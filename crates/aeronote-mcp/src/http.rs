use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use aeronote_app::AeroNoteEngine;
use aeronote_app::domain::{DomainError, DomainResult};
use axum::Router;
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::backend::McpBackend;
use crate::server::AeroNoteMcpServer;

/// Running loopback-only Streamable HTTP MCP server handle (`127.0.0.1:<port>/mcp`).
pub struct McpHttpHandle {
    addr: SocketAddr,
    cancel: CancellationToken,
    join: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for McpHttpHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpHttpHandle")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl McpHttpHandle {
    /// Returns the bound loopback socket address (always `127.0.0.1:<port>`).
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Returns the full MCP endpoint URL (`http://127.0.0.1:<port>/mcp`).
    #[must_use]
    pub fn endpoint_url(&self) -> String {
        format!("http://{}/mcp", self.addr)
    }

    /// Gracefully shuts down the Streamable HTTP MCP server.
    pub async fn shutdown(self) {
        self.cancel.cancel();
        let _ = self.join.await;
    }
}

/// Starts the optional loopback-only Streamable HTTP MCP server on `127.0.0.1:<port>/mcp`.
///
/// **Security invariants:**
/// - Hardcoded to `127.0.0.1` - never binds to `0.0.0.0`.
/// - Requires `Authorization: Bearer <bearer_token>` checked with constant-time equality.
pub async fn start_http_server(
    engine: AeroNoteEngine,
    port: u16,
    bearer_token: String,
) -> DomainResult<McpHttpHandle> {
    if bearer_token.trim().is_empty() {
        return Err(DomainError::InvalidInput(
            "MCP HTTP bearer token must not be empty".to_owned(),
        ));
    }

    let cancel = CancellationToken::new();
    let mut config = StreamableHttpServerConfig::default();
    config.cancellation_token = cancel.child_token();
    config.json_response = true;

    let service = StreamableHttpService::new(
        move || {
            Ok(AeroNoteMcpServer::new(McpBackend::Direct {
                engine: engine.clone(),
                client_label: "http".to_owned(),
            }))
        },
        Arc::new(LocalSessionManager::default()),
        config,
    );

    let expected_token = Arc::new(bearer_token);
    let app = Router::new()
        .nest_service("/mcp", service)
        .layer(middleware::from_fn(move |req: Request, next: Next| {
            let expected = Arc::clone(&expected_token);
            async move { enforce_bearer_auth(req, next, &expected).await }
        }));

    // Hardcoded strictly to loopback 127.0.0.1 (never 0.0.0.0).
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let listener = TcpListener::bind(bind_addr).await.map_err(|e| {
        DomainError::IpcFailure(format!("failed to bind MCP HTTP on {bind_addr}: {e}"))
    })?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| DomainError::IpcFailure(format!("failed to read local MCP HTTP addr: {e}")))?;

    let shutdown_token = cancel.clone();
    let join = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            shutdown_token.cancelled().await;
        });
        let _ = server.await;
    });

    Ok(McpHttpHandle {
        addr: local_addr,
        cancel,
        join,
    })
}

async fn enforce_bearer_auth(
    req: Request,
    next: Next,
    expected_token: &str,
) -> Result<Response, StatusCode> {
    let Some(raw) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    let Some(provided) = raw.strip_prefix("Bearer ") else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if !constant_time_eq(provided.as_bytes(), expected_token.as_bytes()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(req).await)
}

/// Constant-time byte comparison to prevent timing side-channels on bearer auth.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
