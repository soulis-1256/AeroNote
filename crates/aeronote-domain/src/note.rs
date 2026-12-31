use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::id::{NoteId, normalize_tags};

/// Distinguishes plain `.md` public notes, `.md.enc` Private Vault notes,
/// and immutable binary image attachments tracked through LAN sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    /// Plain UTF-8 Markdown file with YAML frontmatter in `<vault>/*.md` or `<vault>/archive/*.md`.
    PublicMd,
    /// Authenticated XChaCha20-Poly1305 ciphertext in `<vault>/private/<uuid>.md.enc`.
    PrivateEnc,
    /// Content-addressed public image file in `<vault>/attachments/<hash>.<ext>`.
    PublicAttachment,
    /// Encrypted Private Vault image file in `<vault>/private/attachments/<uuid>.enc`.
    PrivateAttachment,
}

impl NoteKind {
    /// Returns `true` if this entry belongs to the encrypted Private Vault.
    #[must_use]
    pub const fn is_private(self) -> bool {
        matches!(self, Self::PrivateEnc | Self::PrivateAttachment)
    }

    /// Returns `true` if this entry is an immutable binary attachment rather than a Markdown note.
    #[must_use]
    pub const fn is_attachment(self) -> bool {
        matches!(self, Self::PublicAttachment | Self::PrivateAttachment)
    }
}

/// Pure domain representation of unknown YAML frontmatter values so
/// `aeronote-storage` can preserve arbitrary Obsidian / external keys
/// without pulling YAML serialization crates into `aeronote-domain`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MetadataValue {
    /// YAML null.
    Null,
    /// YAML boolean.
    Bool(bool),
    /// YAML signed integer.
    Int(i64),
    /// YAML floating-point number.
    Float(f64),
    /// YAML string.
    String(String),
    /// YAML sequence.
    Sequence(Vec<Self>),
    /// Ordered YAML mapping.
    Mapping(Vec<(String, Self)>),
}

/// Canonical YAML frontmatter schema for a `AeroNote` document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frontmatter {
    /// Stable `UUIDv7` identifier.
    pub id: NoteId,
    /// Human-readable note title.
    pub title: String,
    /// Whether the note is archived/completed (`Done` tab).
    pub done: bool,
    /// Whether the note is pinned to the top.
    pub pinned: bool,
    /// Normalized lowercase tags without leading `#`.
    pub tags: Vec<String>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
    /// Set when this file is a LAN sync conflict copy of another note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_of: Option<NoteId>,
    /// Unknown YAML keys preserved verbatim across read/write cycles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<(String, MetadataValue)>,
}

impl Frontmatter {
    /// Creates a new frontmatter header with a fresh `UUIDv7`.
    #[must_use]
    pub fn new(title: impl Into<String>, tags: Vec<String>, now: DateTime<Utc>) -> Self {
        Self {
            id: NoteId::new_v7(),
            title: title.into(),
            done: false,
            pinned: false,
            tags: normalize_tags(tags),
            created_at: now,
            updated_at: now,
            conflict_of: None,
            extra: Vec::new(),
        }
    }
}

/// Parsed checklist item from a Markdown note body (ignoring fenced code blocks).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecklistItem {
    /// Zero-based line number in `Note::body`.
    pub line_index: usize,
    /// Whether the item is checked (`- [x]` / `- [X]`).
    pub checked: bool,
    /// Display label after `- [ ] ` / `- [x] `.
    pub label: String,
}

/// Complete loaded note entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// Canonical YAML frontmatter metadata.
    pub frontmatter: Frontmatter,
    /// Raw Markdown body (excluding frontmatter).
    pub body: String,
    /// Relative path inside the vault (`my-note.md` or `private/<uuid>.md.enc`).
    pub filename: String,
    /// Public vs. Private Vault classification.
    pub kind: NoteKind,
    /// BLAKE3 hash of the exact on-disk file bytes (ciphertext bytes for private notes).
    pub content_hash: [u8; 32],
}

impl Note {
    /// Returns the stable `NoteId`.
    #[must_use]
    pub const fn id(&self) -> NoteId {
        self.frontmatter.id
    }

    /// Returns the note title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.frontmatter.title
    }

    /// Returns whether the note belongs to the Private Vault.
    #[must_use]
    pub const fn is_private(&self) -> bool {
        self.kind.is_private()
    }

    /// Deterministic Orbit solid tile index (`0..5`).
    #[must_use]
    pub fn color_index(&self) -> u8 {
        self.frontmatter.id.orbit_tile_index()
    }

    /// Extracts checklist items from the Markdown body, ignoring fenced code blocks.
    #[must_use]
    pub fn checklist_items(&self) -> Vec<ChecklistItem> {
        parse_checklist_items(&self.body)
    }

    /// Returns `(completed_tasks, total_tasks)`.
    #[must_use]
    pub fn task_counts(&self) -> (usize, usize) {
        let items = self.checklist_items();
        let done = items.iter().filter(|i| i.checked).count();
        (done, items.len())
    }

    /// Toggles the `n`-th checklist item (`0`-indexed) in `self.body`.
    /// Returns `true` if the item existed and was toggled.
    pub fn toggle_checklist_item(&mut self, index: usize) -> bool {
        if let Some(updated) = toggle_checklist_in_markdown(&self.body, index) {
            self.body = updated;
            true
        } else {
            false
        }
    }

    /// Extracts a clean plain-text preview line.
    #[must_use]
    pub fn preview_text(&self) -> String {
        extract_preview(&self.body)
    }

    /// Returns the word count of the Markdown body.
    #[must_use]
    pub fn word_count(&self) -> usize {
        self.body.split_whitespace().count()
    }

    /// Returns estimated reading time in whole minutes (minimum 1 if non-empty).
    #[must_use]
    pub fn reading_time_minutes(&self) -> usize {
        let words = self.word_count();
        if words == 0 { 0 } else { words.div_ceil(200) }
    }

    /// Converts this full note into a lightweight `NoteSummary` for lists and shelves.
    #[must_use]
    pub fn to_summary(&self) -> NoteSummary {
        let items = self.checklist_items();
        let task_done = items.iter().filter(|i| i.checked).count();
        let task_total = items.len();
        let task_previews = items.into_iter().take(2).collect();
        NoteSummary {
            agent_written: self
                .frontmatter
                .extra
                .iter()
                .any(|(key, v)| key == "aeronote_agent" && *v == MetadataValue::Bool(true)),
            id: self.frontmatter.id,
            title: self.frontmatter.title.clone(),
            filename: self.filename.clone(),
            kind: self.kind,
            done: self.frontmatter.done,
            pinned: self.frontmatter.pinned,
            tags: self.frontmatter.tags.clone(),
            created_at: self.frontmatter.created_at,
            updated_at: self.frontmatter.updated_at,
            preview: self.preview_text(),
            task_done,
            task_total,
            task_previews,
            color_index: self.color_index(),
            conflict_of: self.frontmatter.conflict_of,
            has_conflict: false,
        }
    }
}

/// Lightweight note summary rendered on Orbit shelves, cards, and MCP listings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct NoteSummary {
    #[serde(default)]
    pub agent_written: bool,
    /// Stable `UUIDv7`.
    pub id: NoteId,
    /// Display title.
    pub title: String,
    /// Vault-relative path.
    pub filename: String,
    /// Public vs. Private.
    pub kind: NoteKind,
    /// Done/archived status.
    pub done: bool,
    /// Pinned status.
    pub pinned: bool,
    /// Tag list.
    pub tags: Vec<String>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Last modification time.
    pub updated_at: DateTime<Utc>,
    /// Clean single-line summary excerpt.
    pub preview: String,
    /// Number of checked tasks.
    pub task_done: usize,
    /// Total checklist tasks.
    pub task_total: usize,
    /// Up to 2 inline checklist items for Orbit card previews.
    pub task_previews: Vec<ChecklistItem>,
    /// OKLCH hue slot (`0..=255`) rendered as the note card background color.
    pub color_index: u8,
    /// Original note ID if this is a conflict copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_of: Option<NoteId>,
    /// Whether this note currently has one or more unresolved sync conflict copies.
    #[serde(default)]
    pub has_conflict: bool,
}

/// Scope selector for note queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteScopeFilter {
    /// Only public `.md` notes (safe default).
    #[default]
    PublicOnly,
    /// Only Private Vault `.md.enc` notes (requires unlocked vault).
    PrivateOnly,
    /// Both public and unlocked private notes.
    AllUnlocked,
}

/// Sort order for note listings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteSort {
    /// Pinned first, then most recently updated first (default Orbit order).
    #[default]
    PinnedThenUpdatedDesc,
    /// Most recently updated first.
    UpdatedDesc,
    /// Most recently created first.
    CreatedDesc,
    /// Alphabetical by title.
    TitleAsc,
}

/// Query filter for listing or searching notes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NoteFilter {
    /// Public vs. private scope.
    pub scope: NoteScopeFilter,
    /// Optional filter on `done` state.
    pub done: Option<bool>,
    /// Optional filter on `pinned` state.
    pub pinned: Option<bool>,
    /// Optional tag filter (exact normalized tag).
    pub tag: Option<String>,
    /// Optional free-text filter.
    pub query: Option<String>,
    /// Optional result cap.
    pub limit: Option<usize>,
    /// Sort order.
    pub sort: NoteSort,
}

/// Ranked full-text search hit returned by SQLite FTS5 or private-memory search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    /// Matching note summary.
    pub note: NoteSummary,
    /// Context snippet around matched terms.
    pub snippet: String,
    /// Relevance score (higher is more relevant).
    pub score: f64,
}

/// Record representing an unresolved LAN merge conflict pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictRecord {
    /// ID of the conflict copy note.
    pub conflict_note_id: NoteId,
    /// ID of the original local note.
    pub original_note_id: NoteId,
    /// Relative path of the original local note.
    pub original_filename: String,
    /// Relative path of the conflict copy file.
    pub conflict_filename: String,
    /// Public vs. private conflict.
    pub kind: NoteKind,
    /// Remote peer display name if parsed from the conflict filename.
    pub peer_name: Option<String>,
    /// Timestamp when the conflict copy was written.
    pub detected_at: DateTime<Utc>,
}

/// User or LLM action to resolve a merge conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "strategy")]
pub enum ConflictResolution {
    /// Keep the local original file and remove the conflict copy.
    KeepLocal,
    /// Replace the local original file with the conflict copy's content and remove the copy.
    KeepRemote,
    /// Detach the conflict copy (`conflict_of = None`) so both remain normal independent notes.
    KeepBoth,
    /// Write custom merged title/body into the local original note and remove the conflict copy.
    Merged {
        /// Optional merged title (preserves local title if `None`).
        title: Option<String>,
        /// Merged Markdown body.
        content: String,
    },
}

/// Aggregate vault statistics exposed to the UI and MCP `vault_stats` tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultStats {
    /// Configured vault root directory.
    pub vault_path: String,
    /// Number of active (not done) public notes.
    pub active_count: usize,
    /// Number of completed (`done = true`) public notes.
    pub done_count: usize,
    /// Number of pinned public notes.
    pub pinned_count: usize,
    /// Number of private encrypted notes on disk (counted without decrypting).
    pub private_count: usize,
    /// Number of unresolved conflict copies.
    pub conflict_count: usize,
    /// Tag frequencies `(tag, count)` sorted descending by count then alphabetically.
    pub tag_counts: Vec<(String, usize)>,
}

/// Extracts all checklist items from Markdown while ignoring fenced code blocks (` ``` `).
///
/// Supports optional leading indentation and both `- [ ]` and `* [ ]` task bullets
/// (checked via `x` or `X`).
#[must_use]
pub fn parse_checklist_items(body: &str) -> Vec<ChecklistItem> {
    let mut items = Vec::new();
    let mut in_code = false;
    for (line_index, line) in body.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- [")
            .or_else(|| trimmed.strip_prefix("* ["))
            && let Some(after_box) = rest.get(1..).and_then(|s| s.strip_prefix(']'))
        {
            let marker = rest.as_bytes()[0];
            if matches!(marker, b' ' | b'x' | b'X')
                && (after_box.is_empty() || after_box.starts_with(' '))
            {
                let label = after_box.strip_prefix(' ').unwrap_or(after_box).to_owned();
                items.push(ChecklistItem {
                    line_index,
                    checked: marker != b' ',
                    label,
                });
            }
        }
    }
    items
}

/// Toggles the `index`-th checklist item in `body`, preserving exact indentation,
/// bullet character (`-` or `*`), and line endings.
#[must_use]
pub fn toggle_checklist_in_markdown(body: &str, index: usize) -> Option<String> {
    let items = parse_checklist_items(body);
    let target = items.get(index)?;
    let mut out = String::with_capacity(body.len());
    for (idx, segment) in body.split_inclusive('\n').enumerate() {
        if idx == target.line_index {
            let indent_len = segment.len() - segment.trim_start().len();
            let indent = &segment[..indent_len];
            let trimmed = &segment[indent_len..];
            let bullet = trimmed.as_bytes().first().copied().unwrap_or(b'-') as char;
            let suffix = trimmed.get(5..).unwrap_or("");
            out.push_str(indent);
            out.push(bullet);
            if target.checked {
                out.push_str(" [ ]");
            } else {
                out.push_str(" [x]");
            }
            out.push_str(suffix);
        } else {
            out.push_str(segment);
        }
    }
    Some(out)
}

/// Parses a standalone Markdown image line (`![alt](target)` or `![alt](target "title")`),
/// returning `(alt_text, raw_target)`.
#[must_use]
pub fn parse_markdown_image_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("![")?;
    let close_bracket = rest.find("](")?;
    let alt = &rest[..close_bracket];
    let after = &rest[close_bracket + 2..];
    let inner = after.strip_suffix(')')?.trim();
    if inner.is_empty() {
        return None;
    }
    let target = if let Some(stripped) = inner.strip_prefix('<') {
        stripped.split('>').next()?.trim()
    } else {
        inner.split_whitespace().next()?
    };
    if target.is_empty() {
        return None;
    }
    Some((alt.to_owned(), target.to_owned()))
}

/// Extracts all Markdown image link targets (`![alt](target)`) from `body`, ignoring
/// fenced code blocks (` ``` `).
#[must_use]
pub fn extract_markdown_image_targets(body: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut in_code = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i + 4 < bytes.len() {
            if bytes[i] == b'!'
                && bytes[i + 1] == b'['
                && let Some(close_bracket) = line[i + 2..].find("](")
                && let target_start = i + 2 + close_bracket + 2
                && let Some(close_paren) = line[target_start..].find(')')
            {
                let inner = line[target_start..target_start + close_paren].trim();
                let target = if let Some(stripped) = inner.strip_prefix('<') {
                    stripped.split('>').next().unwrap_or("").trim()
                } else {
                    inner.split_whitespace().next().unwrap_or("")
                };
                if !target.is_empty() {
                    targets.push(target.to_owned());
                }
                i = target_start + close_paren + 1;
                continue;
            }
            if let Some(ch) = line[i..].chars().next() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
    }
    targets
}

/// Extracts a clean single-line summary excerpt from Markdown, preferring prose outside code
/// fences and falling back to the first non-empty code line (or image caption) when a note
/// contains only code blocks or images.
#[must_use]
pub fn extract_preview(body: &str) -> String {
    let mut in_code = false;
    let mut first_code_line: Option<String> = None;
    let mut first_image_alt: Option<String> = None;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if in_code {
            if first_code_line.is_none() {
                first_code_line = Some(trimmed.chars().take(160).collect());
            }
            continue;
        }
        if let Some((alt, _)) = parse_markdown_image_line(trimmed) {
            if first_image_alt.is_none() {
                first_image_alt = Some(alt.trim().to_owned());
            }
            continue;
        }
        // Strip leading heading / quote / list / checklist markers.
        let stripped = trimmed
            .trim_start_matches('#')
            .trim_start()
            .strip_prefix("> ")
            .unwrap_or(trimmed.trim_start_matches('#').trim_start());
        let stripped = stripped
            .strip_prefix("- [x] ")
            .or_else(|| stripped.strip_prefix("- [X] "))
            .or_else(|| stripped.strip_prefix("- [ ] "))
            .or_else(|| stripped.strip_prefix("- "))
            .unwrap_or(stripped);
        let cleaned: String = stripped
            .chars()
            .filter(|c| !matches!(c, '`' | '*' | '_' | '~'))
            .collect();
        let cleaned = cleaned.trim();
        if !cleaned.is_empty() {
            return cleaned.chars().take(160).collect();
        }
    }
    if let Some(code_line) = first_code_line {
        return code_line;
    }
    if let Some(alt) = first_image_alt {
        if alt.is_empty() {
            return "Image".to_owned();
        }
        return format!("Image: {}", alt.chars().take(150).collect::<String>());
    }
    "Empty note".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checklist_ignores_fenced_code_blocks_and_toggles_exact_item() {
        let md = "Intro\n```md\n- [ ] inside code\n```\n- [ ] First task\n- [x] Second task\n";
        let items = parse_checklist_items(md);
        assert_eq!(items.len(), 2);
        assert!(!items[0].checked);
        assert_eq!(items[0].label, "First task");
        assert!(items[1].checked);
        assert_eq!(items[1].label, "Second task");

        let toggled = toggle_checklist_in_markdown(md, 0).expect("item 0 exists");
        assert!(toggled.contains("- [x] First task"));
        assert!(toggled.contains("- [ ] inside code"));
    }

    #[test]
    fn checklist_supports_indented_and_asterisk_items_preserving_style() {
        let md = "  - [ ] Indented task\n* [x] Asterisk task\n- [ ] Empty label\n";
        let items = parse_checklist_items(md);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].label, "Indented task");
        assert!(items[1].checked);
        assert_eq!(items[1].label, "Asterisk task");

        let t0 = toggle_checklist_in_markdown(md, 0).expect("toggle 0");
        assert!(t0.starts_with("  - [x] Indented task\n"));
        let t1 = toggle_checklist_in_markdown(&t0, 1).expect("toggle 1");
        assert!(t1.contains("* [ ] Asterisk task\n"));
    }

    #[test]
    fn extract_preview_strips_markdown_syntax() {
        let md = "\n## Heading\n- **Bold** item with `code`";
        assert_eq!(extract_preview(md), "Heading");
        let md2 = "```sh\necho hi\n```\n- [ ] Pick up **coffee** beans";
        assert_eq!(extract_preview(md2), "Pick up coffee beans");
        assert_eq!(
            extract_preview("![diagram](attachments/abc.png)\nFirst prose line"),
            "First prose line"
        );
        assert_eq!(
            extract_preview("![Vacation photo](attachments/abc.png)"),
            "Image: Vacation photo"
        );
        assert_eq!(extract_preview("![](attachments/abc.png)"), "Image");
        assert_eq!(
            extract_preview("```\n\ngh workflow run release.yml\n```"),
            "gh workflow run release.yml"
        );
    }

    #[test]
    fn extracts_markdown_image_targets_skipping_code_blocks() {
        let md = "Intro ![a](attachments/one.png)\n```md\n![skip](attachments/no.png)\n```\n![b](private/attachments/test.enc \"caption\")\n";
        assert_eq!(
            extract_markdown_image_targets(md),
            vec!["attachments/one.png", "private/attachments/test.enc"]
        );
        assert_eq!(
            parse_markdown_image_line("![alt text](attachments/one.png \"title\")"),
            Some(("alt text".to_owned(), "attachments/one.png".to_owned()))
        );
    }
}
