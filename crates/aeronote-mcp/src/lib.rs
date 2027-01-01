#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]

//! Official Rust Model Context Protocol (`rmcp`) server exposing full read/write tools,
//! vault resources, activity audit trail, and fail-closed Private Vault enforcement.

pub mod backend;
pub mod http;
pub mod params;
pub mod server;

use std::path::PathBuf;

use aeronote_app::domain::{DomainError, DomainResult};
use rmcp::ServiceExt;

pub use backend::{McpBackend, handle_direct_action, handle_ipc_mcp_forward};
pub use http::{McpHttpHandle, start_http_server};
pub use server::AeroNoteMcpServer;

/// Runs the official `rmcp` server over `stdio`, transparently attaching to an already
/// running `AeroNote` desktop process via IPC if available, or opening `vault_path` directly.
pub async fn serve_stdio(vault_path: PathBuf, ipc_endpoint: PathBuf) -> DomainResult<()> {
    let backend = McpBackend::connect_or_open(vault_path, ipc_endpoint, "stdio").await?;
    let engine_to_shutdown = match &backend {
        McpBackend::Direct { engine, .. } => Some(engine.clone()),
        McpBackend::Ipc { .. } => None,
    };
    let server = AeroNoteMcpServer::new(backend);
    let running = server
        .serve(rmcp::transport::io::stdio())
        .await
        .map_err(|e| DomainError::IpcFailure(format!("MCP stdio handshake failed: {e}")))?;
    let res = running
        .waiting()
        .await
        .map(|_| ())
        .map_err(|e| DomainError::IpcFailure(format!("MCP stdio server error: {e}")));
    if let Some(engine) = engine_to_shutdown {
        engine.shutdown();
    }
    res
}

#[cfg(test)]
mod tests {
    use aeronote_app::crypto::KdfParams;
    use aeronote_app::domain::DeviceKind;
    use aeronote_app::{AeroNoteEngine, CreateNoteRequest, EngineOptions};
    use rmcp::ServiceExt;
    use rmcp::model::{CallToolRequestParams, ReadResourceRequestParams};
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    fn test_engine(dir: &std::path::Path) -> AeroNoteEngine {
        AeroNoteEngine::open_with_options(&EngineOptions {
            vault_path: dir.to_path_buf(),
            device_kind: DeviceKind::Desktop,
            enable_watcher: false,
            enable_auto_lock: false,
            kdf_params: KdfParams {
                argon2_version: 0x13,
                memory_kib: 1_024,
                time_cost: 1,
                parallelism: 1,
            },
        })
        .expect("open test engine")
    }

    fn extract_json(result: &rmcp::model::CallToolResult) -> Value {
        let text = result
            .content
            .first()
            .and_then(|c| c.as_text())
            .map(|t| t.text.as_str())
            .expect("text content block");
        serde_json::from_str(text).expect("valid JSON tool payload")
    }

    async fn connect(
        backend: McpBackend,
    ) -> (
        rmcp::service::RunningService<rmcp::RoleClient, ()>,
        tokio::task::JoinHandle<()>,
    ) {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let task = tokio::spawn(async move {
            let svc = AeroNoteMcpServer::new(backend)
                .serve(server_io)
                .await
                .expect("serve");
            svc.waiting().await.expect("MCP server");
        });
        (().serve(client_io).await.expect("client"), task)
    }

    fn tool(name: &'static str, args: Value) -> CallToolRequestParams {
        let Value::Object(arguments) = args else {
            panic!("expected tool arguments");
        };
        CallToolRequestParams::new(name).with_arguments(arguments)
    }

    fn assert_denied(error: rmcp::ServiceError) {
        let rmcp::ServiceError::McpError(data) = error else {
            panic!("unexpected failure: {error}")
        };
        assert_eq!(data.code, rmcp::model::ErrorCode::INVALID_REQUEST);
        assert!(
            data.message.starts_with("ACCESS_DENIED:"),
            "{}",
            data.message
        );
    }

    #[allow(clippy::too_many_lines)]
    #[tokio::test]
    async fn end_to_end_jsonrpc_tools_resources_and_audit_log() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        engine
            .update_settings(|s| s.mcp_allow_writes = true)
            .expect("enable mcp writes for end-to-end tool test");

        let (client, server_task) = connect(McpBackend::Direct {
            engine: engine.clone(),
            client_label: "test-stdio".into(),
        })
        .await;
        let tools = client.list_all_tools().await.expect("list_tools");
        let mut names: Vec<_> = tools.iter().map(|t| t.name.as_ref()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "append_to_note",
                "create_note",
                "delete_note",
                "list_conflicts",
                "list_notes",
                "patch_note",
                "read_note",
                "resolve_conflict",
                "search_notes",
                "set_tags",
                "toggle_done",
                "toggle_pin",
                "update_note",
                "vault_stats"
            ]
        );
        assert!(tools.iter().all(|t| t.input_schema["type"] == "object"));

        let resources = client.list_all_resources().await.expect("list_resources");
        let mut uris: Vec<_> = resources.iter().map(|r| r.uri.as_str()).collect();
        uris.sort_unstable();
        assert_eq!(
            uris,
            ["aeronote://notes", "aeronote://status", "aeronote://tags"]
        );
        let templates = client
            .list_all_resource_templates()
            .await
            .expect("list_templates");
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].uri_template, "aeronote://notes/{id}");

        let created = client
            .call_tool(tool(
                "create_note",
                json!({
                    "title": "MCP Integration Note",
                    "content": "Initial line.\n- [ ] Ship Phase 2",
                    "tags": ["mcp", "rust"],
                    "pinned": false,
                    "done": false
                }),
            ))
            .await
            .expect("create_note");
        let note_id = extract_json(&created)["id"]
            .as_str()
            .expect("id")
            .to_owned();
        assert!(
            engine
                .get_note_by_key(&note_id, false)
                .expect("created")
                .to_summary()
                .agent_written
        );

        // Patch checklist item 0 -> checked
        let patched = client
            .call_tool(tool(
                "patch_note",
                json!({ "id": note_id, "toggle_task_index": 0 }),
            ))
            .await
            .expect("patch_note");
        assert!(
            extract_json(&patched)["note"]["body"]
                .as_str()
                .expect("body")
                .contains("- [x] Ship Phase 2")
        );

        // Append text + search via SQLite FTS5
        client
            .call_tool(tool(
                "append_to_note",
                json!({ "id": note_id, "text": "UniqueTokenDelta" }),
            ))
            .await
            .expect("append_to_note");

        let searched = client
            .call_tool(tool("search_notes", json!({ "query": "UniqueTokenDelta" })))
            .await
            .expect("search_notes");
        let hits = extract_json(&searched);
        assert_eq!(hits["count"], 1);
        assert_eq!(hits["hits"][0]["note"]["id"], note_id);

        // Read canonical `.md` via `aeronote://notes/{id}` resource
        let res = client
            .read_resource(ReadResourceRequestParams::new(format!(
                "aeronote://notes/{note_id}"
            )))
            .await
            .expect("read_resource note");
        let rmcp::model::ResourceContents::TextResourceContents { text: md_text, .. } =
            res.contents.first().expect("contents")
        else {
            panic!("expected text resource");
        };
        assert!(md_text.starts_with("---\n"));
        assert!(md_text.contains("UniqueTokenDelta"));

        // Verify live audit ring buffer recorded invocations
        let audit = engine.recent_mcp_audit(16);
        assert!(audit.iter().any(|entry| entry.tool == "create_note"
            && entry.target.as_deref() == Some("MCP Integration Note")));
        assert!(
            audit
                .iter()
                .filter(|entry| entry.tool == "search_notes")
                .all(|entry| entry.target.is_none())
        );
        for action in [
            "create_note",
            "patch_note",
            "append_to_note",
            "search_notes",
            "resource:note_by_id",
        ] {
            assert!(
                audit
                    .iter()
                    .any(|e| e.tool == action && e.client == "test-stdio" && e.success),
                "{action}"
            );
        }

        drop(client);
        server_task.await.expect("MCP task");
        engine.shutdown();
    }

    #[allow(clippy::too_many_lines)]
    #[tokio::test]
    async fn private_vault_fails_closed_and_read_only_blocks_writes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());

        // Setup vault, create 1 public and 1 private note
        let public_note = engine
            .create_note(CreateNoteRequest {
                title: "Public Spec".to_owned(),
                content: "Open text".to_owned(),
                tags: vec!["public".to_owned()],
                pinned: false,
                done: false,
                private: false,
            })
            .expect("create public");

        engine.setup_vault("4829").expect("setup vault");
        let priv_note = engine
            .create_note(CreateNoteRequest {
                title: "Secret Credentials".to_owned(),
                content: "SuperSecretVaultToken".to_owned(),
                tags: vec!["secret".to_owned()],
                pinned: false,
                done: false,
                private: true,
            })
            .expect("create private");

        let (client, server_task) = connect(McpBackend::Direct {
            engine: engine.clone(),
            client_label: "security-test".into(),
        })
        .await;
        let read = || tool("read_note", json!({ "id_or_filename": priv_note.id() }));
        let resource =
            || ReadResourceRequestParams::new(format!("aeronote://notes/{}", priv_note.id()));

        // Even while the vault is unlocked, private notes stay blocked until MCP access is granted.
        assert_denied(client.call_tool(read()).await.expect_err("private read"));
        assert_denied(
            client
                .read_resource(resource())
                .await
                .expect_err("raw markdown"),
        );
        assert_denied(
            client
                .call_tool(tool("list_notes", json!({"include_private":true})))
                .await
                .expect_err("private list"),
        );
        let public = client
            .call_tool(tool("list_notes", json!({})))
            .await
            .expect("public list");
        let list = extract_json(&public);
        assert_eq!(list["count"], 1);
        assert_eq!(list["notes"][0]["id"], public_note.id().to_string());

        engine.set_mcp_private_vault_access(true).expect("opt in");
        let allowed = client.call_tool(read()).await.expect("opted in");
        assert_eq!(
            extract_json(&allowed)["note"]["body"],
            "SuperSecretVaultToken"
        );
        client
            .read_resource(resource())
            .await
            .expect("opted-in resource");
        let audit = engine.recent_mcp_audit(16);
        assert!(
            audit
                .iter()
                .any(|entry| entry.tool == "read_note" && entry.success)
        );
        assert!(audit.iter().all(|entry| entry.target.is_none()));
        assert!(audit.iter().any(|entry| entry.outcome == "access_denied"));
        assert!(audit.iter().any(|entry| entry.tool == "list_notes"
            && entry.outcome == "private_access_denied"
            && !entry.success));
        assert!(engine.lock_vault());
        assert_denied(client.call_tool(read()).await.expect_err("revoked"));
        assert_denied(
            client
                .read_resource(resource())
                .await
                .expect_err("revoked resource"),
        );

        // Toggle write access on and back off on the same connection to confirm live enforcement.
        let write = || tool("create_note", json!({"title":"Attempt","content":"body"}));
        assert_denied(
            client
                .call_tool(write())
                .await
                .expect_err("default read-only"),
        );
        engine
            .update_settings(|s| s.mcp_allow_writes = true)
            .expect("enable");
        client.call_tool(write()).await.expect("allowed");
        engine
            .update_settings(|s| s.mcp_allow_writes = false)
            .expect("disable");
        assert_denied(
            client
                .call_tool(write())
                .await
                .expect_err("read-only again"),
        );
        let listed = client
            .call_tool(tool("list_notes", json!({})))
            .await
            .expect("list after writes");
        assert_eq!(extract_json(&listed)["count"], 2);

        drop(client);
        server_task.await.expect("MCP task");
        engine.shutdown();
    }

    async fn post(addr: std::net::SocketAddr, auth: &str, body: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\n{auth}Accept: application/json, text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.expect("write");
        let mut response = String::new();
        stream.read_to_string(&mut response).await.expect("read");
        response
    }

    #[tokio::test]
    async fn loopback_streamable_http_enforces_bearer_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let handle = start_http_server(engine.clone(), 0, "super-secret-token".to_owned())
            .await
            .expect("start http server");

        assert!(handle.local_addr().ip().is_loopback());

        for auth in ["", "Authorization: Bearer wrong\r\n"] {
            let response = post(handle.local_addr(), auth, "{}").await;
            assert!(response.starts_with("HTTP/1.1 401"), "{response}");
        }

        // Valid bearer token + valid JSON-RPC initialize succeeds (200 OK)
        let init_body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-http-client", "version": "0.1" }
            }
        })
        .to_string();
        let response = post(
            handle.local_addr(),
            "Authorization: Bearer super-secret-token\r\n",
            &init_body,
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("aeronote"));

        handle.shutdown().await;
        engine.shutdown();
    }

    #[tokio::test]
    async fn ipc_attached_mcp_updates_live_engine_and_emits_events() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        engine
            .update_settings(|s| s.mcp_allow_writes = true)
            .expect("enable mcp writes for IPC write test");
        let mut events = engine.subscribe();

        let sock = dir.path().join("mcp-attach.sock");
        let ipc_server = aeronote_app::IpcServer::bind(&sock)
            .await
            .expect("bind ipc");

        let engine_for_ipc = engine.clone();
        let ipc_task = tokio::spawn(async move {
            for _ in 0..3 {
                let eng = engine_for_ipc.clone();
                ipc_server
                    .accept_one(move |req| async move {
                        match req {
                            aeronote_app::IpcRequest::Ping => aeronote_app::IpcResponse::Ok {
                                payload: json!({ "pong": true }),
                            },
                            aeronote_app::IpcRequest::McpForward { action, params } => {
                                handle_ipc_mcp_forward(&eng, &action, params)
                            }
                            _ => aeronote_app::IpcResponse::Error {
                                code: "unsupported".to_owned(),
                                message: "unsupported".to_owned(),
                            },
                        }
                    })
                    .await
                    .expect("IPC request");
            }
        });

        let backend = McpBackend::connect_or_open(dir.path().to_path_buf(), sock, "stdio-attached")
            .await
            .expect("attach via ipc");
        assert!(matches!(backend, McpBackend::Ipc { .. }));

        let (client, server_task) = connect(backend).await;
        let created = client
            .call_tool(tool(
                "create_note",
                json!({
                    "title": "IPC Attached Note",
                    "content": "Live GPUI update test",
                    "tags": ["ipc"]
                }),
            ))
            .await
            .expect("create via ipc");
        let created_id = extract_json(&created)["id"]
            .as_str()
            .expect("id")
            .to_owned();

        // Live desktop engine immediately received NoteCreated event!
        let ev = events.recv().await.expect("event");
        assert!(
            matches!(ev, aeronote_app::domain::EngineEvent::NoteCreated { id } if id.to_string() == created_id)
        );

        let stats = client
            .call_tool(CallToolRequestParams::new("vault_stats"))
            .await
            .expect("vault_stats");
        assert_eq!(extract_json(&stats)["stats"]["active_count"], 1);

        drop(client);
        server_task.await.expect("MCP task");
        ipc_task.await.expect("IPC task");
        engine.shutdown();
    }
}
