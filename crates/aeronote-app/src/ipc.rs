use std::path::{Path, PathBuf};

use aeronote_domain::{DomainError, DomainResult};
use interprocess::local_socket::tokio::prelude::*;
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use interprocess::local_socket::{ListenerOptions, Name};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Local single-instance IPC requests sent by `aeronote toggle` and `aeronote mcp --stdio`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "command")]
pub enum IpcRequest {
    /// Health / single-instance check.
    Ping,
    /// Toggle window visibility (compact tray popover or centered expanded studio).
    Toggle {
        /// `true` for `aeronote toggle --expanded`, `false` for compact popover.
        expanded: bool,
    },
    /// Explicitly show the window in compact or expanded mode.
    Show {
        /// `true` for expanded studio.
        expanded: bool,
    },
    /// Hide the desktop window.
    Hide,
    /// Forward an MCP tool or resource operation to the live running desktop engine.
    McpForward {
        /// Operation name (e.g. `list_notes`, `create_note`, `read_resource`).
        action: String,
        /// JSON arguments.
        params: serde_json::Value,
    },
}

/// Response returned by the running `AeroNote` desktop IPC server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum IpcResponse {
    /// Request succeeded with optional structured JSON payload.
    Ok {
        /// Result data.
        payload: serde_json::Value,
    },
    /// Request failed with a structured error.
    Error {
        /// Error classification.
        code: String,
        /// Human-readable error message.
        message: String,
    },
}

/// Returns the default local IPC socket path:
/// - Linux/Unix: `$XDG_RUNTIME_DIR/aeronote.sock` (fallback `$HOME/.local/state/aeronote.sock`).
/// - Windows: named pipe `aeronote`.
#[must_use]
pub fn default_ipc_endpoint() -> PathBuf {
    #[cfg(unix)]
    {
        if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR")
            && !runtime_dir.trim().is_empty()
        {
            return PathBuf::from(runtime_dir).join("aeronote.sock");
        }
        if let Some(state_dir) = dirs::state_dir().or_else(dirs::data_local_dir) {
            return state_dir.join("aeronote").join("aeronote.sock");
        }
        PathBuf::from("aeronote.sock")
    }
    #[cfg(windows)]
    {
        PathBuf::from("aeronote")
    }
}

fn make_socket_name(endpoint: &Path) -> DomainResult<Name<'static>> {
    #[cfg(unix)]
    {
        endpoint
            .to_path_buf()
            .to_fs_name::<GenericFilePath>()
            .map_err(|e| DomainError::IpcFailure(format!("invalid unix socket path: {e}")))
    }
    #[cfg(windows)]
    {
        let raw = endpoint.to_str().unwrap_or("aeronote");
        let pipe_name = if raw.contains(['\\', '/', ':']) {
            let hash = blake3::hash(raw.as_bytes()).to_hex();
            format!("aeronote-{}", &hash[..16])
        } else {
            raw.to_owned()
        };
        pipe_name
            .to_ns_name::<GenericNamespaced>()
            .map_err(|e| DomainError::IpcFailure(format!("invalid windows pipe name: {e}")))
    }
}

/// Single-instance async local socket server.
pub struct IpcServer {
    listener: interprocess::local_socket::tokio::Listener,
    endpoint: PathBuf,
}

impl std::fmt::Debug for IpcServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IpcServer")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl IpcServer {
    /// Binds the single-instance IPC socket, cleaning up stale Unix socket files if no
    /// live instance answers a `Ping`.
    // Async on Unix to probe stale socket files before unlinking.
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    pub async fn bind(endpoint: impl Into<PathBuf>) -> DomainResult<Self> {
        let endpoint = endpoint.into();

        #[cfg(unix)]
        {
            if let Some(parent) = endpoint.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    DomainError::IpcFailure(format!("failed to create socket parent dir: {e}"))
                })?;
            }
            if endpoint.exists() {
                let probe_name = make_socket_name(&endpoint)?;
                let probe = tokio::time::timeout(
                    std::time::Duration::from_millis(250),
                    interprocess::local_socket::tokio::Stream::connect(probe_name),
                )
                .await;
                if matches!(probe, Ok(Ok(_))) {
                    return Err(DomainError::IpcFailure(
                        "another AeroNote instance is already listening on IPC".to_owned(),
                    ));
                }
                let _ = std::fs::remove_file(&endpoint);
            }
        }

        let name = make_socket_name(&endpoint)?;
        let listener = ListenerOptions::new()
            .name(name)
            .create_tokio()
            .map_err(|e| DomainError::IpcFailure(format!("failed to bind IPC listener: {e}")))?;

        Ok(Self { listener, endpoint })
    }

    /// Returns the bound endpoint path/name.
    #[must_use]
    pub fn endpoint(&self) -> &Path {
        &self.endpoint
    }

    /// Accepts the next client connection and processes one JSON-line request using `handler`.
    ///
    /// Empty probe connections (closed immediately without payload) are ignored cleanly.
    pub async fn accept_one<F, Fut>(&self, handler: F) -> DomainResult<()>
    where
        F: FnOnce(IpcRequest) -> Fut,
        Fut: std::future::Future<Output = IpcResponse>,
    {
        loop {
            let stream = self
                .listener
                .accept()
                .await
                .map_err(|e| DomainError::IpcFailure(format!("IPC accept failed: {e}")))?;
            let (reader_half, mut writer_half) = tokio::io::split(stream);
            let mut reader = BufReader::new(reader_half);
            let mut line = String::new();
            let bytes_read = reader
                .read_line(&mut line)
                .await
                .map_err(|e| DomainError::IpcFailure(format!("IPC read failed: {e}")))?;
            if bytes_read == 0 || line.trim().is_empty() {
                continue;
            }

            let response = match serde_json::from_str::<IpcRequest>(line.trim()) {
                Ok(req) => handler(req).await,
                Err(err) => IpcResponse::Error {
                    code: "invalid_request".to_owned(),
                    message: format!("malformed IPC request: {err}"),
                },
            };

            let mut encoded = serde_json::to_vec(&response).map_err(|e| {
                DomainError::IpcFailure(format!("failed to encode IPC response: {e}"))
            })?;
            encoded.push(b'\n');
            writer_half
                .write_all(&encoded)
                .await
                .map_err(|e| DomainError::IpcFailure(format!("IPC write failed: {e}")))?;
            writer_half
                .flush()
                .await
                .map_err(|e| DomainError::IpcFailure(format!("IPC flush failed: {e}")))?;
            return Ok(());
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&self.endpoint);
        }
    }
}

/// Connects to a running `AeroNote` IPC server, sends one request, and returns its response.
pub async fn send_ipc_request(endpoint: &Path, request: &IpcRequest) -> DomainResult<IpcResponse> {
    let name = make_socket_name(endpoint)?;
    let stream = interprocess::local_socket::tokio::Stream::connect(name)
        .await
        .map_err(|e| DomainError::IpcFailure(format!("IPC connect failed: {e}")))?;

    let (reader_half, mut writer_half) = tokio::io::split(stream);
    let mut encoded = serde_json::to_vec(request)
        .map_err(|e| DomainError::IpcFailure(format!("failed to encode IPC request: {e}")))?;
    encoded.push(b'\n');
    writer_half
        .write_all(&encoded)
        .await
        .map_err(|e| DomainError::IpcFailure(format!("IPC request write failed: {e}")))?;
    writer_half
        .flush()
        .await
        .map_err(|e| DomainError::IpcFailure(format!("IPC request flush failed: {e}")))?;

    let mut reader = BufReader::new(reader_half);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .await
        .map_err(|e| DomainError::IpcFailure(format!("IPC response read failed: {e}")))?;

    serde_json::from_str::<IpcResponse>(line.trim())
        .map_err(|e| DomainError::IpcFailure(format!("malformed IPC response: {e}")))
}
