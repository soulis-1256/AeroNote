use aeronote_domain::{
    DomainError, DomainResult, Frontmatter, Hlc, NoteId, NoteKind, SyncEntry, SyncMetadataStore,
    normalize_tags, slugify_title,
};
use chrono::{DateTime, Utc};

/// Default retention window before tombstones can be safely garbage-collected (90 days).
pub const TOMBSTONE_RETENTION_DAYS: u64 = 90;
const MS_PER_DAY: u64 = 86_400_000;

/// Parsed public Markdown document passed to the deterministic 3-way merger.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedPublicDoc {
    /// Parsed canonical YAML frontmatter (including preserved unknown keys).
    pub frontmatter: Frontmatter,
    /// Markdown body text.
    pub body: String,
}

/// Codec abstraction allowing `aeronote-sync` to parse/serialize YAML frontmatter
/// via `aeronote-storage` without introducing a crate cycle.
pub trait PublicDocCodec: Send + Sync {
    /// Parses raw UTF-8 `.md` bytes into `(Frontmatter, body)`.
    fn parse(&self, raw: &[u8], fallback_filename: &str) -> DomainResult<ParsedPublicDoc>;
    /// Serializes `(Frontmatter, body)` back to canonical UTF-8 `.md` bytes.
    fn serialize(&self, doc: &ParsedPublicDoc) -> DomainResult<Vec<u8>>;
}

/// Deterministic outcome of reconciling one `NoteId` between a local entry and a remote entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileOutcome {
    /// Both peers already hold identical state (optionally updating `base_snapshot`).
    NoOp {
        /// Optional base snapshot to persist if it was missing.
        update_base: Option<Vec<u8>>,
    },
    /// Local entry is strictly ahead; push local bytes/tombstone to remote.
    PushLocal,
    /// Remote entry fast-forwards local cleanly (overwrite file atomically).
    AcceptRemoteFile {
        /// Remote filename.
        filename: String,
        /// Remote raw bytes.
        bytes: Vec<u8>,
        /// Winner HLC.
        hlc: Hlc,
    },
    /// Remote tombstone supersedes local cleanly.
    AcceptRemoteDelete {
        /// Tombstone HLC.
        hlc: Hlc,
    },
    /// Clean 3-way merge succeeded for a concurrent public `.md` edit; write merged bytes
    /// locally AND push to remote so both converge cleanly.
    CleanMerge {
        /// Preserved filename.
        filename: String,
        /// Merged `.md` bytes.
        merged_bytes: Vec<u8>,
        /// Converged HLC (`> max(local, remote)`).
        hlc: Hlc,
    },
    /// Overlapping edit conflict (or newer-delete vs local-edit conflict):
    /// preserves BOTH revisions with zero silent data loss!
    ConflictPreserved {
        /// Canonical primary entry to keep/write at `orig_id` (or `None` if tombstoned on delete-wins).
        primary: PrimaryAfterConflict,
        /// Deterministic conflict copy note to persist and replicate.
        conflict_copy: ConflictCopySpec,
    },
}

/// Primary note action when an overlapping or edit-vs-delete conflict occurs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrimaryAfterConflict {
    /// Keep local canonical bytes intact at `orig_id` and advance HLC so remote fast-forwards.
    KeepLocalAndPush {
        /// Updated HLC (`> max(local, remote)`).
        hlc: Hlc,
    },
    /// Accept remote's newer canonical bytes at `orig_id` and advance HLC so both peers converge
    /// with the newer revision as primary while preserving local's older revision in `conflict_copy`.
    AcceptRemoteAndPush {
        /// Winning remote filename.
        filename: String,
        /// Winning remote raw bytes.
        bytes: Vec<u8>,
        /// Updated HLC (`> max(local, remote)`).
        hlc: Hlc,
    },
    /// Record tombstone for `orig_id` while saving edited text into `conflict_copy`.
    DeleteOriginal {
        /// Winning delete HLC.
        hlc: Hlc,
        /// Revision seen by the device that deleted this note.
        deleted_hash: Option<[u8; 32]>,
    },
}

/// Conflict copy generated on overlapping public `.md`, locked private `.md.enc`,
/// or conflicting-title / edit-vs-delete splits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictCopySpec {
    /// Deterministic `NoteId` derived from `(orig_id, rival_hash)` so retries never duplicate copies.
    pub id: NoteId,
    /// Public vs. private.
    pub kind: NoteKind,
    /// Conflict filename (`<slug> (conflict <peer>-<YYYY-MM-DD>-<6hex>).md`, `private/<uuid>.conflict.<peer>-<6hex>.md.enc`,
    /// or a standalone `<slug>-<6hex>.md` filename when split into an independent note).
    pub filename: String,
    /// Exact raw bytes of the preserved rival revision.
    pub bytes: Vec<u8>,
    /// HLC timestamp for the conflict copy.
    pub hlc: Hlc,
    /// `Some(orig_id)` when this file is an unresolved conflict copy attached to `orig_id`;
    /// `None` when promoted to a separate normal independent note (title split or public edit-vs-delete).
    pub conflict_of: Option<NoteId>,
}

/// Deterministically computes a conflict copy `NoteId` from `(original_id, rival_bytes_hash)`
/// so repeated sync retries across partitions never create duplicate conflict copies.
#[must_use]
pub fn deterministic_conflict_note_id(orig_id: NoteId, rival_hash: &[u8; 32]) -> NoteId {
    let mut input = [0u8; 48];
    input[0..16].copy_from_slice(orig_id.as_bytes());
    input[16..48].copy_from_slice(rival_hash);
    let digest = blake3::derive_key("aeronote conflict copy uuid v1", &input);
    let mut uuid_bytes = [0u8; 16];
    uuid_bytes.copy_from_slice(&digest[..16]);
    // Set RFC 4122 variant & v4-compatible version bits so it parses as a standard UUID.
    uuid_bytes[6] = (uuid_bytes[6] & 0x0f) | 0x40;
    uuid_bytes[8] = (uuid_bytes[8] & 0x3f) | 0x80;
    NoteId::from_uuid(uuid::Uuid::from_bytes(uuid_bytes))
}

/// Builds the canonical public conflict filename:
/// `<slug> (conflict <peer_name>-<YYYY-MM-DD>-<6hex>).md`.
///
/// The deterministic 6-hex-char suffix derived from `conflict_id` prevents filename collisions
/// when multiple conflicts occur on the same note with the same peer on the same day.
#[must_use]
pub fn public_conflict_filename(
    original_filename: &str,
    peer_name: &str,
    date: DateTime<Utc>,
    conflict_id: NoteId,
) -> String {
    let stem = original_filename
        .strip_suffix(".md")
        .unwrap_or(original_filename);
    let safe_peer = slugify_title(peer_name);
    let date_str = date.format("%Y-%m-%d");
    let tag = short_conflict_tag(conflict_id);
    format!("{stem} (conflict {safe_peer}-{date_str}-{tag}).md")
}

/// Builds the canonical locked-private conflict filename:
/// `private/<uuid>.conflict.<peer>-<6hex>.md.enc`.
#[must_use]
pub fn private_conflict_filename(orig_id: NoteId, peer_name: &str, conflict_id: NoteId) -> String {
    let safe_peer = slugify_title(peer_name);
    let tag = short_conflict_tag(conflict_id);
    format!("private/{orig_id}.conflict.{safe_peer}-{tag}.md.enc")
}

/// Builds a clean standalone filename for a separate independent note created when
/// two devices rename a note to different titles offline or an edit survives a delete.
#[must_use]
pub fn independent_split_filename(title: &str, done: bool, note_id: NoteId) -> String {
    let raw_slug = slugify_title(title);
    let stem = if raw_slug.is_empty() {
        "untitled".to_owned()
    } else {
        raw_slug
    };
    let tag = short_conflict_tag(note_id);
    if done {
        format!("archive/{stem}-{tag}.md")
    } else {
        format!("{stem}-{tag}.md")
    }
}

/// Returns `true` when both peers independently renamed a note to two different titles offline.
#[must_use]
pub fn titles_conflict(
    base: Option<&ParsedPublicDoc>,
    local: &ParsedPublicDoc,
    remote: &ParsedPublicDoc,
) -> bool {
    let lt = local.frontmatter.title.trim();
    let rt = remote.frontmatter.title.trim();
    if lt == rt {
        return false;
    }
    if let Some(b) = base {
        let bt = b.frontmatter.title.trim();
        lt != bt && rt != bt
    } else {
        !lt.is_empty() && !rt.is_empty()
    }
}

fn short_conflict_tag(id: NoteId) -> String {
    let b = id.as_bytes();
    format!("{:02x}{:02x}{:02x}", b[0], b[1], b[2])
}

/// Deterministically merges frontmatter fields + Markdown body via `diffy::merge`.
///
/// Frontmatter merge rules:
/// - `pinned`, `done`, `title`: per-field 3-way check against `base` (if only one side
///   changed from `base`, keep that change; if both changed, higher HLC wins).
/// - `tags`: when both sides changed from `base` (or no `base`), merged via **set union**!
/// - `extra`: preserved union with higher HLC winning conflicting keys.
/// - Markdown body: deterministic `diffy::merge(base_body, local_body, remote_body)`.
#[must_use]
pub fn merge_public_docs(
    base: Option<&ParsedPublicDoc>,
    local: &ParsedPublicDoc,
    remote: &ParsedPublicDoc,
    local_hlc: Hlc,
    remote_hlc: Hlc,
) -> Option<ParsedPublicDoc> {
    let remote_wins_tie = remote_hlc > local_hlc;

    let merged_title = merge_scalar(
        base.map(|b| &b.frontmatter.title),
        &local.frontmatter.title,
        &remote.frontmatter.title,
        remote_wins_tie,
    );
    let merged_done = merge_scalar(
        base.map(|b| &b.frontmatter.done),
        &local.frontmatter.done,
        &remote.frontmatter.done,
        remote_wins_tie,
    );
    let merged_pinned = merge_scalar(
        base.map(|b| &b.frontmatter.pinned),
        &local.frontmatter.pinned,
        &remote.frontmatter.pinned,
        remote_wins_tie,
    );
    let merged_tags = merge_tags(
        base.map(|b| b.frontmatter.tags.as_slice()),
        &local.frontmatter.tags,
        &remote.frontmatter.tags,
    );

    // Preserve unknown YAML extra keys without loss.
    let mut merged_extra = local.frontmatter.extra.clone();
    for (rk, rv) in &remote.frontmatter.extra {
        if let Some((_, lv)) = merged_extra.iter_mut().find(|(lk, _)| lk == rk) {
            if lv != rv && remote_wins_tie {
                *lv = rv.clone();
            }
        } else {
            merged_extra.push((rk.clone(), rv.clone()));
        }
    }

    let merged_body = if body_eq(&local.body, &remote.body) {
        local.body.clone()
    } else if let Some(b) = base {
        if body_eq(&local.body, &b.body) {
            remote.body.clone()
        } else if body_eq(&remote.body, &b.body) {
            local.body.clone()
        } else {
            // Canonicalize argument order by HLC so `diffy::merge` produces identical output
            // regardless of which peer initiates!
            let (first, second) = if local_hlc <= remote_hlc {
                (local.body.as_str(), remote.body.as_str())
            } else {
                (remote.body.as_str(), local.body.as_str())
            };
            match diffy::merge(&b.body, first, second) {
                Ok(merged) => merged,
                Err(_) => return None,
            }
        }
    } else {
        // Without a common ancestor and with differing bodies, check if one is empty.
        if local.body.trim().is_empty() {
            remote.body.clone()
        } else if remote.body.trim().is_empty() {
            local.body.clone()
        } else {
            return None;
        }
    };

    let created_at = local
        .frontmatter
        .created_at
        .min(remote.frontmatter.created_at);
    let updated_at = local
        .frontmatter
        .updated_at
        .max(remote.frontmatter.updated_at);

    Some(ParsedPublicDoc {
        frontmatter: Frontmatter {
            id: local.frontmatter.id,
            title: merged_title,
            done: merged_done,
            pinned: merged_pinned,
            tags: merged_tags,
            created_at,
            updated_at,
            conflict_of: local
                .frontmatter
                .conflict_of
                .or(remote.frontmatter.conflict_of),
            extra: merged_extra,
        },
        body: merged_body,
    })
}

// Relayed tombstones store the deleted revision's digest in `content_hash` when no local
// snapshot exists, allowing peers to keep forwarding it without copying deleted file bytes.
pub(crate) fn snapshot_hash(entry: &SyncEntry) -> Option<[u8; 32]> {
    entry
        .base_snapshot
        .as_deref()
        .map(|b| *blake3::hash(b).as_bytes())
        .or_else(|| {
            (entry.is_deleted && entry.content_hash != [0; 32]).then_some(entry.content_hash)
        })
}

/// Core state machine reconciling one note between local and remote peers.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn reconcile_note(
    local: Option<(&SyncEntry, Option<&[u8]>)>,
    remote: Option<(&SyncEntry, Option<&[u8]>)>,
    remote_base_hash: Option<[u8; 32]>,
    local_device_name: &str,
    remote_peer_name: &str,
    next_hlc: Hlc,
    now: DateTime<Utc>,
    codec: &dyn PublicDocCodec,
) -> DomainResult<ReconcileOutcome> {
    match (local, remote) {
        (None, None) => Ok(ReconcileOutcome::NoOp { update_base: None }),
        (Some(_), None) => Ok(ReconcileOutcome::PushLocal),
        (None, Some((r_meta, r_bytes))) => {
            if r_meta.is_deleted {
                return Ok(ReconcileOutcome::AcceptRemoteDelete { hlc: r_meta.hlc });
            }
            let bytes = r_bytes.ok_or_else(|| {
                DomainError::SyncFailure(format!("missing remote bytes for note {}", r_meta.id))
            })?;
            Ok(ReconcileOutcome::AcceptRemoteFile {
                filename: r_meta.filename.clone(),
                bytes: bytes.to_vec(),
                hlc: r_meta.hlc,
            })
        }
        (Some((l_meta, l_bytes)), Some((r_meta, r_bytes))) => {
            let local_base_hash = snapshot_hash(l_meta);

            // 1. Already converged on content? Still propagate clean untitled -> slug renames!
            if !l_meta.is_deleted
                && !r_meta.is_deleted
                && l_meta.content_hash == r_meta.content_hash
            {
                if l_meta.filename != r_meta.filename {
                    let local_untitled = is_untitled_filename(&l_meta.filename);
                    let remote_untitled = is_untitled_filename(&r_meta.filename);
                    if (local_untitled && !remote_untitled)
                        || (local_untitled == remote_untitled && r_meta.hlc > l_meta.hlc)
                    {
                        if let Some(bytes) = l_bytes.or(r_bytes) {
                            return Ok(ReconcileOutcome::AcceptRemoteFile {
                                filename: r_meta.filename.clone(),
                                bytes: bytes.to_vec(),
                                hlc: r_meta.hlc.max(l_meta.hlc),
                            });
                        }
                    } else if (!local_untitled && remote_untitled)
                        || (local_untitled == remote_untitled && l_meta.hlc > r_meta.hlc)
                    {
                        return Ok(ReconcileOutcome::PushLocal);
                    }
                }
                let update_base = if !l_meta.kind.is_attachment() && l_meta.base_snapshot.is_none()
                {
                    l_bytes.map(ToOwned::to_owned)
                } else {
                    None
                };
                return Ok(ReconcileOutcome::NoOp { update_base });
            }

            // 2. Both deleted -> converge tombstone
            if l_meta.is_deleted && r_meta.is_deleted {
                if r_meta.hlc > l_meta.hlc {
                    return Ok(ReconcileOutcome::AcceptRemoteDelete { hlc: r_meta.hlc });
                }
                return Ok(ReconcileOutcome::NoOp { update_base: None });
            }

            // 2b. Immutable image attachments: never 3-way merge or create binary conflict copies.
            if l_meta.kind.is_attachment() || r_meta.kind.is_attachment() {
                if l_meta.is_deleted && !r_meta.is_deleted {
                    if l_meta.hlc > r_meta.hlc {
                        return Ok(ReconcileOutcome::PushLocal);
                    }
                    let remote_bytes = r_bytes.ok_or_else(|| {
                        DomainError::SyncFailure(format!(
                            "missing remote attachment bytes for {}",
                            r_meta.id
                        ))
                    })?;
                    return Ok(ReconcileOutcome::AcceptRemoteFile {
                        filename: r_meta.filename.clone(),
                        bytes: remote_bytes.to_vec(),
                        hlc: r_meta.hlc,
                    });
                }
                if !l_meta.is_deleted && r_meta.is_deleted {
                    if r_meta.hlc > l_meta.hlc {
                        return Ok(ReconcileOutcome::AcceptRemoteDelete { hlc: r_meta.hlc });
                    }
                    return Ok(ReconcileOutcome::PushLocal);
                }
                if r_meta.hlc > l_meta.hlc {
                    let remote_bytes = r_bytes.ok_or_else(|| {
                        DomainError::SyncFailure(format!(
                            "missing remote attachment bytes for {}",
                            r_meta.id
                        ))
                    })?;
                    return Ok(ReconcileOutcome::AcceptRemoteFile {
                        filename: r_meta.filename.clone(),
                        bytes: remote_bytes.to_vec(),
                        hlc: r_meta.hlc,
                    });
                }
                return Ok(ReconcileOutcome::PushLocal);
            }

            // 3. Local deleted vs Remote alive (Edit vs Delete)
            if l_meta.is_deleted && !r_meta.is_deleted {
                let remote_bytes = r_bytes.ok_or_else(|| {
                    DomainError::SyncFailure(format!("missing remote bytes for {}", r_meta.id))
                })?;
                // Only an exact match proves the deleting device saw this version.
                if local_base_hash == Some(r_meta.content_hash) && l_meta.hlc >= r_meta.hlc {
                    return Ok(ReconcileOutcome::PushLocal);
                }
                if r_meta.hlc > l_meta.hlc {
                    // Newer edit wins over older delete!
                    return Ok(ReconcileOutcome::AcceptRemoteFile {
                        filename: r_meta.filename.clone(),
                        bytes: remote_bytes.to_vec(),
                        hlc: r_meta.hlc,
                    });
                }
                // Strictly newer delete vs un-synced remote edit: preserve edited text as an
                // independent note (for public notes) or encrypted sibling (for locked private notes).
                let copy = build_independent_or_private_copy(
                    r_meta,
                    remote_bytes,
                    remote_peer_name,
                    next_hlc,
                    codec,
                )?;
                return Ok(ReconcileOutcome::ConflictPreserved {
                    primary: PrimaryAfterConflict::DeleteOriginal {
                        hlc: l_meta.hlc,
                        deleted_hash: local_base_hash,
                    },
                    conflict_copy: copy,
                });
            }

            // 4. Local alive vs Remote deleted (Edit vs Delete)
            if !l_meta.is_deleted && r_meta.is_deleted {
                let local_bytes = l_bytes.ok_or_else(|| {
                    DomainError::SyncFailure(format!("missing local bytes for {}", l_meta.id))
                })?;
                // Only an exact match proves the deleting device saw this version.
                if remote_base_hash == Some(l_meta.content_hash) && r_meta.hlc >= l_meta.hlc {
                    return Ok(ReconcileOutcome::AcceptRemoteDelete { hlc: r_meta.hlc });
                }
                if l_meta.hlc > r_meta.hlc {
                    // Newer local edit wins over older remote delete!
                    return Ok(ReconcileOutcome::PushLocal);
                }
                // Strictly newer remote delete vs unsynced local edit: preserve local edit cleanly!
                let copy = build_independent_or_private_copy(
                    l_meta,
                    local_bytes,
                    local_device_name,
                    next_hlc,
                    codec,
                )?;
                return Ok(ReconcileOutcome::ConflictPreserved {
                    primary: PrimaryAfterConflict::DeleteOriginal {
                        hlc: r_meta.hlc,
                        deleted_hash: remote_base_hash,
                    },
                    conflict_copy: copy,
                });
            }

            // 5. Both alive with different content_hash: causal fast-forward checks!
            let local_bytes = l_bytes.ok_or_else(|| {
                DomainError::SyncFailure(format!("missing local bytes for {}", l_meta.id))
            })?;
            let remote_bytes = r_bytes.ok_or_else(|| {
                DomainError::SyncFailure(format!("missing remote bytes for {}", r_meta.id))
            })?;

            // Exact ancestor fast-forward (works even with clock skew or one missing base):
            // - Remote descended directly from local's exact current bytes -> AcceptRemoteFile
            // - Local descended directly from remote's exact current bytes -> PushLocal
            if remote_base_hash == Some(l_meta.content_hash) {
                return Ok(ReconcileOutcome::AcceptRemoteFile {
                    filename: r_meta.filename.clone(),
                    bytes: remote_bytes.to_vec(),
                    hlc: r_meta.hlc,
                });
            }
            if local_base_hash == Some(r_meta.content_hash) {
                return Ok(ReconcileOutcome::PushLocal);
            }
            if let Some(base_hash) = local_base_hash
                && remote_base_hash == Some(base_hash)
            {
                if l_meta.content_hash == base_hash {
                    return Ok(ReconcileOutcome::AcceptRemoteFile {
                        filename: r_meta.filename.clone(),
                        bytes: remote_bytes.to_vec(),
                        hlc: r_meta.hlc,
                    });
                }
                if r_meta.content_hash == base_hash {
                    return Ok(ReconcileOutcome::PushLocal);
                }
            }

            // Special case: `private/vault.key` PIN rotation - never fork `vault.key` into a
            // conflict file; higher HLC wins cleanly so both devices keep the latest PIN wrapper.
            if l_meta.filename == "private/vault.key" || r_meta.filename == "private/vault.key" {
                if r_meta.hlc > l_meta.hlc {
                    return Ok(ReconcileOutcome::AcceptRemoteFile {
                        filename: r_meta.filename.clone(),
                        bytes: remote_bytes.to_vec(),
                        hlc: r_meta.hlc,
                    });
                }
                return Ok(ReconcileOutcome::PushLocal);
            }

            // 6. Concurrent edits on both sides!
            match l_meta.kind {
                NoteKind::PublicMd => {
                    // Only treat `l_meta.base_snapshot` as a 3-way common ancestor when BOTH
                    // peers agree on that exact base hash (or remote lacks a base while local
                    // genuinely diverged from its base). Passing an unshared base when
                    // `local == base` would falsely roll back local to a stale remote!
                    let base_is_common_ancestor = local_base_hash.is_some()
                        && (local_base_hash == remote_base_hash
                            || (remote_base_hash.is_none()
                                && local_base_hash != Some(l_meta.content_hash)));
                    let base_doc = if base_is_common_ancestor {
                        l_meta
                            .base_snapshot
                            .as_deref()
                            .and_then(|b| codec.parse(b, &l_meta.filename).ok())
                    } else {
                        None
                    };
                    let local_doc = codec.parse(local_bytes, &l_meta.filename)?;
                    let remote_doc = codec.parse(remote_bytes, &r_meta.filename)?;

                    // Conflicting offline title renames: split into two separate independent notes
                    // so neither title is silently overwritten and no awkward title merge UI is needed.
                    if titles_conflict(base_doc.as_ref(), &local_doc, &remote_doc) {
                        if r_meta.hlc > l_meta.hlc {
                            let copy = build_independent_public_copy(
                                l_meta,
                                local_bytes,
                                next_hlc,
                                codec,
                            )?;
                            return Ok(ReconcileOutcome::ConflictPreserved {
                                primary: PrimaryAfterConflict::AcceptRemoteAndPush {
                                    filename: r_meta.filename.clone(),
                                    bytes: remote_bytes.to_vec(),
                                    hlc: next_hlc,
                                },
                                conflict_copy: copy,
                            });
                        }
                        let copy =
                            build_independent_public_copy(r_meta, remote_bytes, next_hlc, codec)?;
                        return Ok(ReconcileOutcome::ConflictPreserved {
                            primary: PrimaryAfterConflict::KeepLocalAndPush { hlc: next_hlc },
                            conflict_copy: copy,
                        });
                    }

                    if let Some(merged_doc) = merge_public_docs(
                        base_doc.as_ref(),
                        &local_doc,
                        &remote_doc,
                        l_meta.hlc,
                        r_meta.hlc,
                    ) {
                        let merged_bytes = codec.serialize(&merged_doc)?;
                        let base_name = if is_untitled_filename(&l_meta.filename)
                            && !is_untitled_filename(&r_meta.filename)
                        {
                            r_meta
                                .filename
                                .strip_prefix("archive/")
                                .unwrap_or(&r_meta.filename)
                        } else {
                            l_meta
                                .filename
                                .strip_prefix("archive/")
                                .unwrap_or(&l_meta.filename)
                        };
                        let filename = if merged_doc.frontmatter.done {
                            format!("archive/{base_name}")
                        } else {
                            base_name.to_owned()
                        };
                        return Ok(ReconcileOutcome::CleanMerge {
                            filename,
                            merged_bytes,
                            hlc: next_hlc,
                        });
                    }

                    // Overlapping line conflict: keep the NEWER (higher HLC) revision at orig_id
                    // and preserve the older revision intact as a conflict copy (zero data loss!).
                    if r_meta.hlc > l_meta.hlc {
                        let copy = build_conflict_copy(
                            l_meta,
                            local_bytes,
                            local_device_name,
                            next_hlc,
                            now,
                            codec,
                        )?;
                        Ok(ReconcileOutcome::ConflictPreserved {
                            primary: PrimaryAfterConflict::AcceptRemoteAndPush {
                                filename: r_meta.filename.clone(),
                                bytes: remote_bytes.to_vec(),
                                hlc: next_hlc,
                            },
                            conflict_copy: copy,
                        })
                    } else {
                        let copy = build_conflict_copy(
                            r_meta,
                            remote_bytes,
                            remote_peer_name,
                            next_hlc,
                            now,
                            codec,
                        )?;
                        Ok(ReconcileOutcome::ConflictPreserved {
                            primary: PrimaryAfterConflict::KeepLocalAndPush { hlc: next_hlc },
                            conflict_copy: copy,
                        })
                    }
                }
                NoteKind::PrivateEnc => {
                    // Private `.md.enc` notes stay encrypted while locked: keep higher-HLC
                    // ciphertext at orig_id and preserve the rival ciphertext as conflict sibling.
                    if r_meta.hlc > l_meta.hlc {
                        let copy = build_conflict_copy(
                            l_meta,
                            local_bytes,
                            local_device_name,
                            next_hlc,
                            now,
                            codec,
                        )?;
                        Ok(ReconcileOutcome::ConflictPreserved {
                            primary: PrimaryAfterConflict::AcceptRemoteAndPush {
                                filename: r_meta.filename.clone(),
                                bytes: remote_bytes.to_vec(),
                                hlc: next_hlc,
                            },
                            conflict_copy: copy,
                        })
                    } else {
                        let copy = build_conflict_copy(
                            r_meta,
                            remote_bytes,
                            remote_peer_name,
                            next_hlc,
                            now,
                            codec,
                        )?;
                        Ok(ReconcileOutcome::ConflictPreserved {
                            primary: PrimaryAfterConflict::KeepLocalAndPush { hlc: next_hlc },
                            conflict_copy: copy,
                        })
                    }
                }
                NoteKind::PublicAttachment | NoteKind::PrivateAttachment => {
                    // Handled in step 2b above.
                    Ok(ReconcileOutcome::NoOp { update_base: None })
                }
            }
        }
    }
}

fn body_eq(a: &str, b: &str) -> bool {
    let al = a
        .trim_end_matches(['\r', '\n'])
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l));
    let bl = b
        .trim_end_matches(['\r', '\n'])
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l));
    al.eq(bl)
}

fn is_untitled_filename(filename: &str) -> bool {
    let base = filename.strip_prefix("archive/").unwrap_or(filename);
    let Some(stem) = base.strip_suffix(".md") else {
        return false;
    };
    for prefix in ["untitled", "untitled-note"] {
        if stem == prefix {
            return true;
        }
        if let Some(suffix) = stem.strip_prefix(prefix).and_then(|s| s.strip_prefix('-'))
            && !suffix.is_empty()
            && suffix.chars().all(|c| c.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn build_conflict_copy(
    rival_meta: &SyncEntry,
    rival_bytes: &[u8],
    peer_name: &str,
    hlc: Hlc,
    now: DateTime<Utc>,
    codec: &dyn PublicDocCodec,
) -> DomainResult<ConflictCopySpec> {
    let rival_hash = *blake3::hash(rival_bytes).as_bytes();
    let conflict_id = deterministic_conflict_note_id(rival_meta.id, &rival_hash);

    match rival_meta.kind {
        NoteKind::PublicMd => {
            let mut doc = codec.parse(rival_bytes, &rival_meta.filename)?;
            doc.frontmatter.id = conflict_id;
            doc.frontmatter.conflict_of = Some(rival_meta.id);
            let serialized = codec.serialize(&doc)?;
            let filename =
                public_conflict_filename(&rival_meta.filename, peer_name, now, conflict_id);
            Ok(ConflictCopySpec {
                id: conflict_id,
                kind: NoteKind::PublicMd,
                filename,
                bytes: serialized,
                hlc,
                conflict_of: Some(rival_meta.id),
            })
        }
        NoteKind::PrivateEnc => {
            let filename = private_conflict_filename(rival_meta.id, peer_name, conflict_id);
            Ok(ConflictCopySpec {
                id: conflict_id,
                kind: NoteKind::PrivateEnc,
                filename,
                bytes: rival_bytes.to_vec(),
                hlc,
                conflict_of: Some(rival_meta.id),
            })
        }
        NoteKind::PublicAttachment | NoteKind::PrivateAttachment => Err(DomainError::SyncFailure(
            "attachments never produce conflict copies".to_owned(),
        )),
    }
}

fn build_independent_public_copy(
    rival_meta: &SyncEntry,
    rival_bytes: &[u8],
    hlc: Hlc,
    codec: &dyn PublicDocCodec,
) -> DomainResult<ConflictCopySpec> {
    let rival_hash = *blake3::hash(rival_bytes).as_bytes();
    let new_id = deterministic_conflict_note_id(rival_meta.id, &rival_hash);
    let mut doc = codec.parse(rival_bytes, &rival_meta.filename)?;
    doc.frontmatter.id = new_id;
    doc.frontmatter.conflict_of = None;
    let serialized = codec.serialize(&doc)?;
    let filename = independent_split_filename(&doc.frontmatter.title, doc.frontmatter.done, new_id);
    Ok(ConflictCopySpec {
        id: new_id,
        kind: NoteKind::PublicMd,
        filename,
        bytes: serialized,
        hlc,
        conflict_of: None,
    })
}

fn build_independent_or_private_copy(
    rival_meta: &SyncEntry,
    rival_bytes: &[u8],
    peer_name: &str,
    hlc: Hlc,
    codec: &dyn PublicDocCodec,
) -> DomainResult<ConflictCopySpec> {
    match rival_meta.kind {
        NoteKind::PublicMd => build_independent_public_copy(rival_meta, rival_bytes, hlc, codec),
        NoteKind::PrivateEnc => {
            let rival_hash = *blake3::hash(rival_bytes).as_bytes();
            let conflict_id = deterministic_conflict_note_id(rival_meta.id, &rival_hash);
            let filename = private_conflict_filename(rival_meta.id, peer_name, conflict_id);
            Ok(ConflictCopySpec {
                id: conflict_id,
                kind: NoteKind::PrivateEnc,
                filename,
                bytes: rival_bytes.to_vec(),
                hlc,
                conflict_of: None,
            })
        }
        NoteKind::PublicAttachment | NoteKind::PrivateAttachment => Err(DomainError::SyncFailure(
            "attachments never produce conflict copies".to_owned(),
        )),
    }
}

/// Garbage-collects tombstones older than `TOMBSTONE_RETENTION_DAYS` (90 days).
pub fn prune_expired_tombstones(store: &dyn SyncMetadataStore, now_ms: u64) -> DomainResult<usize> {
    let cutoff = now_ms.saturating_sub(TOMBSTONE_RETENTION_DAYS * MS_PER_DAY);
    store.prune_tombstones_before(cutoff)
}

fn merge_scalar<T: Clone + PartialEq>(
    base: Option<&T>,
    local: &T,
    remote: &T,
    remote_wins_tie: bool,
) -> T {
    if local == remote {
        return local.clone();
    }
    if let Some(b) = base {
        if local == b {
            return remote.clone();
        }
        if remote == b {
            return local.clone();
        }
    }
    if remote_wins_tie {
        remote.clone()
    } else {
        local.clone()
    }
}

fn merge_tags(base: Option<&[String]>, local: &[String], remote: &[String]) -> Vec<String> {
    if local == remote {
        return normalize_tags(local);
    }
    if let Some(b) = base {
        if local == b {
            return normalize_tags(remote);
        }
        if remote == b {
            return normalize_tags(local);
        }
    }
    // Concurrent tag edits -> deterministic sorted set union!
    let mut union = normalize_tags(local.iter().chain(remote.iter()));
    union.sort();
    union
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(id: NoteId, title: &str, tags: &[&str], body: &str) -> ParsedPublicDoc {
        let now = DateTime::from_timestamp(1_700_000_000, 0).expect("ts");
        ParsedPublicDoc {
            frontmatter: Frontmatter {
                id,
                title: title.to_owned(),
                done: false,
                pinned: false,
                tags: tags.iter().map(|s| (*s).to_owned()).collect(),
                created_at: now,
                updated_at: now,
                conflict_of: None,
                extra: Vec::new(),
            },
            body: body.to_owned(),
        }
    }

    #[test]
    fn clean_three_way_merge_combines_non_overlapping_lines_and_unions_tags() {
        let id = NoteId::new_v7();
        let base = doc(id, "Trip", &["travel"], "Line 1\nLine 2\nLine 3\nLine 4\n");
        let mut local = doc(
            id,
            "Trip",
            &["travel", "tokyo"],
            "Line 1 (edited A)\nLine 2\nLine 3\nLine 4\n",
        );
        local.frontmatter.pinned = true;
        let remote = doc(
            id,
            "Trip to Japan",
            &["travel", "kyoto"],
            "Line 1\nLine 2\nLine 3\nLine 4 (edited B)\n",
        );

        let merged = merge_public_docs(
            Some(&base),
            &local,
            &remote,
            Hlc::new(10, 0, 1),
            Hlc::new(20, 0, 2),
        )
        .expect("clean merge");

        assert_eq!(merged.frontmatter.title, "Trip to Japan");
        assert!(merged.frontmatter.pinned);
        assert_eq!(merged.frontmatter.tags, vec!["kyoto", "tokyo", "travel"]);
        assert_eq!(
            merged.body,
            "Line 1 (edited A)\nLine 2\nLine 3\nLine 4 (edited B)\n"
        );
    }

    #[test]
    fn overlapping_lines_return_conflict_for_copy_preservation() {
        let id = NoteId::new_v7();
        let base = doc(id, "Roadmap", &["work"], "Release on Friday.\n");
        let local = doc(id, "Roadmap", &["work"], "Release on Thursday.\n");
        let remote = doc(id, "Roadmap", &["work"], "Release on Monday.\n");

        let res = merge_public_docs(
            Some(&base),
            &local,
            &remote,
            Hlc::new(10, 0, 1),
            Hlc::new(20, 0, 2),
        );
        assert!(res.is_none());
    }
}
