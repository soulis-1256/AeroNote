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

    fn verify_agent_note(engine: &AeroNoteEngine, result: &rmcp::model::CallToolResult) -> String {
        let created = extract_json(result);
        let id = created["id"].as_str().expect("id");
        let note = engine.get_note_by_key(id, false).expect("created");
        assert!(note.to_summary().agent_written);
        id.to_owned()
    }

    #[allow(clippy::too_many_lines)]
    #[tokio::test]
    async fn end_to_end_jsonrpc_tools_resources_and_audit_log() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        engine
            .update_settings(|s| s.mcp_allow_writes = true)
            .expect("enable mcp writes for end-to-end tool test");

        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server = AeroNoteMcpServer::new(McpBackend::Direct {
            engine: engine.clone(),
            client_label: "test-stdio".to_owned(),
        });

        let server_task = tokio::spawn(async move {
            let svc = server.serve(server_io).await.expect("serve");
            let _ = svc.waiting().await;
        });

        let client = ().serve(client_io).await.expect("connect mcp client");

        // 1. Verify all 14 tools are registered with JSON Schemas
        let tools = client.list_all_tools().await.expect("list_tools");
        assert_eq!(tools.len(), 14, "expected all 14 documented MCP tools");

        // 2. Verify resources and resource templates
        let resources = client.list_all_resources().await.expect("list_resources");
        assert_eq!(resources.len(), 3);
        let templates = client
            .list_all_resource_templates()
            .await
            .expect("list_templates");
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].uri_template, "aeronote://notes/{id}");

        // 3. Create, read, append, patch, tag, pin, done, search
        let created = client
            .call_tool(
                CallToolRequestParams::new("create_note").with_arguments(
                    json!({
                        "title": "MCP Integration Note",
                        "content": "Initial line.\n- [ ] Ship Phase 2",
                        "tags": ["mcp", "rust"],
                        "pinned": false,
                        "done": false
                    })
                    .as_object()
                    .cloned()
                    .expect("obj"),
                ),
            )
            .await
            .expect("create_note");
        let note_id = verify_agent_note(&engine, &created);

        // Patch checklist item 0 -> checked
        let patched = client
            .call_tool(
                CallToolRequestParams::new("patch_note").with_arguments(
                    json!({ "id": note_id, "toggle_task_index": 0 })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await
            .expect("patch_note");
        assert!(
            extract_json(&patched)["note"]["body"]
                .as_str()
                .expect("body")
                .contains("- [x] Ship Phase 2")
        );

        // Append text + search via SQLite FTS5
        let _ = client
            .call_tool(
                CallToolRequestParams::new("append_to_note").with_arguments(
                    json!({ "id": note_id, "text": "UniqueTokenDelta" })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await
            .expect("append_to_note");

        let searched = client
            .call_tool(
                CallToolRequestParams::new("search_notes").with_arguments(
                    json!({ "query": "UniqueTokenDelta" })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await
            .expect("search_notes");
        assert_eq!(extract_json(&searched)["count"], 1);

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
        assert!(audit.len() >= 5);
        assert_eq!(audit[0].client, "test-stdio");

        drop(client);
        let _ = server_task.await;
        engine.shutdown();
    }

    #[allow(clippy::too_many_lines)]
    #[tokio::test]
    async fn private_vault_fails_closed_and_read_only_blocks_writes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());

        // Setup vault, create 1 public and 1 private note
        let _pub_note = engine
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

        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server = AeroNoteMcpServer::new(McpBackend::Direct {
            engine: engine.clone(),
            client_label: "security-test".to_owned(),
        });
        let server_task = tokio::spawn(async move {
            let svc = server.serve(server_io).await.expect("serve");
            let _ = svc.waiting().await;
        });
        let client = ().serve(client_io).await.expect("connect");

        // Vault is UNLOCKED, but MCP Private Vault opt-in is OFF -> MUST DENY!
        let denied_read = client
            .call_tool(
                CallToolRequestParams::new("read_note").with_arguments(
                    json!({ "id_or_filename": priv_note.id().to_string() })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await;
        assert!(denied_read.is_err(), "expected private read to fail closed");

        let denied_list = client
            .call_tool(
                CallToolRequestParams::new("list_notes").with_arguments(
                    json!({ "include_private": true })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await;
        assert!(denied_list.is_err(), "expected private list to fail closed");

        // Grant explicit MCP opt-in while unlocked -> now allowed!
        engine
            .set_mcp_private_vault_access(true)
            .expect("grant opt-in");
        let allowed_read = client
            .call_tool(
                CallToolRequestParams::new("read_note").with_arguments(
                    json!({ "id_or_filename": priv_note.id().to_string() })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await
            .expect("read allowed when unlocked + opted in");
        assert!(
            extract_json(&allowed_read)["note"]["body"]
                .as_str()
                .expect("body")
                .contains("SuperSecretVaultToken")
        );

        // Lock vault -> MUST IMMEDIATELY REVOKE MCP ACCESS!
        assert!(engine.lock_vault());
        let revoked_read = client
            .call_tool(
                CallToolRequestParams::new("read_note").with_arguments(
                    json!({ "id_or_filename": priv_note.id().to_string() })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await;
        assert!(
            revoked_read.is_err(),
            "locking vault must immediately revoke MCP access"
        );

        // Fresh defaults start in read-only mode and block write tools until opted in
        let blocked_default_write = client
            .call_tool(
                CallToolRequestParams::new("create_note").with_arguments(
                    json!({ "title": "Blocked Default", "content": "nope" })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await;
        assert!(
            blocked_default_write.is_err(),
            "write tool must fail under default read-only mode"
        );

        // Read-only mode blocks write tools even after toggling back off
        engine
            .update_settings(|s| s.mcp_allow_writes = true)
            .expect("enable writes");
        engine
            .update_settings(|s| s.mcp_allow_writes = false)
            .expect("set read-only");
        let blocked_write = client
            .call_tool(
                CallToolRequestParams::new("create_note").with_arguments(
                    json!({ "title": "Blocked", "content": "nope" })
                        .as_object()
                        .cloned()
                        .expect("obj"),
                ),
            )
            .await;
        assert!(
            blocked_write.is_err(),
            "write tool must fail in read-only mode"
        );

        drop(client);
        let _ = server_task.await;
        engine.shutdown();
    }

    #[tokio::test]
    async fn loopback_streamable_http_enforces_bearer_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = test_engine(dir.path());
        let handle = start_http_server(engine.clone(), 0, "super-secret-token".to_owned())
            .await
            .expect("start http server");

        assert!(handle.local_addr().ip().is_loopback());

        // Raw TCP HTTP POST without Authorization header must receive 401 Unauthorized
        let mut stream = tokio::net::TcpStream::connect(handle.local_addr())
            .await
            .expect("tcp connect");
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            handle.local_addr()
        );
        stream.write_all(req.as_bytes()).await.expect("write req");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.expect("read resp");
        assert!(
            resp.starts_with("HTTP/1.1 401"),
            "expected 401 Unauthorized without bearer token, got: {resp}"
        );

        // Wrong bearer token must also receive 401 Unauthorized
        let mut stream2 = tokio::net::TcpStream::connect(handle.local_addr())
            .await
            .expect("tcp connect 2");
        let req2 = format!(
            "POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer wrong\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            handle.local_addr()
        );
        stream2
            .write_all(req2.as_bytes())
            .await
            .expect("write req2");
        let mut resp2 = String::new();
        stream2
            .read_to_string(&mut resp2)
            .await
            .expect("read resp2");
        assert!(
            resp2.starts_with("HTTP/1.1 401"),
            "expected 401 Unauthorized with wrong token, got: {resp2}"
        );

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
        let mut stream3 = tokio::net::TcpStream::connect(handle.local_addr())
            .await
            .expect("tcp connect 3");
        let req3 = format!(
            "POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer super-secret-token\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            handle.local_addr(),
            init_body.len(),
            init_body
        );
        stream3
            .write_all(req3.as_bytes())
            .await
            .expect("write req3");
        let mut resp3 = String::new();
        stream3
            .read_to_string(&mut resp3)
            .await
            .expect("read resp3");
        assert!(
            resp3.starts_with("HTTP/1.1 200"),
            "expected 200 OK with valid bearer token, got: {resp3}"
        );
        assert!(resp3.contains("aeronote"));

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
                let _ = ipc_server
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
                    .await;
            }
        });

        let backend = McpBackend::connect_or_open(dir.path().to_path_buf(), sock, "stdio-attached")
            .await
            .expect("attach via ipc");
        assert!(matches!(backend, McpBackend::Ipc { .. }));

        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server = AeroNoteMcpServer::new(backend);
        let server_task = tokio::spawn(async move {
            let svc = server.serve(server_io).await.expect("serve");
            let _ = svc.waiting().await;
        });
        let client = ().serve(client_io).await.expect("connect");

        let created = client
            .call_tool(
                CallToolRequestParams::new("create_note").with_arguments(
                    json!({
                        "title": "IPC Attached Note",
                        "content": "Live GPUI update test",
                        "tags": ["ipc"]
                    })
                    .as_object()
                    .cloned()
                    .expect("obj"),
                ),
            )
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
        let _ = server_task.await;
        let _ = ipc_task.await;
        engine.shutdown();
    }
}
