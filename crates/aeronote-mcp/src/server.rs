use aeronote_app::domain::DomainError;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ListResourceTemplatesResult, ListResourcesResult,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    Resource, ResourceContents, ResourceTemplate, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, tool, tool_handler, tool_router};
use serde_json::{Value, json};

use crate::backend::McpBackend;
use crate::params::{
    AppendToNoteParams, CreateNoteParams, ListNotesParams, NoteIdParams, PatchNoteParams,
    ReadNoteParams, ResolveConflictParams, SearchNotesParams, SetTagsParams, UpdateNoteParams,
};

/// Official `rmcp` MCP server exposing all 14 `AeroNote` tools and 4 vault resources.
#[derive(Debug, Clone)]
pub struct AeroNoteMcpServer {
    backend: McpBackend,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl AeroNoteMcpServer {
    /// Creates a new `AeroNoteMcpServer` wired to `backend` (`Direct` or `Ipc`).
    #[must_use]
    pub fn new(backend: McpBackend) -> Self {
        Self {
            backend,
            tool_router: Self::tool_router(),
        }
    }

    /// List notes with optional filters (`done`, `pinned`, `tag`, `limit`, `sort`).
    #[tool(
        name = "list_notes",
        description = "List notes with optional filters (done, pinned, tag, limit, sort). Returns metadata and short previews. Private Vault notes are excluded by default."
    )]
    async fn list_notes(
        &self,
        Parameters(params): Parameters<ListNotesParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("list_notes", params).await
    }

    /// Full-text SQLite FTS5 search across titles, Markdown bodies, tags, and filenames.
    #[tool(
        name = "search_notes",
        description = "Full-text SQLite FTS5 search across titles, Markdown bodies, tags, and filenames with ranked snippets."
    )]
    async fn search_notes(
        &self,
        Parameters(params): Parameters<SearchNotesParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("search_notes", params).await
    }

    /// Fetch full note metadata, YAML frontmatter, `.md` filename, and raw Markdown by ID or filename.
    #[tool(
        name = "read_note",
        description = "Fetch full note metadata, YAML frontmatter, .md filename, and raw Markdown content by UUIDv7 id or filename."
    )]
    async fn read_note(
        &self,
        Parameters(params): Parameters<ReadNoteParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("read_note", params).await
    }

    /// Create a new `.md` note.
    #[tool(
        name = "create_note",
        description = "Create a new Markdown note with title, content, optional tags, pinned, and done flags. Returns created NoteId and path."
    )]
    async fn create_note(
        &self,
        Parameters(params): Parameters<CreateNoteParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("create_note", params).await
    }

    /// Replace title, content, and/or tags of an existing note with optional optimistic concurrency check.
    #[tool(
        name = "update_note",
        description = "Replace title, content, and/or tags of an existing note, with optional expected_updated_at optimistic concurrency guard."
    )]
    async fn update_note(
        &self,
        Parameters(params): Parameters<UpdateNoteParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("update_note", params).await
    }

    /// Append Markdown text or checklist items (`- [ ] ...`) cleanly to the end of an existing note.
    #[tool(
        name = "append_to_note",
        description = "Append Markdown text or checklist items (- [ ] ...) cleanly to the end of an existing note."
    )]
    async fn append_to_note(
        &self,
        Parameters(params): Parameters<AppendToNoteParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("append_to_note", params).await
    }

    /// Targeted search-and-replace or checklist item toggle without resending the whole document.
    #[tool(
        name = "patch_note",
        description = "Targeted search-and-replace (find/replace) or checklist item toggle (toggle_task_index) inside a note."
    )]
    async fn patch_note(
        &self,
        Parameters(params): Parameters<PatchNoteParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("patch_note", params).await
    }

    /// Mark a note done or restore it to active.
    #[tool(
        name = "toggle_done",
        description = "Mark a note as done or restore a completed note to active."
    )]
    async fn toggle_done(
        &self,
        Parameters(params): Parameters<NoteIdParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("toggle_done", params).await
    }

    /// Pin or unpin a note.
    #[tool(name = "toggle_pin", description = "Pin or unpin a note.")]
    async fn toggle_pin(
        &self,
        Parameters(params): Parameters<NoteIdParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("toggle_pin", params).await
    }

    /// Add, remove, or replace frontmatter tags on a note.
    #[tool(
        name = "set_tags",
        description = "Add, remove, or replace YAML frontmatter tags on a note (mode: add | remove | replace)."
    )]
    async fn set_tags(
        &self,
        Parameters(params): Parameters<SetTagsParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("set_tags", params).await
    }

    /// Delete a note (records sync tombstone and moves original `.md` to `.aeronote/trash/`).
    #[tool(
        name = "delete_note",
        description = "Delete a note (records a LAN sync tombstone and moves the original file into .aeronote/trash/ for safe recovery)."
    )]
    async fn delete_note(
        &self,
        Parameters(params): Parameters<NoteIdParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("delete_note", params).await
    }

    /// List any unresolved LAN merge-conflict note pairs.
    #[tool(
        name = "list_conflicts",
        description = "List any unresolved LAN merge-conflict note pairs."
    )]
    async fn list_conflicts(&self) -> Result<CallToolResult, McpError> {
        self.run_tool("list_conflicts", json!({})).await
    }

    /// Resolve a LAN merge conflict by keeping local, remote, both, or writing merged Markdown.
    #[tool(
        name = "resolve_conflict",
        description = "Resolve a conflict copy using strategy: keep_local, keep_remote, keep_both, or merged."
    )]
    async fn resolve_conflict(
        &self,
        Parameters(params): Parameters<ResolveConflictParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_tool("resolve_conflict", params).await
    }

    /// Return vault path, note counts, tag frequencies, and LAN sync status.
    #[tool(
        name = "vault_stats",
        description = "Return vault path, note counts (active/done/pinned/private/conflicts), tag frequencies, and LAN sync status."
    )]
    async fn vault_stats(&self) -> Result<CallToolResult, McpError> {
        self.run_tool("vault_stats", json!({})).await
    }

    async fn run_tool<P: serde::Serialize>(
        &self,
        name: &str,
        params: P,
    ) -> Result<CallToolResult, McpError> {
        let val = serde_json::to_value(params).map_err(|e| {
            McpError::invalid_params(format!("parameter encoding error: {e}"), None)
        })?;
        let output = self
            .backend
            .invoke(name, val)
            .await
            .map_err(domain_to_mcp_error)?;
        let text = serde_json::to_string_pretty(&output).map_err(|e| {
            McpError::internal_error(format!("failed to serialize tool response: {e}"), None)
        })?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }
}

#[allow(clippy::unused_async_trait_impl)]
#[tool_handler(router = self.tool_router)]
impl ServerHandler for AeroNoteMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new("aeronote", env!("CARGO_PKG_VERSION")))
        .with_instructions(
            "AeroNote local-first Markdown vault MCP server. Plain .md notes are accessible immediately; Private Vault notes fail closed unless unlocked and explicitly granted in AeroNote.",
        )
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListResourcesResult, McpError>> + Send + '_ {
        let resources = vec![
            Resource::new("aeronote://notes", "notes")
                .with_title("Accessible Notes Index")
                .with_description("Index of all accessible notes (metadata and .md filenames).")
                .with_mime_type("application/json"),
            Resource::new("aeronote://tags", "tags")
                .with_title("Vault Tags")
                .with_description("All tags in the vault with note counts.")
                .with_mime_type("application/json"),
            Resource::new("aeronote://status", "status")
                .with_title("Vault & Sync Status")
                .with_description(
                    "Vault health, paired peer statuses, sync state, and MCP security lock state.",
                )
                .with_mime_type("application/json"),
        ];
        std::future::ready(Ok(ListResourcesResult::with_all_items(resources)))
    }

    fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListResourceTemplatesResult, McpError>> + Send + '_
    {
        let templates = vec![
            ResourceTemplate::new("aeronote://notes/{id}", "note_markdown")
                .with_title("Canonical Markdown Note")
                .with_description(
                    "Canonical .md file contents (including YAML frontmatter) for a single note by UUIDv7 id.",
                )
                .with_mime_type("text/markdown"),
        ];
        std::future::ready(Ok(ListResourceTemplatesResult::with_all_items(templates)))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let uri = request.uri.trim();
        let contents = if uri == "aeronote://notes" {
            let val = self
                .backend
                .invoke("resource:notes", json!({}))
                .await
                .map_err(domain_to_mcp_error)?;
            json_resource(uri, &val)?
        } else if uri == "aeronote://tags" {
            let val = self
                .backend
                .invoke("resource:tags", json!({}))
                .await
                .map_err(domain_to_mcp_error)?;
            json_resource(uri, &val)?
        } else if uri == "aeronote://status" {
            let val = self
                .backend
                .invoke("resource:status", json!({}))
                .await
                .map_err(domain_to_mcp_error)?;
            json_resource(uri, &val)?
        } else if let Some(id) = uri.strip_prefix("aeronote://notes/") {
            let val = self
                .backend
                .invoke("resource:note_by_id", json!({ "id": id }))
                .await
                .map_err(domain_to_mcp_error)?;
            let md = val
                .get("markdown")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            ResourceContents::text(md, uri).with_mime_type("text/markdown")
        } else {
            return Err(McpError::resource_not_found(
                format!("unknown AeroNote resource URI: {uri}"),
                None,
            ));
        };

        Ok(ReadResourceResult::new(vec![contents]).into())
    }
}

fn json_resource(uri: &str, value: &Value) -> Result<ResourceContents, McpError> {
    let encoded = serde_json::to_string_pretty(value)
        .map_err(|e| McpError::internal_error(format!("json encode failed: {e}"), None))?;
    Ok(ResourceContents::text(encoded, uri).with_mime_type("application/json"))
}

fn domain_to_mcp_error(err: DomainError) -> McpError {
    match err {
        DomainError::NoteNotFound(msg) => McpError::resource_not_found(msg, None),
        DomainError::InvalidInput(msg) | DomainError::InvalidNoteId(msg) => {
            McpError::invalid_params(msg, None)
        }
        DomainError::AccessDenied(msg) => {
            McpError::invalid_request(format!("ACCESS_DENIED: {msg}"), None)
        }
        DomainError::VaultLocked => {
            McpError::invalid_request("VAULT_LOCKED: Private Vault is locked", None)
        }
        DomainError::OptimisticLockFailed { id } => McpError::invalid_request(
            format!("CONFLICT: optimistic concurrency check failed for note {id}"),
            None,
        ),
        other => McpError::internal_error(other.to_string(), None),
    }
}
