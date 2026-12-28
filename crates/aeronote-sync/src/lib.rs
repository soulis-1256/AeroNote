#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]

//! Pure-LAN QUIC + TLS 1.3 peer-to-peer synchronization, mDNS discovery, QR/SPAKE2
//! pairing, HLC tombstones, and 3-way Markdown merging for `AeroNote`.

pub mod diff;
pub mod engine;
pub mod host;
pub mod merge;
pub mod pairing;
pub mod protocol;

pub use diff::{
    ConflictBlockChoice, ConflictDiff, ConflictDiffBlock, ConflictFieldDiff, InlineConflictSegment,
    InlineConflictVariant, InlineConflictView, build_inline_conflict_view, conflict_other_label,
    diff_notes,
};
pub use engine::{LanSyncNode, SyncRoundSummary, peer_id_from_secret_seed};
pub use host::SyncVaultHost;
pub use merge::{
    ConflictCopySpec, ParsedPublicDoc, PrimaryAfterConflict, PublicDocCodec, ReconcileOutcome,
    TOMBSTONE_RETENTION_DAYS, deterministic_conflict_note_id, independent_split_filename,
    merge_public_docs, private_conflict_filename, prune_expired_tombstones,
    public_conflict_filename, reconcile_note, titles_conflict,
};
pub use pairing::{
    MAX_PIN_ATTEMPTS, PAIRING_TTL, ParsedQrPairing, PinPairingSession, QrMatrix, QrPairingSession,
    encode_qr_matrix, parse_qr_uri,
};
pub use protocol::{
    MDNS_SERVICE_NAME, ManifestItem, ManifestRequest, ManifestResponse, PAIR_ALPN, SYNC_ALPN,
    SYNC_PROTOCOL_VERSION,
};

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    use aeronote_domain::{
        ConflictRecord, DeviceKind, DomainError, DomainResult, Frontmatter, Hlc, HlcClock, NoteId,
        NoteKind, PeerId, SyncEntry,
    };
    use chrono::{DateTime, Utc};
    use proptest::prelude::*;

    use super::*;

    /// Lightweight pure-memory `SyncVaultHost` for deterministic QUIC & `proptest` fuzzing.
    #[derive(Debug)]
    struct SimPeerHost {
        name: String,
        kind: DeviceKind,
        clock: Mutex<HlcClock>,
        paired: Mutex<HashSet<PeerId>>,
        entries: Mutex<HashMap<NoteId, SyncEntry>>,
        files: Mutex<HashMap<String, Vec<u8>>>,
        conflicts: Mutex<Vec<ConflictRecord>>,
    }

    impl SimPeerHost {
        fn new(name: &str, node_prefix: u64) -> Arc<Self> {
            Arc::new(Self {
                name: name.to_owned(),
                kind: DeviceKind::Desktop,
                clock: Mutex::new(HlcClock::new(node_prefix)),
                paired: Mutex::new(HashSet::new()),
                entries: Mutex::new(HashMap::new()),
                files: Mutex::new(HashMap::new()),
                conflicts: Mutex::new(Vec::new()),
            })
        }

        fn write_public_doc(
            &self,
            id: NoteId,
            filename: &str,
            title: &str,
            tags: Vec<String>,
            body: &str,
        ) {
            let now = DateTime::from_timestamp(1_700_000_000, 0).expect("ts");
            let doc = ParsedPublicDoc {
                frontmatter: Frontmatter {
                    id,
                    title: title.to_owned(),
                    done: false,
                    pinned: false,
                    tags,
                    created_at: now,
                    updated_at: now,
                    conflict_of: None,
                    extra: Vec::new(),
                },
                body: body.to_owned(),
            };
            let bytes = self.serialize(&doc).expect("serialize");
            let hash = *blake3::hash(&bytes).as_bytes();
            let hlc = self.next_hlc();
            let base = self
                .entries
                .lock()
                .expect("lock")
                .get(&id)
                .and_then(|e| e.base_snapshot.clone());
            self.files
                .lock()
                .expect("lock")
                .insert(filename.to_owned(), bytes);
            self.entries.lock().expect("lock").insert(
                id,
                SyncEntry {
                    id,
                    kind: NoteKind::PublicMd,
                    filename: filename.to_owned(),
                    content_hash: hash,
                    hlc,
                    is_deleted: false,
                    base_snapshot: base,
                },
            );
        }

        fn write_private_ciphertext(&self, id: NoteId, ciphertext: Vec<u8>) {
            let filename = format!("private/{id}.md.enc");
            let hash = *blake3::hash(&ciphertext).as_bytes();
            let hlc = self.next_hlc();
            let base = self
                .entries
                .lock()
                .expect("lock")
                .get(&id)
                .and_then(|e| e.base_snapshot.clone());
            self.files
                .lock()
                .expect("lock")
                .insert(filename.clone(), ciphertext);
            self.entries.lock().expect("lock").insert(
                id,
                SyncEntry {
                    id,
                    kind: NoteKind::PrivateEnc,
                    filename,
                    content_hash: hash,
                    hlc,
                    is_deleted: false,
                    base_snapshot: base,
                },
            );
        }

        fn delete_local(&self, id: NoteId) {
            let hlc = self.next_hlc();
            let mut entries = self.entries.lock().expect("lock");
            if let Some(entry) = entries.get_mut(&id) {
                let deleted_bytes = self.files.lock().expect("lock").remove(&entry.filename);
                entry.is_deleted = true;
                entry.content_hash = [0u8; 32];
                entry.hlc = hlc;
                if deleted_bytes.is_some() {
                    entry.base_snapshot = deleted_bytes;
                }
            }
        }

        fn state_fingerprint(&self) -> Vec<(NoteId, Option<[u8; 32]>)> {
            let mut out: Vec<_> = self
                .entries
                .lock()
                .expect("lock")
                .values()
                .map(|e| (e.id, (!e.is_deleted).then_some(e.content_hash)))
                .collect();
            out.sort_by_key(|(id, _)| *id);
            out
        }

        fn live_text(&self, id: NoteId) -> Option<String> {
            let entry = self.get_sync_entry(id).expect("entry")?;
            if entry.is_deleted {
                return None;
            }
            let bytes = self.read_file_bytes(&entry.filename).expect("live file");
            if entry.kind == NoteKind::PublicMd {
                Some(
                    self.parse(&bytes, &entry.filename)
                        .expect("valid note")
                        .body,
                )
            } else {
                Some(String::from_utf8(bytes).expect("synthetic ciphertext"))
            }
        }

        fn all_live_bytes(&self) -> Vec<Vec<u8>> {
            let entries = self.entries.lock().expect("lock");
            let files = self.files.lock().expect("lock");
            entries
                .values()
                .filter(|e| !e.is_deleted)
                .map(|e| {
                    let bytes = files.get(&e.filename).expect("live entry must have a file");
                    assert_eq!(
                        blake3::hash(bytes).as_bytes(),
                        &e.content_hash,
                        "{}",
                        e.filename
                    );
                    bytes.clone()
                })
                .collect()
        }
    }

    impl PublicDocCodec for SimPeerHost {
        fn parse(&self, raw: &[u8], _fallback_filename: &str) -> DomainResult<ParsedPublicDoc> {
            let s =
                std::str::from_utf8(raw).map_err(|e| DomainError::StorageFailure(e.to_string()))?;
            let after_open = s
                .strip_prefix("---\n")
                .ok_or_else(|| DomainError::StorageFailure("missing frontmatter".to_owned()))?;
            let (yaml, body) = after_open.split_once("\n---\n").ok_or_else(|| {
                DomainError::StorageFailure("unterminated frontmatter".to_owned())
            })?;
            let fm: Frontmatter = serde_yaml_ng::from_str(yaml)
                .map_err(|e| DomainError::StorageFailure(e.to_string()))?;
            Ok(ParsedPublicDoc {
                frontmatter: fm,
                body: body.strip_prefix('\n').unwrap_or(body).to_owned(),
            })
        }

        fn serialize(&self, doc: &ParsedPublicDoc) -> DomainResult<Vec<u8>> {
            let yaml = serde_yaml_ng::to_string(&doc.frontmatter)
                .map_err(|e| DomainError::StorageFailure(e.to_string()))?;
            Ok(format!("---\n{}---\n\n{}", yaml, doc.body).into_bytes())
        }
    }

    impl SyncVaultHost for SimPeerHost {
        fn device_name(&self) -> String {
            self.name.clone()
        }

        fn device_kind(&self) -> DeviceKind {
            self.kind
        }

        fn is_peer_paired(&self, peer_id: &PeerId) -> DomainResult<bool> {
            Ok(self.paired.lock().expect("lock").contains(peer_id))
        }

        fn record_paired_peer(
            &self,
            peer_id: PeerId,
            _device_name: String,
            _device_kind: DeviceKind,
        ) -> DomainResult<()> {
            self.paired.lock().expect("lock").insert(peer_id);
            Ok(())
        }

        fn mark_peer_synced(
            &self,
            _peer_id: &PeerId,
            _synced_at: DateTime<Utc>,
        ) -> DomainResult<()> {
            Ok(())
        }

        fn next_hlc(&self) -> Hlc {
            let now_ms = 1_700_000_000_000;
            self.clock.lock().expect("lock").tick(now_ms)
        }

        fn receive_hlc(&self, remote: Hlc) -> Hlc {
            let now_ms = 1_700_000_000_000;
            self.clock.lock().expect("lock").receive(now_ms, remote)
        }

        fn list_sync_entries(&self) -> DomainResult<Vec<SyncEntry>> {
            Ok(self
                .entries
                .lock()
                .expect("lock")
                .values()
                .cloned()
                .collect())
        }

        fn get_sync_entry(&self, id: NoteId) -> DomainResult<Option<SyncEntry>> {
            Ok(self.entries.lock().expect("lock").get(&id).cloned())
        }

        fn read_file_bytes(&self, filename: &str) -> DomainResult<Vec<u8>> {
            self.files
                .lock()
                .expect("lock")
                .get(filename)
                .cloned()
                .ok_or_else(|| DomainError::NoteNotFound(filename.to_owned()))
        }

        fn apply_synced_file(
            &self,
            id: NoteId,
            kind: NoteKind,
            filename: &str,
            bytes: &[u8],
            hlc: Hlc,
            base_snapshot: Option<Vec<u8>>,
            _source_peer: Option<&PeerId>,
        ) -> DomainResult<()> {
            let hash = *blake3::hash(bytes).as_bytes();
            self.files
                .lock()
                .expect("lock")
                .insert(filename.to_owned(), bytes.to_vec());
            self.entries.lock().expect("lock").insert(
                id,
                SyncEntry {
                    id,
                    kind,
                    filename: filename.to_owned(),
                    content_hash: hash,
                    hlc,
                    is_deleted: false,
                    base_snapshot,
                },
            );
            Ok(())
        }

        fn update_sync_meta(&self, entry: &SyncEntry) -> DomainResult<()> {
            self.entries
                .lock()
                .expect("lock")
                .insert(entry.id, entry.clone());
            Ok(())
        }

        fn apply_synced_delete(
            &self,
            id: NoteId,
            kind: NoteKind,
            filename: &str,
            hlc: Hlc,
            deleted_hash: Option<[u8; 32]>,
            _source_peer: Option<&PeerId>,
        ) -> DomainResult<()> {
            let deleted_bytes = self.files.lock().expect("lock").remove(filename);
            let mut entries = self.entries.lock().expect("lock");
            let prev_base = entries.get(&id).and_then(|e| e.base_snapshot.clone());
            entries.insert(
                id,
                SyncEntry {
                    id,
                    kind,
                    filename: filename.to_owned(),
                    content_hash: deleted_hash.unwrap_or_default(),
                    hlc,
                    is_deleted: true,
                    base_snapshot: deleted_bytes.or(prev_base),
                },
            );
            Ok(())
        }

        fn notify_conflict(&self, conflict: ConflictRecord) {
            self.conflicts.lock().expect("lock").push(conflict);
        }
    }

    /// Runs a symmetric in-memory sync round between initiator `a` and responder `b`
    /// using the exact same `reconcile_note` state machine as `LanSyncNode`.
    #[allow(clippy::too_many_lines)]
    fn sim_sync_round(a: &SimPeerHost, b: &SimPeerHost) {
        let now = DateTime::from_timestamp(1_700_000_000, 0).expect("ts");
        let a_entries = a.list_sync_entries().expect("a entries");
        let b_entries = b.list_sync_entries().expect("b entries");
        let a_map: HashMap<NoteId, SyncEntry> = a_entries.into_iter().map(|e| (e.id, e)).collect();
        let b_map: HashMap<NoteId, SyncEntry> = b_entries.into_iter().map(|e| (e.id, e)).collect();

        for e in b_map.values() {
            let _ = a.receive_hlc(e.hlc);
        }
        for e in a_map.values() {
            let _ = b.receive_hlc(e.hlc);
        }

        let mut ids: Vec<NoteId> = a_map
            .keys()
            .chain(b_map.keys())
            .copied()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        ids.sort();

        for id in ids {
            let l_entry = a_map.get(&id);
            let r_entry = b_map.get(&id);
            let l_bytes = l_entry
                .filter(|e| !e.is_deleted)
                .map(|e| a.read_file_bytes(&e.filename).expect("live file on a"));
            let r_bytes = r_entry
                .filter(|e| !e.is_deleted)
                .map(|e| b.read_file_bytes(&e.filename).expect("live file on b"));

            let next_hlc = a.next_hlc();
            let remote_base_hash = r_entry.and_then(merge::snapshot_hash);
            let outcome = reconcile_note(
                l_entry.map(|e| (e, l_bytes.as_deref())),
                r_entry.map(|e| (e, r_bytes.as_deref())),
                remote_base_hash,
                &a.name,
                &b.name,
                next_hlc,
                now,
                a,
            )
            .expect("reconcile");

            match outcome {
                ReconcileOutcome::NoOp { update_base } => {
                    if let (Some(l), Some(base)) = (l_entry, update_base) {
                        let mut u = l.clone();
                        u.base_snapshot = Some(base.clone());
                        a.update_sync_meta(&u).expect("u a");
                        if let Some(r) = r_entry {
                            let mut rb = r.clone();
                            rb.base_snapshot = Some(base);
                            b.update_sync_meta(&rb).expect("u b");
                        }
                    }
                }
                ReconcileOutcome::PushLocal => {
                    if let Some(l) = l_entry {
                        if l.is_deleted {
                            b.apply_synced_delete(
                                l.id,
                                l.kind,
                                &l.filename,
                                l.hlc,
                                merge::snapshot_hash(l),
                                None,
                            )
                            .expect("del b");
                        } else if let Some(ref bytes) = l_bytes {
                            let mut u = l.clone();
                            u.base_snapshot = Some(bytes.clone());
                            a.update_sync_meta(&u).expect("u a");
                            b.apply_synced_file(
                                l.id,
                                l.kind,
                                &l.filename,
                                bytes,
                                l.hlc,
                                Some(bytes.clone()),
                                None,
                            )
                            .expect("push b");
                        }
                    }
                }
                ReconcileOutcome::AcceptRemoteFile {
                    filename,
                    bytes,
                    hlc,
                } => {
                    let kind = r_entry.map_or(NoteKind::PublicMd, |r| r.kind);
                    a.apply_synced_file(
                        id,
                        kind,
                        &filename,
                        &bytes,
                        hlc,
                        Some(bytes.clone()),
                        None,
                    )
                    .expect("pull a");
                    if let Some(r) = r_entry {
                        let mut rb = r.clone();
                        rb.base_snapshot = Some(bytes);
                        b.update_sync_meta(&rb).expect("u b");
                    }
                }
                ReconcileOutcome::AcceptRemoteDelete { hlc } => {
                    let (kind, filename) = l_entry
                        .or(r_entry)
                        .map_or((NoteKind::PublicMd, String::new()), |e| {
                            (e.kind, e.filename.clone())
                        });
                    a.apply_synced_delete(id, kind, &filename, hlc, remote_base_hash, None)
                        .expect("del a");
                }
                ReconcileOutcome::CleanMerge {
                    filename,
                    merged_bytes,
                    hlc,
                } => {
                    let kind = l_entry.map_or(NoteKind::PublicMd, |l| l.kind);
                    a.apply_synced_file(
                        id,
                        kind,
                        &filename,
                        &merged_bytes,
                        hlc,
                        Some(merged_bytes.clone()),
                        None,
                    )
                    .expect("merge a");
                    b.apply_synced_file(
                        id,
                        kind,
                        &filename,
                        &merged_bytes,
                        hlc,
                        Some(merged_bytes.clone()),
                        None,
                    )
                    .expect("merge b");
                }
                ReconcileOutcome::ConflictPreserved {
                    primary,
                    conflict_copy,
                } => {
                    let orig_filename = l_entry
                        .or(r_entry)
                        .map_or_else(String::new, |e| e.filename.clone());
                    let orig_kind = l_entry.or(r_entry).map_or(NoteKind::PublicMd, |e| e.kind);

                    a.apply_synced_file(
                        conflict_copy.id,
                        conflict_copy.kind,
                        &conflict_copy.filename,
                        &conflict_copy.bytes,
                        conflict_copy.hlc,
                        Some(conflict_copy.bytes.clone()),
                        None,
                    )
                    .expect("copy a");
                    b.apply_synced_file(
                        conflict_copy.id,
                        conflict_copy.kind,
                        &conflict_copy.filename,
                        &conflict_copy.bytes,
                        conflict_copy.hlc,
                        Some(conflict_copy.bytes.clone()),
                        None,
                    )
                    .expect("copy b");

                    match primary {
                        PrimaryAfterConflict::KeepLocalAndPush { hlc } => {
                            let bytes = l_bytes.expect("local bytes");
                            a.apply_synced_file(
                                id,
                                orig_kind,
                                &orig_filename,
                                &bytes,
                                hlc,
                                Some(bytes.clone()),
                                None,
                            )
                            .expect("keep a");
                            b.apply_synced_file(
                                id,
                                orig_kind,
                                &orig_filename,
                                &bytes,
                                hlc,
                                Some(bytes.clone()),
                                None,
                            )
                            .expect("keep b");
                        }
                        PrimaryAfterConflict::AcceptRemoteAndPush {
                            filename,
                            bytes,
                            hlc,
                        } => {
                            a.apply_synced_file(
                                id,
                                orig_kind,
                                &filename,
                                &bytes,
                                hlc,
                                Some(bytes.clone()),
                                None,
                            )
                            .expect("accept a");
                            b.apply_synced_file(
                                id,
                                orig_kind,
                                &filename,
                                &bytes,
                                hlc,
                                Some(bytes.clone()),
                                None,
                            )
                            .expect("accept b");
                        }
                        PrimaryAfterConflict::DeleteOriginal { hlc, deleted_hash } => {
                            a.apply_synced_delete(
                                id,
                                orig_kind,
                                &orig_filename,
                                hlc,
                                deleted_hash,
                                None,
                            )
                            .expect("del a");
                            b.apply_synced_delete(
                                id,
                                orig_kind,
                                &orig_filename,
                                hlc,
                                deleted_hash,
                                None,
                            )
                            .expect("del b");
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    #[tokio::test]
    async fn live_iroh_quic_zero_trust_qr_pin_pairing_and_encrypted_sync() {
        let host_a = SimPeerHost::new("Atlas", 1);
        let host_b = SimPeerHost::new("Pixel-10", 2);

        let node_a = LanSyncNode::start([0x11u8; 32], Arc::clone(&host_a) as _, false)
            .await
            .expect("start node A");
        let node_b = LanSyncNode::start([0x22u8; 32], Arc::clone(&host_b) as _, false)
            .await
            .expect("start node B");

        let (addrs_a, addrs_b) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let (a, b) = (node_a.direct_addrs(), node_b.direct_addrs());
                if !a.is_empty() && !b.is_empty() {
                    break (a, b);
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("QUIC endpoints ready");

        // 1. Zero-Trust rejection before pairing
        let unpaired_res = node_a
            .sync_with_peer(&node_b.local_peer_id(), Some(addrs_b.clone()))
            .await;
        assert!(matches!(unpaired_res, Err(DomainError::AccessDenied(_))));

        // 2. Wrong 6-digit SPAKE2 PIN MUST fail cryptographically
        let pin_session = node_b.start_pin_pairing().expect("start pin session");
        let wrong_pin = if pin_session.pin == "000000" {
            "111111"
        } else {
            "000000"
        };
        let bad_pair = node_a
            .pair_with_pin(&node_b.local_peer_id(), wrong_pin, Some(addrs_b.clone()))
            .await;
        assert!(
            matches!(bad_pair, Err(DomainError::AccessDenied(_))),
            "wrong SPAKE2 PIN should be rejected, got: {bad_pair:?}"
        );

        // 3. Correct 6-digit SPAKE2 PIN pairing succeeds and pins both Ed25519 EndpointIds
        let paired_b = node_a
            .pair_with_pin(
                &node_b.local_peer_id(),
                &pin_session.pin,
                Some(addrs_b.clone()),
            )
            .await
            .expect("SPAKE2 PIN pair succeeds");
        assert!(paired_b.paired);
        assert_eq!(paired_b.name, "Pixel-10");
        assert!(
            host_a
                .is_peer_paired(&node_b.local_peer_id())
                .expect("a paired")
        );
        assert!(
            host_b
                .is_peer_paired(&node_a.local_peer_id())
                .expect("b paired")
        );

        // 4. Create public `.md` note on A and opaque locked private `.md.enc` ciphertext on B
        let pub_id = NoteId::new_v7();
        host_a.write_public_doc(
            pub_id,
            "sprint.md",
            "Sprint Notes",
            vec!["work".to_owned()],
            "Line 1\nLine 2\nLine 3\n",
        );
        let priv_id = NoteId::new_v7();
        let opaque_ciphertext = b"ANENC\x01012345678901234567890123<opaque-aead-bytes>".to_vec();
        host_b.write_private_ciphertext(priv_id, opaque_ciphertext.clone());

        // 5. Sync over pure-LAN QUIC (no relays, no vault unlock!)
        let round1 = node_a
            .sync_with_peer(&node_b.local_peer_id(), Some(addrs_b.clone()))
            .await
            .expect("sync round 1");
        assert_eq!(round1.files_pulled, 1);
        assert_eq!(round1.files_pushed, 1);
        assert_eq!(host_a.state_fingerprint(), host_b.state_fingerprint());
        assert_eq!(
            host_a
                .read_file_bytes(&format!("private/{priv_id}.md.enc"))
                .expect("private ciphertext synced to A while locked"),
            opaque_ciphertext
        );

        // 6. Concurrent non-overlapping public edit -> deterministic 3-way clean merge!
        host_a.write_public_doc(
            pub_id,
            "sprint.md",
            "Sprint Notes",
            vec!["work".to_owned(), "desktop".to_owned()],
            "Line 1 (edited on Atlas)\nLine 2\nLine 3\n",
        );
        host_b.write_public_doc(
            pub_id,
            "sprint.md",
            "Sprint Notes",
            vec!["work".to_owned(), "android".to_owned()],
            "Line 1\nLine 2\nLine 3 (edited on Pixel)\n",
        );

        let round2 = node_a
            .sync_with_peer(&node_b.local_peer_id(), Some(addrs_b))
            .await
            .expect("sync round 2");
        assert_eq!(round2.clean_merges, 1);
        assert_eq!(host_a.state_fingerprint(), host_b.state_fingerprint());
        let merged_raw =
            String::from_utf8(host_b.read_file_bytes("sprint.md").expect("read b")).expect("utf8");
        assert!(merged_raw.contains("edited on Atlas"));
        assert!(merged_raw.contains("edited on Pixel"));
        assert!(merged_raw.contains("desktop"));
        assert!(merged_raw.contains("android"));

        // 7. Verify QR pairing flow on a fresh third node C -> A
        let host_c = SimPeerHost::new("ThinkPad", 3);
        let node_c = LanSyncNode::start([0x33u8; 32], Arc::clone(&host_c) as _, false)
            .await
            .expect("start node C");
        let qr_session = node_a.start_qr_pairing().expect("start qr");
        let paired_a = node_c
            .pair_with_qr(&qr_session.uri, Some(addrs_a))
            .await
            .expect("QR pair succeeds");
        assert_eq!(paired_a.name, "Atlas");
        assert!(
            host_a
                .is_peer_paired(&node_c.local_peer_id())
                .expect("a paired c")
        );

        node_a.shutdown().await;
        node_b.shutdown().await;
        node_c.shutdown().await;
    }

    #[derive(Debug, Clone)]
    enum FuzzOp {
        EditPublic {
            peer: usize,
            note_slot: usize,
            line_idx: usize,
            tag_idx: u8,
        },
        EditPrivate {
            peer: usize,
            note_slot: usize,
        },
        DeleteNote {
            peer: usize,
            note_slot: usize,
            private: bool,
        },
        SyncPair {
            a: usize,
            b: usize,
        },
    }

    fn arb_fuzz_op() -> impl Strategy<Value = FuzzOp> {
        prop_oneof![
            4 => (0usize..3, 0usize..3, 0usize..4, 0u8..5).prop_map(
                |(peer, note_slot, line_idx, tag_idx)| FuzzOp::EditPublic {
                    peer,
                    note_slot,
                    line_idx,
                    tag_idx,
                }
            ),
            2 => (0usize..3, 0usize..2).prop_map(|(peer, note_slot)| {
                FuzzOp::EditPrivate {
                    peer,
                    note_slot,
                }
            }),
            1 => (0usize..3, 0usize..3, any::<bool>()).prop_map(|(peer, note_slot, private)| {
                FuzzOp::DeleteNote {
                    peer,
                    note_slot,
                    private,
                }
            }),
            3 => (0usize..3, 0usize..3).prop_map(|(a, b)| FuzzOp::SyncPair { a, b }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1200))]

        #[test]
        fn proptest_multi_peer_convergence_and_zero_silent_data_loss(
            ops in prop::collection::vec(arb_fuzz_op(), 4..24)
        ) {
            let peers = [
                SimPeerHost::new("Atlas", 1),
                SimPeerHost::new("Orion", 2),
                SimPeerHost::new("Pixel", 3),
            ];
            let pub_ids = [NoteId::new_v7(), NoteId::new_v7(), NoteId::new_v7()];
            let priv_ids = [NoteId::new_v7(), NoteId::new_v7()];
            let tag_vocab = ["work", "linux", "travel", "ideas", "books"];

            // Every edit writes a unique token. A token may only disappear if a peer that
            // actually saw it overwrites or deletes it; sync alone must never drop an edit.
            let mut expected = HashSet::new();
            for (token, op) in ops.into_iter().enumerate() {
                match op {
                    FuzzOp::EditPublic { peer, note_slot, line_idx, tag_idx } => {
                        let id = pub_ids[note_slot];
                        let fname = format!("note-{note_slot}.md");
                        let existing_body = peers[peer].live_text(id).unwrap_or_default();
                        let mut lines: Vec<String> = existing_body.lines().map(ToOwned::to_owned).collect();
                        while lines.len() < 4 {
                            lines.push(format!("L{}", lines.len()));
                        }
                        expected.remove(&lines[line_idx]);
                        lines[line_idx] = format!("L{line_idx}-P{peer}-T{token}");
                        expected.insert(lines[line_idx].clone());
                        let new_body = format!("{}\n", lines.join("\n"));
                        peers[peer].write_public_doc(
                            id,
                            &fname,
                            &format!("Note {note_slot}"),
                            vec![tag_vocab[usize::from(tag_idx)].to_owned()],
                            &new_body,
                        );
                    }
                    FuzzOp::EditPrivate { peer, note_slot } => {
                        let id = priv_ids[note_slot];
                        if let Some(old) = peers[peer].live_text(id) {
                            expected.remove(&old);
                        }
                        let cipher = format!("ANENC\x01CIPHER-P{peer}-S{note_slot}-T{token}");
                        expected.insert(cipher.clone());
                        peers[peer].write_private_ciphertext(id, cipher.into_bytes());
                    }
                    FuzzOp::DeleteNote { peer, note_slot, private } => {
                        let id = if private {
                            priv_ids[note_slot % priv_ids.len()]
                        } else {
                            pub_ids[note_slot]
                        };
                        if let Some(old) = peers[peer].live_text(id) {
                            for line in old.lines() {
                                expected.remove(line);
                            }
                            // Only delete notes that currently exist on this peer.
                            peers[peer].delete_local(id);
                        }
                    }
                    FuzzOp::SyncPair { a, b } => {
                        if a != b {
                            sim_sync_round(&peers[a], &peers[b]);
                        }
                    }
                }
            }

            // Heal all network partitions with a gossip sweep across all 3 peers
            sim_sync_round(&peers[0], &peers[1]);
            sim_sync_round(&peers[1], &peers[2]);
            sim_sync_round(&peers[0], &peers[2]);
            sim_sync_round(&peers[0], &peers[1]);

            // Hard Invariant 1: 100% deterministic convergence across all 3 devices!
            let fp0 = peers[0].state_fingerprint();
            let fp1 = peers[1].state_fingerprint();
            let fp2 = peers[2].state_fingerprint();
            prop_assert_eq!(&fp0, &fp1, "peer 0 and peer 1 diverged after partition heal");
            prop_assert_eq!(&fp1, &fp2, "peer 1 and peer 2 diverged after partition heal");

            // Hard Invariant 2: Every live synced note file is byte-for-byte identical across all 3 peers!
            let mut b0 = peers[0].all_live_bytes();
            let mut b1 = peers[1].all_live_bytes();
            let mut b2 = peers[2].all_live_bytes();
            b0.sort();
            b1.sort();
            b2.sort();
            prop_assert_eq!(&b0, &b1);
            prop_assert_eq!(&b1, &b2);

            // Convergence alone would still pass if every peer dropped the same edit.
            let actual: HashSet<_> = b0.iter()
                .flat_map(|bytes| std::str::from_utf8(bytes).expect("test data").lines())
                .collect();
            for marker in expected {
                prop_assert!(actual.contains(marker.as_str()), "lost edit: {}", marker);
            }
        }
    }
}
