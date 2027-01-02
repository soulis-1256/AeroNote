//! Single-device integration tests covering the engine, on-disk vault files, and SQLite index.
mod common;

use std::fs;
use std::time::Duration;

use aeronote_app::{AeroNoteEngine, CreateNoteRequest, NotePatch, UpdateNoteRequest};
use aeronote_domain::{
    ConflictResolution, DeviceKind, DomainError, EngineEvent, Frontmatter, NoteFilter, NoteKind,
    NoteRepository, NoteScopeFilter,
};
use chrono::{TimeDelta, Utc};
use common::{JPEG, PNG, edit, note, open};

fn vault() -> (tempfile::TempDir, AeroNoteEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = open(dir.path(), DeviceKind::Desktop, false);
    (dir, engine)
}

#[test]
fn trash_keeps_private_notes_locked_and_restores_without_overwriting() {
    let (_dir, engine) = vault();
    engine.setup_vault("1234").expect("setup");
    let mut keys = vec![];
    for private in [false, true] {
        let deleted = engine
            .create_note(CreateNoteRequest {
                pinned: true,
                private,
                ..note("Test", "recover me\n")
            })
            .expect("create");
        engine.delete_note(deleted.id()).expect("delete");
        let entry = engine
            .list_trash()
            .expect("trash")
            .into_iter()
            .find(|t| t.private == private)
            .expect("entry");
        assert_eq!(entry.title, "Test");
        keys.push((entry, deleted.id()));
    }
    assert!(engine.lock_vault());
    let visible = engine.list_trash().expect("visible");
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].key, keys[0].0.key);
    let hidden = &keys[1].0.key;
    assert!(matches!(
        engine.restore_trash(hidden),
        Err(DomainError::VaultLocked)
    ));
    assert!(matches!(
        engine.purge_trash(hidden),
        Err(DomainError::VaultLocked)
    ));
    assert!(matches!(
        engine.purge_trash("../Test.md"),
        Err(DomainError::InvalidInput(_))
    ));
    engine.unlock_vault("1234").expect("unlock");
    let new = engine.create_note(note("Test", "other\n")).expect("new");
    for (entry, deleted) in keys {
        let id = engine.restore_trash(&entry.key).expect("restore");
        assert_eq!(id, deleted, "restoring a deleted note preserves its NoteId");
        let restored = engine.get_note(id).expect("restored");
        assert_eq!(restored.is_private(), entry.private);
        assert_eq!(restored.body, "recover me\n");
        assert!(restored.frontmatter.pinned);
    }
    assert!(engine.list_trash().expect("trash").is_empty());
    assert_eq!(engine.get_note(new.id()).expect("new").body, "other\n");
}

#[test]
fn draft_rename_archive_and_restore_keep_the_correct_file() {
    let (dir, engine) = vault();
    let draft = engine.create_draft_note(note("L", "")).expect("draft");
    assert_eq!(draft.filename, "untitled.md");
    assert!(dir.path().join(&draft.filename).exists());
    engine
        .update_note(UpdateNoteRequest {
            title: Some("Release Plan 1.2".into()),
            ..edit(draft.id(), "Release planning\n")
        })
        .expect("title");
    let renamed = engine
        .sync_public_filename(draft.id())
        .expect("sync filename")
        .expect("renamed");
    assert_eq!(renamed.filename, "release-plan-1-2.md");
    assert!(!dir.path().join(&draft.filename).exists());
    assert!(dir.path().join(&renamed.filename).exists());

    let pinned = engine.toggle_pin(draft.id()).expect("pin");
    assert!(pinned.frontmatter.pinned);

    let archived = engine.toggle_done(draft.id()).expect("archive");
    assert!(archived.frontmatter.done);
    assert!(
        !archived.frontmatter.pinned,
        "archiving a pinned note must automatically clear pinned"
    );
    assert!(
        engine.toggle_pin(draft.id()).is_err(),
        "archived notes cannot be pinned"
    );
    assert_eq!(archived.filename, format!("archive/{}", renamed.filename));
    assert!(!dir.path().join(&renamed.filename).exists());
    assert!(dir.path().join(&archived.filename).exists());

    engine.delete_note(draft.id()).expect("delete archived");
    let trash = engine.list_trash().expect("list trash");
    assert_eq!(trash.len(), 1);
    assert!(!trash[0].key.contains(['/', '\\']));
    let restored_id = engine.restore_trash(&trash[0].key).expect("restore");
    let restored = engine.get_note(restored_id).expect("restored");
    assert!(restored.frontmatter.done);
    assert_eq!(restored.filename, archived.filename);
    let active = engine.toggle_done(restored_id).expect("unarchive");
    assert_eq!(active.filename, renamed.filename);
    assert!(!dir.path().join(&archived.filename).exists());
    assert!(dir.path().join(&active.filename).exists());
}

#[test]
fn rebuild_organizes_archived_notes_fixes_filenames_and_keeps_collisions_separate() {
    let (dir, engine) = vault();
    let root_archived = "---\nid: 01950000-0000-7000-8000-000000000010\ntitle: Archived Note\ndone: true\npinned: false\ntags: []\ncreated_at: 2026-01-01T00:00:00Z\nupdated_at: 2026-01-01T00:00:00Z\n---\nOld archived note.\n";
    let mismatched_slug = "---\nid: 01950000-0000-7000-8000-000000000011\ntitle: Full Real Title\ndone: false\npinned: false\ntags: []\ncreated_at: 2026-01-01T00:00:00Z\nupdated_at: 2026-01-01T00:00:00Z\n---\nBody.\n";
    std::fs::write(dir.path().join("archived-note.md"), root_archived).expect("write archived");
    std::fs::write(dir.path().join("short-3.md"), mismatched_slug).expect("write mismatched");

    engine.rebuild_index().expect("rebuild");
    assert!(!dir.path().join("archived-note.md").exists());
    assert!(dir.path().join("archive/archived-note.md").exists());
    assert!(!dir.path().join("short-3.md").exists());
    assert!(dir.path().join("full-real-title.md").exists());

    // Moving a file out of `archive/` externally should clear `done` on rebuild.
    std::fs::rename(
        dir.path().join("archive/archived-note.md"),
        dir.path().join("archived-note.md"),
    )
    .expect("move out of archive");
    engine.rebuild_index().expect("rebuild after move out");
    let unarchived = engine
        .get_note(
            "01950000-0000-7000-8000-000000000010"
                .parse()
                .expect("uuid"),
        )
        .expect("get unarchived");
    assert!(!unarchived.frontmatter.done);
    assert_eq!(unarchived.filename, "archived-note.md");

    let first = engine.create_note(note("Dup", "one\n")).expect("first");
    let second = engine.create_note(note("Dup", "two\n")).expect("second");
    engine.rebuild_index().expect("rebuild collision");
    for (id, filename, body) in [
        (first.id(), "dup.md", "one\n"),
        (second.id(), "dup-2.md", "two\n"),
    ] {
        let reloaded = engine.get_note(id).expect("reload");
        assert_eq!(reloaded.filename, filename);
        assert_eq!(reloaded.body, body);
    }
}

#[test]
fn trash_and_attachment_retention_are_independent() {
    let (dir, engine) = vault();
    let old = dir.path().join(".aeronote/trash/20000101T010000Z-old.md");
    let rel = engine.import_attachment_bytes(PNG, false).expect("png");
    engine
        .storage()
        .mark_attachment_orphaned(&rel, Utc::now() - TimeDelta::days(2))
        .expect("backdate");

    for (trash_days, attachment_days) in [(1, 0), (0, 1)] {
        fs::write(&old, "trashed note").expect("old trash");
        engine
            .update_settings(|s| {
                s.trash_days = trash_days;
                s.attachment_cleanup_days = attachment_days;
            })
            .expect("retention");
        engine.clean_trash().expect("clean");
        assert_eq!(old.exists(), trash_days == 0);
        assert_eq!(dir.path().join(&rel).exists(), attachment_days == 0);
    }
}

#[test]
fn undo_clears_orphan_time_and_unlock_sweeps_only_expired_private_images() {
    let (dir, engine) = vault();
    let storage = engine.storage();
    let public = engine.import_attachment_bytes(PNG, false).expect("import");
    let link = format!("![pic]({public})\n");
    let id = engine
        .create_note(note("Media", &link))
        .expect("create")
        .id();
    engine.update_note(edit(id, "removed\n")).expect("unlink");
    assert_eq!(engine.clean_attachments().expect("retention"), 0);
    assert!(dir.path().join(&public).exists());
    assert!(
        storage
            .list_attachment_orphans()
            .expect("orphans")
            .contains_key(&public)
    );

    engine.update_note(edit(id, &link)).expect("undo");
    let future = Utc::now() + TimeDelta::days(1);
    assert_eq!(engine.clean_orphan_attachments(future).expect("sweep"), 0);
    assert!(
        !storage
            .list_attachment_orphans()
            .expect("cleared")
            .contains_key(&public)
    );

    engine.setup_vault("4321").expect("setup");
    let private = engine
        .import_attachment_bytes(JPEG, true)
        .expect("import private");
    let secret = engine
        .create_note(CreateNoteRequest {
            private: true,
            ..note("Private", &format!("![secret]({private})\n"))
        })
        .expect("create private");
    engine
        .update_note(edit(secret.id(), "removed\n"))
        .expect("unlink private");
    assert!(engine.lock_vault());
    assert!(
        storage
            .list_attachment_orphans()
            .expect("orphans")
            .contains_key(&private)
    );
    storage.clear_attachment_orphan(&private).expect("clear");
    storage
        .mark_attachment_orphaned(&private, Utc::now() - TimeDelta::days(45))
        .expect("backdate");
    engine.clean_trash().expect("clean while locked");
    assert!(dir.path().join(&private).exists());
    engine.unlock_vault("4321").expect("unlock");
    assert!(!dir.path().join(&private).exists());
    assert_eq!(
        engine
            .read_attachment(&public)
            .expect("still referenced")
            .bytes,
        PNG
    );
}

#[tokio::test]
async fn checklist_and_external_edits_refresh_search_and_emit_events() {
    // Shut down the blocking watcher on drop so a panic won't hang the Tokio runtime.
    struct Watched(AeroNoteEngine);
    impl Drop for Watched {
        fn drop(&mut self) {
            self.0.shutdown();
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let watched = Watched(open(dir.path(), DeviceKind::Desktop, true));
    let engine = &watched.0;
    let mut events = engine.subscribe();
    let created = engine
        .create_note(note("Japan", "- [ ] Book flight\n- [ ] Reserve ryokan\n"))
        .expect("create");
    let id = created.id();
    assert!(
        matches!(events.try_recv(), Ok(EngineEvent::NoteCreated { id: event_id }) if event_id == id)
    );
    let patched = engine
        .patch_note(id, NotePatch::ToggleChecklistItem { index: 0 })
        .expect("check");
    assert_eq!(patched.body, "- [x] Book flight\n- [ ] Reserve ryokan\n");
    let search = |query| {
        engine
            .search_notes(query, &NoteFilter::default())
            .expect("search")
    };
    let hits = search("ryokan");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].note.id, id);
    assert_eq!((hits[0].note.task_done, hits[0].note.task_total), (1, 2));

    let path = dir.path().join(created.filename);
    let raw = fs::read_to_string(&path).expect("read md");
    fs::write(&path, raw.replace("ryokan", "bamboo tour")).expect("external edit");
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let EngineEvent::ExternalChangeReloaded { id: reloaded } =
                events.recv().await.expect("event")
                && reloaded == id
            {
                break;
            }
        }
    })
    .await
    .expect("external edit deadline");
    assert_eq!(search("ryokan"), Vec::new());
    let hits = search("bamboo");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].note.id, id);
}

#[test]
fn private_notes_require_unlock_and_relocking_revokes_mcp_access() {
    let (dir, engine) = vault();
    let public = engine
        .create_note(note("Public", "Visible"))
        .expect("public");
    let private = || CreateNoteRequest {
        private: true,
        ..note("Birthday surprise", "Secret plans for Mira.\n")
    };
    assert!(!engine.is_vault_initialized().expect("init check"));
    assert!(matches!(
        engine.create_note(private()),
        Err(DomainError::VaultLocked)
    ));
    engine.setup_vault("4829").expect("setup");
    assert!(engine.is_vault_unlocked());
    let secret = engine.create_note(private()).expect("secret");
    assert!(secret.is_private());
    let raw = fs::read(dir.path().join(&secret.filename)).expect("read ciphertext");
    assert!(!raw.is_empty() && !String::from_utf8_lossy(&raw).contains("Mira"));
    assert!(!engine.is_mcp_private_vault_access_allowed());
    engine.set_mcp_private_vault_access(true).expect("grant");
    assert!(engine.is_mcp_private_vault_access_allowed());
    assert!(engine.lock_vault());
    assert!(!engine.is_vault_unlocked());
    assert!(!engine.is_mcp_private_vault_access_allowed());
    assert!(matches!(
        engine.get_note(secret.id()),
        Err(DomainError::VaultLocked)
    ));

    engine.change_vault_pin("4829", "90210").expect("rotate");
    assert!(matches!(
        engine.unlock_vault("4829"),
        Err(DomainError::InvalidPin)
    ));
    assert_eq!(engine.unlock_vault("90210").expect("unlock"), 1);
    assert!(!engine.is_mcp_private_vault_access_allowed());
    let loaded = engine.get_note(secret.id()).expect("read");
    assert_eq!(loaded.title(), secret.title());
    assert_eq!(loaded.body, secret.body);
    let listed = engine
        .list_notes(&NoteFilter {
            scope: NoteScopeFilter::PublicOnly,
            ..NoteFilter::default()
        })
        .expect("public only");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, public.id());
}

#[test]
fn conflict_listing_and_merge_resolution() {
    let (_dir, engine) = vault();
    let orig = engine
        .create_note(CreateNoteRequest {
            tags: vec!["work".into()],
            ..note("Roadmap", "Release on Thursday.")
        })
        .expect("create orig");
    let mut conflict_fm = Frontmatter::new("Roadmap", vec!["work".to_owned()], chrono::Utc::now());
    conflict_fm.conflict_of = Some(orig.id());
    let mut conflict_note = aeronote_domain::Note {
        frontmatter: conflict_fm,
        body: "Release on Friday after QA.".to_owned(),
        filename: "roadmap (conflict Orion-2026-12-13).md".to_owned(),
        kind: NoteKind::PublicMd,
        content_hash: [0u8; 32],
    };
    let hlc = engine.next_hlc();
    engine
        .storage()
        .save_public(&mut conflict_note, hlc)
        .expect("save conflict copy");

    let conflicts = engine.list_conflicts().expect("list conflicts");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].original_note_id, orig.id());
    assert_eq!(conflicts[0].peer_name.as_deref(), Some("Orion"));

    let merged = engine
        .resolve_conflict(
            conflict_note.id(),
            ConflictResolution::Merged {
                title: None,
                content: "Release on Thursday after QA.".to_owned(),
            },
        )
        .expect("resolve conflict")
        .expect("merged note");
    assert_eq!(merged.id(), orig.id());
    assert_eq!(merged.body, "Release on Thursday after QA.");
    assert_eq!(engine.list_conflicts().expect("conflicts cleared").len(), 0);

    assert!(matches!(
        engine.get_note(conflict_note.id()),
        Err(DomainError::NoteNotFound(_))
    ));
}
