#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]

//! Unified `AeroNoteEngine` application facade, broadcast event bus, Private Vault
//! lifecycle management, and single-instance local IPC for `AeroNote`.

mod actions;
pub use actions::{ActionReceipt, NoteAction};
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
    use super::*;
    use aeronote_domain::DomainError;

    #[tokio::test]
    async fn local_ipc_toggle_and_single_instance_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = dir.path().join("aeronote-test.sock");
        let server = IpcServer::bind(&sock).await.expect("bind ipc");

        assert!(matches!(
            IpcServer::bind(&sock).await,
            Err(DomainError::IpcFailure(_))
        ));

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
}
