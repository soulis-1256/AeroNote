#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]

//! Pure domain entities, identifiers, Hybrid Logical Clocks, errors, and hexagonal
//! port traits for `AeroNote`.
//!
//! This crate intentionally performs zero I/O, zero async execution, and has no UI
//! or networking dependencies.

pub mod color;
pub mod error;
pub mod event;
pub mod hlc;
pub mod id;
pub mod note;
pub mod ports;
pub mod sync;

pub use color::{hue_distance, note_tile_rgb, separate_note_colors, separate_summary_colors};
pub use error::{DomainError, DomainResult};
pub use event::EngineEvent;
pub use hlc::{Hlc, HlcClock};
pub use id::{NoteId, PeerId, normalize_tag, normalize_tags, slugify_title};
pub use note::{
    ChecklistItem, ConflictRecord, ConflictResolution, Frontmatter, MetadataValue, Note,
    NoteFilter, NoteKind, NoteScopeFilter, NoteSort, NoteSummary, SearchHit, VaultStats,
    extract_markdown_image_targets, extract_preview, parse_checklist_items,
    parse_markdown_image_line, toggle_checklist_in_markdown,
};
pub use ports::{NoteRepository, SyncMetadataStore, VaultCipher};
pub use sync::{DeviceKind, PeerInfo, SyncEntry, SyncState};

/// Workspace package version exposed across the hexagonal boundary.
pub const DOMAIN_VERSION: &str = env!("CARGO_PKG_VERSION");
