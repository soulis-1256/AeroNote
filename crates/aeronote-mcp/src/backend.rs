use std::path::PathBuf;

use aeronote_app::domain::{
    ConflictResolution, DomainError, DomainResult, NoteFilter, NoteId, NoteScopeFilter, NoteSort,
};
use aeronote_app::{
    AeroNoteEngine, CreateNoteRequest, IpcRequest, IpcResponse, McpAuditEntry, NotePatch,
    TagOperation, UpdateNoteRequest, send_ipc_request,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::params::{
    AppendToNoteParams, CreateNoteParams, ListNotesParams, NoteIdParams, PatchNoteParams,
    ReadNoteParams, ResolveConflictParams, SearchNotesParams, SetTagsParams, UpdateNoteParams,
};

/// Execution backend for `AeroNoteMcpServer`:
/// - `Direct`: runs in-process against a `AeroNoteEngine` (Desktop HTTP server or standalone CLI).
/// - `Ipc`: transparently attaches over local IPC to an already-running Desktop instance so edits
///   appear in GPUI in `<16 ms` and trigger automatic LAN sync.
#[derive(Debug, Clone)]
pub enum McpBackend {
    /// Direct in-process engine access.
    Direct {
        /// Shared application engine.
        engine: AeroNoteEngine,
        /// Client transport label for the audit log (e.g. `stdio`, `http`).
        client_label: String,
    },
    /// Attached to a running desktop process over local IPC.
    Ipc {
        /// Local IPC socket/pipe endpoint.
        endpoint: PathBuf,
        /// Client transport label for audit attribution.
        client_label: String,
    },
}

impl McpBackend {
    /// Connects to a running desktop IPC socket if alive, otherwise opens `AeroNoteEngine` directly.
    pub async fn connect_or_open(
        vault_path: PathBuf,
        ipc_endpoint: PathBuf,
        client_label: impl Into<String>,
    ) -> DomainResult<Self> {
        let label = client_label.into();
        if let Ok(IpcResponse::Ok { payload }) =
            send_ipc_request(&ipc_endpoint, &IpcRequest::Ping).await
        {
            let vault_matches = payload
                .get("vault_path")
                .and_then(Value::as_str)
                .is_none_or(|remote| {
                    let remote_path =
                        std::fs::canonicalize(remote).unwrap_or_else(|_| PathBuf::from(remote));
                    let local_path =
                        std::fs::canonicalize(&vault_path).unwrap_or_else(|_| vault_path.clone());
                    remote_path == local_path
                });
            if vault_matches {
                return Ok(Self::Ipc {
                    endpoint: ipc_endpoint,
                    client_label: label,
                });
            }
        }
        let engine = AeroNoteEngine::open(vault_path)?;
        Ok(Self::Direct {
            engine,
            client_label: label,
        })
    }

    /// Executes an MCP tool or resource action against either the direct engine or IPC host.
    pub async fn invoke(&self, action: &str, params: Value) -> DomainResult<Value> {
        match self {
            Self::Direct {
                engine,
                client_label,
            } => handle_direct_action(engine, client_label, action, params),
            Self::Ipc {
                endpoint,
                client_label,
            } => {
                let mut envelope = params;
                if let Value::Object(ref mut map) = envelope {
                    map.insert("_client".to_owned(), Value::String(client_label.clone()));
                }
                let resp = send_ipc_request(
                    endpoint,
                    &IpcRequest::McpForward {
                        action: action.to_owned(),
                        params: envelope,
                    },
                )
                .await?;
                match resp {
                    IpcResponse::Ok { payload } => Ok(payload),
                    IpcResponse::Error { code, message } => Err(ipc_code_to_domain(&code, message)),
                }
            }
        }
    }
}

/// Dispatches an `IpcRequest::McpForward` received by the running desktop app directly
/// into the live `AeroNoteEngine`, returning a structured `IpcResponse`.
#[must_use]
pub fn handle_ipc_mcp_forward(
    engine: &AeroNoteEngine,
    action: &str,
    mut params: Value,
) -> IpcResponse {
    let client = params
        .as_object_mut()
        .and_then(|m| m.remove("_client"))
        .and_then(|v| v.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "stdio-ipc".to_owned());

    match handle_direct_action(engine, &client, action, params) {
        Ok(payload) => IpcResponse::Ok { payload },
        Err(err) => IpcResponse::Error {
            code: domain_error_code(&err).to_owned(),
            message: err.to_string(),
        },
    }
}

/// Central policy-enforcing dispatcher for all 14 MCP tools and 4 MCP resources.
#[allow(clippy::too_many_lines)]
pub fn handle_direct_action(
    engine: &AeroNoteEngine,
    client: &str,
    action: &str,
    params: Value,
) -> DomainResult<Value> {
    let target = extract_target(&params);
    let result = dispatch_inner(&engine.for_agent(), action, params);

    let (success, outcome) = match &result {
        Ok(val) => (true, summarize_outcome(action, val)),
        Err(err) => (false, format!("error: {err}")),
    };

    engine.record_mcp_audit(McpAuditEntry {
        client: client.to_owned(),
        tool: action.to_owned(),
        target,
        timestamp: Utc::now(),
        outcome,
        success,
    });

    result
}

#[allow(clippy::too_many_lines)]
fn dispatch_inner(engine: &AeroNoteEngine, action: &str, params: Value) -> DomainResult<Value> {
    let settings = engine.settings()?;
    if !settings.mcp_enabled {
        return Err(DomainError::AccessDenied(
            "MCP server access is disabled in AeroNote settings".to_owned(),
        ));
    }

    let allow_writes = settings.mcp_allow_writes;
    let allow_private = engine.is_mcp_private_vault_access_allowed();

    match action {
        "list_notes" => {
            let p: ListNotesParams = parse_params(params)?;
            let scope = resolve_scope(p.include_private.unwrap_or(false), allow_private)?;
            let filter = NoteFilter {
                scope,
                done: p.done,
                pinned: p.pinned,
                tag: p.tag,
                query: None,
                limit: p.limit,
                sort: parse_sort(p.sort.as_deref()),
            };
            let notes = engine.list_notes(&filter)?;
            Ok(json!({ "notes": notes, "count": notes.len() }))
        }
        "search_notes" => {
            let p: SearchNotesParams = parse_params(params)?;
            let scope = resolve_scope(p.include_private.unwrap_or(false), allow_private)?;
            let filter = NoteFilter {
                scope,
                done: p.done,
                pinned: p.pinned,
                tag: p.tag,
                query: None,
                limit: p.limit,
                sort: NoteSort::PinnedThenUpdatedDesc,
            };
            let hits = engine.search_notes(&p.query, &filter)?;
            Ok(json!({ "hits": hits, "count": hits.len() }))
        }
        "read_note" => {
            let p: ReadNoteParams = parse_params(params)?;
            let note = engine.get_note_by_key(&p.id_or_filename, allow_private)?;
            if note.is_private() && !allow_private {
                return Err(DomainError::AccessDenied(
                    "Private Vault access is locked or disabled for MCP".to_owned(),
                ));
            }
            let raw_markdown = engine.read_raw_markdown(note.id(), allow_private)?;
            Ok(json!({
                "note": note,
                "raw_markdown": raw_markdown,
            }))
        }
        "create_note" => {
            require_write(allow_writes)?;
            let p: CreateNoteParams = parse_params(params)?;
            if p.private && !allow_private {
                return Err(DomainError::AccessDenied(
                    "creating Private Vault notes via MCP requires unlocking the vault and enabling MCP Private Vault access".to_owned(),
                ));
            }
            let note = engine.create_note(CreateNoteRequest {
                title: p.title,
                content: p.content,
                tags: p.tags,
                pinned: p.pinned,
                done: p.done,
                private: p.private,
            })?;
            Ok(json!({
                "id": note.id(),
                "filename": note.filename,
                "path": engine.vault_path().join(&note.filename).display().to_string(),
                "note": note,
            }))
        }
        "update_note" => {
            require_write(allow_writes)?;
            let p: UpdateNoteParams = parse_params(params)?;
            let id = parse_note_id(&p.id)?;
            enforce_target_note_access(engine, id, allow_private)?;
            let expected_updated_at = p
                .expected_updated_at
                .as_deref()
                .map(|raw| {
                    DateTime::parse_from_rfc3339(raw)
                        .map(|dt| dt.with_timezone(&Utc))
                        .map_err(|e| {
                            DomainError::InvalidInput(format!("invalid expected_updated_at: {e}"))
                        })
                })
                .transpose()?;
            let note = engine.update_note(UpdateNoteRequest {
                id,
                title: p.title,
                content: p.content,
                tags: p.tags,
                expected_updated_at,
            })?;
            Ok(json!({ "note": note }))
        }
        "append_to_note" => {
            require_write(allow_writes)?;
            let p: AppendToNoteParams = parse_params(params)?;
            let id = parse_note_id(&p.id)?;
            enforce_target_note_access(engine, id, allow_private)?;
            let note = engine.append_to_note(id, &p.text)?;
            Ok(json!({ "note": note }))
        }
        "patch_note" => {
            require_write(allow_writes)?;
            let p: PatchNoteParams = parse_params(params)?;
            let id = parse_note_id(&p.id)?;
            enforce_target_note_access(engine, id, allow_private)?;
            let patch = if let Some(index) = p.toggle_task_index {
                NotePatch::ToggleChecklistItem { index }
            } else if let Some(find) = p.find {
                let replace = p.replace.ok_or_else(|| {
                    DomainError::InvalidInput(
                        "`replace` is required when `find` is provided".to_owned(),
                    )
                })?;
                NotePatch::ReplaceText {
                    find,
                    replace,
                    replace_all: p.replace_all,
                }
            } else {
                return Err(DomainError::InvalidInput(
                    "patch_note requires either `toggle_task_index` or `find` + `replace`"
                        .to_owned(),
                ));
            };
            let note = engine.patch_note(id, patch)?;
            Ok(json!({ "note": note }))
        }
        "toggle_done" => {
            require_write(allow_writes)?;
            let p: NoteIdParams = parse_params(params)?;
            let id = parse_note_id(&p.id)?;
            enforce_target_note_access(engine, id, allow_private)?;
            let note = engine.toggle_done(id)?;
            Ok(json!({ "note": note }))
        }
        "toggle_pin" => {
            require_write(allow_writes)?;
            let p: NoteIdParams = parse_params(params)?;
            let id = parse_note_id(&p.id)?;
            enforce_target_note_access(engine, id, allow_private)?;
            let note = engine.toggle_pin(id)?;
            Ok(json!({ "note": note }))
        }
        "set_tags" => {
            require_write(allow_writes)?;
            let p: SetTagsParams = parse_params(params)?;
            let id = parse_note_id(&p.id)?;
            enforce_target_note_access(engine, id, allow_private)?;
            let op = match p.mode.to_lowercase().as_str() {
                "add" => TagOperation::Add { tags: p.tags },
                "remove" => TagOperation::Remove { tags: p.tags },
                "replace" => TagOperation::Replace { tags: p.tags },
                other => {
                    return Err(DomainError::InvalidInput(format!(
                        "invalid set_tags mode `{other}`; expected `add`, `remove`, or `replace`"
                    )));
                }
            };
            let note = engine.set_tags(id, op)?;
            Ok(json!({ "note": note }))
        }
        "delete_note" => {
            require_write(allow_writes)?;
            let p: NoteIdParams = parse_params(params)?;
            let id = parse_note_id(&p.id)?;
            enforce_target_note_access(engine, id, allow_private)?;
            engine.delete_note(id)?;
            Ok(json!({ "deleted": true, "id": id }))
        }
        "list_conflicts" => {
            let conflicts = engine.list_conflicts()?;
            Ok(json!({ "conflicts": conflicts, "count": conflicts.len() }))
        }
        "resolve_conflict" => {
            require_write(allow_writes)?;
            let p: ResolveConflictParams = parse_params(params)?;
            let conflict_id = parse_note_id(&p.conflict_note_id)?;
            let resolution = match p.strategy.to_lowercase().as_str() {
                "keep_local" => ConflictResolution::KeepLocal,
                "keep_remote" => ConflictResolution::KeepRemote,
                "keep_both" => ConflictResolution::KeepBoth,
                "merged" => {
                    let content = p.content.ok_or_else(|| {
                        DomainError::InvalidInput(
                            "`content` is required for `merged` conflict resolution".to_owned(),
                        )
                    })?;
                    ConflictResolution::Merged {
                        title: p.title,
                        content,
                    }
                }
                other => {
                    return Err(DomainError::InvalidInput(format!(
                        "invalid strategy `{other}`; expected keep_local, keep_remote, keep_both, or merged"
                    )));
                }
            };
            let resolved = engine.resolve_conflict(conflict_id, resolution)?;
            Ok(json!({ "resolved": true, "note": resolved }))
        }
        "vault_stats" => {
            let stats = engine.vault_stats()?;
            let sync_state = engine.sync_state();
            let peers = engine.paired_peers()?;
            Ok(json!({
                "stats": stats,
                "sync_state": sync_state,
                "paired_peers_count": peers.len(),
                "private_vault_unlocked": engine.is_vault_unlocked(),
                "mcp_private_vault_access": allow_private,
                "mcp_allow_writes": allow_writes,
            }))
        }
        "resource:notes" => {
            let scope = if allow_private {
                NoteScopeFilter::AllUnlocked
            } else {
                NoteScopeFilter::PublicOnly
            };
            let notes = engine.list_notes(&NoteFilter {
                scope,
                ..NoteFilter::default()
            })?;
            Ok(json!({ "notes": notes }))
        }
        "resource:note_by_id" => {
            let id_str = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| DomainError::InvalidInput("missing resource note id".to_owned()))?;
            let id = parse_note_id(id_str)?;
            let raw = engine.read_raw_markdown(id, allow_private)?;
            Ok(json!({ "markdown": raw }))
        }
        "resource:tags" => {
            let scope = if allow_private {
                NoteScopeFilter::AllUnlocked
            } else {
                NoteScopeFilter::PublicOnly
            };
            let tags = engine.list_tags(scope)?;
            let entries: Vec<Value> = tags
                .into_iter()
                .map(|(tag, count)| json!({ "tag": tag, "count": count }))
                .collect();
            Ok(json!({ "tags": entries }))
        }
        "resource:status" => {
            let stats = engine.vault_stats()?;
            let peers = engine.paired_peers()?;
            let sync_state = engine.sync_state();
            let device = engine.device_identity()?;
            Ok(json!({
                "vault_path": stats.vault_path,
                "device_name": device.device_name,
                "active_notes": stats.active_count,
                "done_notes": stats.done_count,
                "conflict_count": stats.conflict_count,
                "paired_peers": peers,
                "sync_state": sync_state,
                "mcp": {
                    "enabled": settings.mcp_enabled,
                    "allow_writes": allow_writes,
                    "private_vault_unlocked": engine.is_vault_unlocked(),
                    "private_vault_mcp_allowed": allow_private,
                }
            }))
        }
        other => Err(DomainError::InvalidInput(format!(
            "unknown MCP action: {other}"
        ))),
    }
}

fn require_write(allow_writes: bool) -> DomainResult<()> {
    if !allow_writes {
        return Err(DomainError::AccessDenied(
            "MCP server is currently in read-only mode (`mcp_allow_writes = false`)".to_owned(),
        ));
    }
    Ok(())
}

fn resolve_scope(requested_private: bool, allow_private: bool) -> DomainResult<NoteScopeFilter> {
    if requested_private {
        if !allow_private {
            return Err(DomainError::AccessDenied(
                "Private Vault access is locked or disabled for MCP".to_owned(),
            ));
        }
        Ok(NoteScopeFilter::AllUnlocked)
    } else {
        Ok(NoteScopeFilter::PublicOnly)
    }
}

fn enforce_target_note_access(
    engine: &AeroNoteEngine,
    id: NoteId,
    allow_private: bool,
) -> DomainResult<()> {
    let private_path = engine.vault_path().join(format!("private/{id}.md.enc"));
    if private_path.exists() {
        if !allow_private {
            return Err(DomainError::AccessDenied(
                "Private Vault access is locked or disabled for MCP".to_owned(),
            ));
        }
        if !engine.is_vault_unlocked() {
            return Err(DomainError::VaultLocked);
        }
    }
    Ok(())
}

fn parse_params<T: serde::de::DeserializeOwned>(params: Value) -> DomainResult<T> {
    serde_json::from_value(params)
        .map_err(|e| DomainError::InvalidInput(format!("invalid tool parameters: {e}")))
}

fn parse_note_id(raw: &str) -> DomainResult<NoteId> {
    raw.parse()
}

fn parse_sort(raw: Option<&str>) -> NoteSort {
    match raw.map(str::to_lowercase).as_deref() {
        Some("updated_desc") => NoteSort::UpdatedDesc,
        Some("created_desc") => NoteSort::CreatedDesc,
        Some("title_asc") => NoteSort::TitleAsc,
        _ => NoteSort::PinnedThenUpdatedDesc,
    }
}

fn extract_target(params: &Value) -> Option<String> {
    for key in ["id", "id_or_filename", "conflict_note_id", "title", "query"] {
        if let Some(s) = params.get(key).and_then(Value::as_str)
            && !s.is_empty()
        {
            return Some(s.chars().take(64).collect());
        }
    }
    None
}

fn summarize_outcome(action: &str, payload: &Value) -> String {
    if let Some(count) = payload.get("count").and_then(Value::as_u64) {
        return format!("{count} results");
    }
    if let Some(filename) = payload.get("filename").and_then(Value::as_str) {
        return filename.to_owned();
    }
    if payload.get("deleted").and_then(Value::as_bool) == Some(true) {
        return "deleted".to_owned();
    }
    if payload.get("resolved").and_then(Value::as_bool) == Some(true) {
        return "resolved".to_owned();
    }
    format!("{action} ok")
}

fn domain_error_code(err: &DomainError) -> &'static str {
    match err {
        DomainError::AccessDenied(_) => "access_denied",
        DomainError::VaultLocked => "vault_locked",
        DomainError::NoteNotFound(_) => "not_found",
        DomainError::OptimisticLockFailed { .. } => "optimistic_lock_failed",
        DomainError::InvalidInput(_) | DomainError::InvalidNoteId(_) => "invalid_input",
        _ => "internal_error",
    }
}

fn ipc_code_to_domain(code: &str, message: String) -> DomainError {
    match code {
        "access_denied" => DomainError::AccessDenied(message),
        "vault_locked" => DomainError::VaultLocked,
        "not_found" => DomainError::NoteNotFound(message),
        "invalid_input" => DomainError::InvalidInput(message),
        _ => DomainError::IpcFailure(message),
    }
}
