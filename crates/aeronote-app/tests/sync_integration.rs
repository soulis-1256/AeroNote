//! End-to-end sync tests using real on-disk vaults, QR pairing, and local QUIC endpoints.
//! Direct loopback addresses keep CI independent of mDNS.
mod common;

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use aeronote_app::{AeroNoteEngine, CreateNoteRequest, UpdateNoteRequest, sync::SyncRoundSummary};
use aeronote_domain::{
    ConflictResolution, DeviceKind, DomainError, Note, NoteFilter, NoteId, NoteScopeFilter,
    SyncEntry, SyncMetadataStore, SyncState,
};
use common::{JPEG, PNG, edit, note, open};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

struct Pair {
    desk: AeroNoteEngine,
    phone: AeroNoteEngine,
    desk_dir: TempDir,
    phone_dir: TempDir,
}

impl Pair {
    async fn new() -> Self {
        let desk_dir = tempfile::tempdir().expect("desktop");
        let phone_dir = tempfile::tempdir().expect("phone");
        let desk = open(desk_dir.path(), DeviceKind::Desktop, false);
        let phone = open(phone_dir.path(), DeviceKind::Mobile, false);
        listen(&desk).await;
        listen(&phone).await;
        pair_devices(&desk, &phone).await;
        Self {
            desk,
            phone,
            desk_dir,
            phone_dir,
        }
    }

    async fn stop(&self) {
        tokio::join!(self.desk.stop_lan_sync(), self.phone.stop_lan_sync());
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        // Shut down background watchers even if a test panics.
        self.desk.shutdown();
        self.phone.shutdown();
    }
}

async fn pair_devices(desk: &AeroNoteEngine, phone: &AeroNoteEngine) {
    let qr = phone.start_qr_pairing().expect("qr");
    let paired = desk
        .pair_with_qr(&qr.uri, Some(phone.lan_direct_addrs()))
        .await
        .expect("pair");
    assert_eq!(paired.id, phone.lan_peer_id());
    assert!(
        phone
            .is_peer_paired(&desk.lan_peer_id())
            .expect("reciprocal pairing")
    );
}

async fn listen(engine: &AeroNoteEngine) {
    engine.start_lan_sync(false).await.expect("start listener");
    timeout(Duration::from_secs(3), async {
        while !engine.lan_direct_addrs().iter().any(SocketAddr::is_ipv4) {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("IPv4 endpoint ready");
}

async fn round(a: &AeroNoteEngine, b: &AeroNoteEngine) -> SyncRoundSummary {
    timeout(
        Duration::from_secs(10),
        a.sync_with_peer(&b.lan_peer_id(), Some(b.lan_direct_addrs())),
    )
    .await
    .expect("sync deadline")
    .expect("sync round")
}

async fn sync(a: &AeroNoteEngine, b: &AeroNoteEngine) {
    assert_eq!(round(a, b).await.conflicts_created, 0);
}

fn create(engine: &AeroNoteEngine, title: &str, body: &str) -> Note {
    engine.create_note(note(title, body)).expect("create")
}

fn entry(engine: &AeroNoteEngine, id: NoteId) -> SyncEntry {
    engine
        .storage()
        .get_sync_entry(id)
        .expect("lookup")
        .expect("sync entry")
}

fn assert_deleted(engine: &AeroNoteEngine, id: NoteId) {
    assert!(matches!(
        engine.get_note(id),
        Err(DomainError::NoteNotFound(_))
    ));
    assert!(entry(engine, id).is_deleted);
}

fn assert_only_note(engine: &AeroNoteEngine, id: NoteId, body: &str) {
    let notes = engine.list_notes(&NoteFilter::default()).expect("notes");
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, id);
    assert_eq!(engine.get_note(id).expect("note").body, body);
    assert_eq!(engine.list_conflicts().expect("conflicts"), Vec::new());
}

#[tokio::test]
async fn stale_noop_save_preserves_clock_and_accepts_rename_plus_numbered_edits() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let initial = "1. Milk\n2. Eggs\n";
    let complete = "1. Milk\n2. Eggs\n3. Bread\n4. Pears\n5. Jam\n6. Tea\n";
    let draft = create(desk, "", initial);
    let id = draft.id();
    assert!(draft.filename.starts_with("untitled"));
    sync(phone, desk).await;
    let original = phone.get_note(id).expect("phone draft");
    let path = phone.vault_path().join(&draft.filename);
    assert_eq!(original.body, initial);
    assert!(path.exists());

    desk.update_note(UpdateNoteRequest {
        title: Some("Grocery List".into()),
        ..edit(id, complete)
    })
    .expect("title and extend");
    desk.rename_public_if_untitled(id).expect("rename");

    // Simulate an unmodified editor re-saving its buffer without a trailing newline.
    let before = entry(phone, id);
    let saved = phone
        .update_note(UpdateNoteRequest {
            title: Some(original.frontmatter.title.clone()),
            tags: Some(original.frontmatter.tags.clone()),
            ..edit(id, initial.strip_suffix('\n').expect("newline"))
        })
        .expect("no-op");
    assert_eq!(
        saved.frontmatter.updated_at,
        original.frontmatter.updated_at
    );
    assert_eq!(entry(phone, id), before);

    sync(phone, desk).await;
    assert!(!path.exists());
    assert!(phone.vault_path().join("grocery-list.md").exists());
    phone.rebuild_index().expect("reindex");
    for device in [desk, phone] {
        assert_only_note(device, id, complete);
        let reloaded = device.get_note(id).expect("reloaded");
        assert_eq!(reloaded.filename, "grocery-list.md");
        assert_eq!(reloaded.title(), "Grocery List");
        assert_eq!(
            fs::read_dir(device.vault_path())
                .expect("root")
                .filter(|item| item
                    .as_ref()
                    .expect("dir entry")
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "md"))
                .count(),
            1
        );
    }
    pair.stop().await;
}

#[tokio::test]
async fn sequential_pushes_and_pulls_update_responder_snapshots() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let id = create(desk, "Plan", "Start\n").id();
    sync(phone, desk).await;
    let mut body = "Start\n".to_owned();
    for (writer, initiator, responder, line) in [
        (phone, desk, phone, "phone pull\n"),
        (desk, phone, desk, "desktop pull\n"),
        (desk, desk, phone, "desktop push\n"),
        (phone, phone, desk, "phone push\n"),
    ] {
        body.push_str(line);
        let mut change = edit(id, &body);
        if line == "desktop push\n" {
            change.title = Some("Revised".into());
            change.tags = Some(vec!["work".into(), "verified".into()]);
        }
        writer.update_note(change).expect("edit");
        sync(initiator, responder).await;
        for device in [desk, phone] {
            assert_only_note(device, id, &body);
            let meta = entry(device, id);
            let raw = fs::read(device.vault_path().join(&meta.filename)).expect("disk bytes");
            assert_eq!(meta.base_snapshot.as_ref(), Some(&raw));
        }
    }
    for device in [desk, phone] {
        let n = device.get_note(id).expect("final");
        assert_eq!(n.title(), "Revised");
        assert_eq!(n.frontmatter.tags, ["work", "verified"]);
    }
    pair.stop().await;
}

#[tokio::test]
async fn simultaneous_bidirectional_sync_merges_disjoint_edits_and_new_notes() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let id = create(desk, "Shared", "Top\nMiddle\nBottom\n").id();
    sync(desk, phone).await;
    desk.update_note(edit(id, "Desktop\nMiddle\nBottom\n"))
        .expect("desk");
    phone
        .update_note(edit(id, "Top\nMiddle\nPhone\n"))
        .expect("phone");
    let left = create(desk, "Desk", "From desktop\n");
    let right = create(phone, "Mobile", "From phone\n");

    tokio::join!(sync(desk, phone), sync(phone, desk));
    sync(desk, phone).await;
    for device in [desk, phone] {
        assert_eq!(
            device
                .list_notes(&NoteFilter::default())
                .expect("notes")
                .len(),
            3
        );
        assert_eq!(device.list_conflicts().expect("conflicts"), Vec::new());
        assert_eq!(
            device.get_note(id).expect("merged").body,
            "Desktop\nMiddle\nPhone\n"
        );
        for created in [&left, &right] {
            assert_eq!(
                device.get_note(created.id()).expect("new note").body,
                created.body
            );
        }
    }
    pair.stop().await;
}

#[tokio::test]
async fn delete_by_app_or_external_editor_propagates_a_durable_tombstone() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let local = create(desk, "Local", "trash me\n");
    let external = create(desk, "External", "remove file\n");
    sync(phone, desk).await;
    for n in [&local, &external] {
        assert_eq!(phone.get_note(n.id()).expect("synced").body, n.body);
    }
    desk.delete_note(local.id()).expect("delete");
    fs::remove_file(desk.vault_path().join(&external.filename)).expect("external delete");
    desk.rebuild_index().expect("detect missing file");
    sync(phone, desk).await;
    sync(desk, phone).await;
    for device in [desk, phone] {
        assert_deleted(device, local.id());
        assert_deleted(device, external.id());
        assert_eq!(
            device
                .list_notes(&NoteFilter::default())
                .expect("no copies"),
            Vec::new()
        );
        assert_eq!(device.list_conflicts().expect("no conflicts"), Vec::new());
    }
    pair.stop().await;
}

#[tokio::test]
async fn relayed_edit_vs_delete_enforces_latest_hlc_and_backs_up_overwritten_edit_in_trash() {
    let first = Pair::new().await;
    let second = Pair::new().await;
    let (writer, deleter) = (&first.desk, &first.phone);
    let (backup, relay) = (&second.desk, &second.phone);
    pair_devices(writer, backup).await;
    pair_devices(deleter, relay).await;
    pair_devices(relay, writer).await;

    let deleted_later = create(writer, "Deleted Later", "old\n").id();
    let edited_later = create(writer, "Edited Later", "old\n").id();
    sync(writer, deleter).await;

    // Case 1: Writer edits first, then deleter deletes at a strictly newer HLC -> delete wins
    // on all peers under the same NoteId, while writer's overwritten edit is kept in writer Trash.
    writer
        .update_note(edit(deleted_later, "older offline edit\n"))
        .expect("edit");
    sync(writer, backup).await;
    let _ = deleter.receive_hlc(entry(writer, deleted_later).hlc);
    deleter.delete_note(deleted_later).expect("newer delete");

    // Case 2: Deleter deletes first, then writer edits at a strictly newer HLC -> edit wins
    // on all peers under the same NoteId (no duplicate UUIDv4 copies).
    deleter.delete_note(edited_later).expect("older delete");
    let _ = writer.receive_hlc(entry(deleter, edited_later).hlc);
    writer
        .update_note(edit(edited_later, "newer offline edit\n"))
        .expect("newer edit");
    sync(writer, backup).await;

    sync(deleter, relay).await;
    round(relay, writer).await;
    sync(writer, backup).await;
    sync(writer, deleter).await;
    sync(deleter, relay).await;
    for device in [writer, backup, relay, deleter] {
        assert_deleted(device, deleted_later);
        assert_only_note(device, edited_later, "newer offline edit\n");
    }
    assert!(
        writer
            .list_trash()
            .expect("writer trash")
            .iter()
            .any(|t| t.title == "Deleted Later"),
        "overwritten offline edit should be preserved in local Trash"
    );
    first.stop().await;
    second.stop().await;
}

#[tokio::test]
async fn offline_edit_pin_archive_delete_and_undo_preserve_note_id_without_respawning() {
    use aeronote_app::NoteAction::{Archive, Trash};

    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);

    // 1. Offline edit/pin/archive followed by delete must NOT respawn when phone reconnects.
    let edited_then_deleted = create(desk, "Portfolio", "initial\n").id();
    let archived_then_deleted = create(desk, "Old Plan", "done\n").id();
    let pure_archived = create(desk, "Archive Me", "keep archived\n").id();
    let delete_undo_archive = create(desk, "Undo Flow", "stay one note\n").id();
    let delete_sync_then_undo = create(desk, "Synced Undo", "restore across peers\n").id();
    sync(desk, phone).await;

    // Phone is now offline (we simply don't sync until all desktop actions complete).
    desk.update_note(edit(edited_then_deleted, "edited offline\n"))
        .expect("offline edit");
    desk.toggle_pin(edited_then_deleted).expect("offline pin");
    desk.delete_note(edited_then_deleted)
        .expect("offline delete after edit");

    desk.toggle_done(archived_then_deleted)
        .expect("offline archive");
    desk.delete_note(archived_then_deleted)
        .expect("offline delete after archive");

    desk.toggle_done(pure_archived)
        .expect("offline pure archive");

    // Delete -> Undo -> Archive while phone is offline must keep the original NoteId.
    desk.toggle_pin(delete_undo_archive).expect("pin");
    let receipt = desk.apply_note_action(&[delete_undo_archive], Trash, false);
    assert_eq!(desk.undo_note_action(&receipt), 1);
    assert!(desk.get_note(delete_undo_archive).is_ok());
    let _ = desk.apply_note_action(&[delete_undo_archive], Archive, false);

    // Phone comes back online: test BOTH sync directions.
    sync(phone, desk).await;
    sync(desk, phone).await;

    for device in [desk, phone] {
        assert_deleted(device, edited_then_deleted);
        assert_deleted(device, archived_then_deleted);
        assert_eq!(device.list_conflicts().expect("no conflicts"), Vec::new());

        let active = device
            .list_notes(&NoteFilter {
                done: Some(false),
                ..NoteFilter::default()
            })
            .expect("active");
        assert_eq!(
            active.len(),
            1,
            "only the untouched note should remain active; nothing may respawn"
        );
        assert_eq!(active[0].id, delete_sync_then_undo);

        let archived = device
            .list_notes(&NoteFilter {
                done: Some(true),
                ..NoteFilter::default()
            })
            .expect("archived");
        assert_eq!(archived.len(), 2);
        let archived_ids: std::collections::HashSet<_> = archived.iter().map(|n| n.id).collect();
        assert!(archived_ids.contains(&pure_archived));
        assert!(archived_ids.contains(&delete_undo_archive));
    }

    // 2. Delete -> sync tombstone to phone -> Undo on desktop -> sync restores SAME NoteId on both!
    let synced_trash = desk.apply_note_action(&[delete_sync_then_undo], Trash, false);
    sync(desk, phone).await;
    assert_deleted(phone, delete_sync_then_undo);
    assert_eq!(desk.undo_note_action(&synced_trash), 1);
    sync(phone, desk).await;
    for device in [desk, phone] {
        let live = device.get_note(delete_sync_then_undo).expect("restored");
        assert_eq!(live.body, "restore across peers\n");
    }

    // 3. Stale `base_snapshot` is repaired on a NoOp sync so subsequent offline archive fast-forwards.
    let mut stale = entry(desk, delete_sync_then_undo);
    stale.base_snapshot = Some(b"stale ancestor bytes".to_vec());
    desk.storage()
        .upsert_sync_entry(&stale)
        .expect("corrupt base");
    sync(phone, desk).await;
    let repaired = entry(desk, delete_sync_then_undo);
    assert_eq!(
        repaired
            .base_snapshot
            .as_deref()
            .map(|b| *blake3::hash(b).as_bytes()),
        Some(repaired.content_hash),
        "NoOp sync must repair stale base_snapshot"
    );
    desk.toggle_done(delete_sync_then_undo)
        .expect("archive after repair");
    sync(desk, phone).await;
    for device in [desk, phone] {
        assert!(
            device
                .get_note(delete_sync_then_undo)
                .expect("note")
                .frontmatter
                .done
        );
    }

    pair.stop().await;
}

#[tokio::test]
async fn locked_vault_sync_preserves_public_access_and_rotates_the_pin() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let public = create(desk, "Weekend", "Pack headlamp\n");
    desk.setup_vault("1234").expect("setup");
    assert!(!desk.verify_vault_pin("0000").expect("wrong pin"));
    assert!(desk.verify_vault_pin("1234").expect("correct pin"));
    let secret = desk
        .create_note(CreateNoteRequest {
            private: true,
            ..note("Recovery Codes", "ALPHA-BETA-GAMMA\n")
        })
        .expect("secret");
    assert!(desk.lock_vault());
    let first = round(phone, desk).await;
    assert_eq!(first.files_pulled, 3); // public, private, vault.key
    assert_eq!(first.conflicts_created, 0);
    assert_eq!(
        phone.get_note(public.id()).expect("public").body,
        public.body
    );
    for device in [desk, phone] {
        assert!(matches!(
            device.get_note(secret.id()),
            Err(DomainError::VaultLocked)
        ));
    }
    assert_eq!(phone.unlock_vault("1234").expect("unlock"), 1);
    assert_eq!(
        phone.get_note(secret.id()).expect("decrypted").body,
        secret.body
    );
    assert!(phone.lock_vault());
    desk.change_vault_pin("1234", "5678").expect("rotate");
    sync(desk, phone).await;
    assert!(!phone.verify_vault_pin("1234").expect("old PIN"));
    assert!(phone.verify_vault_pin("5678").expect("new PIN"));
    assert_eq!(phone.unlock_vault("5678").expect("unlock"), 1);
    let recovered = phone.get_note(secret.id()).expect("recovered");
    assert_eq!(recovered.title(), secret.title());
    assert_eq!(recovered.body, secret.body);
    pair.stop().await;
}

#[tokio::test]
async fn rapid_mid_sync_typing_on_responder_never_loses_entries() {
    use aeronote_sync::engine::BEFORE_PUSH;

    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let id = create(desk, "Draft", "1. First\n2. Second\n").id();
    sync(phone, desk).await;
    let original = entry(desk, id).content_hash;
    let phone_body = "1. Checked on phone\n2. Second\n";
    phone
        .update_note(edit(id, phone_body))
        .expect("offline edit");
    let outgoing = entry(phone, id);
    let pushed = fs::read(phone.vault_path().join(&outgoing.filename)).expect("phone bytes");
    let lines: Vec<_> = (3..=12).map(|i| format!("{i}. Entry {i}\n")).collect();
    let expected = format!("{phone_body}{}", lines.concat());

    // The phone has already read the desktop's old revision and is about to push,
    // so it won't see these ten desktop edits until the next sync round.
    let writer = desk.clone();
    let report = BEFORE_PUSH
        .scope(
            Box::new(move |item| {
                assert_eq!(item.id, id);
                assert_eq!(item.base_hash, Some(original));
                assert_eq!(item.content_hash, outgoing.content_hash);
                assert_eq!(entry(&writer, id).content_hash, original);
                let mut body = writer.get_note(id).expect("desktop draft").body;
                for line in &lines {
                    body.push_str(line);
                    writer
                        .update_note(edit(id, &body))
                        .expect("type during push");
                }
            }),
            round(phone, desk),
        )
        .await;
    assert_eq!(report.files_pushed, 1);
    assert_eq!(report.conflicts_created, 0);
    // Check immediately that the desktop merged the stale push rather than overwriting its edits.
    assert_only_note(desk, id, &expected);
    assert_only_note(phone, id, phone_body);
    assert_eq!(entry(desk, id).base_snapshot, Some(pushed));
    sync(desk, phone).await;
    for device in [desk, phone] {
        assert_only_note(device, id, &expected);
    }
    pair.stop().await;
}

#[tokio::test]
async fn single_writer_typing_and_undo_during_pushes_and_pulls_never_fork() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let id = create(phone, "Draft", "First\n").id();
    sync(phone, desk).await;
    let mut expected = "First\n".to_owned();
    for (i, chunk) in ["Second", " line", " with", " changes", " to undo"]
        .iter()
        .enumerate()
    {
        let (a, b) = if i % 2 == 0 {
            (desk, phone)
        } else {
            (phone, desk)
        };
        tokio::join!(biased; sync(a, b), async {
            for c in chunk.chars() {
                expected.push(c);
                phone.update_note(edit(id, &expected)).expect("type");
                tokio::task::yield_now().await;
            }
        });
    }
    expected.push('\n');
    assert_only_note(phone, id, &expected);
    sync(phone, desk).await;
    assert_only_note(desk, id, &expected);
    let final_body = "First\nSecond line with changes\n";
    phone.update_note(edit(id, final_body)).expect("undo");
    sync(desk, phone).await;
    for device in [desk, phone] {
        assert_only_note(device, id, final_body);
    }
    pair.stop().await;
}

fn route(from: &AeroNoteEngine, to: &AeroNoteEngine) {
    let addr = to
        .lan_direct_addrs()
        .into_iter()
        .find(SocketAddr::is_ipv4)
        .expect("IPv4");
    from.set_remote_address(&to.lan_peer_id(), &addr.to_string())
        .expect("route");
}

async fn eventually(engine: &AeroNoteEngine, condition: impl Fn() -> bool) {
    let mut events = engine.subscribe();
    timeout(Duration::from_secs(3), async {
        while !condition() {
            events.recv().await.expect("engine event");
        }
    })
    .await
    .expect("automatic delivery deadline");
}

#[tokio::test]
async fn automatic_two_way_sync_offline_restart_and_agent_writes() {
    let mut pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    route(desk, phone);
    route(phone, desk);
    desk.start_auto_sync();
    phone.start_auto_sync();
    eventually(desk, || {
        desk.paired_peers().expect("peers")[0]
            .last_synced_at
            .is_some()
    })
    .await;
    let id = create(phone, "Draft", "phone\n").id();
    eventually(desk, || {
        desk.get_note(id).is_ok_and(|n| n.body == "phone\n")
    })
    .await;
    desk.for_agent()
        .update_note(edit(id, "agent\n"))
        .expect("agent update");
    eventually(phone, || {
        phone
            .get_note(id)
            .is_ok_and(|n| n.body == "agent\n" && n.to_summary().agent_written)
    })
    .await;

    let old_id = phone.lan_peer_id();
    desk.set_remote_address(&old_id, "").expect("remove route");
    phone.stop_lan_sync().await;
    phone.shutdown();
    let queued = create(desk, "Offline", "pending\n").id();
    pair.phone = open(pair.phone_dir.path(), DeviceKind::Mobile, false);
    let phone = &pair.phone;
    assert_eq!(phone.lan_peer_id(), old_id);
    assert!(matches!(
        phone.get_note(queued),
        Err(DomainError::NoteNotFound(_))
    ));
    listen(phone).await;
    phone.start_auto_sync();
    eventually(phone, || {
        phone.get_note(queued).is_ok_and(|n| n.body == "pending\n")
    })
    .await;
    phone.delete_note(queued).expect("delete");
    eventually(desk, || {
        matches!(desk.get_note(queued), Err(DomainError::NoteNotFound(_)))
    })
    .await;
    assert_deleted(desk, queued);
    let trash = desk.list_trash().expect("trash");
    assert_eq!(trash.len(), 1);
    assert_eq!(trash[0].title, "Offline");
    pair.stop().await;
}

#[tokio::test]
async fn idle_phone_receives_external_desktop_file_after_missing_discovery() {
    let mut pair = Pair::new().await;
    pair.desk.stop_lan_sync().await;
    pair.desk.shutdown();
    pair.desk = open(pair.desk_dir.path(), DeviceKind::Desktop, true);
    let (desk, phone) = (&pair.desk, &pair.phone);
    listen(desk).await;
    desk.start_auto_sync();
    let path = desk.vault_path().join("external.md");
    fs::write(&path, "# External\nfirst version\n").expect("external editor");
    eventually(desk, || desk.get_note_by_key("external.md", false).is_ok()).await;
    let original = desk.get_note_by_key("external.md", false).expect("indexed");

    // Wait past the debounce and one scheduler tick before giving desktop a route.
    sleep(Duration::from_millis(750)).await;
    assert!(matches!(
        phone.get_note(original.id()),
        Err(DomainError::NoteNotFound(_))
    ));
    route(desk, phone);
    eventually(phone, || {
        phone
            .get_note(original.id())
            .is_ok_and(|n| n.body == original.body)
    })
    .await;
    let raw = fs::read_to_string(&path).expect("read");
    fs::write(&path, raw.replace("first version", "second version")).expect("save");
    eventually(phone, || {
        phone
            .get_note(original.id())
            .is_ok_and(|n| n.body == "# External\nsecond version\n")
    })
    .await;
    pair.stop().await;
}

#[tokio::test]
async fn incoming_sync_does_not_echo_to_an_already_scheduled_sender() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    route(desk, phone);
    desk.start_auto_sync();
    eventually(desk, || {
        desk.paired_peers().expect("peers")[0]
            .last_synced_at
            .is_some()
    })
    .await;
    let pushed = create(phone, "Manual", "no echo\n");
    sync(phone, desk).await;
    assert_eq!(
        desk.get_note(pushed.id()).expect("received").body,
        pushed.body
    );
    let last = || {
        phone.paired_peers().expect("peers")[0]
            .last_synced_at
            .expect("synced")
    };
    let after_push = last();
    // Wait longer than the 450 ms debounce plus one 200 ms scheduler tick.
    sleep(Duration::from_millis(900)).await;
    assert_eq!(last(), after_push);
    pair.stop().await;
}

#[tokio::test]
async fn incoming_connection_clears_errors_and_enables_reverse_autosync() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    desk.stop_lan_sync().await;
    listen(desk).await;
    let online = || {
        desk.all_lan_peers()
            .expect("peers")
            .iter()
            .any(|p| p.id == phone.lan_peer_id() && p.online)
    };
    assert!(!online());
    desk.start_auto_sync();
    desk.set_sync_state(SyncState::Error {
        message: "stale".into(),
    });
    sync(phone, desk).await;
    assert!(matches!(desk.sync_state(), SyncState::Completed { .. }));
    assert!(online());

    // Only desktop runs auto-sync here, with no manual route or phone polling.
    let pushed = create(desk, "Reverse", "desktop push\n");
    eventually(phone, || {
        phone
            .get_note(pushed.id())
            .is_ok_and(|n| n.body == pushed.body)
    })
    .await;
    pair.stop().await;
}

#[tokio::test]
async fn offline_peer_is_unreachable_without_a_sticky_error() {
    let pair = Pair::new().await;
    let id = pair.phone.lan_peer_id();
    pair.phone.stop_lan_sync().await;
    let err = pair
        .desk
        .sync_with_peer(&id, None)
        .await
        .expect_err("offline");
    assert!(matches!(err, DomainError::PeerUnreachable(_)), "{err:?}");
    assert!(err.to_string().contains("is offline"));
    assert_eq!(pair.desk.sync_state(), SyncState::Idle);
    pair.stop().await;
}

#[tokio::test]
async fn unpairing_persists_and_blocks_sync_even_with_a_direct_address() {
    let mut pair = Pair::new().await;
    let id = pair.phone.lan_peer_id();
    assert!(pair.desk.remove_paired_peer(&id).expect("unpair"));
    pair.desk.stop_lan_sync().await;
    pair.desk.shutdown();
    pair.desk = open(pair.desk_dir.path(), DeviceKind::Desktop, false);
    listen(&pair.desk).await;
    let unsent = create(&pair.desk, "Local", "offline\n");
    let result = pair
        .desk
        .sync_with_peer(&id, Some(pair.phone.lan_direct_addrs()))
        .await;
    assert!(
        matches!(result, Err(DomainError::AccessDenied(_))),
        "{result:?}"
    );
    assert!(matches!(
        pair.phone.get_note(unsent.id()),
        Err(DomainError::NoteNotFound(_))
    ));
    pair.stop().await;
}

#[tokio::test]
async fn public_and_private_images_sync_while_locked_and_survive_cleanup() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let public = desk.import_attachment_bytes(PNG, false).expect("png");
    assert_eq!(
        desk.import_attachment_bytes(PNG, false).expect("dedup"),
        public
    );
    assert!(public.starts_with("attachments/"));
    assert_eq!(Path::new(&public).extension().expect("extension"), "png");
    let photo = create(desk, "Photo", &format!("![shot]({public})\n"));

    desk.setup_vault("4321").expect("setup");
    let private = desk.import_attachment_bytes(JPEG, true).expect("jpg");
    assert!(private.starts_with("private/attachments/"));
    assert_eq!(Path::new(&private).extension().expect("extension"), "enc");
    let encrypted = fs::read(desk.vault_path().join(&private)).expect("ciphertext");
    assert!(encrypted.starts_with(b"ANATT"));
    assert!(!encrypted.windows(JPEG.len()).any(|w| w == JPEG));
    let secret = desk
        .create_note(CreateNoteRequest {
            private: true,
            ..note("Secret", &format!("![secret]({private})\n"))
        })
        .expect("secret");
    sync(desk, phone).await;
    assert_eq!(phone.get_note(photo.id()).expect("photo").body, photo.body);
    let png = phone.read_attachment(&public).expect("public");
    assert_eq!(png.bytes, PNG);
    assert_eq!(png.extension, "png");
    assert_eq!(
        fs::read(phone.vault_path().join(&private)).expect("opaque"),
        encrypted
    );
    assert!(matches!(
        phone.read_attachment(&private),
        Err(DomainError::VaultLocked)
    ));
    phone.unlock_vault("4321").expect("unlock");
    assert_eq!(
        phone.get_note(secret.id()).expect("secret").body,
        secret.body
    );
    let image = phone.read_attachment(&private).expect("private");
    assert_eq!(image.bytes, JPEG);
    assert_eq!(image.extension, "jpg");

    let orphan = desk.import_attachment_bytes(JPEG, false).expect("orphan");
    let hidden = desk.import_attachment_bytes(PNG, true).expect("hidden");
    assert!(desk.lock_vault());
    let future = chrono::Utc::now() + chrono::TimeDelta::days(1);
    assert_eq!(
        desk.clean_orphan_attachments(future).expect("locked sweep"),
        1
    );
    assert!(!desk.vault_path().join(orphan).exists());
    assert!(desk.vault_path().join(&hidden).exists());
    desk.unlock_vault("4321").expect("unlock");
    assert_eq!(desk.clean_orphan_attachments(future).expect("sweep"), 1);
    assert!(!desk.vault_path().join(hidden).exists());
    assert_eq!(
        desk.read_attachment(&private).expect("referenced").bytes,
        JPEG
    );
    assert_eq!(
        desk.read_attachment(&public).expect("referenced").bytes,
        PNG
    );
    pair.stop().await;
}

#[tokio::test]
async fn large_image_transfers_exactly_and_removing_a_missing_image_converges() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let mut bytes = vec![0; 1_048_576];
    blake3::Hasher::new().finalize_xof().fill(&mut bytes);
    bytes[..PNG.len()].copy_from_slice(PNG);
    let path = desk
        .import_attachment_bytes(&bytes, false)
        .expect("large image");
    let photo = create(desk, "Large", &format!("![shot]({path})\n"));
    sync(desk, phone).await;
    assert_eq!(phone.get_note(photo.id()).expect("linked").body, photo.body);
    assert!(phone.read_attachment(&path).expect("transferred").bytes == bytes);

    desk.update_note(edit(photo.id(), "Removed image\n"))
        .expect("remove");
    sync(desk, phone).await;
    fs::remove_file(desk.vault_path().join(&path)).expect("delete file externally");
    sync(desk, phone).await;
    sync(phone, desk).await;
    for device in [desk, phone] {
        assert_only_note(device, photo.id(), "Removed image\n");
    }
    pair.stop().await;
}

#[tokio::test]
async fn conflicting_renames_keep_each_title_with_its_body_on_both_devices() {
    let pair = Pair::new().await;
    let (desk, phone) = (&pair.desk, &pair.phone);
    let id = create(desk, "Original", "Shared\n").id();
    sync(desk, phone).await;
    for (device, title, body) in [
        (desk, "Desktop Plan", "Left\n"),
        (phone, "Phone Plan", "Right\n"),
    ] {
        device
            .update_note(UpdateNoteRequest {
                title: Some(title.into()),
                ..edit(id, body)
            })
            .expect("rename");
    }
    sync(desk, phone).await;
    sync(phone, desk).await;
    let plans = |device: &AeroNoteEngine| {
        assert_eq!(device.list_conflicts().expect("conflicts"), Vec::new());
        let mut notes = device.list_notes(&NoteFilter::default()).expect("notes");
        notes.sort_by(|a, b| a.title.cmp(&b.title));
        assert_eq!(notes.len(), 2);
        for (n, (title, body)) in notes
            .iter()
            .zip([("Desktop Plan", "Left\n"), ("Phone Plan", "Right\n")])
        {
            assert_eq!(n.title, title);
            assert!(!n.has_conflict && n.conflict_of.is_none());
            assert_eq!(device.get_note(n.id).expect("plan").body, body);
        }
        [notes[0].id, notes[1].id]
    };
    assert_eq!(plans(desk), plans(phone));
    pair.stop().await;
}

async fn overlapping_edits(pair: &Pair, private: bool) -> (NoteId, NoteId) {
    let (desk, phone) = (&pair.desk, &pair.phone);
    if private {
        desk.setup_vault("1234").expect("setup");
    }
    let id = desk
        .create_note(CreateNoteRequest {
            private,
            ..note("Plan", "Intro\nOriginal\nEnd\n")
        })
        .expect("create")
        .id();
    sync(desk, phone).await;
    if private {
        phone.unlock_vault("1234").expect("unlock");
    }
    for (device, line) in [(desk, "desktop"), (phone, "phone")] {
        device
            .update_note(UpdateNoteRequest {
                tags: Some(vec!["shared".into(), line.into()]),
                ..edit(id, &format!("Intro\n{line}\nEnd\n"))
            })
            .expect("overlap");
        // Order the clocks deterministically even on coarse timers without syncing note bytes.
        if line == "desktop" {
            let _ = phone.receive_hlc(entry(desk, id).hlc);
        }
    }
    assert!(entry(phone, id).hlc > entry(desk, id).hlc);
    assert_eq!(round(desk, phone).await.conflicts_created, 1);
    let conflicts = desk.list_conflicts().expect("conflicts");
    assert_eq!(conflicts.len(), 1);
    let copy = conflicts[0].conflict_note_id;
    for device in [desk, phone] {
        assert_eq!(
            device.get_note(id).expect("newer edit").body,
            "Intro\nphone\nEnd\n"
        );
        assert_eq!(
            device.get_note(copy).expect("older edit").body,
            "Intro\ndesktop\nEnd\n"
        );
        let listed = device
            .list_notes(&NoteFilter {
                scope: if private {
                    NoteScopeFilter::PrivateOnly
                } else {
                    NoteScopeFilter::PublicOnly
                },
                ..NoteFilter::default()
            })
            .expect("list");
        assert_eq!(listed.len(), 1);
        assert!(listed[0].has_conflict);
        assert_eq!(listed[0].id, id);
    }
    (id, copy)
}

#[tokio::test]
async fn keep_local_does_not_resurrect_a_conflict_copy() {
    let pair = Pair::new().await;
    let (id, copy) = overlapping_edits(&pair, false).await;
    pair.desk
        .resolve_conflict(copy, ConflictResolution::KeepLocal)
        .expect("keep primary");
    sync(&pair.phone, &pair.desk).await;
    sync(&pair.desk, &pair.phone).await;
    for device in [&pair.desk, &pair.phone] {
        assert_only_note(device, id, "Intro\nphone\nEnd\n");
        assert_deleted(device, copy);
    }
    pair.stop().await;
}

async fn resolve_inline(private: bool) {
    let pair = Pair::new().await;
    let (id, copy) = overlapping_edits(&pair, private).await;
    let view = pair.desk.inline_conflict_view(id).expect("inline");
    assert_eq!(view.conflict_note_ids, [copy]);
    assert_eq!(view.default_selections().len(), 1);
    let merged = view.assemble(&[vec![true, true]]);
    assert_eq!(merged, "Intro\nphone\ndesktop\nEnd");
    pair.desk
        .resolve_note_conflicts(id, &view.revision, merged.clone())
        .expect("resolve");
    sync(&pair.phone, &pair.desk).await;
    sync(&pair.desk, &pair.phone).await;
    for device in [&pair.desk, &pair.phone] {
        assert_eq!(device.list_conflicts().expect("conflicts"), Vec::new());
        assert_deleted(device, copy);
        let result = device.get_note(id).expect("primary");
        assert_eq!(
            result.body.strip_suffix('\n').unwrap_or(&result.body),
            merged
        );
        let mut tags = result.frontmatter.tags;
        tags.sort();
        assert_eq!(tags, ["desktop", "phone", "shared"]);
        let listed = device
            .list_notes(&NoteFilter {
                scope: NoteScopeFilter::AllUnlocked,
                ..NoteFilter::default()
            })
            .expect("resolved list");
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].has_conflict);
    }
    pair.stop().await;
}

#[tokio::test]
async fn public_inline_resolution_syncs_both_edits_and_tag_union() {
    resolve_inline(false).await;
}

#[tokio::test]
async fn private_inline_resolution_syncs_both_edits_and_tag_union() {
    resolve_inline(true).await;
}

#[tokio::test]
async fn stale_save_after_sync_is_rejected() {
    for private in [false, true] {
        let pair = Pair::new().await;
        let (id, _) = overlapping_edits(&pair, private).await;
        let desk_view = pair.desk.inline_conflict_view(id).expect("desk view");
        let phone_view = pair.phone.inline_conflict_view(id).expect("phone view");
        let desk_merged = desk_view.assemble(&[vec![true, true]]);
        let phone_merged = phone_view.assemble(&[vec![false, true]]);

        pair.desk
            .resolve_note_conflicts(id, &desk_view.revision, desk_merged.clone())
            .expect("first save");
        sync(&pair.phone, &pair.desk).await;

        assert_eq!(pair.phone.list_conflicts().expect("conflicts").len(), 0);
        assert_eq!(
            pair.phone.get_note(id).expect("phone note").body.trim_end(),
            desk_merged
        );
        assert!(matches!(
            pair.phone
                .resolve_note_conflicts(id, &phone_view.revision, phone_merged),
            Err(DomainError::OptimisticLockFailed { .. })
        ));
        sync(&pair.desk, &pair.phone).await;
        assert_eq!(
            pair.desk.get_note(id).expect("desk note").body.trim_end(),
            desk_merged
        );
        pair.stop().await;
    }
}

#[tokio::test]
async fn matching_a_copy_manually_clears_the_conflict() {
    for private in [false, true] {
        let pair = Pair::new().await;
        let (id, copy_id) = overlapping_edits(&pair, private).await;
        let matched = pair.desk.get_note(copy_id).expect("conflict copy").body;
        pair.desk.update_note(edit(id, &matched)).expect("match");
        sync(&pair.phone, &pair.desk).await;

        for device in [&pair.desk, &pair.phone] {
            assert!(!device.has_conflicts(id).expect("conflict status"));
            assert_eq!(
                device
                    .inline_conflict_view(id)
                    .expect("view")
                    .default_selections()
                    .len(),
                0
            );
            assert!(
                !device
                    .list_notes(&NoteFilter {
                        scope: NoteScopeFilter::AllUnlocked,
                        ..Default::default()
                    })
                    .expect("notes")[0]
                    .has_conflict
            );
        }
        pair.stop().await;
    }
}

#[tokio::test]
async fn offline_resolutions_preserve_overlapping_edits() {
    for private in [false, true] {
        let pair = Pair::new().await;
        let (id, _) = overlapping_edits(&pair, private).await;
        let desk_view = pair.desk.inline_conflict_view(id).expect("desk view");
        let phone_view = pair.phone.inline_conflict_view(id).expect("phone view");
        let desk_merged = desk_view.assemble(&[vec![true, true]]);
        let phone_merged = phone_view.assemble(&[vec![false, true]]);

        pair.desk
            .resolve_note_conflicts(id, &desk_view.revision, desk_merged.clone())
            .expect("desk save");
        pair.phone
            .resolve_note_conflicts(id, &phone_view.revision, phone_merged.clone())
            .expect("phone save");

        let stats = round(&pair.desk, &pair.phone).await;
        assert!(stats.conflicts_created > 0);
        let mut versions = vec![pair.desk.get_note(id).expect("primary").body];
        for record in pair.desk.list_conflicts().expect("copies") {
            versions.push(
                pair.desk
                    .get_note(record.conflict_note_id)
                    .expect("copy")
                    .body,
            );
        }
        for expected in [desk_merged, phone_merged] {
            assert!(versions.iter().any(|v| v.trim_end() == expected));
        }
        pair.stop().await;
    }
}

#[tokio::test]
async fn late_copy_invalidates_review() {
    let pair = Pair::new().await;
    let (id, _) = overlapping_edits(&pair, false).await;
    let view = pair.desk.inline_conflict_view(id).expect("initial view");
    let merged = view.assemble(&[vec![true, true]]);

    pair.desk
        .update_note(edit(id, "Intro\nnewer desktop edit\nEnd\n"))
        .expect("desk edit");
    pair.phone
        .update_note(edit(id, "Intro\nnewer phone edit\nEnd\n"))
        .expect("phone edit");

    let stats = round(&pair.desk, &pair.phone).await;
    let copy_count = pair.desk.list_conflicts().expect("conflicts").len();
    let saved = pair
        .desk
        .resolve_note_conflicts(id, &view.revision, merged)
        .is_ok();
    assert!(stats.conflicts_created > 0 && copy_count > view.conflict_note_ids.len());
    assert!(!saved);
    assert_eq!(
        pair.desk.list_conflicts().expect("copies").len(),
        copy_count
    );
    pair.stop().await;
}

#[tokio::test]
async fn primary_edit_invalidates_review() {
    let pair = Pair::new().await;
    let (id, _) = overlapping_edits(&pair, false).await;
    let view = pair.desk.inline_conflict_view(id).expect("initial view");
    let merged = view.assemble(&[vec![true, true]]);

    pair.phone
        .update_note(edit(id, "Intro\nnewer phone edit\nEnd\n"))
        .expect("phone edit");
    sync(&pair.desk, &pair.phone).await;
    assert!(
        pair.desk
            .get_note(id)
            .expect("updated note")
            .body
            .contains("newer phone edit")
    );

    let copy_count = pair.desk.list_conflicts().expect("conflicts").len();
    let saved = pair
        .desk
        .resolve_note_conflicts(id, &view.revision, merged)
        .is_ok();
    assert_eq!(copy_count, view.conflict_note_ids.len());
    assert!(!saved);
    pair.stop().await;
}

#[test]
fn archive_and_trash_undo_recheck_each_note() {
    use aeronote_app::NoteAction::{Archive, EmptyArchive, Trash, Unarchive};

    let dir = tempfile::tempdir().expect("vault");
    let engine = open(dir.path(), DeviceKind::Desktop, false);
    let first_id = create(&engine, "Same", "first").id();
    let second_id = create(&engine, "Same", "second").id();
    engine.toggle_pin(first_id).expect("pin");

    let archived = engine.apply_note_action(&[first_id, second_id], Archive, false);
    assert_eq!(archived.count(), 2);
    assert!(!engine.get_note(first_id).expect("first").frontmatter.pinned);
    assert_eq!(engine.undo_note_action(&archived), 2);
    assert!(engine.get_note(first_id).expect("first").frontmatter.pinned);
    assert!(
        !engine
            .get_note(second_id)
            .expect("second")
            .frontmatter
            .pinned
    );

    let stale = engine.apply_note_action(&[first_id, second_id], Archive, false);
    engine
        .update_note(edit(second_id, "later"))
        .expect("later edit");
    let _ = engine.apply_note_action(&[first_id], Unarchive, false);
    assert!(!engine.get_note(first_id).expect("first").frontmatter.pinned);
    assert_eq!(engine.undo_note_action(&stale), 0);

    let emptied = engine.apply_note_action(&[first_id, second_id], EmptyArchive, false);
    assert_eq!((emptied.count(), emptied.skipped), (1, 1));
    let _ = engine.apply_note_action(&[first_id], Trash, false);
    assert_eq!(engine.undo_note_action(&emptied), 1);
    assert_eq!(engine.undo_note_action(&emptied), 0);

    let notes = engine.list_notes(&NoteFilter::default()).expect("notes");
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id, second_id);
    assert_eq!(
        engine.get_note(notes[0].id).expect("restored").body.trim(),
        "later"
    );
    engine.shutdown();
}

#[tokio::test]
async fn private_conflicts_follow_the_current_mcp_session_permission() {
    let pair = Pair::new().await;
    let (id, copy) = overlapping_edits(&pair, true).await;
    let agent = pair.desk.for_agent();
    assert_eq!(agent.list_conflicts().expect("public only"), Vec::new());
    assert!(matches!(
        agent.resolve_conflict(copy, ConflictResolution::KeepLocal),
        Err(DomainError::AccessDenied(_))
    ));
    pair.desk
        .set_mcp_private_vault_access(true)
        .expect("grant session");
    assert_eq!(agent.list_conflicts().expect("allowed").len(), 1);
    pair.desk
        .set_mcp_private_vault_access(false)
        .expect("revoke");
    assert_eq!(agent.list_conflicts().expect("revoked"), Vec::new());
    assert!(matches!(
        agent.resolve_conflict(copy, ConflictResolution::KeepRemote),
        Err(DomainError::AccessDenied(_))
    ));
    let review = pair
        .desk
        .inline_conflict_view(id)
        .expect("still unresolved");
    assert_eq!(review.conflict_note_ids, [copy]);
    assert!(pair.desk.lock_vault());
    assert!(
        pair.desk
            .resolve_note_conflicts(id, &review.revision, "late".into())
            .is_err()
    );
    pair.desk.unlock_vault("1234").expect("unlock");
    assert!(pair.desk.has_conflicts(id).expect("preserved"));
    pair.stop().await;
}

#[tokio::test]
async fn unreadable_copy_blocks_resolution_and_a_review_can_only_be_saved_once() {
    let pair = Pair::new().await;
    let (id, copy) = overlapping_edits(&pair, false).await;
    let engine = &pair.desk;
    let review = engine.inline_conflict_view(id).expect("review");
    let path = engine
        .vault_path()
        .join(engine.get_note(copy).expect("copy").filename);
    let bytes = std::fs::read(&path).expect("copy bytes");
    std::fs::write(&path, [0xff]).expect("unreadable markdown");
    assert!(matches!(
        engine.resolve_note_conflicts(id, &review.revision, "invalid".into()),
        Err(DomainError::StorageFailure(_))
    ));
    assert_eq!(
        engine.get_note(id).expect("untouched").body,
        "Intro\nphone\nEnd\n"
    );
    assert_eq!(std::fs::read(&path).expect("still present"), [0xff]);
    std::fs::write(path, bytes).expect("repair");
    engine
        .resolve_note_conflicts(id, &review.revision, "first".into())
        .expect("first save");
    assert!(matches!(
        engine.resolve_note_conflicts(id, &review.revision, "second".into()),
        Err(DomainError::OptimisticLockFailed { .. })
    ));
    assert_eq!(engine.get_note(id).expect("saved").body.trim_end(), "first");
    pair.stop().await;
}
