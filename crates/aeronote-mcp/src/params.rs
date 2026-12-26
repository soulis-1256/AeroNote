use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Parameters for `list_notes`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ListNotesParams {
    /// Optional filter on completed (`done`) status.
    #[serde(default)]
    pub done: Option<bool>,
    /// Optional filter on pinned status.
    #[serde(default)]
    pub pinned: Option<bool>,
    /// Optional exact tag filter (without leading `#`).
    #[serde(default)]
    pub tag: Option<String>,
    /// Optional maximum number of notes to return.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Sort order: `pinned_updated_desc` (default), `updated_desc`, `created_desc`, `title_asc`.
    #[serde(default)]
    pub sort: Option<String>,
    /// Include Private Vault notes (requires vault unlocked AND explicit MCP vault opt-in).
    #[serde(default)]
    pub include_private: Option<bool>,
}

/// Parameters for `search_notes`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SearchNotesParams {
    /// Full-text search query (SQLite FTS5 prefix & keyword search).
    pub query: String,
    /// Optional filter on completed (`done`) status.
    #[serde(default)]
    pub done: Option<bool>,
    /// Optional filter on pinned status.
    #[serde(default)]
    pub pinned: Option<bool>,
    /// Optional tag filter.
    #[serde(default)]
    pub tag: Option<String>,
    /// Optional result cap.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Include Private Vault notes (requires vault unlocked AND explicit MCP vault opt-in).
    #[serde(default)]
    pub include_private: Option<bool>,
}

/// Parameters for `read_note`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReadNoteParams {
    /// Note `UUIDv7` ID or vault-relative `.md` filename.
    pub id_or_filename: String,
}

/// Parameters for `create_note`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CreateNoteParams {
    /// Note title.
    pub title: String,
    /// Raw Markdown body.
    pub content: String,
    /// Optional list of tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Pin the created note.
    #[serde(default)]
    pub pinned: bool,
    /// Mark the created note as done.
    #[serde(default)]
    pub done: bool,
    /// Create inside Private Vault (denied unless vault is unlocked AND MCP vault access is enabled).
    #[serde(default)]
    pub private: bool,
}

/// Parameters for `update_note`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct UpdateNoteParams {
    /// Target note `UUIDv7` ID.
    pub id: String,
    /// Optional replacement title.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional replacement Markdown body.
    #[serde(default)]
    pub content: Option<String>,
    /// Optional replacement tag list.
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// Optional RFC-3339 `updated_at` timestamp for optimistic concurrency verification.
    #[serde(default)]
    pub expected_updated_at: Option<String>,
}

/// Parameters for `append_to_note`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AppendToNoteParams {
    /// Target note `UUIDv7` ID.
    pub id: String,
    /// Markdown text or checklist lines (`- [ ] ...`) to append.
    pub text: String,
}

/// Parameters for `patch_note` (targeted search-and-replace OR checklist toggle).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PatchNoteParams {
    /// Target note `UUIDv7` ID.
    pub id: String,
    /// Substring to locate (for search-and-replace mode).
    #[serde(default)]
    pub find: Option<String>,
    /// Replacement text (required when `find` is set).
    #[serde(default)]
    pub replace: Option<String>,
    /// Replace all occurrences (`true`) or first occurrence only (`false`).
    #[serde(default)]
    pub replace_all: bool,
    /// Zero-based checklist item index to toggle (`- [ ]` ↔ `- [x]`).
    #[serde(default)]
    pub toggle_task_index: Option<usize>,
}

/// Parameters for single-note ID tools (`toggle_done`, `toggle_pin`, `delete_note`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NoteIdParams {
    /// Target note `UUIDv7` ID.
    pub id: String,
}

/// Parameters for `set_tags`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SetTagsParams {
    /// Target note `UUIDv7` ID.
    pub id: String,
    /// Operation mode: `add`, `remove`, or `replace`.
    pub mode: String,
    /// Tags to apply.
    pub tags: Vec<String>,
}

/// Parameters for `resolve_conflict`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ResolveConflictParams {
    /// `UUIDv7` ID of the conflict copy note.
    pub conflict_note_id: String,
    /// Strategy: `keep_local`, `keep_remote`, `keep_both`, or `merged`.
    pub strategy: String,
    /// Optional merged title (only used when `strategy == "merged"`).
    #[serde(default)]
    pub title: Option<String>,
    /// Merged Markdown body (required when `strategy == "merged"`).
    #[serde(default)]
    pub content: Option<String>,
}
