use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use aeronote_crypto::{
    KdfParams, VaultDek, decrypt_attachment_bytes, decrypt_note_bytes, encrypt_attachment_bytes,
    encrypt_note_bytes, initialize_vault_key, rotate_vault_pin, unlock_vault_key,
};
use aeronote_domain::{
    ConflictRecord, DomainError, DomainResult, Hlc, Note, NoteFilter, NoteId, NoteKind, NoteSort,
    NoteSummary, SearchHit, SyncMetadataStore,
};
use aeronote_storage::{
    VaultStorage, parse_markdown, parse_private_attachment_id, parse_private_conflict_filename,
    serialize_markdown, validate_attachment_bytes,
};
use chrono::Utc;
use tracing::warn;

struct UnlockedSession {
    dek: VaultDek,
    notes: HashMap<NoteId, Note>,
    last_activity: Instant,
    /// Fail-closed MCP access grant for Private Vault notes.
    /// Always starts `false` on unlock and is cleared immediately on lock.
    mcp_access_granted: bool,
}

/// Manages the lifecycle of the encrypted Private Vault strictly in memory.
///
/// When locked, `session` is `None`: the `VaultDek` is dropped (zeroizing key material
/// via `ZeroizeOnDrop`), every decrypted note is dropped from RAM, and MCP access is
/// immediately revoked.
pub struct PrivateVaultManager {
    session: RwLock<Option<UnlockedSession>>,
    kdf_params: KdfParams,
}

impl std::fmt::Debug for PrivateVaultManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let unlocked = self.is_unlocked();
        f.debug_struct("PrivateVaultManager")
            .field("unlocked", &unlocked)
            .finish()
    }
}

impl PrivateVaultManager {
    /// Creates a locked `PrivateVaultManager` with explicit OWASP Argon2id parameters.
    #[must_use]
    pub const fn new(kdf_params: KdfParams) -> Self {
        Self {
            session: RwLock::new(None),
            kdf_params,
        }
    }

    /// Returns `true` if `private/vault.key` exists on disk.
    pub fn is_initialized(storage: &VaultStorage) -> DomainResult<bool> {
        Ok(storage.read_vault_key()?.is_some())
    }

    /// Returns `true` if the Private Vault is currently unlocked in memory.
    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.session.read().is_ok_and(|guard| guard.is_some())
    }

    /// Initializes a brand-new Private Vault with `pin`, writes `private/vault.key`
    /// atomically, and unlocks the vault immediately.
    pub fn setup(&self, storage: &VaultStorage, pin: &str) -> DomainResult<()> {
        if Self::is_initialized(storage)? {
            return Err(DomainError::VaultAlreadyInitialized);
        }
        let (dek, vault_key_bytes) = initialize_vault_key(pin, self.kdf_params)?;
        storage.write_vault_key(&vault_key_bytes)?;

        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        *guard = Some(UnlockedSession {
            dek,
            notes: HashMap::new(),
            last_activity: Instant::now(),
            mcp_access_granted: false,
        });
        Ok(())
    }

    /// Unlocks the Private Vault with `pin` and decrypts all `private/*.md.enc` files into RAM.
    pub fn unlock(&self, storage: &VaultStorage, pin: &str) -> DomainResult<usize> {
        let key_bytes = storage
            .read_vault_key()?
            .ok_or(DomainError::VaultNotInitialized)?;
        let dek = unlock_vault_key(pin, &key_bytes)?;
        self.unlock_with_dek(storage, dek)
    }

    /// Unlocks the Private Vault using an already-unwrapped `VaultDek`
    /// (e.g. retrieved from Android `BiometricPrompt` + `AndroidKeyStore`).
    pub fn unlock_with_dek(&self, storage: &VaultStorage, dek: VaultDek) -> DomainResult<usize> {
        let notes = load_all_private_notes(storage, &dek)?;
        let count = notes.len();
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        *guard = Some(UnlockedSession {
            dek,
            notes,
            last_activity: Instant::now(),
            mcp_access_granted: false,
        });
        Ok(count)
    }

    /// Immediately locks the Private Vault, dropping all decrypted notes, zeroizing the DEK,
    /// and revoking MCP vault access. Returns `true` if the vault was unlocked before locking.
    pub fn lock(&self) -> bool {
        if let Ok(mut guard) = self.session.write() {
            guard.take().is_some()
        } else {
            false
        }
    }

    /// Verifies `pin` against `private/vault.key` without modifying vault lock state.
    pub fn verify_pin(&self, storage: &VaultStorage, pin: &str) -> DomainResult<bool> {
        let key_bytes = storage
            .read_vault_key()?
            .ok_or(DomainError::VaultNotInitialized)?;
        match unlock_vault_key(pin, &key_bytes) {
            Ok(_dek) => {
                self.touch_activity();
                Ok(true)
            }
            Err(DomainError::InvalidPin) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Rotates the Private Vault PIN instantaneously without re-encrypting note files.
    pub fn change_pin(
        &self,
        storage: &VaultStorage,
        old_pin: &str,
        new_pin: &str,
    ) -> DomainResult<()> {
        let key_bytes = storage
            .read_vault_key()?
            .ok_or(DomainError::VaultNotInitialized)?;
        let (_dek, new_key_bytes) =
            rotate_vault_pin(old_pin, new_pin, &key_bytes, self.kdf_params)?;
        storage.write_vault_key(&new_key_bytes)?;
        self.touch_activity();
        Ok(())
    }

    /// Returns a copy of the unlocked DEK (strictly for Android Keystore wrapping on user opt-in).
    pub fn clone_unlocked_dek(&self) -> DomainResult<VaultDek> {
        let guard = self
            .session
            .read()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_ref().ok_or(DomainError::VaultLocked)?;
        Ok(session.dek.clone())
    }

    /// Resets the inactivity timer when the user interacts with Private Vault notes.
    pub fn touch_activity(&self) {
        if let Ok(mut guard) = self.session.write()
            && let Some(session) = guard.as_mut()
        {
            session.last_activity = Instant::now();
        }
    }

    /// Returns remaining seconds before auto-lock, or `None` if locked.
    #[must_use]
    pub fn remaining_seconds(&self, auto_lock_minutes: u32) -> Option<u64> {
        let guard = self.session.read().ok()?;
        let session = guard.as_ref()?;
        let limit = Duration::from_secs(u64::from(auto_lock_minutes.max(1)) * 60);
        let elapsed = session.last_activity.elapsed();
        Some(limit.saturating_sub(elapsed).as_secs())
    }

    /// Returns `true` if the vault is unlocked and has exceeded its inactivity timeout.
    #[must_use]
    pub fn is_expired(&self, auto_lock_minutes: u32) -> bool {
        self.remaining_seconds(auto_lock_minutes)
            .is_some_and(|rem| rem == 0)
    }

    /// Explicitly grants or revokes session-scoped MCP access to Private Vault notes.
    ///
    /// Fails closed if the vault is currently locked.
    pub fn set_mcp_access_granted(&self, granted: bool) -> DomainResult<()> {
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_mut().ok_or(DomainError::VaultLocked)?;
        session.mcp_access_granted = granted;
        Ok(())
    }

    /// Returns `true` ONLY when the vault is currently unlocked AND the user explicitly
    /// enabled MCP Private Vault access in this session.
    #[must_use]
    pub fn is_mcp_access_allowed(&self) -> bool {
        self.session
            .read()
            .is_ok_and(|guard| guard.as_ref().is_some_and(|s| s.mcp_access_granted))
    }

    /// Reloads decrypted private notes from disk if currently unlocked (e.g. after LAN sync).
    pub fn reload_if_unlocked(&self, storage: &VaultStorage) -> DomainResult<()> {
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let Some(session) = guard.as_mut() else {
            return Ok(());
        };
        session.notes = load_all_private_notes(storage, &session.dek)?;
        Ok(())
    }

    pub(crate) fn decrypt_trashed(&self, id: NoteId, bytes: &[u8]) -> DomainResult<String> {
        let guard = self.session.read().map_err(|_| DomainError::VaultLocked)?;
        let dek = &guard.as_ref().ok_or(DomainError::VaultLocked)?.dek;
        String::from_utf8(decrypt_note_bytes(dek, id, bytes)?)
            .map_err(|e| DomainError::CorruptCiphertext(e.to_string()))
    }

    /// Encrypts and persists an image attachment under `private/attachments/<uuid>.enc`.
    pub fn encrypt_attachment(
        &self,
        storage: &VaultStorage,
        raw_bytes: &[u8],
        hlc: Hlc,
    ) -> DomainResult<String> {
        let fmt = validate_attachment_bytes(raw_bytes)?;
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_mut().ok_or(DomainError::VaultLocked)?;
        session.last_activity = Instant::now();

        let att_id = NoteId::new_v7();
        let ciphertext =
            encrypt_attachment_bytes(&session.dek, att_id, fmt.extension(), raw_bytes)?;
        storage.save_private_attachment(att_id, &ciphertext, hlc)
    }

    /// Decrypts a `private/attachments/<uuid>.enc` attachment strictly in memory while unlocked.
    pub fn decrypt_attachment(
        &self,
        storage: &VaultStorage,
        rel_path: &str,
    ) -> DomainResult<(String, Vec<u8>)> {
        let att_id = parse_private_attachment_id(rel_path).ok_or_else(|| {
            DomainError::InvalidInput(format!("invalid private attachment path: {rel_path}"))
        })?;
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_mut().ok_or(DomainError::VaultLocked)?;
        session.last_activity = Instant::now();

        let ciphertext = storage.read_raw_relative(rel_path)?;
        decrypt_attachment_bytes(&session.dek, att_id, &ciphertext)
    }

    /// Returns all decrypted private note bodies when unlocked (`None` when locked).
    #[must_use]
    pub fn all_decrypted_bodies(&self) -> Option<Vec<String>> {
        let guard = self.session.read().ok()?;
        let session = guard.as_ref()?;
        Some(session.notes.values().map(|n| n.body.clone()).collect())
    }

    /// Encrypts and saves a private note atomically to `private/<id>.md.enc` and updates memory cache.
    pub fn save_private_note(
        &self,
        storage: &VaultStorage,
        note: &mut Note,
        hlc: Hlc,
    ) -> DomainResult<()> {
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_mut().ok_or(DomainError::VaultLocked)?;
        session.last_activity = Instant::now();

        note.kind = NoteKind::PrivateEnc;
        note.filename = format!("private/{}.md.enc", note.id());
        let markdown = serialize_markdown(&note.frontmatter, &note.body)?;
        let ciphertext = encrypt_note_bytes(&session.dek, note.id(), markdown.as_bytes())?;
        let hash = storage.write_private_ciphertext(note.id(), &ciphertext, hlc)?;
        note.content_hash = hash;
        session.notes.insert(note.id(), note.clone());
        Ok(())
    }

    /// Deletes a private note from disk (trash + tombstone) and removes it from memory.
    pub fn delete_private_note(
        &self,
        storage: &VaultStorage,
        id: NoteId,
        hlc: Hlc,
    ) -> DomainResult<Option<String>> {
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_mut().ok_or(DomainError::VaultLocked)?;
        session.last_activity = Instant::now();
        if !session.notes.contains_key(&id) {
            return Ok(None);
        }
        let key = storage.delete_private_ciphertext(id, hlc, None)?;
        if key.is_some() {
            session.notes.remove(&id);
        }
        Ok(key)
    }

    /// Reads a decrypted private note by ID if unlocked.
    pub fn get_note(&self, id: NoteId) -> DomainResult<Option<Note>> {
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_mut().ok_or(DomainError::VaultLocked)?;
        session.last_activity = Instant::now();
        Ok(session.notes.get(&id).cloned())
    }

    /// Serializes raw canonical Markdown for an unlocked private note.
    pub fn read_raw_markdown(&self, id: NoteId) -> DomainResult<Option<String>> {
        let Some(note) = self.get_note(id)? else {
            return Ok(None);
        };
        serialize_markdown(&note.frontmatter, &note.body).map(Some)
    }

    /// Lists decrypted private notes matching `filter`, folding conflict copies under their parent.
    pub fn list_notes(&self, filter: &NoteFilter) -> DomainResult<Vec<NoteSummary>> {
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_mut().ok_or(DomainError::VaultLocked)?;
        session.last_activity = Instant::now();

        let conflict_parents = active_private_conflict_parents(&session.notes);
        let mut results: Vec<NoteSummary> = session
            .notes
            .values()
            .filter(|note| {
                !is_hidden_conflict_copy(note, &session.notes)
                    && matches_private_filter(note, filter)
            })
            .map(|note| {
                let mut summary = note.to_summary();
                summary.has_conflict = conflict_parents.contains(&summary.id);
                summary
            })
            .collect();

        sort_summaries(&mut results, filter.sort);
        if let Some(limit) = filter.limit {
            results.truncate(limit);
        }
        Ok(results)
    }

    /// Performs full-text search across decrypted private notes strictly in RAM.
    pub fn search_notes(&self, query: &str, filter: &NoteFilter) -> DomainResult<Vec<SearchHit>> {
        let mut guard = self
            .session
            .write()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_mut().ok_or(DomainError::VaultLocked)?;
        session.last_activity = Instant::now();

        let needle = query.trim().to_lowercase();
        let meta_filter = NoteFilter {
            query: None,
            ..filter.clone()
        };
        let conflict_parents = active_private_conflict_parents(&session.notes);

        let mut hits = Vec::new();
        for note in session.notes.values() {
            if is_hidden_conflict_copy(note, &session.notes)
                || !matches_private_filter(note, &meta_filter)
            {
                continue;
            }
            if needle.is_empty() {
                let mut summary = note.to_summary();
                summary.has_conflict = conflict_parents.contains(&summary.id);
                let snippet = summary.preview.clone();
                hits.push(SearchHit {
                    note: summary,
                    snippet,
                    score: 0.0,
                });
                continue;
            }

            let title_low = note.frontmatter.title.to_lowercase();
            let body_low = note.body.to_lowercase();
            let tags_low = note.frontmatter.tags.join(" ").to_lowercase();

            let mut score = 0.0;
            if title_low.contains(&needle) {
                score += 10.0;
            }
            if tags_low.contains(&needle) {
                score += 5.0;
            }
            if body_low.contains(&needle) {
                score += 2.0;
            }
            if score > 0.0 {
                let snippet = note
                    .body
                    .lines()
                    .find(|l| l.to_lowercase().contains(&needle))
                    .map_or_else(
                        || note.preview_text(),
                        |l| l.trim().chars().take(160).collect(),
                    );
                let mut summary = note.to_summary();
                summary.has_conflict = conflict_parents.contains(&summary.id);
                hits.push(SearchHit {
                    note: summary,
                    snippet,
                    score,
                });
            }
        }

        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.note.updated_at.cmp(&a.note.updated_at))
        });
        if let Some(limit) = filter.limit {
            hits.truncate(limit);
        }
        Ok(hits)
    }

    /// Lists tag counts across unlocked private notes (excluding folded conflict copies).
    pub fn list_tags(&self) -> DomainResult<Vec<(String, usize)>> {
        let guard = self
            .session
            .read()
            .map_err(|_| DomainError::StorageFailure("vault lock poisoned".to_owned()))?;
        let session = guard.as_ref().ok_or(DomainError::VaultLocked)?;
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for note in session.notes.values() {
            if is_hidden_conflict_copy(note, &session.notes) {
                continue;
            }
            for tag in &note.frontmatter.tags {
                *counts.entry(tag.clone()).or_insert(0) += 1;
            }
        }
        let mut list: Vec<(String, usize)> = counts.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(list)
    }

    /// Lists unresolved conflict records for unlocked private notes (empty when locked).
    #[must_use]
    pub fn list_conflicts(&self) -> Vec<ConflictRecord> {
        let Ok(guard) = self.session.read() else {
            return Vec::new();
        };
        let Some(session) = guard.as_ref() else {
            return Vec::new();
        };
        let mut records: Vec<ConflictRecord> = session
            .notes
            .values()
            .filter_map(|note| {
                let orig_id = note.frontmatter.conflict_of?;
                let orig_filename = session
                    .notes
                    .get(&orig_id)
                    .map_or_default(|n| n.filename.clone());
                let peer_name = parse_private_conflict_filename(&note.filename)
                    .map(|(_, peer)| peer)
                    .filter(|s| !s.is_empty());
                Some(ConflictRecord {
                    conflict_note_id: note.id(),
                    original_note_id: orig_id,
                    original_filename: orig_filename,
                    conflict_filename: note.filename.clone(),
                    kind: NoteKind::PrivateEnc,
                    peer_name,
                    detected_at: note.frontmatter.updated_at,
                })
            })
            .collect();
        records.sort_by_key(|a| std::cmp::Reverse(a.detected_at));
        records
    }
}

fn active_private_conflict_parents(notes: &HashMap<NoteId, Note>) -> HashSet<NoteId> {
    notes
        .values()
        .filter_map(|n| n.frontmatter.conflict_of)
        .filter(|orig| notes.contains_key(orig))
        .collect()
}

fn is_hidden_conflict_copy(note: &Note, notes: &HashMap<NoteId, Note>) -> bool {
    note.frontmatter
        .conflict_of
        .is_some_and(|orig| notes.contains_key(&orig))
}

fn load_all_private_notes(
    storage: &VaultStorage,
    dek: &VaultDek,
) -> DomainResult<HashMap<NoteId, Note>> {
    let mut notes = HashMap::new();
    for (note_id, path) in storage.list_private_ciphertext_files()? {
        let ciphertext = fs::read(&path).map_err(|e| {
            DomainError::StorageFailure(format!("failed to read {}: {e}", path.display()))
        })?;
        let content_hash = *blake3::hash(&ciphertext).as_bytes();
        match decrypt_note_bytes(dek, note_id, &ciphertext) {
            Ok(plaintext) => {
                let raw = String::from_utf8(plaintext).map_err(|e| {
                    DomainError::CorruptCiphertext(format!(
                        "non-UTF-8 decrypted note {note_id}: {e}"
                    ))
                })?;
                let filename = format!("private/{note_id}.md.enc");
                let parsed = parse_markdown(&raw, &filename, Utc::now())?;
                let mut frontmatter = parsed.frontmatter;
                frontmatter.id = note_id;
                notes.insert(
                    note_id,
                    Note {
                        frontmatter,
                        body: parsed.body,
                        filename,
                        kind: NoteKind::PrivateEnc,
                        content_hash,
                    },
                );
            }
            Err(err) => {
                warn!("skipping undecryptable private note {note_id}: {err}");
            }
        }
    }

    // Also decrypt any Private Vault conflict siblings (`private/<orig_id>.conflict.<peer>-<6hex>.md.enc`)
    // using the original note's UUID as AEAD associated data so they appear in the conflict resolver.
    let sync_id_by_filename: HashMap<String, NoteId> = storage
        .list_sync_entries()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !e.is_deleted && e.kind == NoteKind::PrivateEnc)
        .map(|e| (e.filename, e.id))
        .collect();
    for file in storage.list_private_conflict_files()? {
        let ciphertext = fs::read(&file.path).map_err(|e| {
            DomainError::StorageFailure(format!("failed to read {}: {e}", file.path.display()))
        })?;
        let content_hash = *blake3::hash(&ciphertext).as_bytes();
        let conflict_id = sync_id_by_filename
            .get(&file.filename)
            .copied()
            .unwrap_or_else(|| {
                aeronote_sync::deterministic_conflict_note_id(file.original_id, &content_hash)
            });
        match decrypt_note_bytes(dek, file.original_id, &ciphertext) {
            Ok(plaintext) => {
                let raw = String::from_utf8(plaintext).map_err(|e| {
                    DomainError::CorruptCiphertext(format!(
                        "non-UTF-8 decrypted private conflict {}: {e}",
                        file.filename
                    ))
                })?;
                let parsed = parse_markdown(&raw, &file.filename, Utc::now())?;
                let mut frontmatter = parsed.frontmatter;
                frontmatter.id = conflict_id;
                frontmatter.conflict_of = Some(file.original_id);
                notes.insert(
                    conflict_id,
                    Note {
                        frontmatter,
                        body: parsed.body,
                        filename: file.filename,
                        kind: NoteKind::PrivateEnc,
                        content_hash,
                    },
                );
            }
            Err(err) => {
                warn!(
                    "skipping undecryptable private conflict {}: {err}",
                    file.filename
                );
            }
        }
    }

    Ok(notes)
}

fn matches_private_filter(note: &Note, filter: &NoteFilter) -> bool {
    if let Some(done) = filter.done
        && note.frontmatter.done != done
    {
        return false;
    }
    if let Some(pinned) = filter.pinned
        && note.frontmatter.pinned != pinned
    {
        return false;
    }
    if let Some(tag) = filter.tag.as_deref().filter(|t| !t.is_empty())
        && !note.frontmatter.tags.iter().any(|t| t == tag)
    {
        return false;
    }
    if let Some(q) = filter
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        let needle = q.to_lowercase();
        let hay = format!(
            "{} {} {}",
            note.frontmatter.title,
            note.body,
            note.frontmatter.tags.join(" ")
        )
        .to_lowercase();
        if !hay.contains(&needle) {
            return false;
        }
    }
    true
}

fn sort_summaries(items: &mut [NoteSummary], sort: NoteSort) {
    match sort {
        NoteSort::PinnedThenUpdatedDesc => {
            items.sort_by(|a, b| {
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::UpdatedDesc => {
            items.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::CreatedDesc => {
            items.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::TitleAsc => {
            items.sort_by(|a, b| {
                a.title
                    .to_lowercase()
                    .cmp(&b.title.to_lowercase())
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }
}
