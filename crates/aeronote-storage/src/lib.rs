#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]

//! Markdown + YAML frontmatter persistence, atomic file writes, filesystem watching,
//! and disposable SQLite FTS5 indexing for `AeroNote`.

pub mod atomic;
pub mod attachments;
pub mod frontmatter;
pub mod index;
pub mod store;
pub mod watcher;

pub use atomic::{SelfWriteGuard, atomic_write_bytes, atomic_write_secret_bytes};
pub use attachments::{
    AttachmentFormat, MAX_ATTACHMENT_BYTES, is_private_attachment_path, is_public_attachment_path,
    normalize_attachment_ref, parse_private_attachment_id, public_attachment_sync_id,
    validate_attachment_bytes,
};
pub use frontmatter::{ParsedMarkdown, parse_markdown, serialize_markdown};
pub use index::IndexDb;
pub use store::{
    PrivateConflictFile, VaultStorage, parse_private_conflict_filename, validate_synced_path,
};
pub use watcher::{VaultWatcher, WatchEvent};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use aeronote_domain::{
        Frontmatter, Hlc, Note, NoteFilter, NoteKind, NoteRepository, SyncMetadataStore,
    };
    use chrono::Utc;

    use super::*;

    #[test]
    fn fts5_search_and_full_index_rebuild_from_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = VaultStorage::open(dir.path()).expect("open storage");

        let now = Utc::now();
        let mut note = Note {
            frontmatter: Frontmatter::new(
                "Hyprland workspace rules",
                vec!["linux".to_owned(), "hyprland".to_owned()],
                now,
            ),
            body: "Bind `aeronote toggle` to Super + N.\n\n- [x] Verify layer-shell\n- [ ] Add shortcut\n"
                .to_owned(),
            filename: String::new(),
            kind: NoteKind::PublicMd,
            content_hash: [0u8; 32],
        };
        let hlc = Hlc::new(1_700_000_000_000, 0, 1);
        storage.save_public(&mut note, hlc).expect("save note");
        assert_eq!(note.filename, "hyprland-workspace-rules.md");

        // Search via FTS5 prefix & punctuation safety
        let hits = storage
            .search_public("layer-shell", &NoteFilter::default())
            .expect("fts search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].note.id, note.id());
        assert_eq!(hits[0].note.task_done, 1);
        assert_eq!(hits[0].note.task_total, 2);

        // Delete index.db completely to prove zero data loss on rebuild!
        drop(storage);
        fs::remove_file(dir.path().join(".aeronote/index.db")).expect("remove index.db");

        let rebuilt_storage = VaultStorage::open(dir.path()).expect("reopen storage");
        let count = rebuilt_storage.rebuild_index(hlc).expect("rebuild index");
        assert_eq!(count, 1);

        let hits_after = rebuilt_storage
            .search_public("hypr", &NoteFilter::default())
            .expect("fts prefix search after rebuild");
        assert_eq!(hits_after.len(), 1);
        assert_eq!(hits_after[0].note.id, note.id());
        assert_eq!(hits_after[0].note.title, "Hyprland workspace rules");
    }

    #[test]
    fn external_edit_detected_while_self_writes_are_suppressed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = VaultStorage::open(dir.path()).expect("open storage");
        let (_watcher, rx) = storage.start_watcher().expect("start watcher");

        // Give OS watcher a moment to arm
        std::thread::sleep(Duration::from_millis(80));

        // 1. AeroNote self-write should be suppressed by BLAKE3 SelfWriteGuard
        let mut note = Note {
            frontmatter: Frontmatter::new("Watch Test", vec![], Utc::now()),
            body: "Written by AeroNote.\n".to_owned(),
            filename: String::new(),
            kind: NoteKind::PublicMd,
            content_hash: [0u8; 32],
        };
        let hlc = Hlc::new(1_700_000_000_001, 0, 1);
        storage.save_public(&mut note, hlc).expect("save");

        let self_ev = rx.recv_timeout(Duration::from_millis(350));
        assert!(
            self_ev.is_err(),
            "expected AeroNote self-write to be suppressed, got {self_ev:?}"
        );

        // 2. Genuine external edit (e.g. Neovim) MUST be surfaced
        let path = dir.path().join(&note.filename);
        let mut raw = fs::read_to_string(&path).expect("read");
        raw.push_str("\nAppended from Neovim.\n");
        fs::write(&path, raw).expect("external write");

        let ext_ev = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("expected external edit event");
        match ext_ev {
            WatchEvent::FileChanged(changed_path) => {
                assert_eq!(
                    changed_path.file_name(),
                    path.file_name(),
                    "wrong changed filename"
                );
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn delete_moves_to_trash_and_records_tombstone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = VaultStorage::open(dir.path()).expect("open");
        let mut note = Note {
            frontmatter: Frontmatter::new("Delete Me", vec![], Utc::now()),
            body: "Temp note.\n".to_owned(),
            filename: String::new(),
            kind: NoteKind::PublicMd,
            content_hash: [0u8; 32],
        };
        storage
            .save_public(&mut note, Hlc::new(100, 0, 1))
            .expect("save");
        let id = note.id();
        let file = dir.path().join(&note.filename);
        assert!(file.exists());

        storage
            .delete_public(id, Hlc::new(200, 0, 1))
            .expect("delete");
        assert!(!file.exists());

        let trash_count = fs::read_dir(dir.path().join(".aeronote/trash"))
            .expect("trash dir")
            .count();
        assert_eq!(trash_count, 1);

        let meta = storage
            .get_sync_entry(id)
            .expect("get sync meta")
            .expect("tombstone present");
        assert!(meta.is_deleted);
        assert_eq!(meta.hlc.physical_ms, 200);
    }

    #[test]
    fn slug_collision_allocates_numbered_suffixes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = VaultStorage::open(dir.path()).expect("open");
        let now = Utc::now();

        let mut n1 = Note {
            frontmatter: Frontmatter::new("Roadmap", vec![], now),
            body: "First".to_owned(),
            filename: String::new(),
            kind: NoteKind::PublicMd,
            content_hash: [0u8; 32],
        };
        storage
            .save_public(&mut n1, Hlc::new(1, 0, 1))
            .expect("save 1");
        assert_eq!(n1.filename, "roadmap.md");

        let mut n2 = Note {
            frontmatter: Frontmatter::new("Roadmap", vec![], now),
            body: "Second".to_owned(),
            filename: String::new(),
            kind: NoteKind::PublicMd,
            content_hash: [0u8; 32],
        };
        storage
            .save_public(&mut n2, Hlc::new(2, 0, 1))
            .expect("save 2");
        assert_eq!(n2.filename, "roadmap-2.md");
    }

    #[test]
    fn untitled_note_renames_cleanly_once_titled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = VaultStorage::open(dir.path()).expect("open");
        let now = Utc::now();

        let mut note = Note {
            frontmatter: Frontmatter::new("", vec![], now),
            body: "Draft body".to_owned(),
            filename: String::new(),
            kind: NoteKind::PublicMd,
            content_hash: [0u8; 32],
        };
        storage
            .save_public(&mut note, Hlc::new(1, 0, 1))
            .expect("save untitled");
        assert_eq!(note.filename, "untitled.md");
        assert!(dir.path().join("untitled.md").exists());

        note.frontmatter.title = "Weekly Sprint Plan".to_owned();
        let renamed = storage
            .rename_public_if_untitled(&mut note, Hlc::new(2, 0, 1))
            .expect("rename");
        assert!(renamed);
        assert_eq!(note.filename, "weekly-sprint-plan.md");
        assert!(!dir.path().join("untitled.md").exists());
        assert!(dir.path().join("weekly-sprint-plan.md").exists());
        assert_eq!(
            storage.load_public(note.id()).expect("reload").filename,
            "weekly-sprint-plan.md"
        );
    }

    #[test]
    fn synced_path_validation_blocks_internal_dirs_and_traversal() {
        assert!(validate_synced_path(NoteKind::PublicMd, "hello.md").is_ok());
        assert!(validate_synced_path(NoteKind::PublicMd, "archive/old.md").is_ok());
        assert!(validate_synced_path(NoteKind::PrivateEnc, "private/vault.key").is_ok());
        assert!(validate_synced_path(NoteKind::PrivateEnc, "private/abc.md.enc").is_ok());

        for bad in [
            ".aeronote/settings.toml",
            ".aeronote/peers.toml",
            ".aeronote/device.toml",
            "../escape.md",
            "/etc/passwd",
            "C:escape.md",
            "archive/sub/note.md",
            "private/vault.key",
            "notes\\windows.md",
            ".hidden.md",
        ] {
            assert!(
                validate_synced_path(NoteKind::PublicMd, bad).is_err(),
                "PublicMd must reject {bad}"
            );
        }

        for bad in [
            ".aeronote/settings.toml",
            "private/.hidden.md.enc",
            "private/nested/a.md.enc",
            "private/plain.md",
            "note.md",
        ] {
            assert!(
                validate_synced_path(NoteKind::PrivateEnc, bad).is_err(),
                "PrivateEnc must reject {bad}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn secret_atomic_write_enforces_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let storage = VaultStorage::open(dir.path()).expect("open");
        storage.write_vault_key(b"test-key").expect("write key");

        let mode = fs::metadata(storage.vault_key_path())
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}
