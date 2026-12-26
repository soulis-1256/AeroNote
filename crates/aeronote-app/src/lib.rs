#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]

//! Unified `AeroNoteEngine` application facade, broadcast event bus, Private Vault
//! lifecycle management, and single-instance local IPC for `AeroNote`.

mod autosync;
mod trash;
pub use config::WindowPreference;
pub use trash::TrashItem;
pub mod config;
pub mod engine;
pub mod ipc;
pub mod sync_bridge;
pub mod vault;

pub use aeronote_crypto as crypto;
pub use aeronote_domain as domain;
pub use aeronote_storage as storage;
pub use aeronote_sync as sync;
pub use config::{
    AppSettings, DeviceIdentityConfig, PairedPeerRecord, PeersConfig, ThemeMode, default_vault_dir,
};
pub use engine::{
    AeroNoteEngine, AttachmentData, CreateNoteRequest, EngineOptions, McpAuditEntry, NotePatch,
    TagOperation, UpdateNoteRequest,
};
pub use ipc::{IpcRequest, IpcResponse, IpcServer, default_ipc_endpoint, send_ipc_request};
pub use vault::PrivateVaultManager;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use aeronote_crypto::KdfParams;
    use aeronote_domain::{
        ConflictResolution, DomainError, EngineEvent, Frontmatter, NoteFilter, NoteKind,
        NoteRepository, NoteScopeFilter,
    };

    use super::*;

    fn test_options(dir: &std::path::Path) -> EngineOptions {
        EngineOptions {
            vault_path: dir.to_path_buf(),
            device_kind: aeronote_domain::DeviceKind::Desktop,
            enable_watcher: true,
            enable_auto_lock: true,
            kdf_params: KdfParams {
                argon2_version: 0x13,
                memory_kib: 1_024,
                time_cost: 1,
                parallelism: 1,
            },
        }
    }

    #[tokio::test]
    async fn public_crud_search_and_external_edit_reload() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = AeroNoteEngine::open_with_options(&test_options(dir.path())).expect("open");
        let mut events = engine.subscribe();

        let created = engine
            .create_note(CreateNoteRequest {
                title: "Japan in spring".to_owned(),
                content: "Travel plan.\n\n- [ ] Book flight\n- [ ] Reserve ryokan\n".to_owned(),
                tags: vec!["travel".to_owned(), "journal".to_owned()],
                pinned: true,
                done: false,
                private: false,
            })
            .expect("create public");

        let ev = events.recv().await.expect("created event");
        assert!(matches!(ev, EngineEvent::NoteCreated { id } if id == created.id()));

        let patched = engine
            .patch_note(created.id(), NotePatch::ToggleChecklistItem { index: 0 })
            .expect("toggle task");
        assert!(patched.body.contains("- [x] Book flight"));

        let hits = engine
            .search_notes("ryokan", &NoteFilter::default())
            .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].note.id, created.id());
        assert_eq!(hits[0].note.task_done, 1);
        assert_eq!(hits[0].note.task_total, 2);

        // Genuine external disk edit triggers EngineEvent::ExternalChangeReloaded
        tokio::time::sleep(Duration::from_millis(80)).await;
        let md_path = dir.path().join(&created.filename);
        let mut raw = fs::read_to_string(&md_path).expect("read md");
        raw.push_str("\nEdited externally in Neovim: Kyoto bamboo forest.\n");
        fs::write(&md_path, raw).expect("external edit");

        let reloaded = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match events.recv().await {
                    Ok(EngineEvent::ExternalChangeReloaded { id }) if id == created.id() => {
                        return true;
                    }
                    Ok(_) => {}
                    Err(_) => return false,
                }
            }
        })
        .await
        .expect("timed out waiting for external reload");
        assert!(reloaded);

        let ext_hits = engine
            .search_notes("bamboo", &NoteFilter::default())
            .expect("search external edit");
        assert_eq!(ext_hits.len(), 1);

        engine.shutdown();
    }

    #[tokio::test]
    async fn private_vault_lock_unlock_pin_rotation_and_fail_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = AeroNoteEngine::open_with_options(&test_options(dir.path())).expect("open");

        let public_note = engine
            .create_note(CreateNoteRequest {
                title: "Public note".to_owned(),
                content: "Visible everywhere.".to_owned(),
                tags: vec![],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create public");

        assert!(!engine.is_vault_initialized().expect("init check"));
        assert!(!engine.is_vault_unlocked());
        assert!(matches!(
            engine.create_note(CreateNoteRequest {
                title: "Locked attempt".to_owned(),
                content: "nope".to_owned(),
                tags: vec![],
                pinned: false,
                done: false,
                private: true,
            }),
            Err(DomainError::VaultLocked)
        ));

        engine.setup_vault("4829").expect("setup vault");
        assert!(engine.is_vault_unlocked());
        assert!(!engine.is_mcp_private_vault_access_allowed());

        let secret = engine
            .create_note(CreateNoteRequest {
                title: "Birthday surprise".to_owned(),
                content: "Secret plans for Mira.".to_owned(),
                tags: vec!["personal".to_owned()],
                pinned: true,
                done: false,
                private: true,
            })
            .expect("create private");
        assert!(secret.is_private());
        let enc_path = dir.path().join(&secret.filename);
        let raw_cipher = fs::read(&enc_path).expect("read enc");
        assert!(!String::from_utf8_lossy(&raw_cipher).contains("Mira"));

        engine
            .set_mcp_private_vault_access(true)
            .expect("grant mcp vault");
        assert!(engine.is_mcp_private_vault_access_allowed());

        assert!(engine.lock_vault());
        assert!(!engine.is_vault_unlocked());
        assert!(!engine.is_mcp_private_vault_access_allowed());
        assert!(matches!(
            engine.get_note(secret.id()),
            Err(DomainError::VaultLocked)
        ));

        engine
            .change_vault_pin("4829", "90210")
            .expect("rotate pin");
        assert!(matches!(
            engine.unlock_vault("4829"),
            Err(DomainError::InvalidPin)
        ));
        let count = engine.unlock_vault("90210").expect("unlock new pin");
        assert_eq!(count, 1);
        assert!(!engine.is_mcp_private_vault_access_allowed());

        let loaded_secret = engine.get_note(secret.id()).expect("read unlocked secret");
        assert_eq!(loaded_secret.title(), "Birthday surprise");
        assert!(loaded_secret.body.contains("Mira"));

        let public_list = engine
            .list_notes(&NoteFilter {
                scope: NoteScopeFilter::PublicOnly,
                ..NoteFilter::default()
            })
            .expect("list public");
        assert_eq!(public_list.len(), 1);
        assert_eq!(public_list[0].id, public_note.id());

        engine.shutdown();
    }

    #[tokio::test]
    async fn local_ipc_toggle_and_single_instance_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = dir.path().join("aeronote-test.sock");
        let server = IpcServer::bind(&sock).await.expect("bind ipc");

        assert!(IpcServer::bind(&sock).await.is_err());

        let server_task = tokio::spawn(async move {
            server
                .accept_one(|req| async move {
                    match req {
                        IpcRequest::Toggle { expanded } => IpcResponse::Ok {
                            payload: serde_json::json!({ "toggled_expanded": expanded }),
                        },
                        other => IpcResponse::Error {
                            code: "unexpected".to_owned(),
                            message: format!("{other:?}"),
                        },
                    }
                })
                .await
                .expect("accept_one");
        });

        let resp = send_ipc_request(&sock, &IpcRequest::Toggle { expanded: true })
            .await
            .expect("send ipc");
        server_task.await.expect("server join");

        assert_eq!(
            resp,
            IpcResponse::Ok {
                payload: serde_json::json!({ "toggled_expanded": true })
            }
        );
    }

    #[tokio::test]
    async fn conflict_listing_and_merge_resolution() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = AeroNoteEngine::open_with_options(&test_options(dir.path())).expect("open");

        let orig = engine
            .create_note(CreateNoteRequest {
                title: "Roadmap".to_owned(),
                content: "Release on Thursday.".to_owned(),
                tags: vec!["work".to_owned()],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create orig");

        let mut conflict_fm =
            Frontmatter::new("Roadmap", vec!["work".to_owned()], chrono::Utc::now());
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

        engine.shutdown();
    }

    #[tokio::test]
    async fn two_disk_engines_pair_and_sync_public_and_locked_private_vault() {
        let dir_a = tempfile::tempdir().expect("dir_a");
        let dir_b = tempfile::tempdir().expect("dir_b");
        let engine_a =
            AeroNoteEngine::open_with_options(&test_options(dir_a.path())).expect("open a");
        let engine_b =
            AeroNoteEngine::open_with_options(&test_options(dir_b.path())).expect("open b");

        let peer_a = engine_a.start_lan_sync(false).await.expect("start a");
        let peer_b = engine_b.start_lan_sync(false).await.expect("start b");
        tokio::time::sleep(Duration::from_millis(50)).await;
        let addrs_a = engine_a.lan_direct_addrs();

        // Create a public note and an encrypted private note on Device A, then lock Device A's vault
        let pub_note = engine_a
            .create_note(CreateNoteRequest {
                title: "Weekend hikes".to_owned(),
                content: "Mount Olympus trail.\n- [ ] Pack headlamp\n".to_owned(),
                tags: vec!["outdoors".to_owned()],
                pinned: true,
                done: false,
                private: false,
            })
            .expect("create public");
        engine_a.setup_vault("7391").expect("setup vault a");
        let priv_note = engine_a
            .create_note(CreateNoteRequest {
                title: "Passport backup".to_owned(),
                content: "Safe combo 44-12-89.".to_owned(),
                tags: vec!["docs".to_owned()],
                pinned: false,
                done: false,
                private: true,
            })
            .expect("create private");
        assert!(engine_a.lock_vault());
        assert!(!engine_a.is_vault_unlocked());
        assert!(!engine_b.is_vault_unlocked());

        // Pair Device B -> Device A via QR code and sync while BOTH vaults are locked!
        let qr = engine_a.start_qr_pairing().expect("start qr");
        let paired = engine_b
            .pair_with_qr(&qr.uri, Some(addrs_a.clone()))
            .await
            .expect("pair qr");
        assert_eq!(paired.id, peer_a);
        assert!(engine_a.is_peer_paired(&peer_b).expect("a paired b"));

        let summary = engine_b
            .sync_with_peer(&peer_a, Some(addrs_a))
            .await
            .expect("sync b -> a");
        assert!(summary.files_pulled >= 3); // public .md + private .md.enc + private/vault.key

        // Public note is immediately readable & indexed on Device B
        let synced_pub = engine_b.get_note(pub_note.id()).expect("read synced pub");
        assert_eq!(synced_pub.title(), "Weekend hikes");
        assert!(synced_pub.body.contains("Pack headlamp"));

        // Private note is STILL locked on Device B until unlocked with PIN "7391"
        assert!(matches!(
            engine_b.get_note(priv_note.id()),
            Err(DomainError::VaultLocked)
        ));
        let decrypted_count = engine_b.unlock_vault("7391").expect("unlock synced vault");
        assert_eq!(decrypted_count, 1);
        let synced_priv = engine_b.get_note(priv_note.id()).expect("read synced priv");
        assert_eq!(synced_priv.title(), "Passport backup");
        assert!(synced_priv.body.contains("44-12-89"));

        engine_a.stop_lan_sync().await;
        engine_b.stop_lan_sync().await;
        engine_a.shutdown();
        engine_b.shutdown();
    }
}
