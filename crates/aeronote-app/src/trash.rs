use crate::AeroNoteEngine;
use aeronote_domain::{
    DomainError, DomainResult, EngineEvent, Note, NoteFilter, NoteId, NoteKind, NoteScopeFilter,
    extract_markdown_image_targets,
};
use aeronote_storage::{normalize_attachment_ref, parse_markdown};
use chrono::{DateTime, NaiveDateTime, Utc};
use std::collections::HashSet;
use std::{fs, path::PathBuf};

#[derive(Clone, Debug)]
pub struct TrashItem {
    pub key: String,
    pub title: String,
    pub deleted_at: DateTime<Utc>,
    pub private: bool,
}

fn io(err: impl std::fmt::Display) -> DomainError {
    DomainError::StorageFailure(err.to_string())
}

fn details(key: &str) -> Option<(DateTime<Utc>, &str)> {
    let (date, name) = key.split_once('-')?;
    let time = NaiveDateTime::parse_from_str(date, "%Y%m%dT%H%M%SZ")
        .ok()?
        .and_utc();
    let name = name
        .split_once('_')
        .filter(|(prefix, _)| prefix.parse::<NoteId>().is_ok())
        .map_or(name, |(_, n)| n);
    (name.strip_suffix(".md").is_some() || name.ends_with(".md.enc")).then_some((time, name))
}

impl AeroNoteEngine {
    fn trash_dir(&self) -> PathBuf {
        self.vault_path().join(".aeronote/trash")
    }

    fn trash_path(&self, key: &str) -> DomainResult<PathBuf> {
        let path = self.trash_dir().join(key);
        if key.contains(['/', '\\'])
            || details(key).is_none()
            || path.parent() != Some(self.trash_dir().as_path())
            || !path.symlink_metadata().is_ok_and(|m| m.is_file())
        {
            return Err(DomainError::InvalidInput("Unknown trash entry".into()));
        }
        Ok(path)
    }

    fn trashed_note(&self, key: &str) -> DomainResult<Note> {
        let path = self.trash_path(key)?;
        let (_, name) = details(key).ok_or_else(|| DomainError::InvalidInput(key.into()))?;
        let (raw, kind) = if let Some(id) = name.strip_suffix(".md.enc") {
            (
                self.inner
                    .vault
                    .decrypt_trashed(id.parse()?, &fs::read(path).map_err(io)?)?,
                NoteKind::PrivateEnc,
            )
        } else {
            (fs::read_to_string(path).map_err(io)?, NoteKind::PublicMd)
        };
        let parsed = parse_markdown(&raw, name, Utc::now())?;
        Ok(Note {
            frontmatter: parsed.frontmatter,
            body: parsed.body,
            filename: String::new(),
            kind,
            content_hash: [0; 32],
        })
    }

    pub fn list_trash(&self) -> DomainResult<Vec<TrashItem>> {
        let mut items = Vec::new();
        for entry in fs::read_dir(self.trash_dir()).map_err(io)? {
            let key = entry
                .map_err(io)?
                .file_name()
                .to_string_lossy()
                .into_owned();
            let Some((deleted_at, name)) = details(&key) else {
                continue;
            };
            let private = name.ends_with(".md.enc");
            if private && !self.is_vault_unlocked() {
                continue;
            }
            if self.trash_path(&key).is_err() {
                continue;
            }
            let title = self.trashed_note(&key).map_or_else(
                |_| "Unreadable note".to_string(),
                |note| note.frontmatter.title,
            );
            items.push(TrashItem {
                key,
                title,
                deleted_at,
                private,
            });
        }
        items.sort_by_key(|item| std::cmp::Reverse(item.deleted_at));
        Ok(items)
    }

    /// Restores a trashed note under its original `NoteId` (with a strictly newer HLC) so
    /// Undo and Trash Restore preserve note identity across paired devices without spawning
    /// duplicate copies. Falls back to a fresh `NoteId` only if another live note already
    /// occupies the original ID.
    pub fn restore_trash(&self, key: &str) -> DomainResult<NoteId> {
        let _write = self.inner.writes.lock();
        let mut note = self.trashed_note(key)?;
        let orig_id = note.frontmatter.id;
        let id_in_use = match self.get_note(orig_id) {
            Ok(_) | Err(DomainError::VaultLocked) => true,
            Err(DomainError::NoteNotFound(_)) => false,
            Err(err) => return Err(err),
        };
        if id_in_use {
            note.frontmatter.id = NoteId::new_v7();
        }
        note.frontmatter.updated_at = crate::engine::now_whole_secs();
        note.frontmatter.conflict_of = None;
        self.persist_note(&mut note)?;
        self.emit(EngineEvent::NoteCreated { id: note.id() });
        fs::remove_file(self.trash_path(key)?).map_err(io)?;
        Ok(note.id())
    }

    pub fn purge_trash(&self, key: &str) -> DomainResult<()> {
        let _write = self.inner.writes.lock();
        if key.ends_with(".md.enc") && !self.is_vault_unlocked() {
            return Err(DomainError::VaultLocked);
        }
        fs::remove_file(self.trash_path(key)?).map_err(io)
    }

    pub fn clean_trash(&self) -> DomainResult<()> {
        let days = self.settings()?.trash_days;
        if days > 0 {
            let cutoff = Utc::now() - chrono::TimeDelta::days(i64::from(days.min(36500)));
            for entry in fs::read_dir(self.trash_dir()).map_err(io)? {
                let key = entry
                    .map_err(io)?
                    .file_name()
                    .to_string_lossy()
                    .into_owned();
                if details(&key).is_some_and(|(date, _)| date < cutoff)
                    && let Ok(path) = self.trash_path(&key)
                {
                    fs::remove_file(path).map_err(io)?;
                }
            }
        }
        let _ = self.clean_attachments()?;
        Ok(())
    }

    /// Garbage-collects unreferenced attachment files according to `attachment_cleanup_days`.
    pub fn clean_attachments(&self) -> DomainResult<usize> {
        let days = self.settings()?.attachment_cleanup_days;
        if days == 0 {
            return Ok(0);
        }
        let cutoff = Utc::now() - chrono::TimeDelta::days(i64::from(days.min(36500)));
        self.clean_orphan_attachments(cutoff)
    }

    /// Garbage-collects unreferenced attachment files older than `cutoff` (matching trash
    /// retention). Public attachments are checked against all public notes, public trash,
    /// and any unlocked private notes; private attachments are ONLY swept while unlocked
    /// so locked encrypted notes can never lose their images.
    pub fn clean_orphan_attachments(&self, cutoff: DateTime<Utc>) -> DomainResult<usize> {
        let mut referenced_public = HashSet::new();
        let mut referenced_private = HashSet::new();
        let collect_refs =
            |body: &str, pub_set: &mut HashSet<String>, priv_set: &mut HashSet<String>| {
                for target in extract_markdown_image_targets(body) {
                    if let Some(norm) = normalize_attachment_ref(&target) {
                        if norm.starts_with("private/attachments/") {
                            priv_set.insert(norm);
                        } else {
                            pub_set.insert(norm);
                        }
                    }
                }
            };

        // 1. Live public notes (root + archive/)
        let filter = NoteFilter {
            scope: NoteScopeFilter::PublicOnly,
            ..NoteFilter::default()
        };
        for summary in self.list_notes(&filter)? {
            if let Ok(note) = self.get_note(summary.id) {
                collect_refs(&note.body, &mut referenced_public, &mut referenced_private);
            }
        }

        // 2. Live unlocked private notes
        let vault_unlocked = self.is_vault_unlocked();
        if let Some(bodies) = self.inner.vault.all_decrypted_bodies() {
            for body in bodies {
                collect_refs(&body, &mut referenced_public, &mut referenced_private);
            }
        }

        // 3. Trashed notes (public always; private when unlocked)
        if let Ok(entries) = fs::read_dir(self.trash_dir()) {
            for entry in entries.flatten() {
                let key = entry.file_name().to_string_lossy().into_owned();
                let Some((_, name)) = details(&key) else {
                    continue;
                };
                if name.ends_with(".md.enc") && !vault_unlocked {
                    continue;
                }
                if let Ok(note) = self.trashed_note(&key) {
                    collect_refs(&note.body, &mut referenced_public, &mut referenced_private);
                }
            }
        }

        let now = Utc::now();
        let storage = self.storage();
        let tracked_orphans = storage.list_attachment_orphans()?;
        let pub_paths: Vec<String> = storage
            .list_public_attachment_files()?
            .into_iter()
            .map(|(rel, _)| rel)
            .collect();
        let mut removed = self.sweep_orphan_bucket(
            &pub_paths,
            &referenced_public,
            &tracked_orphans,
            now,
            cutoff,
        )?;
        let existing_public: HashSet<&str> = pub_paths.iter().map(String::as_str).collect();

        let priv_paths: Vec<String> = if vault_unlocked {
            let paths: Vec<String> = storage
                .list_private_attachment_files()?
                .into_iter()
                .map(|(_, rel, _)| rel)
                .collect();
            removed += self.sweep_orphan_bucket(
                &paths,
                &referenced_private,
                &tracked_orphans,
                now,
                cutoff,
            )?;
            paths
        } else {
            Vec::new()
        };
        let existing_private: HashSet<&str> = priv_paths.iter().map(String::as_str).collect();

        // Prune stale orphan rows whose files are already gone from disk.
        for rel in tracked_orphans.keys() {
            let is_private = rel.starts_with("private/attachments/");
            if is_private {
                if vault_unlocked && !existing_private.contains(rel.as_str()) {
                    storage.clear_attachment_orphan(rel)?;
                }
            } else if !existing_public.contains(rel.as_str()) {
                storage.clear_attachment_orphan(rel)?;
            }
        }

        if removed > 0 {
            self.notify_sync_dirty(None);
        }
        Ok(removed)
    }

    fn sweep_orphan_bucket(
        &self,
        paths: &[String],
        referenced: &HashSet<String>,
        tracked_orphans: &std::collections::BTreeMap<String, DateTime<Utc>>,
        now: DateTime<Utc>,
        cutoff: DateTime<Utc>,
    ) -> DomainResult<usize> {
        let storage = self.storage();
        let mut removed = 0usize;
        for rel in paths {
            if referenced.contains(rel) {
                if tracked_orphans.contains_key(rel) {
                    storage.clear_attachment_orphan(rel)?;
                }
                continue;
            }
            let orphaned_since = if let Some(&since) = tracked_orphans.get(rel) {
                since
            } else {
                storage.mark_attachment_orphaned(rel, now)?;
                now
            };
            if orphaned_since < cutoff {
                storage.delete_attachment_by_path(rel, self.next_hlc())?;
                removed += 1;
            }
        }
        Ok(removed)
    }
}
