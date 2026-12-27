#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]

//! Real end-to-end multi-engine integration tests verifying pure-LAN QUIC synchronization,
//! conflict-free sequential editing, delete propagation, concurrent typing safety, untitled
//! rename cleanup, and locked Private Vault sync across two genuine on-disk vaults.

use std::fmt::Write as _;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use aeronote_app::{AeroNoteEngine, CreateNoteRequest, EngineOptions, UpdateNoteRequest};
use aeronote_crypto::KdfParams;
use aeronote_domain::{ConflictResolution, DeviceKind, NoteFilter, NoteId};

fn test_options(dir: &Path, kind: DeviceKind) -> EngineOptions {
    EngineOptions {
        vault_path: dir.to_path_buf(),
        device_kind: kind,
        enable_watcher: false,
        enable_auto_lock: false,
        kdf_params: KdfParams {
            argon2_version: 0x13,
            memory_kib: 1_024,
            time_cost: 1,
            parallelism: 1,
        },
    }
}

async fn start_paired_pair() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    AeroNoteEngine,
    AeroNoteEngine,
) {
    let dir_desktop = tempfile::tempdir().expect("desktop tempdir");
    let dir_phone = tempfile::tempdir().expect("phone tempdir");

    let desktop =
        AeroNoteEngine::open_with_options(&test_options(dir_desktop.path(), DeviceKind::Desktop))
            .expect("open desktop");

    let phone =
        AeroNoteEngine::open_with_options(&test_options(dir_phone.path(), DeviceKind::Mobile))
            .expect("open phone");

    desktop
        .start_lan_sync(false)
        .await
        .expect("start desktop sync");
    phone.start_lan_sync(false).await.expect("start phone sync");
    tokio::time::sleep(Duration::from_millis(40)).await;

    let qr = phone.start_qr_pairing().expect("start qr");
    desktop
        .pair_with_qr(&qr.uri, Some(phone.lan_direct_addrs()))
        .await
        .expect("pair desktop -> phone");

    (dir_desktop, dir_phone, desktop, phone)
}

async fn sync_a_to_b(
    a: &AeroNoteEngine,
    b: &AeroNoteEngine,
) -> aeronote_app::sync::SyncRoundSummary {
    a.sync_with_peer(&b.lan_peer_id(), Some(b.lan_direct_addrs()))
        .await
        .expect("sync round")
}

#[tokio::test]
async fn six_numbered_entries_desktop_phone_never_loses_entries() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    // 1. Desktop creates a note and writes the first 2 numbered entries
    let created = desktop
        .create_note(CreateNoteRequest {
            title: String::new(),
            content: "1. Never expose markdown\n2. Support numbered lists properly\n".to_owned(),
            tags: Vec::new(),
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create note");

    // First sync to phone (note still untitled!)
    let r1 = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(r1.conflicts_created, 0);
    assert_eq!(
        phone
            .get_note(created.id())
            .expect("phone has note")
            .body
            .trim(),
        "1. Never expose markdown\n2. Support numbered lists properly"
    );

    // 2. Desktop titles the note, renames from untitled, and adds entries 3..6
    let six_entries = "\
1. Never expose markdown
2. Support numbered lists properly
3. Fix sync data loss bug
4. Abstract morphing split button
5. Remove technical jargon labels
6. Consistent button proportions
";
    desktop
        .update_note(UpdateNoteRequest {
            id: created.id(),
            title: Some("AeroNote Improvements".to_owned()),
            content: Some(six_entries.to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("desktop adds entries 3..6");
    desktop
        .rename_public_if_untitled(created.id())
        .expect("desktop renames untitled");

    // 3. Phone opens the note read-only (even if UI calls update_note with unchanged text!)
    let phone_view = phone.get_note(created.id()).expect("phone reads note");
    phone
        .update_note(UpdateNoteRequest {
            id: phone_view.id(),
            title: Some(phone_view.frontmatter.title.clone()),
            content: Some(phone_view.body.trim_end_matches('\n').to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("phone no-op save");

    // 4. Phone initiates sync with Desktop!
    let r2 = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(
        r2.conflicts_created, 0,
        "must not create conflict on sequential edits"
    );

    let desktop_after = desktop.get_note(created.id()).expect("desktop note");
    let phone_after = phone.get_note(created.id()).expect("phone note");
    assert_eq!(desktop_after.frontmatter.title, "AeroNote Improvements");
    assert_eq!(phone_after.frontmatter.title, "AeroNote Improvements");
    for entry in [
        "1. Never expose markdown",
        "2. Support numbered lists properly",
        "3. Fix sync data loss bug",
        "4. Abstract morphing split button",
        "5. Remove technical jargon labels",
        "6. Consistent button proportions",
    ] {
        assert!(
            desktop_after.body.contains(entry),
            "desktop lost entry: {entry}"
        );
        assert!(
            phone_after.body.contains(entry),
            "phone lost entry: {entry}"
        );
    }
    assert_eq!(
        desktop.list_conflicts().expect("desktop conflicts").len(),
        0
    );
    assert_eq!(phone.list_conflicts().expect("phone conflicts").len(), 0);

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn multi_round_ping_pong_sequential_edits_produce_zero_conflicts() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    let note = desktop
        .create_note(CreateNoteRequest {
            title: "Ping Pong".to_owned(),
            content: "Step 0\n".to_owned(),
            tags: vec!["sync".to_owned()],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create");
    let id = note.id();

    // Round 1: Phone pulls initial note (Desktop is RESPONDER - tests responder base_snapshot backfill!)
    let r1 = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(r1.conflicts_created, 0);

    // Round 2: Phone edits -> Desktop initiates sync (Desktop was responder in R1!)
    phone
        .update_note(UpdateNoteRequest {
            id,
            title: None,
            content: Some("Step 0\nStep 1 from phone\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("phone edit 1");
    let r2 = sync_a_to_b(&desktop, &phone).await;
    assert_eq!(r2.conflicts_created, 0, "R2 must fast-forward cleanly");
    assert!(
        desktop
            .get_note(id)
            .expect("d2")
            .body
            .contains("Step 1 from phone")
    );

    // Round 3: Desktop edits -> Phone initiates sync
    desktop
        .update_note(UpdateNoteRequest {
            id,
            title: None,
            content: Some("Step 0\nStep 1 from phone\nStep 2 from desktop\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("desktop edit 2");
    let r3 = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(r3.conflicts_created, 0, "R3 must fast-forward cleanly");
    assert!(
        phone
            .get_note(id)
            .expect("p3")
            .body
            .contains("Step 2 from desktop")
    );

    // Round 4: Desktop edits again -> Desktop initiates sync
    desktop
        .update_note(UpdateNoteRequest {
            id,
            title: Some("Ping Pong Updated".to_owned()),
            content: Some(
                "Step 0\nStep 1 from phone\nStep 2 from desktop\nStep 3 from desktop\n".to_owned(),
            ),
            tags: Some(vec!["sync".to_owned(), "verified".to_owned()]),
            expected_updated_at: None,
        })
        .expect("desktop edit 3");
    let r4 = sync_a_to_b(&desktop, &phone).await;
    assert_eq!(r4.conflicts_created, 0, "R4 must fast-forward cleanly");

    // Round 5: Phone edits -> Phone initiates sync
    phone
        .update_note(UpdateNoteRequest {
            id,
            title: None,
            content: Some(
                "Step 0\nStep 1 from phone\nStep 2 from desktop\nStep 3 from desktop\nStep 4 from phone\n"
                    .to_owned(),
            ),
            tags: None,
            expected_updated_at: None,
        })
        .expect("phone edit 4");
    let r5 = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(r5.conflicts_created, 0, "R5 must fast-forward cleanly");

    let d_final = desktop.get_note(id).expect("d final");
    let p_final = phone.get_note(id).expect("p final");
    assert_eq!(d_final.frontmatter.title, "Ping Pong Updated");
    assert_eq!(p_final.frontmatter.title, "Ping Pong Updated");
    assert_eq!(d_final.body, p_final.body);
    assert!(d_final.body.contains("Step 4 from phone"));
    assert_eq!(desktop.list_conflicts().expect("d conf").len(), 0);
    assert_eq!(phone.list_conflicts().expect("p conf").len(), 0);

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn simultaneous_bidirectional_sync_converges_without_data_loss() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    let shared = desktop
        .create_note(CreateNoteRequest {
            title: "Shared Plan".to_owned(),
            content: "Top line\nMiddle line\nBottom line\n".to_owned(),
            tags: vec!["plan".to_owned()],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create shared");
    sync_a_to_b(&desktop, &phone).await;

    // Both edit non-overlapping lines + each creates a brand-new note
    desktop
        .update_note(UpdateNoteRequest {
            id: shared.id(),
            title: None,
            content: Some("Top line (desktop)\nMiddle line\nBottom line\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("desktop edit");
    let only_desktop = desktop
        .create_note(CreateNoteRequest {
            title: "Desktop Only".to_owned(),
            content: "Created on desktop\n".to_owned(),
            tags: Vec::new(),
            pinned: false,
            done: false,
            private: false,
        })
        .expect("desktop only");

    phone
        .update_note(UpdateNoteRequest {
            id: shared.id(),
            title: None,
            content: Some("Top line\nMiddle line\nBottom line (phone)\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("phone edit");
    let only_phone = phone
        .create_note(CreateNoteRequest {
            title: "Phone Only".to_owned(),
            content: "Created on phone\n".to_owned(),
            tags: Vec::new(),
            pinned: false,
            done: false,
            private: false,
        })
        .expect("phone only");

    // Fire BOTH directions concurrently!
    let phone_id = phone.lan_peer_id();
    let desktop_id = desktop.lan_peer_id();
    let (res_d, res_p) = tokio::join!(
        desktop.sync_with_peer(&phone_id, Some(phone.lan_direct_addrs())),
        phone.sync_with_peer(&desktop_id, Some(desktop.lan_direct_addrs())),
    );
    assert!(res_d.is_ok(), "desktop concurrent sync failed: {res_d:?}");
    assert!(res_p.is_ok(), "phone concurrent sync failed: {res_p:?}");

    // One calm follow-up sync to converge any mid-flight responder merge
    sync_a_to_b(&desktop, &phone).await;

    let d_shared = desktop.get_note(shared.id()).expect("d shared");
    let p_shared = phone.get_note(shared.id()).expect("p shared");
    assert_eq!(d_shared.body, p_shared.body);
    assert!(
        d_shared.body.contains("Top line (desktop)"),
        "desktop edit vanished: {}",
        d_shared.body
    );
    assert!(
        d_shared.body.contains("Bottom line (phone)"),
        "phone edit vanished: {}",
        d_shared.body
    );
    assert!(desktop.get_note(only_phone.id()).is_ok());
    assert!(phone.get_note(only_desktop.id()).is_ok());

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn clean_delete_and_conflict_resolution_never_resurrect_copies() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    // 1. Clean delete propagation (was previously resurrecting as conflict copy!)
    let ephemeral = desktop
        .create_note(CreateNoteRequest {
            title: "Delete Me".to_owned(),
            content: "Temporary content\n".to_owned(),
            tags: Vec::new(),
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create ephemeral");
    sync_a_to_b(&phone, &desktop).await;
    assert!(phone.get_note(ephemeral.id()).is_ok());

    desktop
        .delete_note(ephemeral.id())
        .expect("delete on desktop");
    let del_round = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(
        del_round.conflicts_created, 0,
        "deleting an unmodified synced note MUST NOT create a conflict copy"
    );
    assert!(desktop.get_note(ephemeral.id()).is_err());
    assert!(phone.get_note(ephemeral.id()).is_err());

    // 2. Genuine overlapping conflict -> resolve KeepLocal -> sync both ways -> ZERO resurrection!
    let conflicting = desktop
        .create_note(CreateNoteRequest {
            title: "Schedule".to_owned(),
            content: "Meeting on Friday\n".to_owned(),
            tags: Vec::new(),
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create conflicting");
    sync_a_to_b(&desktop, &phone).await;

    // Older edit on desktop, newer edit on phone on the exact same line
    desktop
        .update_note(UpdateNoteRequest {
            id: conflicting.id(),
            title: None,
            content: Some("Meeting on Wednesday\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("desktop overlap");
    tokio::time::sleep(Duration::from_millis(5)).await;
    phone
        .update_note(UpdateNoteRequest {
            id: conflicting.id(),
            title: None,
            content: Some("Meeting on Monday (newer)\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("phone overlap");

    let conf_round = sync_a_to_b(&desktop, &phone).await;
    assert_eq!(conf_round.conflicts_created, 1);

    // Higher HLC (phone's newer edit) MUST be primary; desktop's older edit preserved in copy!
    let primary_d = desktop.get_note(conflicting.id()).expect("primary d");
    let primary_p = phone.get_note(conflicting.id()).expect("primary p");
    assert!(
        primary_d.body.contains("Meeting on Monday (newer)"),
        "newer HLC should win primary, got: {}",
        primary_d.body
    );
    assert_eq!(primary_d.body, primary_p.body);

    let conflicts = desktop.list_conflicts().expect("list conflicts");
    assert_eq!(conflicts.len(), 1);
    let copy_id = conflicts[0].conflict_note_id;
    let copy_note = desktop.get_note(copy_id).expect("conflict copy preserved");
    assert!(
        copy_note.body.contains("Meeting on Wednesday"),
        "older edit must be preserved in conflict copy"
    );

    // Resolve with KeepLocal (deletes conflict copy) and sync repeatedly in both directions!
    desktop
        .resolve_conflict(copy_id, ConflictResolution::KeepLocal)
        .expect("resolve keep local");
    let after1 = sync_a_to_b(&phone, &desktop).await;
    let after2 = sync_a_to_b(&desktop, &phone).await;
    assert_eq!(
        after1.conflicts_created, 0,
        "resolved conflict resurrected!"
    );
    assert_eq!(
        after2.conflicts_created, 0,
        "resolved conflict resurrected on round 2!"
    );
    assert_eq!(desktop.list_conflicts().expect("d empty").len(), 0);
    assert_eq!(phone.list_conflicts().expect("p empty").len(), 0);
    assert!(desktop.get_note(copy_id).is_err());
    assert!(phone.get_note(copy_id).is_err());

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn untitled_rename_sync_cleans_stale_file_and_survives_rebuild_index() {
    let (_d_desk, d_phone, desktop, phone) = start_paired_pair().await;

    let note = desktop
        .create_note(CreateNoteRequest {
            title: String::new(),
            content: "Draft line 1\n".to_owned(),
            tags: Vec::new(),
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create untitled");
    let orig_filename = note.filename.clone();
    assert!(orig_filename.starts_with("untitled"));

    sync_a_to_b(&phone, &desktop).await;
    assert!(d_phone.path().join(&orig_filename).exists());

    // Title + rename + edit on desktop
    desktop
        .update_note(UpdateNoteRequest {
            id: note.id(),
            title: Some("Grocery List".to_owned()),
            content: Some("1. Milk\n2. Eggs\n3. Bread\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("update grocery");
    desktop
        .rename_public_if_untitled(note.id())
        .expect("rename");

    sync_a_to_b(&phone, &desktop).await;

    // Stale untitled file MUST be gone on phone, and rebuild_index must preserve the renamed note!
    assert!(
        !d_phone.path().join(&orig_filename).exists(),
        "stale {orig_filename} was left behind on peer disk!"
    );
    assert!(d_phone.path().join("grocery-list.md").exists());

    phone.rebuild_index().expect("rebuild index on phone");
    let reloaded = phone.get_note(note.id()).expect("reloaded grocery");
    assert_eq!(reloaded.filename, "grocery-list.md");
    assert!(reloaded.body.contains("3. Bread"));

    // Only one .md file on phone root
    let md_count = fs::read_dir(d_phone.path())
        .expect("read_dir")
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .count();
    assert_eq!(md_count, 1);

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn locked_private_vault_sync_pin_verify_and_pin_rotation() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    desktop.setup_vault("1234").expect("setup vault");
    assert!(!desktop.verify_vault_pin("0000").expect("wrong pin check"));
    assert!(desktop.verify_vault_pin("1234").expect("right pin check"));

    let secret = desktop
        .create_note(CreateNoteRequest {
            title: "Recovery Codes".to_owned(),
            content: "ALPHA-BETA-GAMMA\n".to_owned(),
            tags: vec!["security".to_owned()],
            pinned: false,
            done: false,
            private: true,
        })
        .expect("create private");
    let secret_id: NoteId = secret.id();

    // Lock desktop BEFORE syncing (sync must work while locked on BOTH devices!)
    assert!(desktop.lock_vault());
    let r1 = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(r1.conflicts_created, 0);

    // Phone unlocks with original PIN and decrypts the private note
    let count = phone.unlock_vault("1234").expect("phone unlock");
    assert_eq!(count, 1);
    let on_phone = phone.get_note(secret_id).expect("phone private note");
    assert!(on_phone.body.contains("ALPHA-BETA-GAMMA"));
    assert!(phone.lock_vault());

    // Desktop rotates PIN to 5678 and syncs to Phone
    desktop
        .change_vault_pin("1234", "5678")
        .expect("rotate pin");
    let r2 = sync_a_to_b(&desktop, &phone).await;
    assert_eq!(r2.conflicts_created, 0, "vault.key must never conflict");

    assert!(
        !phone
            .verify_vault_pin("1234")
            .expect("old pin invalid on phone")
    );
    assert!(
        phone
            .verify_vault_pin("5678")
            .expect("new pin valid on phone")
    );
    phone.unlock_vault("5678").expect("unlock with new pin");
    assert_eq!(
        phone
            .list_notes(&NoteFilter {
                scope: aeronote_domain::NoteScopeFilter::PrivateOnly,
                ..NoteFilter::default()
            })
            .expect("list private")
            .len(),
        1
    );

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn noop_update_note_does_not_bump_updated_at_or_hlc() {
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = AeroNoteEngine::open_with_options(&test_options(dir.path(), DeviceKind::Desktop))
        .expect("open");

    let created = engine
        .create_note(CreateNoteRequest {
            title: "Stable Note".to_owned(),
            content: "Line A\nLine B\n".to_owned(),
            tags: vec!["work".to_owned()],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create");
    let entries_before = engine.list_sync_entries().expect("entries before");
    let hlc_before = entries_before
        .iter()
        .find(|e| e.id == created.id())
        .expect("entry")
        .hlc;

    // Save identical content (without trailing newline!) -> MUST be a strict no-op!
    let updated = engine
        .update_note(UpdateNoteRequest {
            id: created.id(),
            title: Some("Stable Note".to_owned()),
            content: Some("Line A\nLine B".to_owned()),
            tags: Some(vec!["work".to_owned()]),
            expected_updated_at: None,
        })
        .expect("noop update");
    assert_eq!(
        updated.frontmatter.updated_at,
        created.frontmatter.updated_at
    );
    let entries_after = engine.list_sync_entries().expect("entries after");
    let hlc_after = entries_after
        .iter()
        .find(|e| e.id == created.id())
        .expect("entry after")
        .hlc;
    assert_eq!(
        hlc_before, hlc_after,
        "no-op update_note must NOT advance HLC"
    );

    engine.shutdown();
}

#[tokio::test]
async fn rapid_mid_sync_typing_on_responder_never_loses_entries() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    let note = desktop
        .create_note(CreateNoteRequest {
            title: "Live Draft".to_owned(),
            content: "1. First\n2. Second\n".to_owned(),
            tags: Vec::new(),
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create");
    let note_id = note.id();
    sync_a_to_b(&phone, &desktop).await;

    // Phone makes a small offline edit to line 1 while Desktop keeps typing entries 3..12
    // concurrently WITH Phone initiating multiple sync rounds!
    phone
        .update_note(UpdateNoteRequest {
            id: note_id,
            title: None,
            content: Some("1. First (checked on phone)\n2. Second\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("phone edit");

    let desktop_writer = desktop.clone();
    let writer_task = tokio::spawn(async move {
        let mut body = "1. First\n2. Second\n".to_owned();
        for idx in 3..=12 {
            let _ = writeln!(body, "{idx}. Entry number {idx}");
            desktop_writer
                .update_note(UpdateNoteRequest {
                    id: note_id,
                    title: None,
                    content: Some(body.clone()),
                    tags: None,
                    expected_updated_at: None,
                })
                .expect("desktop incremental edit");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });

    let phone_syncer = phone.clone();
    let desktop_id = desktop.lan_peer_id();
    let desktop_addrs = desktop.lan_direct_addrs();
    let sync_task = tokio::spawn(async move {
        for _ in 0..4 {
            let _ = phone_syncer
                .sync_with_peer(&desktop_id, Some(desktop_addrs.clone()))
                .await;
            tokio::time::sleep(Duration::from_millis(12)).await;
        }
    });

    writer_task.await.expect("writer task");
    sync_task.await.expect("sync task");

    // Final convergence sync
    sync_a_to_b(&desktop, &phone).await;
    sync_a_to_b(&phone, &desktop).await;

    // Gather ALL live notes on desktop & phone (primary + any hidden conflict copy if overlap occurred):
    // EVERY single entry 3..12 MUST exist on BOTH devices (zero silent data loss)!
    let gather_all = |eng: &AeroNoteEngine| -> String {
        let mut bodies: Vec<String> = eng
            .list_notes(&NoteFilter::default())
            .expect("list")
            .into_iter()
            .filter_map(|s| eng.get_note(s.id).ok().map(|n| n.body))
            .collect();
        for c in eng.list_conflicts().expect("conflicts") {
            if let Ok(n) = eng.get_note(c.conflict_note_id) {
                bodies.push(n.body);
            }
        }
        bodies.join("\n---\n")
    };
    let d_all = gather_all(&desktop);
    let p_all = gather_all(&phone);

    for idx in 3..=12 {
        let needle = format!("{idx}. Entry number {idx}");
        assert!(
            d_all.contains(&needle),
            "desktop lost '{needle}' during concurrent sync! corpus:\n{d_all}"
        );
        assert!(
            p_all.contains(&needle),
            "phone lost '{needle}' during concurrent sync! corpus:\n{p_all}"
        );
    }

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn external_file_delete_and_rebuild_index_propagates_tombstone_to_peer() {
    let (d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    let note = desktop
        .create_note(CreateNoteRequest {
            title: "External Delete Me".to_owned(),
            content: "to be deleted from disk directly\n".to_owned(),
            tags: Vec::new(),
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create");
    sync_a_to_b(&desktop, &phone).await;
    assert_eq!(
        phone
            .list_notes(&NoteFilter::default())
            .expect("p list")
            .len(),
        1
    );

    // Delete file directly on disk (bypassing delete_note) and run rebuild_index.
    let file_path = d_desk.path().join(&note.filename);
    std::fs::remove_file(&file_path).expect("remove file externally");
    desktop.rebuild_index().expect("rebuild index");

    // Next sync MUST cleanly delete the note on phone too (no ghost NoOp!).
    let report = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(report.conflicts_created, 0);
    assert!(
        phone
            .list_notes(&NoteFilter::default())
            .expect("p after")
            .is_empty(),
        "external file removal + rebuild_index must propagate tombstone to phone"
    );
    assert!(
        desktop
            .list_notes(&NoteFilter::default())
            .expect("d after")
            .is_empty(),
        "deleted file must not resurrect on desktop"
    );

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

fn sample(private: bool, text: &str) -> CreateNoteRequest {
    CreateNoteRequest {
        title: "Test".into(),
        content: text.into(),
        tags: vec!["demo".into()],
        pinned: true,
        done: false,
        private,
    }
}

fn route(from: &AeroNoteEngine, to: &AeroNoteEngine) {
    let addr = to
        .lan_direct_addrs()
        .into_iter()
        .find(SocketAddr::is_ipv4)
        .expect("IPv4 endpoint");
    from.set_remote_address(&to.lan_peer_id(), &addr.to_string())
        .expect("route");
}

async fn eventually(engine: &AeroNoteEngine, condition: impl Fn() -> bool) {
    let mut events = engine.subscribe();
    tokio::time::timeout(Duration::from_secs(2), async {
        while !condition() {
            events.recv().await.expect("engine event");
        }
    })
    .await
    .expect("automatic delivery deadline");
}

#[tokio::test]
async fn automatic_two_way_sync_offline_restart_and_agent_writes() {
    let (_desk_dir, phone_dir, desk, phone) = start_paired_pair().await;
    // Real pinned peers, actual disk and QUIC. The network switch is explicit address
    // availability so the test is independent of multicast support on a CI runner.
    route(&desk, &phone);
    route(&phone, &desk);
    desk.start_auto_sync();
    phone.start_auto_sync();
    eventually(&desk, || {
        desk.paired_peers().expect("peers")[0]
            .last_synced_at
            .is_some()
    })
    .await;
    let id = phone
        .create_note(sample(false, "phone"))
        .expect("create")
        .id();
    eventually(&desk, || desk.get_note(id).is_ok()).await;
    desk.for_agent()
        .update_note(UpdateNoteRequest {
            id,
            title: None,
            content: Some("agent".into()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("update");
    eventually(&phone, || {
        phone
            .get_note(id)
            .is_ok_and(|n| n.body.trim() == "agent" && n.to_summary().agent_written)
    })
    .await;
    desk.set_remote_address(&phone.lan_peer_id(), "")
        .expect("remove route");
    phone.stop_lan_sync().await;
    phone.shutdown();
    drop(phone);
    let queued = desk
        .create_note(sample(false, "offline"))
        .expect("create")
        .id();
    let phone =
        AeroNoteEngine::open_with_options(&test_options(phone_dir.path(), DeviceKind::Mobile))
            .expect("reopen");
    phone.start_lan_sync(false).await.expect("start");
    phone.start_auto_sync();
    eventually(&phone, || phone.get_note(queued).is_ok()).await;
    phone.delete_note(queued).expect("delete");
    eventually(&desk, || desk.get_note(queued).is_err()).await;
    assert_eq!(desk.list_trash().expect("trash").len(), 1);
    phone.stop_lan_sync().await;
    desk.stop_lan_sync().await;
}

#[test]
fn trash_keeps_private_notes_locked_and_restores_without_overwriting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = AeroNoteEngine::open_with_options(&test_options(dir.path(), DeviceKind::Desktop))
        .expect("open");
    engine.setup_vault("1234").expect("setup");
    let mut keys = vec![];
    for private in [false, true] {
        let note = engine
            .create_note(sample(private, "recover me"))
            .expect("note");
        engine.delete_note(note.id()).expect("delete");
        let entry = engine
            .list_trash()
            .expect("trash")
            .into_iter()
            .find(|t| t.private == private)
            .expect("entry");
        assert_eq!(entry.title, "Test");
        keys.push(entry.key);
    }
    assert!(engine.lock_vault());
    assert_eq!(engine.list_trash().expect("visible").len(), 1);
    assert!(engine.restore_trash(&keys[1]).is_err());
    assert!(engine.purge_trash(&keys[1]).is_err());
    assert!(engine.purge_trash("../Test.md").is_err());
    engine.unlock_vault("1234").expect("unlock");
    let new = engine.create_note(sample(false, "other")).expect("new");
    for (i, key) in keys.iter().enumerate() {
        let id = engine.restore_trash(key).expect("restore");
        let restored = engine.get_note(id).expect("restored");
        assert_eq!(restored.is_private(), i == 1);
        assert_eq!(restored.body.trim(), "recover me");
        assert!(restored.frontmatter.pinned);
    }
    assert_eq!(engine.get_note(new.id()).expect("new").body.trim(), "other");
    let old = dir.path().join(".aeronote/trash/20000101T010000Z-old.md");
    fs::write(&old, "legacy note").expect("old");
    engine.update_settings(|s| s.trash_days = 0).expect("never");
    engine.clean_trash().expect("clean");
    assert!(old.exists());
    engine
        .update_settings(|s| s.trash_days = 30)
        .expect("30 days");
    engine.clean_trash().expect("clean");
    assert!(!old.exists());
}

#[tokio::test]
async fn idle_phone_receives_external_desktop_file_after_missing_discovery() {
    // Drop guard also shuts down the blocking filesystem watcher on a failed assertion.
    struct Watched(AeroNoteEngine);
    impl Drop for Watched {
        fn drop(&mut self) {
            self.0.shutdown();
        }
    }
    let (desk_dir, _phone_dir, desk, phone) = start_paired_pair().await;
    desk.stop_lan_sync().await;
    desk.shutdown();
    drop(desk);
    let mut options = test_options(desk_dir.path(), DeviceKind::Desktop);
    options.enable_watcher = true;
    let watched = Watched(AeroNoteEngine::open_with_options(&options).expect("desktop"));
    let desk = &watched.0;
    desk.start_listener(false, true).await.expect("listen");
    let path = desk_dir.path().join("external.md");
    fs::write(&path, "# External\nfirst version\n").expect("external editor");
    eventually(desk, || desk.get_note_by_key("external.md", false).is_ok()).await;
    let note = desk.get_note_by_key("external.md", false).expect("indexed");
    // All deadlines pass while discovery reports no route. Only the desktop runs
    // a scheduler. The phone cannot accidentally make this test pass by polling.
    tokio::time::sleep(Duration::from_millis(750)).await;
    assert!(phone.get_note(note.id()).is_err());
    route(desk, &phone);
    eventually(&phone, || phone.get_note(note.id()).is_ok()).await;
    let raw = fs::read_to_string(&path).expect("read");
    fs::write(&path, raw.replace("first version", "second version")).expect("save");
    eventually(&phone, || {
        phone
            .get_note(note.id())
            .is_ok_and(|n| n.body.contains("second version"))
    })
    .await;
    desk.stop_lan_sync().await;
    phone.stop_lan_sync().await;
}

#[tokio::test]
async fn continuous_single_device_typing_during_live_sync_never_creates_conflicts() {
    let (_d_desk, _d_phone, desk, phone) = start_paired_pair().await;
    route(&desk, &phone);
    route(&phone, &desk);

    let note = phone
        .create_note(CreateNoteRequest {
            title: "Personal website".to_owned(),
            content: "1. item one\n2. item two\n".to_owned(),
            tags: Vec::new(),
            pinned: true,
            done: false,
            private: false,
        })
        .expect("create");
    let id = note.id();
    sync_a_to_b(&phone, &desk).await;

    // Simulate rapid single-device typing overlapping concurrent pushes AND pulls
    // (the exact condition that previously dropped base_snapshot and forked conflicts).
    let phone_for_typing = phone.clone();
    let typing = tokio::spawn(async move {
        let mut body = "1. item one\n2. item two\n3. ".to_owned();
        for ch in "Typing smoothly across multiple sync rounds!".chars() {
            body.push(ch);
            phone_for_typing
                .update_note(UpdateNoteRequest {
                    id,
                    title: None,
                    content: Some(body.clone()),
                    tags: None,
                    expected_updated_at: None,
                })
                .expect("typing edit");
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
        // Also test quick undo/revert back to a shorter line right after typing.
        body.truncate(body.len() - 10);
        phone_for_typing
            .update_note(UpdateNoteRequest {
                id,
                title: None,
                content: Some(body.clone()),
                tags: None,
                expected_updated_at: None,
            })
            .expect("revert edit");
        body
    });

    // Interleave both pull (desk -> phone) and push (phone -> desk) rounds mid-typing.
    for round in 0..8 {
        tokio::time::sleep(Duration::from_millis(35)).await;
        let res = if round % 2 == 0 {
            sync_a_to_b(&desk, &phone).await
        } else {
            sync_a_to_b(&phone, &desk).await
        };
        assert_eq!(
            res.conflicts_created, 0,
            "single-device typing must never create conflicts (round {round})"
        );
    }

    let expected_body = typing.await.expect("typing task");
    let final_round = sync_a_to_b(&desk, &phone).await;
    assert_eq!(final_round.conflicts_created, 0);

    assert_eq!(desk.get_note(id).expect("desk").body.trim(), expected_body);
    assert_eq!(
        phone.get_note(id).expect("phone").body.trim(),
        expected_body
    );
    assert_eq!(desk.list_conflicts().expect("desk conflicts"), Vec::new());
    assert_eq!(phone.list_conflicts().expect("phone conflicts"), Vec::new());
    assert_eq!(
        desk.list_notes(&NoteFilter::default())
            .expect("desk list")
            .len(),
        1
    );
    assert_eq!(
        phone
            .list_notes(&NoteFilter::default())
            .expect("phone list")
            .len(),
        1
    );

    desk.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn incoming_sync_does_not_echo_redundant_sync_back_to_sender() {
    let (_d_desk, _d_phone, desk, phone) = start_paired_pair().await;
    route(&desk, &phone);
    desk.start_auto_sync();

    // Wait for desktop's initial connect-time sync to settle.
    eventually(&desk, || {
        desk.paired_peers().expect("peers")[0]
            .last_synced_at
            .is_some()
    })
    .await;

    // Phone edits and pushes directly to desktop (phone auto-sync is off).
    let note = phone
        .create_note(sample(false, "no echo"))
        .expect("create on phone");
    sync_a_to_b(&phone, &desk).await;
    assert!(desk.get_note(note.id()).is_ok());

    let synced_after_push = phone.paired_peers().expect("phone peers")[0].last_synced_at;
    // Wait longer than DEBOUNCE (450ms) + clock tick (200ms); desktop must NOT bounce back.
    tokio::time::sleep(Duration::from_millis(900)).await;
    let synced_later = phone.paired_peers().expect("phone peers")[0].last_synced_at;
    assert_eq!(
        synced_later, synced_after_push,
        "desktop must not schedule an echo sync back to the peer that just pushed"
    );

    desk.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn archive_folder_migration_trash_restore_and_filename_sync() {
    let dir = tempfile::tempdir().expect("tempdir");
    let opts = test_options(dir.path(), DeviceKind::Desktop);
    let engine = AeroNoteEngine::open_with_options(&opts).expect("open");

    // 1. Live draft materialization starts as `untitled.md` (never freezes `l.md` / `l-3.md`)
    let draft = engine
        .create_draft_note(CreateNoteRequest {
            title: "L".to_owned(),
            content: String::new(),
            tags: vec![],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create draft");
    assert_eq!(draft.filename, "untitled.md");
    assert!(dir.path().join("untitled.md").exists());

    // Updating title and committing syncs filename cleanly to full slug
    engine
        .update_note(UpdateNoteRequest {
            id: draft.id(),
            title: Some("AeroNote 0.2.5 or 0.3".to_owned()),
            content: Some("Release planning".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("update title");
    let renamed = engine
        .sync_public_filename(draft.id())
        .expect("sync filename")
        .expect("renamed");
    assert_eq!(renamed.filename, "aeronote-0-2-5-or-0-3.md");
    assert!(!dir.path().join("untitled.md").exists());
    assert!(dir.path().join("aeronote-0-2-5-or-0-3.md").exists());

    // 2. Archiving moves note into lowercase `archive/<slug>.md`; unarchiving moves it back
    let archived = engine.toggle_done(draft.id()).expect("archive");
    assert!(archived.frontmatter.done);
    assert_eq!(archived.filename, "archive/aeronote-0-2-5-or-0-3.md");
    assert!(!dir.path().join("aeronote-0-2-5-or-0-3.md").exists());
    assert!(dir.path().join("archive/aeronote-0-2-5-or-0-3.md").exists());

    // Deleting an archived note creates a valid trash entry without path separators and restores to `archive/`
    engine.delete_note(draft.id()).expect("delete archived");
    let trash = engine.list_trash().expect("list trash");
    assert_eq!(trash.len(), 1);
    assert!(!trash[0].key.contains('/'));
    let restored_id = engine.restore_trash(&trash[0].key).expect("restore");
    let restored = engine.get_note(restored_id).expect("get restored");
    assert!(restored.frontmatter.done);
    assert!(restored.filename.starts_with("archive/"));

    // 3. Startup / rebuild_index migrates legacy root `done: true` notes into `archive/`
    //    AND auto-renames broken mismatched filenames like `l-3.md`.
    let legacy_done = "---\nid: 01950000-0000-7000-8000-000000000010\ntitle: Legacy Done\ndone: true\npinned: false\ntags: []\ncreated_at: 2026-01-01T00:00:00Z\nupdated_at: 2026-01-01T00:00:00Z\n---\nOld archived note.\n";
    let broken_slug = "---\nid: 01950000-0000-7000-8000-000000000011\ntitle: Full Real Title\ndone: false\npinned: false\ntags: []\ncreated_at: 2026-01-01T00:00:00Z\nupdated_at: 2026-01-01T00:00:00Z\n---\nBody.\n";
    std::fs::write(dir.path().join("legacy-done.md"), legacy_done).expect("write legacy");
    std::fs::write(dir.path().join("l-3.md"), broken_slug).expect("write l-3");

    engine.rebuild_index().expect("rebuild");
    assert!(!dir.path().join("legacy-done.md").exists());
    assert!(dir.path().join("archive/legacy-done.md").exists());
    assert!(!dir.path().join("l-3.md").exists());
    assert!(dir.path().join("full-real-title.md").exists());

    // 4. External file manager move OUT of `archive/` sets `done = false`
    std::fs::rename(
        dir.path().join("archive/legacy-done.md"),
        dir.path().join("legacy-done.md"),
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
    assert_eq!(unarchived.filename, "legacy-done.md");

    // 5. Duplicate-title collision suffix (`dup-2.md`) stays stable across rebuilds
    let d1 = engine
        .create_note(CreateNoteRequest {
            title: "Dup".to_owned(),
            content: "one".to_owned(),
            tags: vec![],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("d1");
    let d2 = engine
        .create_note(CreateNoteRequest {
            title: "Dup".to_owned(),
            content: "two".to_owned(),
            tags: vec![],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("d2");
    assert_eq!(d1.filename, "dup.md");
    assert_eq!(d2.filename, "dup-2.md");
    engine.rebuild_index().expect("rebuild collision check");
    assert_eq!(
        engine.get_note(d2.id()).expect("reload d2").filename,
        "dup-2.md"
    );

    engine.shutdown();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn public_and_private_image_attachments_sync_encrypted_and_gc_safely() {
    let (_d_desk, _d_phone, desk, phone) = start_paired_pair().await;

    // Minimal valid 1x1 PNG header bytes (magic bytes + IHDR-like payload)
    let sample_png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00,
    ];
    let sample_jpg: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];

    // 1. Public image deduplicates by hash and syncs to phone
    let pub_rel = desk
        .import_attachment_bytes(&sample_png, false)
        .expect("import public png");
    let pub_rel_dup = desk
        .import_attachment_bytes(&sample_png, false)
        .expect("dedup public png");
    assert_eq!(pub_rel, pub_rel_dup);
    assert!(pub_rel.starts_with("attachments/"));
    assert!(
        std::path::Path::new(&pub_rel)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    );

    let pub_note = desk
        .create_note(CreateNoteRequest {
            title: "Photo Note".to_owned(),
            content: format!("Check this out:\n![shot]({pub_rel})\n"),
            tags: vec![],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create public note");

    // 2. Private image encrypts with Vault DEK and syncs opaquely while phone's vault is LOCKED
    desk.setup_vault("4321").expect("setup vault on desk");
    let priv_rel = desk
        .import_attachment_bytes(&sample_jpg, true)
        .expect("import private jpg");
    assert!(priv_rel.starts_with("private/attachments/"));
    assert!(
        std::path::Path::new(&priv_rel)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("enc"))
    );

    // Ciphertext on disk must NOT contain raw JPEG magic bytes
    let on_disk_enc = std::fs::read(desk.vault_path().join(&priv_rel)).expect("read enc");
    assert_eq!(&on_disk_enc[0..5], b"ANATT");
    assert!(!on_disk_enc.windows(4).any(|w| w == &sample_jpg[0..4]));

    let priv_note = desk
        .create_note(CreateNoteRequest {
            title: "Secret Photo".to_owned(),
            content: format!("![secret]({priv_rel})\n"),
            tags: vec![],
            pinned: false,
            done: false,
            private: true,
        })
        .expect("create private note");

    // Sync to phone while phone's vault is completely locked!
    sync_a_to_b(&desk, &phone).await;

    // Phone reads public attachment directly
    let phone_pub = phone
        .read_attachment(&pub_rel)
        .expect("read public on phone");
    assert_eq!(phone_pub.bytes, sample_png);
    assert_eq!(phone_pub.extension, "png");

    // Phone refuses private attachment while locked
    assert!(matches!(
        phone.read_attachment(&priv_rel),
        Err(aeronote_domain::DomainError::VaultLocked)
    ));

    // Unlock phone vault with the synced vault.key -> private note & image decrypt seamlessly!
    phone.unlock_vault("4321").expect("unlock phone vault");
    assert_eq!(
        phone.get_note(priv_note.id()).expect("priv note").title(),
        "Secret Photo"
    );
    let phone_priv = phone
        .read_attachment(&priv_rel)
        .expect("decrypt private image on phone");
    assert_eq!(phone_priv.bytes, sample_jpg);
    assert_eq!(phone_priv.extension, "jpg");

    // 3. Retention GC keeps referenced attachments and deletes only expired orphans
    let orphan_pub = desk
        .import_attachment_bytes(&sample_jpg, false)
        .expect("orphan pub");
    let orphan_priv = desk
        .import_attachment_bytes(&sample_png, true)
        .expect("orphan priv");

    // Lock desk first: GC must NOT touch private attachments while locked!
    assert!(desk.lock_vault());
    let future_cutoff = chrono::Utc::now() + chrono::TimeDelta::days(1);
    let swept_locked = desk
        .clean_orphan_attachments(future_cutoff)
        .expect("gc while locked");
    assert_eq!(swept_locked, 1, "only orphan public attachment swept");
    assert!(!desk.vault_path().join(&orphan_pub).exists());
    assert!(
        desk.vault_path().join(&pub_rel).exists(),
        "referenced public kept"
    );
    assert!(
        desk.vault_path().join(&orphan_priv).exists(),
        "private orphan must not be swept while locked"
    );

    // Unlock desk: GC sweeps expired unreferenced private attachment while keeping referenced one
    desk.unlock_vault("4321").expect("re-unlock desk");
    let swept_unlocked = desk
        .clean_orphan_attachments(future_cutoff)
        .expect("gc while unlocked");
    assert_eq!(swept_unlocked, 1, "only orphan private attachment swept");
    assert!(!desk.vault_path().join(&orphan_priv).exists());
    assert!(
        desk.vault_path().join(&priv_rel).exists(),
        "referenced private kept"
    );
    assert!(desk.get_note(pub_note.id()).is_ok());

    desk.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn attach_remove_image_and_sync_large_payload_converges_cleanly() {
    let (_d_desk, _d_phone, desk, phone) = start_paired_pair().await;

    // Build a realistic ~1 MiB valid PNG payload (header + incompressible chunk bytes)
    let mut big_png = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x08, 0x02, 0x00, 0x00, 0x00,
    ];
    big_png.resize(1_048_576, 0x5A);

    let img_rel = desk
        .import_attachment_bytes(&big_png, false)
        .expect("import 1 MiB png");
    let note = desk
        .create_note(CreateNoteRequest {
            title: "Tux Test".to_owned(),
            content: format!("Before image\n\n![tux]({img_rel})\n"),
            tags: vec!["media".to_owned()],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create note with image");

    // 1. Sync desktop -> phone with the 1 MiB attachment referenced
    let r1 = sync_a_to_b(&desk, &phone).await;
    assert_eq!(r1.conflicts_created, 0);
    assert_eq!(
        phone
            .read_attachment(&img_rel)
            .expect("phone reads 1 MiB png")
            .bytes
            .len(),
        big_png.len()
    );

    // 2. Remove the image reference from the note on desktop and sync both directions
    desk.update_note(UpdateNoteRequest {
        id: note.id(),
        title: None,
        content: Some("After removing image\n".to_owned()),
        tags: None,
        expected_updated_at: None,
    })
    .expect("remove image markdown");
    let r2 = sync_a_to_b(&desk, &phone).await;
    assert_eq!(r2.conflicts_created, 0);
    assert_eq!(
        phone.get_note(note.id()).expect("phone note").body.trim(),
        "After removing image"
    );

    // 3. Simulate the user deleting the unreferenced attachment file on disk before rebuild,
    //    then syncing again - sync must still succeed cleanly without missing-bytes errors.
    std::fs::remove_file(desk.vault_path().join(&img_rel)).expect("delete attachment file");
    let r3 = sync_a_to_b(&desk, &phone).await;
    assert_eq!(r3.conflicts_created, 0);
    let r4 = sync_a_to_b(&phone, &desk).await;
    assert_eq!(r4.conflicts_created, 0);

    desk.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn orphan_attachments_track_unreferenced_time_and_clean_on_vault_unlock() {
    let dir = tempfile::tempdir().expect("tempdir");
    let opts = test_options(dir.path(), DeviceKind::Desktop);
    let engine = AeroNoteEngine::open_with_options(&opts).expect("open");

    let png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00,
    ];
    let jpg: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];

    // 1. Unlinking an attachment stamps `orphaned_since = now` and keeps it for the full
    //    retention period (does NOT delete immediately even with normal 30-day cutoff).
    let pub_rel = engine
        .import_attachment_bytes(&png, false)
        .expect("import pub");
    let note = engine
        .create_note(CreateNoteRequest {
            title: "Media Note".to_owned(),
            content: format!("![pic]({pub_rel})\n"),
            tags: vec![],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create note");

    engine
        .update_note(UpdateNoteRequest {
            id: note.id(),
            title: None,
            content: Some("Image removed\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("unlink image");

    let normal_cutoff = chrono::Utc::now() - chrono::TimeDelta::days(30);
    assert_eq!(
        engine
            .clean_orphan_attachments(normal_cutoff)
            .expect("first sweep stamps orphan"),
        0
    );
    assert!(
        dir.path().join(&pub_rel).exists(),
        "newly unlinked attachment must survive full retention window"
    );
    assert!(
        engine
            .storage()
            .list_attachment_orphans()
            .expect("orphans")
            .contains_key(&pub_rel)
    );

    // Re-referencing (undo / restore) clears `orphaned_since` cleanly.
    engine
        .update_note(UpdateNoteRequest {
            id: note.id(),
            title: None,
            content: Some(format!("Restored ![pic]({pub_rel})\n")),
            tags: None,
            expected_updated_at: None,
        })
        .expect("relink image");
    assert_eq!(
        engine
            .clean_orphan_attachments(chrono::Utc::now() + chrono::TimeDelta::days(1))
            .expect("referenced image must not be swept"),
        0
    );
    assert!(
        !engine
            .storage()
            .list_attachment_orphans()
            .expect("orphans cleared")
            .contains_key(&pub_rel)
    );

    // 2. Private attachment unlinked while unlocked gets stamped on `lock_vault()`,
    //    stays untouched while locked, and auto-deletes on `unlock_vault()` once expired.
    engine.setup_vault("4321").expect("setup vault");
    let priv_rel = engine
        .import_attachment_bytes(&jpg, true)
        .expect("import priv");
    let pnote = engine
        .create_note(CreateNoteRequest {
            title: "Private Media".to_owned(),
            content: format!("![secret]({priv_rel})\n"),
            tags: vec![],
            pinned: false,
            done: false,
            private: true,
        })
        .expect("create private note");
    engine
        .update_note(UpdateNoteRequest {
            id: pnote.id(),
            title: None,
            content: Some("Removed private image\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("unlink private image");

    // Locking runs cleanup while still unlocked, stamping `orphaned_since` immediately.
    assert!(engine.lock_vault());
    assert!(
        dir.path().join(&priv_rel).exists(),
        "freshly orphaned private image kept"
    );
    assert!(
        engine
            .storage()
            .list_attachment_orphans()
            .expect("orphans")
            .contains_key(&priv_rel)
    );

    // Backdate `orphaned_since` to 45 days ago to simulate passage of time while locked.
    engine
        .storage()
        .clear_attachment_orphan(&priv_rel)
        .expect("clear");
    engine
        .storage()
        .mark_attachment_orphaned(&priv_rel, chrono::Utc::now() - chrono::TimeDelta::days(45))
        .expect("backdate");

    // Cleaning while locked must NOT touch private attachments.
    engine.clean_trash().expect("clean while locked");
    assert!(
        dir.path().join(&priv_rel).exists(),
        "locked clean_trash must never touch private attachments"
    );

    // Unlocking Private automatically runs `clean_trash()` and sweeps the expired private orphan!
    engine.unlock_vault("4321").expect("unlock triggers clean");
    assert!(
        !dir.path().join(&priv_rel).exists(),
        "expired orphaned private attachment must be swept automatically on unlock"
    );

    engine.shutdown();
}

#[tokio::test]
async fn conflicting_title_renames_split_into_separate_independent_notes() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    let orig = desktop
        .create_note(CreateNoteRequest {
            title: "Original Plan".to_owned(),
            content: "Shared body line.\n".to_owned(),
            tags: vec!["work".to_owned()],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create orig");
    sync_a_to_b(&desktop, &phone).await;

    // Both devices rename the note to different titles while offline
    desktop
        .update_note(UpdateNoteRequest {
            id: orig.id(),
            title: Some("Desktop Plan".to_owned()),
            content: Some("Desktop body edit.\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("desktop rename");
    tokio::time::sleep(Duration::from_millis(5)).await;
    phone
        .update_note(UpdateNoteRequest {
            id: orig.id(),
            title: Some("Phone Plan".to_owned()),
            content: Some("Phone body edit.\n".to_owned()),
            tags: None,
            expected_updated_at: None,
        })
        .expect("phone rename");

    let report = sync_a_to_b(&desktop, &phone).await;
    assert_eq!(
        report.conflicts_created, 0,
        "conflicting title renames split cleanly into separate notes without a conflict dot"
    );
    assert_eq!(desktop.list_conflicts().expect("d conflicts"), Vec::new());
    assert_eq!(phone.list_conflicts().expect("p conflicts"), Vec::new());

    let d_notes = desktop.list_notes(&NoteFilter::default()).expect("d list");
    let p_notes = phone.list_notes(&NoteFilter::default()).expect("p list");
    assert_eq!(d_notes.len(), 2);
    assert_eq!(p_notes.len(), 2);
    let mut d_titles: Vec<String> = d_notes.iter().map(|n| n.title.clone()).collect();
    d_titles.sort();
    assert_eq!(d_titles, vec!["Desktop Plan", "Phone Plan"]);
    assert!(
        d_notes
            .iter()
            .all(|n| !n.has_conflict && n.conflict_of.is_none())
    );

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn conflict_copies_fold_under_parent_resolve_inline_and_union_tags() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    let orig = desktop
        .create_note(CreateNoteRequest {
            title: "Groceries".to_owned(),
            content: "Intro\n- Milk\nFooter\n".to_owned(),
            tags: vec!["home".to_owned()],
            pinned: false,
            done: false,
            private: false,
        })
        .expect("create orig");
    sync_a_to_b(&desktop, &phone).await;

    desktop
        .update_note(UpdateNoteRequest {
            id: orig.id(),
            title: None,
            content: Some("Intro\n- Oat milk\nFooter\n".to_owned()),
            tags: Some(vec!["home".to_owned(), "desktop-tag".to_owned()]),
            expected_updated_at: None,
        })
        .expect("desktop edit");
    tokio::time::sleep(Duration::from_millis(5)).await;
    phone
        .update_note(UpdateNoteRequest {
            id: orig.id(),
            title: None,
            content: Some("Intro\n- Almond milk\nFooter\n".to_owned()),
            tags: Some(vec!["home".to_owned(), "phone-tag".to_owned()]),
            expected_updated_at: None,
        })
        .expect("phone edit");

    let report = sync_a_to_b(&desktop, &phone).await;
    assert_eq!(report.conflicts_created, 1);

    // Only ONE note appears in the list, flagged with `has_conflict = true`!
    let listed = desktop.list_notes(&NoteFilter::default()).expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, orig.id());
    assert!(listed[0].has_conflict);

    // Inline conflict view exposes the single conflicting region with both devices
    let view = desktop
        .inline_conflict_view(orig.id())
        .expect("inline view");
    assert_eq!(view.conflict_note_ids.len(), 1);
    let assembled = view.assemble(&[vec![true, true]]);
    assert!(assembled.contains("- Oat milk"));
    assert!(assembled.contains("- Almond milk"));

    // Resolving saves the assembled body, unions tags from both devices, and clears conflicts
    let resolved = desktop
        .resolve_note_conflicts(orig.id(), assembled)
        .expect("resolve inline");
    assert!(resolved.frontmatter.tags.contains(&"home".to_owned()));
    assert!(
        resolved
            .frontmatter
            .tags
            .contains(&"desktop-tag".to_owned())
    );
    assert!(resolved.frontmatter.tags.contains(&"phone-tag".to_owned()));
    assert_eq!(desktop.list_conflicts().expect("cleared"), Vec::new());
    let listed_after = desktop
        .list_notes(&NoteFilter::default())
        .expect("list after");
    assert_eq!(listed_after.len(), 1);
    assert!(!listed_after[0].has_conflict);

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn private_vault_conflicts_decrypt_and_resolve_inline_when_unlocked() {
    let (_d_desk, _d_phone, desktop, phone) = start_paired_pair().await;

    desktop.setup_vault("1234").expect("setup vault");
    let secret = desktop
        .create_note(CreateNoteRequest {
            title: "Vault Codes".to_owned(),
            content: "Top\nCode A\nBottom\n".to_owned(),
            tags: vec!["keys".to_owned()],
            pinned: false,
            done: false,
            private: true,
        })
        .expect("create private");
    sync_a_to_b(&phone, &desktop).await;
    phone.unlock_vault("1234").expect("unlock phone");

    desktop
        .update_note(UpdateNoteRequest {
            id: secret.id(),
            title: None,
            content: Some("Top\nCode Desktop\nBottom\n".to_owned()),
            tags: Some(vec!["keys".to_owned(), "desk".to_owned()]),
            expected_updated_at: None,
        })
        .expect("desktop private edit");
    tokio::time::sleep(Duration::from_millis(5)).await;
    phone
        .update_note(UpdateNoteRequest {
            id: secret.id(),
            title: None,
            content: Some("Top\nCode Phone\nBottom\n".to_owned()),
            tags: Some(vec!["keys".to_owned(), "phone".to_owned()]),
            expected_updated_at: None,
        })
        .expect("phone private edit");

    let report = sync_a_to_b(&desktop, &phone).await;
    assert_eq!(report.conflicts_created, 1);

    let priv_list = desktop
        .list_notes(&NoteFilter {
            scope: aeronote_domain::NoteScopeFilter::PrivateOnly,
            ..NoteFilter::default()
        })
        .expect("private list");
    assert_eq!(priv_list.len(), 1);
    assert!(priv_list[0].has_conflict);

    let view = desktop
        .inline_conflict_view(secret.id())
        .expect("private inline view");
    assert_eq!(view.conflict_note_ids.len(), 1);
    let assembled = view.assemble(&[vec![true, true]]);
    assert!(assembled.contains("Code Desktop"));
    assert!(assembled.contains("Code Phone"));

    let resolved = desktop
        .resolve_note_conflicts(secret.id(), assembled)
        .expect("resolve private");
    assert!(resolved.frontmatter.tags.contains(&"desk".to_owned()));
    assert!(resolved.frontmatter.tags.contains(&"phone".to_owned()));
    assert_eq!(desktop.list_conflicts().expect("cleared"), Vec::new());

    // Syncing again deletes the private conflict copy on phone too without resurrection
    let after = sync_a_to_b(&phone, &desktop).await;
    assert_eq!(after.conflicts_created, 0);
    assert_eq!(phone.list_conflicts().expect("phone cleared"), Vec::new());

    desktop.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desktop.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn incoming_peer_connection_enables_fast_reverse_desktop_autosync_and_clears_errors() {
    let (_d_desk, _d_phone, desk, phone) = start_paired_pair().await;
    // Restart desktop's sync node so desktop starts with ZERO discovered peers and ZERO routes,
    // simulating asymmetric mDNS where mobile discovers desktop but desktop sees mobile offline.
    desk.stop_lan_sync().await;
    desk.start_lan_sync(false).await.expect("restart desk sync");
    assert!(
        !desk
            .all_lan_peers()
            .expect("desk peers")
            .iter()
            .any(|p| p.id == phone.lan_peer_id() && p.online),
        "desktop should start with phone offline before incoming connection"
    );

    route(&phone, &desk);
    desk.start_auto_sync();

    // Seed a prior sync error on desktop to verify incoming sync clears it cleanly.
    desk.set_sync_state(aeronote_domain::SyncState::Error {
        message: "stale error".to_owned(),
    });

    // Phone initiates one sync to desktop; desktop must record phone's live QUIC address,
    // mark phone online, and clear the stale SyncState::Error without echoing back.
    sync_a_to_b(&phone, &desk).await;
    assert!(
        matches!(
            desk.sync_state(),
            aeronote_domain::SyncState::Completed { .. }
        ),
        "successful incoming sync must clear stale SyncState::Error, got {:?}",
        desk.sync_state()
    );
    let desk_peers = desk.all_lan_peers().expect("desk peers");
    assert!(
        desk_peers
            .iter()
            .any(|p| p.id == phone.lan_peer_id() && p.online),
        "desktop must mark peer online after an authenticated incoming sync"
    );

    // Let desktop's scheduler tick once to register phone in `plans`, then edit on desktop ONLY
    // (phone auto-sync is OFF!): desktop must push to phone within 2s instead of a 60s timer.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let pushed = desk
        .create_note(sample(false, "fast desktop push"))
        .expect("create on desktop");
    eventually(&phone, || phone.get_note(pushed.id()).is_ok()).await;

    desk.stop_lan_sync().await;
    phone.stop_lan_sync().await;
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn offline_peer_sync_returns_unreachable_without_setting_sticky_sync_error() {
    let (_d_desk, _d_phone, desk, phone) = start_paired_pair().await;
    let phone_id = phone.lan_peer_id();
    phone.stop_lan_sync().await;
    phone.shutdown();
    drop(phone);

    // Clicking sync on an offline peer must fail cleanly as PeerUnreachable and leave
    // SyncState clean (Idle), never stuck in SyncState::Error.
    let err = desk
        .sync_with_peer(&phone_id, None)
        .await
        .expect_err("offline peer must fail");
    assert!(
        matches!(err, aeronote_domain::DomainError::PeerUnreachable(_)),
        "expected PeerUnreachable for offline peer, got {err:?}"
    );
    assert!(
        err.to_string().contains("is offline"),
        "expected friendly offline message, got {err}"
    );
    assert_eq!(
        desk.sync_state(),
        aeronote_domain::SyncState::Idle,
        "offline companion must not leave SyncState stuck in Error"
    );

    desk.stop_lan_sync().await;
    desk.shutdown();
}

#[test]
fn attachment_cleanup_timer_is_independent_from_trash_timer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = AeroNoteEngine::open_with_options(&test_options(dir.path(), DeviceKind::Desktop))
        .expect("open engine");

    let png = [0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
    let rel = engine
        .import_attachment_bytes(&png, false)
        .expect("import png");

    // Backdate orphan stamp to 2 days ago.
    engine
        .storage()
        .mark_attachment_orphaned(&rel, chrono::Utc::now() - chrono::TimeDelta::days(2))
        .expect("mark orphaned");

    // 1. Trash = 1 day, Attachments = Never (0) -> attachment must stay intact.
    engine
        .update_settings(|s| {
            s.trash_days = 1;
            s.attachment_cleanup_days = 0;
        })
        .expect("settings");
    engine.clean_trash().expect("clean trash");
    assert!(
        dir.path().join(&rel).exists(),
        "attachment_cleanup_days = 0 must preserve orphaned attachments even when trash_days = 1"
    );

    // 2. Trash = Never (0), Attachments = 1 day -> orphaned attachment must be swept.
    engine
        .update_settings(|s| {
            s.trash_days = 0;
            s.attachment_cleanup_days = 1;
        })
        .expect("settings");
    engine.clean_trash().expect("clean trash");
    assert!(
        !dir.path().join(&rel).exists(),
        "attachment_cleanup_days = 1 must sweep 2-day-old orphan even when trash_days = 0"
    );

    engine.shutdown();
}
