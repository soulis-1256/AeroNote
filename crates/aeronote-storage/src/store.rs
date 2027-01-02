use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use aeronote_domain::{
    ConflictRecord, DomainError, DomainResult, Hlc, Note, NoteFilter, NoteId, NoteKind,
    NoteRepository, NoteSummary, SearchHit, SyncEntry, SyncMetadataStore, slugify_title,
};
use chrono::{DateTime, Utc};

use crate::atomic::{SelfWriteGuard, atomic_write_bytes, atomic_write_secret_bytes};
use crate::attachments::{
    is_private_attachment_path, is_public_attachment_path, normalize_attachment_ref,
    parse_private_attachment_id, public_attachment_sync_id, validate_attachment_bytes,
};
use crate::frontmatter::{parse_markdown, serialize_markdown};
use crate::index::IndexDb;
use crate::watcher::{VaultWatcher, WatchEvent};

/// Encrypted Private Vault conflict file (`private/<orig_id>.conflict.<peer>-<6hex>.md.enc`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateConflictFile {
    /// Original private note UUID whose AEAD associated data decrypts this ciphertext.
    pub original_id: NoteId,
    /// Peer slug parsed from the conflict filename.
    pub peer_name: String,
    /// Vault-relative path (`private/<orig_id>.conflict.<peer>-<6hex>.md.enc`).
    pub filename: String,
    /// Absolute filesystem path.
    pub path: PathBuf,
}

/// Parses `private/<orig_id>.conflict.<peer>-<6hex>.md.enc` (with or without `private/` prefix).
#[must_use]
pub fn parse_private_conflict_filename(name: &str) -> Option<(NoteId, String)> {
    let base = name.strip_prefix("private/").unwrap_or(name);
    let stem = base.strip_suffix(".md.enc")?;
    let (orig_str, rest) = stem.split_once(".conflict.")?;
    let orig_id: NoteId = orig_str.parse().ok()?;
    let peer = rest
        .rsplit_once('-')
        .filter(|(_, tag)| tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_hexdigit()))
        .map_or(rest, |(prefix, _)| prefix);
    Some((orig_id, peer.to_owned()))
}

/// Validates that a peer-supplied synced vault-relative path belongs strictly to the
/// allowed directory and extension for `kind`, blocking traversal and `.aeronote/` writes.
pub fn validate_synced_path(kind: NoteKind, rel_path: &str) -> DomainResult<()> {
    if rel_path.is_empty()
        || rel_path.contains('\0')
        || rel_path.contains('\\')
        || rel_path.starts_with('/')
        || rel_path.ends_with('/')
    {
        return Err(DomainError::InvalidInput(format!(
            "invalid synced vault path: {rel_path}"
        )));
    }

    let segments: Vec<&str> = rel_path.split('/').collect();
    if segments
        .iter()
        .any(|s| s.is_empty() || *s == "." || *s == ".." || s.starts_with('.') || s.contains(':'))
    {
        return Err(DomainError::InvalidInput(format!(
            "disallowed synced vault path segment: {rel_path}"
        )));
    }

    let valid = match kind {
        NoteKind::PublicMd => match segments.as_slice() {
            [file] | ["archive", file] => is_valid_markdown_filename(file),
            _ => false,
        },
        NoteKind::PrivateEnc => match segments.as_slice() {
            ["private", "vault.key"] => true,
            ["private", file] => file.len() > ".md.enc".len() && file.ends_with(".md.enc"),
            _ => false,
        },
        NoteKind::PublicAttachment => is_public_attachment_path(rel_path),
        NoteKind::PrivateAttachment => is_private_attachment_path(rel_path),
    };

    if !valid {
        return Err(DomainError::InvalidInput(format!(
            "synced path {rel_path} is not permitted for {kind:?}"
        )));
    }
    Ok(())
}

fn is_valid_markdown_filename(name: &str) -> bool {
    !name.starts_with('.')
        && name.len() > 3
        && Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// Filesystem + SQLite FTS5 storage adapter for a `AeroNote` vault directory.
#[derive(Debug)]
pub struct VaultStorage {
    vault_root: PathBuf,
    index: IndexDb,
    self_writes: Arc<SelfWriteGuard>,
}

impl VaultStorage {
    /// Opens a vault directory, creating `private/` and `.aeronote/` if absent,
    /// and ensures the disposable SQLite FTS5 index is initialized.
    pub fn open(vault_root: impl Into<PathBuf>) -> DomainResult<Self> {
        let vault_root = vault_root.into();
        fs::create_dir_all(vault_root.join("private")).map_err(|e| {
            DomainError::StorageFailure(format!("failed to create private dir: {e}"))
        })?;
        fs::create_dir_all(vault_root.join(".aeronote").join(".tmp")).map_err(|e| {
            DomainError::StorageFailure(format!("failed to create .aeronote/.tmp: {e}"))
        })?;
        fs::create_dir_all(vault_root.join(".aeronote").join("trash")).map_err(|e| {
            DomainError::StorageFailure(format!("failed to create .aeronote/trash: {e}"))
        })?;

        let index = IndexDb::open(&vault_root.join(".aeronote").join("index.db"))?;
        Ok(Self {
            vault_root,
            index,
            self_writes: Arc::new(SelfWriteGuard::new()),
        })
    }

    /// Returns the vault root path.
    #[must_use]
    pub fn vault_root(&self) -> &Path {
        &self.vault_root
    }

    /// Returns the `.aeronote/` metadata directory path.
    #[must_use]
    pub fn meta_dir(&self) -> PathBuf {
        self.vault_root.join(".aeronote")
    }

    /// Returns the `archive/` archived public notes directory path.
    #[must_use]
    pub fn archive_dir(&self) -> PathBuf {
        self.vault_root.join("archive")
    }

    /// Returns the `attachments/` public image attachments directory path.
    #[must_use]
    pub fn attachments_dir(&self) -> PathBuf {
        self.vault_root.join("attachments")
    }

    /// Returns the `private/` encrypted vault directory path.
    #[must_use]
    pub fn private_dir(&self) -> PathBuf {
        self.vault_root.join("private")
    }

    /// Returns the `private/attachments/` encrypted attachment directory path.
    #[must_use]
    pub fn private_attachments_dir(&self) -> PathBuf {
        self.private_dir().join("attachments")
    }

    /// Resolves `path` into a canonical forward-slash vault-relative path (`foo.md`,
    /// `archive/foo.md`, `attachments/abc.png`, `private/...`), returning `None` if outside vault.
    #[must_use]
    pub fn relative_vault_path(&self, path: &Path) -> Option<String> {
        let rel = path
            .strip_prefix(&self.vault_root)
            .ok()
            .map(Path::to_path_buf)
            .or_else(|| {
                let root_canon = fs::canonicalize(&self.vault_root).ok()?;
                let path_canon = fs::canonicalize(path).ok().or_else(|| {
                    let parent = fs::canonicalize(path.parent()?).ok()?;
                    Some(parent.join(path.file_name()?))
                })?;
                path_canon
                    .strip_prefix(&root_canon)
                    .ok()
                    .map(Path::to_path_buf)
            })?;

        let mut parts = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(os) => parts.push(os.to_str()?.to_owned()),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            }
        }
        if parts.is_empty() {
            return None;
        }
        Some(parts.join("/"))
    }

    /// Returns the path to `private/vault.key`.
    #[must_use]
    pub fn vault_key_path(&self) -> PathBuf {
        self.private_dir().join("vault.key")
    }

    /// Returns the shared self-write guard (also used by the watcher).
    #[must_use]
    pub fn self_write_guard(&self) -> Arc<SelfWriteGuard> {
        Arc::clone(&self.self_writes)
    }

    /// Spawns a debounced filesystem watcher over the vault with self-write suppression.
    pub fn start_watcher(
        &self,
    ) -> DomainResult<(VaultWatcher, std::sync::mpsc::Receiver<WatchEvent>)> {
        VaultWatcher::start(&self.vault_root, Arc::clone(&self.self_writes))
    }

    /// Rebuilds the disposable SQLite FTS5 index from on-disk `.md` files (in the vault root
    /// and `archive/`), normalizes archived and mismatched public filenames, and reconciles
    /// opaque `private/*.md.enc` and attachment entries in `sync_meta` without decrypting them.
    #[allow(clippy::too_many_lines)]
    pub fn rebuild_index(&self, fallback_hlc: Hlc) -> DomainResult<usize> {
        // Remember previously indexed paths so we can tell a note dragged out of `archive/`
        // externally apart from a newly dropped root file whose frontmatter has `done: true`.
        let mut prev_filenames: HashMap<NoteId, String> = self.index.list_public_filenames()?;
        for entry in self.index.list_sync_entries()? {
            if entry.kind == NoteKind::PublicMd && !entry.is_deleted {
                prev_filenames.entry(entry.id).or_insert(entry.filename);
            }
        }

        self.index.clear_public_notes()?;

        let mut md_paths: Vec<(String, PathBuf)> = Vec::new();
        for (dir, prefix) in [(&self.vault_root, ""), (&self.archive_dir(), "archive/")] {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with('.')
                    || !Path::new(name)
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                {
                    continue;
                }
                md_paths.push((format!("{prefix}{name}"), path));
            }
        }
        // Sort deterministically so duplicate-ID resolution is repeatable across filesystems.
        md_paths.sort_by(|a, b| a.0.cmp(&b.0));

        // Guard against duplicate NoteIds on disk (for example, a leftover `untitled.md`
        // alongside its renamed `<slug>.md`): keep the newer revision and never let an
        // older file overwrite a newer one in arbitrary directory order.
        let mut seen_ids = HashSet::new();
        let mut seen_meta: HashMap<NoteId, (DateTime<Utc>, String, bool)> = HashMap::new();
        let mut indexed_ids = Vec::new();
        for (rel_filename, path) in md_paths {
            let mut parsed_id: Option<NoteId> = None;
            if let Ok(raw_bytes) = fs::read(&path)
                && let Ok(raw_text) = String::from_utf8(raw_bytes)
            {
                let fallback_time = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .map_or_else(|_| Utc::now(), DateTime::<Utc>::from);
                if let Ok(parsed) = parse_markdown(&raw_text, &rel_filename, fallback_time) {
                    let id = parsed.frontmatter.id;
                    let folder_matches =
                        rel_filename.starts_with("archive/") == parsed.frontmatter.done;
                    if let Some((prev_updated, prev_name, prev_folder_matches)) = seen_meta.get(&id)
                    {
                        let new_is_better = parsed.frontmatter.updated_at > *prev_updated
                            || (parsed.frontmatter.updated_at == *prev_updated
                                && ((!prev_folder_matches && folder_matches)
                                    || (Self::is_untitled_filename(prev_name)
                                        && !Self::is_untitled_filename(&rel_filename))));
                        if !new_is_better {
                            continue;
                        }
                    }
                    seen_meta.insert(
                        id,
                        (
                            parsed.frontmatter.updated_at,
                            rel_filename.clone(),
                            folder_matches,
                        ),
                    );
                    parsed_id = Some(id);
                }
            }
            let prev = parsed_id.and_then(|id| prev_filenames.get(&id).map(String::as_str));
            if let Ok(note) = self.ingest_public_file_with_prev(&path, fallback_hlc, prev)
                && seen_ids.insert(note.id())
            {
                indexed_ids.push(note.id());
            }
        }

        // Pass 2: once all public files are indexed (so slug collisions are accurate),
        // move root `done: true` notes into `archive/` and normalize mismatched filenames.
        let mut logical_bump = 0u32;
        for id in &indexed_ids {
            if let Ok(mut note) = self.load_public(*id) {
                let hlc = Hlc {
                    physical_ms: fallback_hlc.physical_ms,
                    logical: fallback_hlc.logical.saturating_add(logical_bump),
                    node_id: fallback_hlc.node_id,
                };
                if let Ok(true) = self.sync_public_filename(&mut note, hlc) {
                    logical_bump = logical_bump.saturating_add(1);
                }
            }
        }
        let indexed = indexed_ids.len();

        // Also register opaque `.md.enc` files in `sync_meta` (without decrypting!).
        if let Ok(private_entries) = fs::read_dir(self.private_dir()) {
            for entry in private_entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if let Some(stem) = name.strip_suffix(".md.enc")
                    && let Ok(note_id) = stem.parse::<NoteId>()
                    && let Ok(bytes) = fs::read(&path)
                {
                    let hash = *blake3::hash(&bytes).as_bytes();
                    let rel = format!("private/{name}");
                    let existing = self.index.get_sync_entry(note_id)?;
                    let needs_update = existing.as_ref().is_none_or(|e| {
                        e.content_hash != hash || e.filename != rel || e.is_deleted
                    });
                    if needs_update {
                        let base_snapshot = existing.and_then(|e| e.base_snapshot);
                        self.index.upsert_sync_entry(&SyncEntry {
                            id: note_id,
                            kind: NoteKind::PrivateEnc,
                            filename: rel,
                            content_hash: hash,
                            hlc: fallback_hlc,
                            is_deleted: false,
                            base_snapshot,
                        })?;
                    }
                    seen_ids.insert(note_id);
                }
            }
        }

        // Register public attachments (`attachments/*`) in `sync_meta`.
        for (rel, path) in self.list_public_attachment_files()? {
            if let Ok(bytes) = fs::read(&path) {
                let hash = *blake3::hash(&bytes).as_bytes();
                let att_id = public_attachment_sync_id(&rel);
                let existing = self.index.get_sync_entry(att_id)?;
                let needs_update = existing
                    .as_ref()
                    .is_none_or(|e| e.content_hash != hash || e.filename != rel || e.is_deleted);
                if needs_update {
                    self.index.upsert_sync_entry(&SyncEntry {
                        id: att_id,
                        kind: NoteKind::PublicAttachment,
                        filename: rel,
                        content_hash: hash,
                        hlc: fallback_hlc,
                        is_deleted: false,
                        base_snapshot: None,
                    })?;
                }
                seen_ids.insert(att_id);
            }
        }

        // Register opaque encrypted private attachments (`private/attachments/<uuid>.enc`).
        for (att_id, rel, path) in self.list_private_attachment_files()? {
            if let Ok(bytes) = fs::read(&path) {
                let hash = *blake3::hash(&bytes).as_bytes();
                let existing = self.index.get_sync_entry(att_id)?;
                let needs_update = existing
                    .as_ref()
                    .is_none_or(|e| e.content_hash != hash || e.filename != rel || e.is_deleted);
                if needs_update {
                    self.index.upsert_sync_entry(&SyncEntry {
                        id: att_id,
                        kind: NoteKind::PrivateAttachment,
                        filename: rel,
                        content_hash: hash,
                        hlc: fallback_hlc,
                        is_deleted: false,
                        base_snapshot: None,
                    })?;
                }
                seen_ids.insert(att_id);
            }
        }

        // Tombstone any previously-live `sync_meta` entry whose file no longer exists on disk
        // (e.g. deleted externally while the app was closed or during a watcher rescan) so
        // peers cleanly propagate the deletion instead of treating it as a live NoOp.
        for entry in self.index.list_sync_entries()? {
            if entry.is_deleted || seen_ids.contains(&entry.id) {
                continue;
            }
            if entry.filename == "private/vault.key" && self.vault_key_path().exists() {
                continue;
            }
            self.index.upsert_sync_entry(&SyncEntry {
                id: entry.id,
                kind: entry.kind,
                filename: entry.filename,
                content_hash: [0u8; 32],
                hlc: fallback_hlc,
                is_deleted: true,
                base_snapshot: entry.base_snapshot,
            })?;
        }

        Ok(indexed)
    }

    /// Reads, parses, optionally normalizes missing IDs or folder-implied `done` state,
    /// and indexes a single public `.md` file (either root or `archive/`).
    pub fn ingest_public_file(&self, path: &Path, hlc: Hlc) -> DomainResult<Note> {
        self.ingest_public_file_with_prev(path, hlc, None)
    }

    fn ingest_public_file_with_prev(
        &self,
        path: &Path,
        hlc: Hlc,
        explicit_prev: Option<&str>,
    ) -> DomainResult<Note> {
        let filename = self.relative_vault_path(path).ok_or_else(|| {
            DomainError::StorageFailure(format!("path outside vault: {}", path.display()))
        })?;
        let raw_bytes = fs::read(path).map_err(|e| {
            DomainError::StorageFailure(format!("failed to read {}: {e}", path.display()))
        })?;
        let raw_text = String::from_utf8(raw_bytes.clone()).map_err(|e| {
            DomainError::StorageFailure(format!("non-UTF-8 markdown file {filename}: {e}"))
        })?;

        let fallback_time = fs::metadata(path)
            .and_then(|m| m.modified())
            .map_or_else(|_| Utc::now(), DateTime::<Utc>::from);

        let mut parsed = parse_markdown(&raw_text, &filename, fallback_time)?;
        let note_id = parsed.frontmatter.id;

        // Reconcile folder location (`archive/` vs root) with frontmatter `done` for external
        // file manager moves into or out of `archive/`.
        let in_archive = filename.starts_with("archive/");
        let prev_filename = explicit_prev.map(ToOwned::to_owned).or_else(|| {
            self.index
                .filename_for_id(note_id)
                .ok()
                .flatten()
                .or_else(|| {
                    self.index
                        .get_sync_entry(note_id)
                        .ok()
                        .flatten()
                        .map(|e| e.filename)
                })
        });
        let prev_in_archive = prev_filename
            .as_deref()
            .is_some_and(|f| f.starts_with("archive/"));
        let mut needs_writeback = parsed.needs_id_writeback;
        if in_archive && (!parsed.frontmatter.done || parsed.frontmatter.pinned) {
            parsed.frontmatter.done = true;
            parsed.frontmatter.pinned = false;
            needs_writeback = true;
        } else if !in_archive && parsed.frontmatter.done && prev_in_archive {
            parsed.frontmatter.done = false;
            needs_writeback = true;
        }

        let content_hash = if needs_writeback {
            // Persist the generated UUIDv7 id or reconciled `done` flag atomically with
            // self-write suppression so future rebuilds and LAN sync stay consistent.
            let serialized = serialize_markdown(&parsed.frontmatter, &parsed.body)?;
            atomic_write_bytes(
                &self.vault_root,
                path,
                serialized.as_bytes(),
                Some(&self.self_writes),
            )?
        } else {
            *blake3::hash(&raw_bytes).as_bytes()
        };

        let note = Note {
            frontmatter: parsed.frontmatter,
            body: parsed.body,
            filename: filename.clone(),
            kind: NoteKind::PublicMd,
            content_hash,
        };

        self.index.upsert_public_note(&note)?;

        let existing = self.index.get_sync_entry(note.id())?;
        let changed = existing.as_ref().is_none_or(|e| {
            e.content_hash != content_hash || e.filename != filename || e.is_deleted
        });
        if changed {
            let base_snapshot = existing.and_then(|e| e.base_snapshot);
            self.index.upsert_sync_entry(&SyncEntry {
                id: note.id(),
                kind: NoteKind::PublicMd,
                filename,
                content_hash,
                hlc,
                is_deleted: false,
                base_snapshot,
            })?;
        }

        Ok(note)
    }

    /// Registers an externally added or modified attachment file into `sync_meta`.
    pub fn ingest_attachment_file(&self, path: &Path, hlc: Hlc) -> DomainResult<Option<NoteId>> {
        let Some(rel) = self.relative_vault_path(path) else {
            return Ok(None);
        };
        let (id, kind) = if is_public_attachment_path(&rel) {
            (public_attachment_sync_id(&rel), NoteKind::PublicAttachment)
        } else if let Some(priv_id) = parse_private_attachment_id(&rel) {
            (priv_id, NoteKind::PrivateAttachment)
        } else {
            return Ok(None);
        };
        let bytes = fs::read(path).map_err(|e| {
            DomainError::StorageFailure(format!("failed to read attachment {rel}: {e}"))
        })?;
        let content_hash = *blake3::hash(&bytes).as_bytes();
        let existing = self.index.get_sync_entry(id)?;
        let changed = existing
            .as_ref()
            .is_none_or(|e| e.content_hash != content_hash || e.filename != rel || e.is_deleted);
        if changed {
            self.index.upsert_sync_entry(&SyncEntry {
                id,
                kind,
                filename: rel,
                content_hash,
                hlc,
                is_deleted: false,
                base_snapshot: None,
            })?;
        }
        Ok(Some(id))
    }

    /// Handles an external deletion of a public `.md`, `archive/*.md`, private `.md.enc`,
    /// or attachment file detected by the watcher.
    pub fn handle_external_removal(&self, path: &Path, hlc: Hlc) -> DomainResult<Option<NoteId>> {
        let Some(rel) = self.relative_vault_path(path) else {
            return Ok(None);
        };
        if let Some(stem) = rel
            .strip_prefix("private/")
            .and_then(|s| s.strip_suffix(".md.enc"))
            && !stem.contains('/')
            && let Ok(id) = stem.parse::<NoteId>()
        {
            let prev_base = self.index.get_sync_entry(id)?.and_then(|e| e.base_snapshot);
            self.index.upsert_sync_entry(&SyncEntry {
                id,
                kind: NoteKind::PrivateEnc,
                filename: rel,
                content_hash: [0u8; 32],
                hlc,
                is_deleted: true,
                base_snapshot: prev_base,
            })?;
            return Ok(Some(id));
        }

        if is_public_attachment_path(&rel) {
            let id = public_attachment_sync_id(&rel);
            if self.index.get_sync_entry(id)?.is_some() {
                self.index.upsert_sync_entry(&SyncEntry {
                    id,
                    kind: NoteKind::PublicAttachment,
                    filename: rel,
                    content_hash: [0u8; 32],
                    hlc,
                    is_deleted: true,
                    base_snapshot: None,
                })?;
                return Ok(Some(id));
            }
            return Ok(None);
        }

        if let Some(id) = parse_private_attachment_id(&rel) {
            if self.index.get_sync_entry(id)?.is_some() {
                self.index.upsert_sync_entry(&SyncEntry {
                    id,
                    kind: NoteKind::PrivateAttachment,
                    filename: rel,
                    content_hash: [0u8; 32],
                    hlc,
                    is_deleted: true,
                    base_snapshot: None,
                })?;
                return Ok(Some(id));
            }
            return Ok(None);
        }

        let target_id = if let Some(id) = self.index.id_for_filename(&rel)? {
            Some(id)
        } else {
            self.index
                .list_sync_entries()?
                .into_iter()
                .find(|e| !e.is_deleted && e.kind == NoteKind::PublicMd && e.filename == rel)
                .map(|e| e.id)
        };
        if let Some(id) = target_id {
            let prev_base = self.index.get_sync_entry(id)?.and_then(|e| e.base_snapshot);
            self.index.remove_public_note(id)?;
            self.index.upsert_sync_entry(&SyncEntry {
                id,
                kind: NoteKind::PublicMd,
                filename: rel,
                content_hash: [0u8; 32],
                hlc,
                is_deleted: true,
                base_snapshot: prev_base,
            })?;
            return Ok(Some(id));
        }
        Ok(None)
    }

    /// Atomically writes and indexes a synced public `.md` file with exact `hlc` and
    /// `base_snapshot`, cleaning up any previous filename on disk if the note was renamed.
    pub fn apply_synced_public_file(
        &self,
        id: NoteId,
        filename: &str,
        bytes: &[u8],
        hlc: Hlc,
        base_snapshot: Option<Vec<u8>>,
    ) -> DomainResult<()> {
        validate_synced_path(NoteKind::PublicMd, filename)?;
        let prev_filename = self.index.filename_for_id(id)?.or_else(|| {
            self.index
                .get_sync_entry(id)
                .ok()
                .flatten()
                .filter(|e| !e.is_deleted)
                .map(|e| e.filename)
        });

        let hash = self.write_raw_relative(filename, bytes)?;
        let raw_text = std::str::from_utf8(bytes).map_err(|e| {
            DomainError::StorageFailure(format!("non-UTF-8 markdown file {filename}: {e}"))
        })?;
        let parsed = parse_markdown(raw_text, filename, Utc::now())?;
        let mut frontmatter = parsed.frontmatter;
        frontmatter.id = id;
        let note = Note {
            frontmatter,
            body: parsed.body,
            filename: filename.to_owned(),
            kind: NoteKind::PublicMd,
            content_hash: hash,
        };

        self.index.upsert_public_note(&note)?;
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind: NoteKind::PublicMd,
            filename: filename.to_owned(),
            content_hash: hash,
            hlc,
            is_deleted: false,
            base_snapshot,
        })?;

        // Remove stale old file on disk when a synced note was renamed (e.g. untitled.md -> slug.md)
        // so future index rebuilds never see duplicate NoteIds!
        if let Some(old_name) = prev_filename
            && old_name != filename
            && let Ok(old_path) = self.safe_resolve_relative(&old_name)
            && old_path.exists()
        {
            let _ = fs::remove_file(&old_path);
        }
        Ok(())
    }

    /// Applies a replicated public tombstone deletion cleanly: backs up any existing file
    /// into `.aeronote/trash/`, removes it from the index, and records the tombstone with
    /// the deleted bytes preserved in `base_snapshot` so future syncs never resurrect it.
    pub fn apply_synced_public_delete(
        &self,
        id: NoteId,
        filename: &str,
        hlc: Hlc,
        deleted_hash: Option<[u8; 32]>,
    ) -> DomainResult<()> {
        if !filename.is_empty() {
            validate_synced_path(NoteKind::PublicMd, filename)?;
        }
        let live_filename = self
            .index
            .filename_for_id(id)?
            .unwrap_or_else(|| filename.to_owned());
        let live_path = if live_filename.is_empty()
            || validate_synced_path(NoteKind::PublicMd, &live_filename).is_err()
        {
            None
        } else {
            self.safe_resolve_relative(&live_filename)
                .ok()
                .filter(|p| p.exists())
        };
        let alt_path = if !filename.is_empty() && filename != live_filename {
            self.safe_resolve_relative(filename)
                .ok()
                .filter(|p| p.exists())
        } else {
            None
        };
        let deleted_bytes = live_path
            .as_deref()
            .and_then(|p| fs::read(p).ok())
            .or_else(|| alt_path.as_deref().and_then(|p| fs::read(p).ok()));
        let prev_base = self.index.get_sync_entry(id)?.and_then(|e| e.base_snapshot);

        // Update index & tombstone BEFORE moving files to trash so the filesystem
        // watcher never races and overwrites our tombstone HLC.
        self.index.remove_public_note(id)?;
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind: NoteKind::PublicMd,
            filename: if live_filename.is_empty() {
                filename.to_owned()
            } else {
                live_filename.clone()
            },
            content_hash: deleted_hash.unwrap_or_default(),
            hlc,
            is_deleted: true,
            base_snapshot: prev_base.or(deleted_bytes),
        })?;
        if let Some(path) = live_path {
            self.move_to_trash(&path, &live_filename)?;
        }
        if let Some(path) = alt_path {
            self.move_to_trash(&path, filename)?;
        }
        Ok(())
    }

    /// Picks a unique `.md` filename in root for `title` avoiding collisions with other notes.
    pub fn allocate_public_filename(
        &self,
        title: &str,
        for_note_id: NoteId,
    ) -> DomainResult<String> {
        self.allocate_public_filename_in(title, false, for_note_id)
    }

    /// Picks a unique `.md` filename in root (`done == false`) or `archive/` (`done == true`)
    /// avoiding collisions with other notes.
    pub fn allocate_public_filename_in(
        &self,
        title: &str,
        done: bool,
        for_note_id: NoteId,
    ) -> DomainResult<String> {
        let prefix = if done { "archive/" } else { "" };
        let base_slug = slugify_title(title);
        for suffix in 0u32..10_000 {
            let candidate = if suffix == 0 {
                format!("{prefix}{base_slug}.md")
            } else {
                format!("{prefix}{base_slug}-{}.md", suffix + 1)
            };
            let full = self.vault_root.join(&candidate);
            if !full.exists() {
                return Ok(candidate);
            }
            if let Some(owner) = self.index.id_for_filename(&candidate)?
                && owner == for_note_id
            {
                return Ok(candidate);
            }
        }
        Ok(format!("{prefix}{base_slug}-{for_note_id}.md"))
    }

    /// Returns `true` when `filename` is an auto-generated placeholder (`untitled.md`,
    /// `archive/untitled.md`, `untitled-<N>.md`, `untitled-note.md`, or `untitled-note-<N>.md`).
    #[must_use]
    pub fn is_untitled_filename(filename: &str) -> bool {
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

    /// Returns `true` if `note.filename` lives in the right folder (`archive/` vs root) and
    /// already matches the canonical slug (or a valid collision suffix) for `note.frontmatter.title`.
    pub fn filename_matches_note(&self, note: &Note) -> DomainResult<bool> {
        if note.is_private() {
            return Ok(true);
        }
        let in_archive = note.filename.starts_with("archive/");
        if in_archive != note.frontmatter.done {
            return Ok(false);
        }
        if note.frontmatter.conflict_of.is_some() || note.frontmatter.title.trim().is_empty() {
            return Ok(true);
        }
        let prefix = if note.frontmatter.done {
            "archive/"
        } else {
            ""
        };
        let base = note
            .filename
            .strip_prefix("archive/")
            .unwrap_or(&note.filename);
        let Some(stem) = base.strip_suffix(".md") else {
            return Ok(false);
        };
        let expected_slug = slugify_title(&note.frontmatter.title);
        if stem == expected_slug {
            return Ok(true);
        }
        if let Some(suffix) = stem
            .strip_prefix(&expected_slug)
            .and_then(|s| s.strip_prefix('-'))
            && !suffix.is_empty()
            && suffix.chars().all(|c| c.is_ascii_digit())
            && suffix.parse::<u32>().is_ok_and(|n| n >= 2)
        {
            let base_candidate = format!("{prefix}{expected_slug}.md");
            let base_path = self.vault_root.join(&base_candidate);
            if base_path.exists() && self.index.id_for_filename(&base_candidate)? != Some(note.id())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Syncs a public note's on-disk filename and folder (`<slug>.md` vs `archive/<slug>.md`)
    /// with its current title and `done` flag, removing the stale old file cleanly.
    pub fn sync_public_filename(&self, note: &mut Note, hlc: Hlc) -> DomainResult<bool> {
        if note.is_private() || self.filename_matches_note(note)? {
            return Ok(false);
        }
        let new_filename = if note.frontmatter.conflict_of.is_some() {
            let base = note
                .filename
                .strip_prefix("archive/")
                .unwrap_or(&note.filename);
            if note.frontmatter.done {
                format!("archive/{base}")
            } else {
                base.to_owned()
            }
        } else if note.frontmatter.title.trim().is_empty() {
            self.allocate_public_filename_in("", note.frontmatter.done, note.id())?
        } else {
            self.allocate_public_filename_in(
                &note.frontmatter.title,
                note.frontmatter.done,
                note.id(),
            )?
        };
        if new_filename == note.filename {
            return Ok(false);
        }
        let old_filename = note.filename.clone();
        note.filename = new_filename;
        self.save_public(note, hlc)?;

        let old_path = self.vault_root.join(&old_filename);
        if old_path.exists() {
            let _ = fs::remove_file(&old_path);
        }
        Ok(true)
    }

    /// Renames a public note to match its current title and archive folder cleanly.
    pub fn rename_public_if_untitled(&self, note: &mut Note, hlc: Hlc) -> DomainResult<bool> {
        self.sync_public_filename(note, hlc)
    }

    /// Loads a public note by either `NoteId` string or vault-relative `.md` filename.
    pub fn load_public_by_id_or_filename(&self, key: &str) -> DomainResult<Note> {
        if let Ok(id) = key.parse::<NoteId>() {
            return self.load_public(id);
        }
        let cleaned = key.trim().trim_start_matches('/');
        let with_ext = if Path::new(cleaned)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            cleaned.to_owned()
        } else {
            format!("{cleaned}.md")
        };
        for candidate in [
            cleaned.to_owned(),
            with_ext.clone(),
            format!("archive/{cleaned}"),
            format!("archive/{with_ext}"),
        ] {
            if let Some(id) = self.index.id_for_filename(&candidate)? {
                return self.load_public(id);
            }
        }
        Err(DomainError::NoteNotFound(key.to_owned()))
    }

    /// Reads exact raw UTF-8 `.md` bytes of a public note (for MCP `aeronote://notes/{id}`).
    pub fn read_public_raw_markdown(&self, id: NoteId) -> DomainResult<String> {
        let filename = self
            .index
            .filename_for_id(id)?
            .ok_or_else(|| DomainError::NoteNotFound(id.to_string()))?;
        let path = self.vault_root.join(&filename);
        fs::read_to_string(&path).map_err(|e| {
            DomainError::StorageFailure(format!("failed to read raw markdown {filename}: {e}"))
        })
    }

    /// Reads exact raw bytes for any relative vault path (public `.md` or `private/*.md.enc`).
    pub fn read_raw_relative(&self, rel_path: &str) -> DomainResult<Vec<u8>> {
        let target = self.safe_resolve_relative(rel_path)?;
        fs::read(&target)
            .map_err(|e| DomainError::StorageFailure(format!("failed to read {rel_path}: {e}")))
    }

    /// Atomically writes exact raw bytes to a relative vault path (used by sync & crypto).
    pub fn write_raw_relative(&self, rel_path: &str, bytes: &[u8]) -> DomainResult<[u8; 32]> {
        let target = self.safe_resolve_relative(rel_path)?;
        atomic_write_bytes(&self.vault_root, &target, bytes, Some(&self.self_writes))
    }

    /// Validates and writes a synced encrypted private note or `private/vault.key`.
    pub fn write_synced_private_file(
        &self,
        rel_path: &str,
        bytes: &[u8],
    ) -> DomainResult<[u8; 32]> {
        validate_synced_path(NoteKind::PrivateEnc, rel_path)?;
        let target = self.safe_resolve_relative(rel_path)?;
        if rel_path == "private/vault.key" {
            atomic_write_secret_bytes(&self.vault_root, &target, bytes, Some(&self.self_writes))
        } else {
            atomic_write_bytes(&self.vault_root, &target, bytes, Some(&self.self_writes))
        }
    }

    /// Reads `private/vault.key` if initialized.
    pub fn read_vault_key(&self) -> DomainResult<Option<Vec<u8>>> {
        let path = self.vault_key_path();
        if !path.exists() {
            return Ok(None);
        }
        fs::read(&path)
            .map(Some)
            .map_err(|e| DomainError::StorageFailure(format!("failed to read vault.key: {e}")))
    }

    /// Atomically persists `private/vault.key` with owner-only permissions on Unix.
    pub fn write_vault_key(&self, bytes: &[u8]) -> DomainResult<()> {
        let path = self.vault_key_path();
        let _ = atomic_write_secret_bytes(&self.vault_root, &path, bytes, Some(&self.self_writes))?;
        Ok(())
    }

    /// Lists all `(NoteId, PathBuf)` encrypted private notes in `private/*.md.enc`.
    pub fn list_private_ciphertext_files(&self) -> DomainResult<Vec<(NoteId, PathBuf)>> {
        let mut out = Vec::new();
        let entries = fs::read_dir(self.private_dir())
            .map_err(|e| DomainError::StorageFailure(format!("failed to list private dir: {e}")))?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                DomainError::StorageFailure(format!("failed to inspect private entry: {e}"))
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && let Some(stem) = name.strip_suffix(".md.enc")
                && let Ok(id) = stem.parse::<NoteId>()
            {
                out.push((id, path));
            }
        }
        Ok(out)
    }

    /// Lists all encrypted Private Vault conflict files (`private/<orig_id>.conflict.<peer>-<6hex>.md.enc`).
    pub fn list_private_conflict_files(&self) -> DomainResult<Vec<PrivateConflictFile>> {
        let mut out = Vec::new();
        let entries = fs::read_dir(self.private_dir())
            .map_err(|e| DomainError::StorageFailure(format!("failed to list private dir: {e}")))?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                DomainError::StorageFailure(format!("failed to inspect private entry: {e}"))
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && let Some((original_id, peer_name)) = parse_private_conflict_filename(name)
            {
                out.push(PrivateConflictFile {
                    original_id,
                    peer_name,
                    filename: format!("private/{name}"),
                    path,
                });
            }
        }
        Ok(out)
    }

    /// Counts encrypted private notes on disk without decrypting any of them.
    pub fn count_private_files(&self) -> DomainResult<usize> {
        Ok(self.list_private_ciphertext_files()?.len())
    }

    /// Atomically persists an encrypted private note (`private/<id>.md.enc`) and updates `sync_meta`.
    pub fn write_private_ciphertext(
        &self,
        id: NoteId,
        ciphertext: &[u8],
        hlc: Hlc,
    ) -> DomainResult<[u8; 32]> {
        let rel = format!("private/{id}.md.enc");
        let target = self.vault_root.join(&rel);
        let hash = atomic_write_bytes(
            &self.vault_root,
            &target,
            ciphertext,
            Some(&self.self_writes),
        )?;
        let base_snapshot = self.index.get_sync_entry(id)?.and_then(|e| e.base_snapshot);
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind: NoteKind::PrivateEnc,
            filename: rel,
            content_hash: hash,
            hlc,
            is_deleted: false,
            base_snapshot,
        })?;
        Ok(hash)
    }

    /// Deletes a private note file (moving backup ciphertext to `.aeronote/trash/`)
    /// and records a sync tombstone preserving the deleted ciphertext snapshot so
    /// unmodified copies on paired peers delete cleanly without spurious conflicts.
    pub fn delete_private_ciphertext(
        &self,
        id: NoteId,
        hlc: Hlc,
        deleted_hash: Option<[u8; 32]>,
    ) -> DomainResult<Option<String>> {
        let existing_entry = self.index.get_sync_entry(id)?;
        let rel = existing_entry
            .as_ref()
            .map(|e| e.filename.clone())
            .filter(|f| f.starts_with("private/"))
            .unwrap_or_else(|| format!("private/{id}.md.enc"));
        let trash_name = rel.strip_prefix("private/").unwrap_or(&rel);
        let path = self.vault_root.join(&rel);
        let mut key = None;
        let deleted_bytes = if path.exists() {
            let bytes = fs::read(&path).ok();
            key = Some(self.move_to_trash(&path, trash_name)?);
            bytes
        } else {
            None
        };
        let prev_base = existing_entry.and_then(|e| e.base_snapshot);
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind: NoteKind::PrivateEnc,
            filename: rel,
            content_hash: deleted_hash.unwrap_or_default(),
            hlc,
            is_deleted: true,
            base_snapshot: prev_base.or(deleted_bytes),
        })?;
        Ok(key)
    }

    /// Lists all tags across public notes.
    pub fn list_public_tags(&self) -> DomainResult<Vec<(String, usize)>> {
        self.index.list_public_tags()
    }

    /// Lists unresolved public conflict copies.
    pub fn list_public_conflicts(&self) -> DomainResult<Vec<ConflictRecord>> {
        self.index.list_public_conflicts()
    }

    /// Returns `(active, done, pinned, conflicts)` counts for public notes.
    pub fn public_counts(&self) -> DomainResult<(usize, usize, usize, usize)> {
        self.index.public_counts()
    }

    /// Returns the highest persisted HLC across `sync_meta`.
    pub fn highest_hlc(&self) -> DomainResult<Option<Hlc>> {
        self.index.highest_hlc()
    }

    /// Lists all public attachment files in `attachments/*` as `(rel_path, full_path)`.
    pub fn list_public_attachment_files(&self) -> DomainResult<Vec<(String, PathBuf)>> {
        let dir = self.attachments_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&dir)
            .map_err(|e| DomainError::StorageFailure(format!("failed to list attachments: {e}")))?
        {
            let entry = entry.map_err(|e| {
                DomainError::StorageFailure(format!("failed to inspect attachment: {e}"))
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let rel = format!("attachments/{name}");
                if is_public_attachment_path(&rel) {
                    out.push((rel, path));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// Lists all opaque encrypted private attachment files in `private/attachments/<uuid>.enc`.
    pub fn list_private_attachment_files(&self) -> DomainResult<Vec<(NoteId, String, PathBuf)>> {
        let dir = self.private_attachments_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|e| {
            DomainError::StorageFailure(format!("failed to list private attachments: {e}"))
        })? {
            let entry = entry.map_err(|e| {
                DomainError::StorageFailure(format!("failed to inspect private attachment: {e}"))
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let rel = format!("private/attachments/{name}");
                if let Some(id) = parse_private_attachment_id(&rel) {
                    out.push((id, rel, path));
                }
            }
        }
        out.sort_by(|a, b| a.1.cmp(&b.1));
        Ok(out)
    }

    /// Validates, content-addresses, and persists a public image attachment under
    /// `attachments/<blake3_32hex>.<ext>`, updating `sync_meta` cleanly.
    pub fn save_public_attachment(&self, bytes: &[u8], hlc: Hlc) -> DomainResult<String> {
        let fmt = validate_attachment_bytes(bytes)?;
        let hash = blake3::hash(bytes);
        let hex = hash.to_hex();
        let rel = format!("attachments/{}.{}", &hex[..32], fmt.extension());
        let target = self.vault_root.join(&rel);
        let content_hash = if target.exists() {
            *hash.as_bytes()
        } else {
            atomic_write_bytes(&self.vault_root, &target, bytes, Some(&self.self_writes))?
        };
        let id = public_attachment_sync_id(&rel);
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind: NoteKind::PublicAttachment,
            filename: rel.clone(),
            content_hash,
            hlc,
            is_deleted: false,
            base_snapshot: None,
        })?;
        self.index.clear_attachment_orphan(&rel)?;
        Ok(rel)
    }

    /// Atomically persists an encrypted private image attachment under
    /// `private/attachments/<id>.enc` and registers it in `sync_meta`.
    pub fn save_private_attachment(
        &self,
        id: NoteId,
        ciphertext: &[u8],
        hlc: Hlc,
    ) -> DomainResult<String> {
        let rel = format!("private/attachments/{id}.enc");
        let target = self.vault_root.join(&rel);
        let content_hash = atomic_write_bytes(
            &self.vault_root,
            &target,
            ciphertext,
            Some(&self.self_writes),
        )?;
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind: NoteKind::PrivateAttachment,
            filename: rel.clone(),
            content_hash,
            hlc,
            is_deleted: false,
            base_snapshot: None,
        })?;
        self.index.clear_attachment_orphan(&rel)?;
        Ok(rel)
    }

    /// Applies a synced public or encrypted private attachment blob safely inside `attachments/`
    /// or `private/attachments/`.
    pub fn apply_synced_attachment(
        &self,
        id: NoteId,
        kind: NoteKind,
        filename: &str,
        bytes: &[u8],
        hlc: Hlc,
    ) -> DomainResult<()> {
        let valid = match kind {
            NoteKind::PublicAttachment => is_public_attachment_path(filename),
            NoteKind::PrivateAttachment => is_private_attachment_path(filename),
            NoteKind::PublicMd | NoteKind::PrivateEnc => false,
        };
        if !valid {
            return Err(DomainError::InvalidInput(format!(
                "refusing invalid synced attachment path: {filename}"
            )));
        }
        let hash = self.write_raw_relative(filename, bytes)?;
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind,
            filename: filename.to_owned(),
            content_hash: hash,
            hlc,
            is_deleted: false,
            base_snapshot: None,
        })?;
        self.index.clear_attachment_orphan(filename)?;
        Ok(())
    }

    /// Removes an orphaned or synced-deleted attachment file and records its tombstone.
    pub fn delete_attachment_by_path(&self, rel_path: &str, hlc: Hlc) -> DomainResult<()> {
        let normalized = normalize_attachment_ref(rel_path).ok_or_else(|| {
            DomainError::InvalidInput(format!("invalid attachment path: {rel_path}"))
        })?;
        let (id, kind) = if let Some(priv_id) = parse_private_attachment_id(&normalized) {
            (priv_id, NoteKind::PrivateAttachment)
        } else {
            (
                public_attachment_sync_id(&normalized),
                NoteKind::PublicAttachment,
            )
        };
        self.apply_synced_attachment_delete(id, kind, &normalized, hlc)
    }

    /// Applies a replicated attachment deletion cleanly.
    pub fn apply_synced_attachment_delete(
        &self,
        id: NoteId,
        kind: NoteKind,
        filename: &str,
        hlc: Hlc,
    ) -> DomainResult<()> {
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind,
            filename: filename.to_owned(),
            content_hash: [0u8; 32],
            hlc,
            is_deleted: true,
            base_snapshot: None,
        })?;
        self.index.clear_attachment_orphan(filename)?;
        if normalize_attachment_ref(filename).is_some()
            && let Ok(path) = self.safe_resolve_relative(filename)
            && path.exists()
        {
            let _ = fs::remove_file(&path);
        }
        Ok(())
    }

    /// Lists `(rel_path, orphaned_since)` records for tracked unreferenced attachments.
    pub fn list_attachment_orphans(
        &self,
    ) -> DomainResult<std::collections::BTreeMap<String, DateTime<Utc>>> {
        self.index.list_attachment_orphans()
    }

    /// Stamps when an attachment first became unreferenced (keeping any earlier timestamp).
    pub fn mark_attachment_orphaned(
        &self,
        rel_path: &str,
        since: DateTime<Utc>,
    ) -> DomainResult<()> {
        self.index.mark_attachment_orphaned(rel_path, since)
    }

    /// Clears the orphan timestamp once an attachment is referenced again or deleted.
    pub fn clear_attachment_orphan(&self, rel_path: &str) -> DomainResult<()> {
        self.index.clear_attachment_orphan(rel_path)
    }

    pub fn trash_public(&self, id: NoteId, hlc: Hlc) -> DomainResult<String> {
        let filename = self
            .index
            .filename_for_id(id)?
            .ok_or_else(|| DomainError::NoteNotFound(id.to_string()))?;
        let path = self.vault_root.join(&filename);
        let deleted_bytes = fs::read(&path).ok();
        let key = self.move_to_trash(&path, &filename)?;
        let prev_base = self.index.get_sync_entry(id)?.and_then(|e| e.base_snapshot);

        self.index.remove_public_note(id)?;
        self.index.upsert_sync_entry(&SyncEntry {
            id,
            kind: NoteKind::PublicMd,
            filename: filename.clone(),
            content_hash: [0u8; 32],
            hlc,
            is_deleted: true,
            base_snapshot: prev_base.or(deleted_bytes),
        })?;
        Ok(key)
    }

    /// Moves a file safely into `.aeronote/trash/<timestamp>-<name>` before deletion.
    fn move_to_trash(&self, path: &Path, display_name: &str) -> DomainResult<String> {
        let trash_dir = self.vault_root.join(".aeronote").join("trash");
        fs::create_dir_all(&trash_dir)
            .map_err(|e| DomainError::StorageFailure(format!("failed to create trash dir: {e}")))?;
        let safe_name = Path::new(display_name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(display_name);
        let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
        let key = format!("{ts}-{}_{safe_name}", NoteId::new_v7());
        let dest = trash_dir.join(&key);
        fs::rename(path, &dest)
            .or_else(|_| {
                fs::copy(path, &dest)?;
                fs::remove_file(path)
            })
            .map_err(|e| {
                DomainError::StorageFailure(format!(
                    "failed to move {} to trash: {e}",
                    path.display()
                ))
            })?;
        Ok(key)
    }

    /// Prevents path traversal, absolute paths, drive prefixes, and backslash escapes outside vault root.
    fn safe_resolve_relative(&self, rel_path: &str) -> DomainResult<PathBuf> {
        if rel_path.is_empty() || rel_path.contains('\0') || rel_path.contains('\\') {
            return Err(DomainError::InvalidInput(format!(
                "invalid relative vault path: {rel_path}"
            )));
        }
        let rel = Path::new(rel_path);
        if rel.is_absolute() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(DomainError::InvalidInput(format!(
                "invalid relative vault path: {rel_path}"
            )));
        }
        Ok(self.vault_root.join(rel))
    }
}

impl NoteRepository for VaultStorage {
    fn list_public(&self, filter: &NoteFilter) -> DomainResult<Vec<NoteSummary>> {
        self.index.list_public(filter)
    }

    fn search_public(&self, query: &str, filter: &NoteFilter) -> DomainResult<Vec<SearchHit>> {
        self.index.search_public(query, filter)
    }

    fn load_public(&self, id: NoteId) -> DomainResult<Note> {
        let filename = self
            .index
            .filename_for_id(id)?
            .ok_or_else(|| DomainError::NoteNotFound(id.to_string()))?;
        let path = self.vault_root.join(&filename);
        let raw_bytes = fs::read(&path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                DomainError::NoteNotFound(id.to_string())
            } else {
                DomainError::StorageFailure(format!("failed to read {filename}: {err}"))
            }
        })?;
        let raw_text = String::from_utf8(raw_bytes.clone()).map_err(|e| {
            DomainError::StorageFailure(format!("non-UTF-8 markdown file {filename}: {e}"))
        })?;
        let parsed = parse_markdown(&raw_text, &filename, Utc::now())?;
        let content_hash = *blake3::hash(&raw_bytes).as_bytes();
        Ok(Note {
            frontmatter: parsed.frontmatter,
            body: parsed.body,
            filename,
            kind: NoteKind::PublicMd,
            content_hash,
        })
    }

    fn save_public(&self, note: &mut Note, hlc: Hlc) -> DomainResult<()> {
        if note.is_private() {
            return Err(DomainError::AccessDenied(
                "cannot save private note through public repository".to_owned(),
            ));
        }

        let mut moved_from: Option<String> = None;
        if note.filename.is_empty() {
            note.filename = self.allocate_public_filename_in(
                &note.frontmatter.title,
                note.frontmatter.done,
                note.id(),
            )?;
        } else if note.filename.starts_with("archive/") != note.frontmatter.done {
            let old = note.filename.clone();
            note.filename = if note.frontmatter.conflict_of.is_some() {
                let base = old.strip_prefix("archive/").unwrap_or(&old);
                if note.frontmatter.done {
                    format!("archive/{base}")
                } else {
                    base.to_owned()
                }
            } else if Self::is_untitled_filename(&old) || note.frontmatter.title.trim().is_empty() {
                self.allocate_public_filename_in("", note.frontmatter.done, note.id())?
            } else {
                self.allocate_public_filename_in(
                    &note.frontmatter.title,
                    note.frontmatter.done,
                    note.id(),
                )?
            };
            if note.filename != old {
                moved_from = Some(old);
            }
        }
        let target = self.safe_resolve_relative(&note.filename)?;
        let serialized = serialize_markdown(&note.frontmatter, &note.body)?;
        let hash = atomic_write_bytes(
            &self.vault_root,
            &target,
            serialized.as_bytes(),
            Some(&self.self_writes),
        )?;
        note.content_hash = hash;

        self.index.upsert_public_note(note)?;
        let base_snapshot = self
            .index
            .get_sync_entry(note.id())?
            .and_then(|e| e.base_snapshot);
        self.index.upsert_sync_entry(&SyncEntry {
            id: note.id(),
            kind: NoteKind::PublicMd,
            filename: note.filename.clone(),
            content_hash: hash,
            hlc,
            is_deleted: false,
            base_snapshot,
        })?;
        if let Some(old_name) = moved_from {
            let old_path = self.vault_root.join(&old_name);
            if old_path.exists() {
                let _ = fs::remove_file(&old_path);
            }
        }
        Ok(())
    }

    fn delete_public(&self, id: NoteId, hlc: Hlc) -> DomainResult<()> {
        self.trash_public(id, hlc).map(drop)
    }
}

impl SyncMetadataStore for VaultStorage {
    fn list_sync_entries(&self) -> DomainResult<Vec<SyncEntry>> {
        self.index.list_sync_entries()
    }

    fn get_sync_entry(&self, id: NoteId) -> DomainResult<Option<SyncEntry>> {
        self.index.get_sync_entry(id)
    }

    fn upsert_sync_entry(&self, entry: &SyncEntry) -> DomainResult<()> {
        self.index.upsert_sync_entry(entry)
    }

    fn prune_tombstones_before(&self, cutoff_physical_ms: u64) -> DomainResult<usize> {
        self.index.prune_tombstones_before(cutoff_physical_ms)
    }
}
