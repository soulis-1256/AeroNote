use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aeronote_app::{
    AeroNoteEngine, AppSettings, CreateNoteRequest, McpAuditEntry, NotePatch, TagOperation,
    ThemeMode, UpdateNoteRequest,
};
use aeronote_domain::{
    ConflictRecord, EngineEvent, Frontmatter, Note, NoteFilter, NoteId, NoteKind, NoteScopeFilter,
    NoteSort, NoteSummary, PeerId, PeerInfo, SyncState,
};
use aeronote_mcp::McpHttpHandle;
use aeronote_sync::{InlineConflictView, PinPairingSession, QrPairingSession};
use chrono::{DateTime, Utc};
use gpui::{
    App, ClipboardItem, Context, Entity, Image, ImageFormat, PathPromptOptions, SharedString,
    WeakEntity,
};

use crate::autostart::{open_folder_in_file_manager, sync_startup_registration};
use crate::theme::{OrbitTheme, sync_gpui_component_theme};
use crate::tray::refresh_tray_menu;

/// Number of Orbit color tiles visible simultaneously in the Expanded Studio shelf.
pub const SHELF_VISIBLE_TILES: usize = 5;

/// Minimum duration the Material 3 Expressive wavy sync indicator stays visible during
/// an explicit user-triggered sync so fast (<10ms) LAN syncs still give reassuring feedback.
const MIN_SYNC_VISUAL_DURATION: Duration = Duration::from_millis(1200);

/// Top-level navigation destination on the Orbit rail (and compact sub-panels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavDestination {
    #[default]
    Notes,
    Sync,
    Mcp,
    Settings,
}

/// Archive keeps the existing `done` flag in files and sync messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoteTab {
    #[default]
    Active,
    Archive,
}

/// Note editor display mode (`Edit` | `Preview` | inline `ResolveConflict`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorViewMode {
    #[default]
    Edit,
    Preview,
    ResolveConflict,
}

/// Active mode of the 4-digit PIN dialpad gate modal (reused for Unlock, Setup, and Change PIN).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VaultGateMode {
    #[default]
    UnlockOrSetup,
    ChangePinCurrent,
    ChangePinNew,
    ChangePinConfirm,
}

/// Optional interactive action button rendered inside a transient Orbit toast.
#[derive(Debug, Clone)]
pub enum ToastAction {
    OpenFolder { label: String, path: PathBuf },
}

/// Transient Orbit toast notification state.
#[derive(Debug, Clone)]
pub struct ToastNotice {
    pub message: String,
    pub shown_at: Instant,
    pub duration: Duration,
    pub action: Option<ToastAction>,
}

/// Active inline Supercharged Preview conflict-resolution state for the current note.
#[derive(Debug, Clone)]
pub struct InlineConflictState {
    pub view: InlineConflictView,
    pub selections: Vec<Vec<bool>>,
    pub return_mode: EditorViewMode,
}

/// Active modal dialog or dropdown popover overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveDialog {
    /// Add a tag to the currently active note.
    AddTag,
    /// Display this device's pairing QR code and 6-digit code together in one stable modal.
    ShowPairing,
    /// Inspect details about a paired device (status, local IP, ID fingerprint, sync timestamps).
    PeerInfo(PeerId),
    Trash,
    Purge(Vec<String>),
    /// Enter the 6-digit PIN displayed on a discovered nearby peer to pair with it.
    PairWithPeer {
        peer_id: String,
        peer_name: String,
        short_id: String,
    },
    /// Explicit fail-closed confirmation before granting MCP session access to unlocked private notes.
    ConfirmMcpVault,
    /// Morphing Split-Button New Note menu (`New checklist` / `New private note`).
    NewNoteMenu,
    /// Morphing Split-Button per-peer Sync menu (`Sync now` / `Unpair`).
    PeerSyncMenu(PeerId),
    /// Filter-by-tag popover menu.
    TagFilterMenu,
    /// Confirm deleting a note.
    ConfirmDelete(NoteId),
    /// Confirm deleting multiple selected notes in bulk.
    ConfirmBulkDelete,
    /// Note actions overflow dropdown (`Pin` / `Archive` / `Copy` / `Export` / `Add tag` / `Delete`).
    NoteMoreMenu(NoteId),
    /// Right-click context menu on a note card in Compact or Studio.
    CardContextMenu {
        note_id: NoteId,
        pos: (i16, i16),
    },
    /// Inline Settings dropdown picker.
    SettingsPicker(SettingsPickerKind),
    /// 4-digit PIN setup / unlock / change-PIN dialpad modal dialog.
    VaultGate {
        create_after_unlock: bool,
    },
    /// Full-view image lightbox modal when clicking an inline preview image.
    ImagePreview {
        path: String,
        alt: String,
    },
}

impl ActiveDialog {
    /// Returns `true` for full modal dialogs (with scrim) and `false` for lightweight dropdowns.
    #[must_use]
    pub const fn is_blocking_modal(&self) -> bool {
        matches!(
            self,
            Self::VaultGate { .. }
                | Self::ShowPairing
                | Self::PeerInfo(_)
                | Self::Trash
                | Self::Purge(_)
                | Self::PairWithPeer { .. }
                | Self::ConfirmMcpVault
                | Self::ConfirmDelete(_)
                | Self::ConfirmBulkDelete
                | Self::ImagePreview { .. }
        )
    }
}

/// Which Settings dropdown picker is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPickerKind {
    AutoLock,
    Retention,
}

/// Commands dispatched from background Tokio tasks (LAN sync, IPC server, MCP HTTP) back
/// onto the GPUI foreground thread cleanly.
#[derive(Debug)]
pub enum AsyncUiEvent {
    EngineEventReceived(EngineEvent),
    Toast(String),
    SyncStateUpdated {
        force: bool,
    },
    LanSyncStartResult {
        ok: bool,
        error: Option<String>,
    },
    PairResult {
        ok: bool,
        message: String,
    },
    McpHttpStateChanged {
        running: bool,
        endpoint: Option<String>,
    },
    McpHttpStartFailed(String),
    IpcToggle {
        expanded: bool,
    },
    IpcShow {
        expanded: bool,
    },
    IpcHide,
}

/// Single shared reactive GPUI state entity (`Entity<AppStore>`) observed simultaneously by
/// both the Compact Tray Popover and the Expanded Studio window.
///
/// Swapping Compact ↔ Expanded preserves the exact active note, unsaved edits, editor mode,
/// search filter, and Private Vault unlocked session with zero state loss.
#[allow(clippy::struct_excessive_bools)]
pub struct AppStore {
    pub engine: AeroNoteEngine,
    pub tokio: tokio::runtime::Handle,
    pub async_tx: tokio::sync::mpsc::UnboundedSender<AsyncUiEvent>,
    mcp_http_handle: Arc<Mutex<Option<McpHttpHandle>>>,

    pub nav: NavDestination,
    pub tab: NoteTab,
    pub editor_mode: EditorViewMode,
    pub compact_editing: bool,

    pub settings: AppSettings,
    palette: Option<(bool, OrbitTheme)>,
    pub trash: Vec<aeronote_app::TrashItem>,
    pub device_name: String,

    pub search_query: String,
    pub tag_filter: Option<String>,
    pub notes: Vec<NoteSummary>,
    pub tags: Vec<(String, usize)>,
    pub multi_mode: bool,
    pub bulk_selected: HashSet<NoteId>,

    pub selected_note_id: Option<NoteId>,
    pub active_note: Option<Note>,
    /// True when `active_note` is a brand-new blank draft kept purely in memory until first edit.
    pub active_is_draft: bool,
    /// Incremented whenever `active_note` is loaded/replaced externally so text inputs resync.
    pub note_revision: u64,
    pub save_status: String,
    pub save_error: bool,
    pub inspector_tags_expanded: bool,

    // Focus & modal synchronization nonces observed by CompactView / StudioView
    pub focus_title_nonce: u64,
    pub dialog_open_nonce: u64,
    pub dialog_close_nonce: u64,

    // Private Vault state
    pub vault_initialized: bool,
    pub vault_unlocked: bool,
    pub in_vault: bool,
    pub vault_gate_mode: VaultGateMode,
    pub vault_pin_input: String,
    pub vault_pin_confirm: String,
    pub vault_setup_confirming: bool,
    vault_change_old_pin: String,
    vault_change_new_pin: String,
    pub vault_error: Option<String>,
    pub vault_remaining_secs: Option<u64>,

    // Pure-LAN Sync state
    pub sync_running: bool,
    pub sync_state: SyncState,
    sync_visual_until: Option<Instant>,
    pub peers: Vec<PeerInfo>,
    pub conflicts: Vec<ConflictRecord>,
    pub active_qr: Option<QrPairingSession>,
    pub active_pin: Option<PinPairingSession>,
    pub pair_busy: bool,
    pub pair_error: Option<String>,

    // MCP Server state
    pub mcp_http_running: bool,
    pub mcp_http_endpoint: Option<String>,
    pub mcp_private_allowed: bool,
    pub mcp_audit: Vec<McpAuditEntry>,

    // Transient UI overlays
    pub dialog: Option<ActiveDialog>,
    pub inline_conflict: Option<InlineConflictState>,
    pub window_is_compact: bool,
    pub toast: Option<ToastNotice>,
    pub file_dialog_open: bool,
    file_dialog_closed_at: Option<Instant>,
    /// In-memory decoded image cache keyed by normalized vault-relative attachment path.
    /// Private entries are purged immediately when the Private Vault locks.
    image_cache: Mutex<HashMap<String, Arc<Image>>>,
}

impl std::fmt::Debug for AppStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppStore")
            .field("nav", &self.nav)
            .field("selected_note_id", &self.selected_note_id)
            .field("vault_unlocked", &self.vault_unlocked)
            .field("sync_running", &self.sync_running)
            .finish_non_exhaustive()
    }
}

impl AppStore {
    /// Creates the single shared `AppStore` wrapping `engine` and initializes its caches.
    pub fn new(
        engine: AeroNoteEngine,
        tokio: tokio::runtime::Handle,
        async_tx: tokio::sync::mpsc::UnboundedSender<AsyncUiEvent>,
    ) -> Self {
        let settings = engine.settings().unwrap_or_default();
        let device_name = engine
            .device_identity()
            .map_or_else(|_| "AeroNote".to_owned(), |d| d.device_name);
        let vault_initialized = engine.is_vault_initialized().unwrap_or(false);
        let vault_unlocked = engine.is_vault_unlocked();

        let initial_compact =
            matches!(
                settings.window_mode,
                aeronote_app::WindowPreference::Compact
            ) || (matches!(settings.window_mode, aeronote_app::WindowPreference::Last)
                && !settings.last_expanded);
        let initial_preview = if initial_compact {
            settings.preview_on_open_compact()
        } else {
            settings.preview_on_open_full()
        };

        let mut store = Self {
            engine,
            tokio,
            async_tx,
            mcp_http_handle: Arc::new(Mutex::new(None)),
            nav: NavDestination::Notes,
            tab: NoteTab::Active,
            editor_mode: if initial_preview {
                EditorViewMode::Preview
            } else {
                EditorViewMode::Edit
            },
            compact_editing: false,
            palette: if settings.matugen {
                crate::theme::dux_palette()
            } else {
                None
            },
            trash: Vec::new(),
            settings,
            device_name,
            search_query: String::new(),
            tag_filter: None,
            notes: Vec::new(),
            tags: Vec::new(),
            multi_mode: false,
            bulk_selected: HashSet::new(),
            selected_note_id: None,
            active_note: None,
            active_is_draft: false,
            note_revision: 1,
            save_status: "Saved locally".to_owned(),
            save_error: false,
            inspector_tags_expanded: false,
            focus_title_nonce: 0,
            dialog_open_nonce: 0,
            dialog_close_nonce: 0,
            vault_initialized,
            vault_unlocked,
            in_vault: false,
            vault_gate_mode: VaultGateMode::UnlockOrSetup,
            vault_pin_input: String::new(),
            vault_pin_confirm: String::new(),
            vault_setup_confirming: false,
            vault_change_old_pin: String::new(),
            vault_change_new_pin: String::new(),
            vault_error: None,
            vault_remaining_secs: None,
            sync_running: false,
            sync_state: SyncState::Idle,
            sync_visual_until: None,
            peers: Vec::new(),
            conflicts: Vec::new(),
            active_qr: None,
            active_pin: None,
            pair_busy: false,
            pair_error: None,
            mcp_http_running: false,
            mcp_http_endpoint: None,
            mcp_private_allowed: false,
            mcp_audit: Vec::new(),
            dialog: None,
            inline_conflict: None,
            window_is_compact: initial_compact,
            toast: None,
            file_dialog_open: false,
            file_dialog_closed_at: None,
            image_cache: Mutex::new(HashMap::new()),
        };
        store.reload_all_sync();
        // Auto-select first note in Expanded Studio if vault already has notes
        if let Some(first) = store.notes.first() {
            let first_id = first.id;
            if let Ok(note) = store.engine.get_note(first_id) {
                store.selected_note_id = Some(first_id);
                store.active_note = Some(note);
            }
        }
        store
    }

    /// Returns the active Orbit theme resolved from persisted settings.
    #[must_use]
    pub fn theme(&self) -> OrbitTheme {
        self.palette
            .map_or_else(|| OrbitTheme::resolve(self.is_dark()), |(_, theme)| theme)
    }

    /// Returns `true` when Orbit dark mode is active.
    #[must_use]
    pub const fn is_dark(&self) -> bool {
        if let Some((dark, _)) = self.palette {
            dark
        } else {
            matches!(self.settings.theme_mode, ThemeMode::Dark)
        }
    }

    /// Starts optional background services configured in `settings.toml` (LAN sync & MCP HTTP).
    pub fn start_configured_services(&mut self) {
        if self.settings.auto_sync_wifi && !self.sync_running {
            self.start_lan_sync_bg();
        }
        if self.settings.mcp_enabled && self.settings.mcp_http_enabled && !self.mcp_http_running {
            self.start_mcp_http_bg();
        }
    }

    /// Cleanly stops background MCP HTTP and LAN sync services before exit.
    pub fn stop_all_background_services(&mut self) {
        self.stop_mcp_http_bg();
        if self.sync_running {
            self.sync_running = false;
            self.engine.cancel_pairing();
        }
    }

    /// Opens a modal dialog or dropdown popover, clearing stale inline errors and signaling views
    /// to focus the appropriate input or root container.
    pub fn open_dialog(&mut self, dialog: ActiveDialog, cx: &mut Context<Self>) {
        if dialog == ActiveDialog::Trash {
            match self.engine.list_trash() {
                Ok(items) => self.trash = items,
                Err(err) => {
                    self.show_toast(err.to_string(), cx);
                    return;
                }
            }
        } else if !matches!(dialog, ActiveDialog::Purge(_)) {
            self.trash.clear();
        }
        self.pair_error = None;
        self.dialog = Some(dialog);
        self.dialog_open_nonce = self.dialog_open_nonce.wrapping_add(1);
        cx.notify();
    }

    /// Closes any active dialog/dropdown, cancelling any open LAN pairing window on the network
    /// and signaling views to clear sensitive modal input buffers.
    pub fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.trash.clear();
        if matches!(self.dialog, Some(ActiveDialog::ShowPairing)) {
            self.engine.cancel_pairing();
            self.active_qr = None;
            self.active_pin = None;
        }
        self.pair_busy = false;
        self.pair_error = None;
        self.vault_error = None;
        self.vault_gate_mode = VaultGateMode::UnlockOrSetup;
        self.vault_pin_input.clear();
        self.vault_pin_confirm.clear();
        self.vault_setup_confirming = false;
        self.vault_change_old_pin.clear();
        self.vault_change_new_pin.clear();
        self.dialog = None;
        self.dialog_close_nonce = self.dialog_close_nonce.wrapping_add(1);
        cx.notify();
    }

    /// Displays a transient Orbit toast notification.
    pub fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(ToastNotice {
            message: msg.into(),
            shown_at: Instant::now(),
            duration: Duration::from_millis(2600),
            action: None,
        });
        cx.notify();
    }

    /// Displays a transient Orbit toast with an "Open folder" shortcut button.
    pub fn show_toast_with_folder(
        &mut self,
        msg: impl Into<String>,
        folder: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.toast = Some(ToastNotice {
            message: msg.into(),
            shown_at: Instant::now(),
            duration: Duration::from_millis(4800),
            action: Some(ToastAction::OpenFolder {
                label: "Open folder".to_owned(),
                path: folder,
            }),
        });
        cx.notify();
    }

    /// Opens an exported destination folder in the OS file manager and dismisses the toast.
    pub fn open_exported_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.toast = None;
        if let Err(err) = open_folder_in_file_manager(path) {
            self.show_toast(err, cx);
        } else {
            cx.notify();
        }
    }

    pub fn finish_file_dialog(&mut self) {
        self.file_dialog_open = false;
        self.file_dialog_closed_at = Some(Instant::now());
    }

    /// Returns `true` while a native OS file picker is open or just closed, preventing
    /// Compact mode's blur-to-hide from dismissing the popover unexpectedly.
    #[must_use]
    pub fn is_file_dialog_guard_active(&self) -> bool {
        self.file_dialog_open
            || self
                .file_dialog_closed_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(450))
    }

    /// Periodic 1s UI ticker handling toasts, auto-lock transitions, pairing timers,
    /// peer discovery and the animated sync indicator.
    #[allow(clippy::too_many_lines)]
    pub fn tick_1s(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if self.settings.matugen
            && let Some(palette) = crate::theme::dux_palette()
            && self.palette != Some(palette)
        {
            self.palette = Some(palette);
            crate::theme::apply_palette(palette.0, &palette.1, cx);
            changed = true;
        }
        if let Some(toast) = &self.toast
            && toast.shown_at.elapsed() >= toast.duration
        {
            self.toast = None;
            changed = true;
        }

        let unlocked = self.engine.is_vault_unlocked();
        if unlocked != self.vault_unlocked {
            self.vault_unlocked = unlocked;
            if !unlocked {
                self.mcp_private_allowed = false;
                self.trash.retain(|t| !t.private);
                self.clear_inline_conflict_if_active();
                self.leave_private_view();
                self.reload_notes_sync();
                self.select_first_visible_note_if_missing();
                self.toast = Some(ToastNotice {
                    message: "Private notes locked".to_owned(),
                    shown_at: Instant::now(),
                    duration: Duration::from_millis(2600),
                    action: None,
                });
            }
            refresh_tray_menu(cx);
            changed = true;
        }
        let rem = self.engine.auto_lock_remaining_secs().ok().flatten();
        if rem != self.vault_remaining_secs {
            self.vault_remaining_secs = rem;
            changed = true;
        }

        // Refresh countdown & expire 60s QR/PIN sessions cleanly in UI
        if matches!(self.dialog, Some(ActiveDialog::ShowPairing))
            && (self.active_qr.is_some() || self.active_pin.is_some())
        {
            changed = true;
        }
        if self.active_qr.as_ref().is_some_and(|s| !s.is_valid()) {
            self.active_qr = None;
            changed = true;
        }
        if self.active_pin.as_ref().is_some_and(|s| !s.is_valid()) {
            self.active_pin = None;
            changed = true;
        }

        if self.sync_running
            && let Ok(peers) = self.engine.all_lan_peers()
            && peers != self.peers
        {
            self.peers = peers;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn is_sync_visual_held(&self) -> bool {
        self.sync_visual_until
            .is_some_and(|until| Instant::now() < until)
    }

    /// Reloads notes, tags, vault status, peers, conflicts, and MCP audit log from `AeroNoteEngine`.
    pub fn reload_all_sync(&mut self) {
        self.settings = self
            .engine
            .settings()
            .unwrap_or_else(|_| self.settings.clone());
        if let Ok(id) = self.engine.device_identity() {
            self.device_name = id.device_name;
        }
        self.vault_initialized = self.engine.is_vault_initialized().unwrap_or(false);
        self.vault_unlocked = self.engine.is_vault_unlocked();
        let just_locked = !self.vault_unlocked && self.in_vault;
        if !self.vault_unlocked {
            self.clear_inline_conflict_if_active();
            self.leave_private_view();
            self.trash.retain(|t| !t.private);
        }
        self.vault_remaining_secs = self.engine.auto_lock_remaining_secs().ok().flatten();
        if !self.is_sync_visual_held() {
            self.sync_state = self.engine.sync_state();
        }
        self.peers = self.engine.all_lan_peers().unwrap_or_default();
        self.conflicts = self.engine.list_conflicts().unwrap_or_default();
        self.mcp_private_allowed = self.engine.is_mcp_private_vault_access_allowed();
        self.mcp_audit = self.engine.recent_mcp_audit(40);
        self.reload_notes_sync();
        if just_locked {
            self.select_first_visible_note_if_missing();
        }
    }

    /// Reloads filtered notes and tag list for the current tab/search/tag filter
    /// without touching `active_note` or `note_revision` (safe to call on every local keystroke).
    ///
    /// Unlocking switches the list and its filters to the private collection.
    pub fn refresh_note_list_only(&mut self) {
        let scope = if self.in_vault && self.vault_unlocked {
            NoteScopeFilter::PrivateOnly
        } else {
            NoteScopeFilter::PublicOnly
        };
        let q = self.search_query.trim();
        let filter = NoteFilter {
            scope,
            done: Some(self.tab == NoteTab::Archive),
            pinned: None,
            tag: self.tag_filter.clone(),
            query: None,
            limit: None,
            sort: NoteSort::PinnedThenUpdatedDesc,
        };
        self.notes = if q.is_empty() {
            self.engine.list_notes(&filter).unwrap_or_default()
        } else {
            self.engine
                .search_notes(q, &filter)
                .unwrap_or_default()
                .into_iter()
                .map(|hit| hit.note)
                .collect()
        };
        self.tags = self.engine.list_tags(scope).unwrap_or_default();
    }

    fn select_first_visible_note_if_missing(&mut self) {
        if self.active_is_draft {
            return;
        }
        let visible = self
            .selected_note_id
            .is_some_and(|id| self.notes.iter().any(|n| n.id == id));
        if !visible {
            if let Some(first) = self.notes.first() {
                let id = first.id;
                self.selected_note_id = Some(id);
                self.active_note = self.engine.get_note(id).ok();
                self.inline_conflict = None;
                let preview = if self.window_is_compact {
                    self.settings.preview_on_open_compact()
                } else {
                    self.settings.preview_on_open_full()
                };
                self.editor_mode = if preview {
                    EditorViewMode::Preview
                } else {
                    EditorViewMode::Edit
                };
                self.inspector_tags_expanded = false;
            } else {
                self.selected_note_id = None;
                self.active_note = None;
                self.inline_conflict = None;
                if self.editor_mode == EditorViewMode::ResolveConflict {
                    self.editor_mode = EditorViewMode::Preview;
                }
                self.inspector_tags_expanded = false;
            }
            self.note_revision += 1;
        }
    }

    /// Reloads filtered notes, tags, and synchronizes `active_note` against external disk/sync/MCP
    /// updates without disturbing the active editor caret for POSIX trailing-newline normalization.
    pub fn reload_notes_sync(&mut self) {
        self.refresh_note_list_only();

        if !self.active_is_draft
            && let Some(sel_id) = self.selected_note_id
        {
            if let Ok(fresh) = self.engine.get_note(sel_id) {
                let text_changed = self.active_note.as_ref().is_none_or(|a| {
                    a.frontmatter.title != fresh.frontmatter.title
                        || !body_matches_disk(&a.body, &fresh.body)
                });
                let meta_changed = self
                    .active_note
                    .as_ref()
                    .is_none_or(|a| a.frontmatter != fresh.frontmatter);
                if text_changed {
                    self.active_note = Some(fresh);
                    self.note_revision += 1;
                } else if meta_changed {
                    if let Some(ref mut cur) = self.active_note {
                        cur.frontmatter = fresh.frontmatter;
                        cur.filename = fresh.filename;
                        cur.content_hash = fresh.content_hash;
                    } else {
                        self.active_note = Some(fresh);
                    }
                }
            } else {
                self.active_note = None;
                self.selected_note_id = None;
                self.note_revision += 1;
            }
        }
    }

    // -------------------------------------------------------------------------
    // Navigation, tabs, search & filters
    // -------------------------------------------------------------------------

    pub fn set_nav(&mut self, dest: NavDestination, cx: &mut Context<Self>) {
        if dest == NavDestination::Notes {
            self.rename_active_if_untitled();
        } else {
            self.finalize_leaving_active_note();
        }
        if matches!(self.dialog, Some(ActiveDialog::ShowPairing)) {
            self.engine.cancel_pairing();
            self.active_qr = None;
            self.active_pin = None;
        }
        self.pair_busy = false;
        self.nav = dest;
        self.dialog = None;
        self.dialog_close_nonce = self.dialog_close_nonce.wrapping_add(1);
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.compact_editing = false;
        self.clear_inline_conflict_if_active();
        self.inspector_tags_expanded = false;
        self.reload_all_sync();
        if dest == NavDestination::Notes {
            self.select_first_visible_note_if_missing();
        }
        cx.notify();
    }

    fn reset_collection(&mut self, private: bool) {
        self.in_vault = private;
        self.tab = NoteTab::Active;
        self.search_query.clear();
        self.tag_filter = None;
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.active_note = None;
        self.selected_note_id = None;
        self.active_is_draft = false;
        self.compact_editing = false;
        self.inspector_tags_expanded = false;
        self.dialog = None;
        self.dialog_close_nonce = self.dialog_close_nonce.wrapping_add(1);
        self.note_revision += 1;
    }

    fn leave_private_view(&mut self) {
        if self.in_vault || self.active_note.as_ref().is_some_and(Note::is_private) {
            self.reset_collection(false);
        }
    }

    fn enter_private_view(&mut self, create: bool, cx: &mut Context<Self>) {
        self.finalize_leaving_active_note();
        self.reset_collection(true);
        self.nav = NavDestination::Notes;
        self.reload_all_sync();
        refresh_tray_menu(cx);
        if create {
            self.create_note(true, false, cx);
        } else {
            self.select_first_visible_note_if_missing();
            cx.notify();
        }
    }

    pub fn toggle_vault_lock(&mut self, cx: &mut Context<Self>) {
        if self.in_vault {
            self.lock_vault(cx);
        } else if self.vault_unlocked {
            self.enter_private_view(false, cx);
        } else {
            self.open_vault_gate(false, cx);
        }
    }

    pub fn has_filter(&self) -> bool {
        !self.search_query.is_empty() || self.tag_filter.is_some()
    }

    pub fn empty_collection(&self) -> bool {
        self.notes.is_empty() && !self.active_is_draft && !self.has_filter()
    }

    pub fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.tag_filter = None;
        self.search_query.clear();
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        cx.notify();
    }

    /// Opens the 4-digit PIN setup / unlock dialpad modal over the current workspace.
    pub fn open_vault_gate(&mut self, create_after_unlock: bool, cx: &mut Context<Self>) {
        self.vault_gate_mode = VaultGateMode::UnlockOrSetup;
        self.vault_pin_input.clear();
        self.vault_pin_confirm.clear();
        self.vault_setup_confirming = false;
        self.vault_change_old_pin.clear();
        self.vault_change_new_pin.clear();
        self.vault_error = None;
        self.open_dialog(
            ActiveDialog::VaultGate {
                create_after_unlock,
            },
            cx,
        );
    }

    /// Opens the 3-step Change PIN flow directly inside the existing 4-digit PIN dialpad modal.
    pub fn open_change_pin(&mut self, cx: &mut Context<Self>) {
        self.vault_gate_mode = VaultGateMode::ChangePinCurrent;
        self.vault_pin_input.clear();
        self.vault_pin_confirm.clear();
        self.vault_setup_confirming = false;
        self.vault_change_old_pin.clear();
        self.vault_change_new_pin.clear();
        self.vault_error = None;
        self.open_dialog(
            ActiveDialog::VaultGate {
                create_after_unlock: false,
            },
            cx,
        );
    }

    /// Tracks which desktop window form factor is currently active so opening a note
    /// respects the separate Compact vs. Full "Open in preview" toggle.
    pub const fn set_window_is_compact(&mut self, compact: bool) {
        self.window_is_compact = compact;
    }

    /// Returns `true` when `note_id` currently has one or more unresolved conflict copies.
    #[must_use]
    pub fn note_has_conflict(&self, note_id: NoteId) -> bool {
        self.conflicts.iter().any(|c| c.original_note_id == note_id)
    }

    fn clear_inline_conflict_if_active(&mut self) {
        if let Some(state) = self.inline_conflict.take() {
            if self.editor_mode == EditorViewMode::ResolveConflict {
                self.editor_mode = state.return_mode;
            }
        } else if self.editor_mode == EditorViewMode::ResolveConflict {
            self.editor_mode = EditorViewMode::Preview;
        }
    }

    pub fn set_tab(&mut self, tab: NoteTab, cx: &mut Context<Self>) {
        if tab == self.tab {
            self.rename_active_if_untitled();
        } else {
            self.finalize_leaving_active_note();
            self.search_query.clear();
            self.tag_filter = None;
        }
        self.tab = tab;
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.clear_inline_conflict_if_active();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        cx.notify();
    }

    pub fn set_editor_mode(&mut self, mode: EditorViewMode, cx: &mut Context<Self>) {
        self.rename_active_if_untitled();
        if mode != EditorViewMode::ResolveConflict {
            self.inline_conflict = None;
        }
        self.editor_mode = mode;
        self.note_revision += 1;
        cx.notify();
    }

    pub fn set_search_query(&mut self, query: String, cx: &mut Context<Self>) {
        if self.search_query == query {
            return;
        }
        self.search_query = query;
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        cx.notify();
    }

    pub fn set_tag_filter(&mut self, tag: Option<String>, cx: &mut Context<Self>) {
        self.tag_filter = tag;
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Notes CRUD & live editing
    // -------------------------------------------------------------------------

    pub fn select_note(&mut self, id: NoteId, open_compact_editor: bool, cx: &mut Context<Self>) {
        if self.selected_note_id == Some(id) {
            self.rename_active_if_untitled();
        } else {
            self.finalize_leaving_active_note();
        }
        match self.engine.get_note(id) {
            Ok(note) => {
                let switching = self.selected_note_id != Some(id);
                if switching || open_compact_editor {
                    self.inline_conflict = None;
                    let open_in_preview = if open_compact_editor {
                        self.settings.preview_on_open_compact()
                    } else {
                        self.settings.preview_on_open_full()
                    };
                    self.editor_mode = if open_in_preview {
                        EditorViewMode::Preview
                    } else {
                        EditorViewMode::Edit
                    };
                }
                self.selected_note_id = Some(id);
                self.active_note = Some(note);
                self.note_revision += 1;
                self.inspector_tags_expanded = false;
                self.save_error = false;
                self.save_status.clear();
                self.save_status.push_str("Saved locally");
                if open_compact_editor {
                    self.compact_editing = true;
                }
                if self.vault_unlocked {
                    self.engine.touch_vault_activity();
                }
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("Unable to open note: {err}"), cx);
            }
        }
    }

    pub fn create_note(&mut self, private: bool, checklist: bool, cx: &mut Context<Self>) {
        if private && !self.vault_unlocked {
            self.open_vault_gate(true, cx);
            return;
        }
        self.finalize_leaving_active_note();
        if self.in_vault && !private {
            self.lock_vault(cx);
        }
        if self.in_vault != private {
            self.reset_collection(private);
        }
        let tags = self.tag_filter.clone().map_or_else(Vec::new, |t| vec![t]);

        if !checklist {
            let now = Utc::now();
            let draft = Note {
                frontmatter: Frontmatter::new("", tags, now),
                body: String::new(),
                filename: String::new(),
                kind: if private {
                    NoteKind::PrivateEnc
                } else {
                    NoteKind::PublicMd
                },
                content_hash: [0_u8; 32],
            };
            let id = draft.id();
            self.nav = NavDestination::Notes;
            self.tab = NoteTab::Active;
            self.search_query.clear();
            self.multi_mode = false;
            self.bulk_selected.clear();
            self.dialog = None;
            self.active_is_draft = true;
            self.selected_note_id = Some(id);
            self.active_note = Some(draft);
            self.note_revision += 1;
            self.inspector_tags_expanded = false;
            self.compact_editing = true;
            self.editor_mode = EditorViewMode::Edit;
            self.save_error = false;
            self.save_status.clear();
            self.save_status.push_str("Draft");
            self.focus_title_nonce = self.focus_title_nonce.wrapping_add(1);
            self.refresh_note_list_only();
            cx.notify();
            return;
        }

        let title = "New checklist";
        let content = "- [ ] First task\n- [ ] Second task\n".to_owned();

        match self.engine.create_note(CreateNoteRequest {
            title: title.to_owned(),
            content,
            tags,
            pinned: false,
            done: false,
            private,
        }) {
            Ok(note) => {
                let id = note.id();
                self.nav = NavDestination::Notes;
                self.tab = NoteTab::Active;
                self.search_query.clear();
                self.multi_mode = false;
                self.bulk_selected.clear();
                self.dialog = None;
                self.active_is_draft = false;
                self.selected_note_id = Some(id);
                self.active_note = Some(note);
                self.note_revision += 1;
                self.inspector_tags_expanded = false;
                self.compact_editing = true;
                self.editor_mode = EditorViewMode::Edit;
                self.save_error = false;
                self.save_status.clear();
                self.save_status.push_str("Saved locally");
                self.focus_title_nonce = self.focus_title_nonce.wrapping_add(1);
                self.reload_notes_sync();
                cx.notify();
            }
            Err(err) => self.show_toast(format!("Failed to create note: {err}"), cx),
        }
    }

    fn materialize_active_draft(&mut self) -> Result<NoteId, String> {
        let Some(draft) = self.active_note.as_ref() else {
            return Err("No active draft".to_owned());
        };
        let title = draft.frontmatter.title.clone();
        let body = draft.body.clone();
        let tags = draft.frontmatter.tags.clone();
        let pinned = draft.frontmatter.pinned;
        let done = draft.frontmatter.done;
        let private = draft.is_private();

        match self.engine.create_draft_note(CreateNoteRequest {
            title,
            content: body.clone(),
            tags,
            pinned,
            done,
            private,
        }) {
            Ok(mut created) => {
                // Preserve exact in-memory editor body string (without serializer's added
                // POSIX trailing newline) so materialization never resets the editor caret.
                created.body = body;
                let created_id = created.id();
                self.active_is_draft = false;
                self.selected_note_id = Some(created_id);
                self.active_note = Some(created);
                self.save_error = false;
                self.save_status.clear();
                self.save_status.push_str("Saved locally");
                Ok(created_id)
            }
            Err(err) => Err(err.to_string()),
        }
    }

    /// Saves live title/body edits atomically to disk via `AeroNoteEngine`, suppressing the
    /// self-emitted `EngineEvent::NoteUpdated` echo so fast typing never triggers reload loops.
    pub fn save_active_edits(
        &mut self,
        new_title: Option<String>,
        new_body: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(ref current) = self.active_note else {
            return;
        };
        let id = current.id();
        let title_changed = new_title
            .as_deref()
            .is_some_and(|t| t != current.frontmatter.title);
        let body_changed = new_body.as_deref().is_some_and(|b| b != current.body);
        if !title_changed && !body_changed {
            return;
        }

        if self.active_is_draft {
            if let Some(ref mut draft) = self.active_note {
                if let Some(title) = new_title {
                    draft.frontmatter.title = title;
                }
                if let Some(body) = new_body {
                    draft.body = body;
                }
                if draft.frontmatter.title.trim().is_empty() && draft.body.trim().is_empty() {
                    cx.notify();
                    return;
                }
            }
            match self.materialize_active_draft() {
                Ok(_) => {
                    self.refresh_note_list_only();
                    cx.notify();
                }
                Err(err) => {
                    self.save_error = true;
                    self.save_status = format!("Save error: {err}");
                    cx.notify();
                }
            }
            return;
        }

        let body_snapshot = new_body.clone();
        match self.engine.update_note(UpdateNoteRequest {
            id,
            title: new_title,
            content: new_body,
            tags: None,
            expected_updated_at: None,
        }) {
            Ok(mut updated) => {
                // Preserve exact in-memory editor body string (e.g. without serializer's added
                // POSIX trailing newline) so local keystrokes NEVER trigger a set_value cursor reset.
                if let Some(ref edited_body) = body_snapshot {
                    updated.body.clone_from(edited_body);
                }
                self.active_note = Some(updated);
                self.save_error = false;
                self.save_status.clear();
                self.save_status.push_str("Saved locally");
                self.refresh_note_list_only();
                cx.notify();
            }
            Err(err) => {
                self.save_error = true;
                self.save_status = format!("Save error: {err}");
                cx.notify();
            }
        }
    }

    /// Silently removes the active note if both its title and content are completely empty,
    /// returning `true` when pruned. Never called mid-edit or on blur/mode-switch.
    pub fn prune_active_if_empty(&mut self) -> bool {
        if self.active_is_draft {
            self.active_is_draft = false;
            self.selected_note_id = None;
            self.active_note = None;
            self.compact_editing = false;
            self.note_revision += 1;
            return true;
        }
        let Some(ref current) = self.active_note else {
            return false;
        };
        if !current.frontmatter.title.trim().is_empty() || !current.body.trim().is_empty() {
            return false;
        }
        let id = current.id();
        self.selected_note_id = None;
        self.active_note = None;
        self.compact_editing = false;
        self.note_revision += 1;
        let _ = self.engine.delete_note(id);
        self.reload_notes_sync();
        true
    }

    /// Finalizes leaving the active note: prunes it if completely empty, otherwise renames
    /// `untitled*.md` once it has a real title.
    pub fn finalize_leaving_active_note(&mut self) {
        if !self.prune_active_if_empty() {
            self.rename_active_if_untitled();
        }
    }

    /// Leaves the Compact note editor back to the notes list, pruning blank drafts cleanly.
    pub fn leave_compact_editor(&mut self, cx: &mut Context<Self>) {
        self.finalize_leaving_active_note();
        self.clear_inline_conflict_if_active();
        self.compact_editing = false;
        cx.notify();
    }

    /// Syncs the active note's on-disk filename and archive folder with its title
    /// (called on title blur, Enter, note switch, mode toggle, or window close).
    pub fn rename_active_if_untitled(&mut self) {
        if self.active_is_draft {
            return;
        }
        let Some(ref current) = self.active_note else {
            return;
        };
        if current.is_private() || current.frontmatter.title.trim().is_empty() {
            return;
        }
        let id = current.id();
        let preserved_body = current.body.clone();
        if let Ok(Some(mut renamed)) = self.engine.sync_public_filename(id) {
            renamed.body = preserved_body;
            self.active_note = Some(renamed);
            self.refresh_note_list_only();
        }
    }

    /// Imports raw image bytes into the current note's scope (public `attachments/` or
    /// encrypted `private/attachments/`), returning `(alt, rel_path)`.
    pub fn import_image_bytes(
        &mut self,
        bytes: &[u8],
        alt: &str,
    ) -> Result<(String, String), String> {
        let is_private = self
            .active_note
            .as_ref()
            .map_or(self.in_vault, Note::is_private);
        let rel = self
            .engine
            .import_attachment_bytes(bytes, is_private)
            .map_err(|e| e.to_string())?;
        Ok((alt.trim().to_owned(), rel))
    }

    /// Imports an on-disk image file into the current note's scope, returning `(alt, rel_path)`.
    pub fn import_image_file(&mut self, path: &Path) -> Result<(String, String), String> {
        let is_private = self
            .active_note
            .as_ref()
            .map_or(self.in_vault, Note::is_private);
        let rel = self
            .engine
            .import_attachment_file(path, is_private)
            .map_err(|e| e.to_string())?;
        let alt = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("image")
            .trim()
            .to_owned();
        Ok((alt, rel))
    }

    /// Loads (and caches in RAM) a vault-local image attachment for Preview / Lightbox rendering.
    /// Private attachments are decrypted strictly while unlocked and cleared immediately on lock.
    pub fn load_preview_image(&self, raw_ref: &str) -> Result<Arc<Image>, String> {
        let Some(key) = aeronote_app::storage::normalize_attachment_ref(raw_ref) else {
            return Err("External or unsupported image path".to_owned());
        };
        if key.starts_with("private/") && !self.vault_unlocked {
            return Err("Unlock private notes to view image".to_owned());
        }
        if let Ok(cache) = self.image_cache.lock()
            && let Some(cached) = cache.get(&key)
        {
            return Ok(Arc::clone(cached));
        }
        let data = self.engine.read_attachment(&key).map_err(|e| match e {
            aeronote_domain::DomainError::VaultLocked => {
                "Unlock private notes to view image".to_owned()
            }
            _ => "Image file not found".to_owned(),
        })?;
        let format = match data.extension.as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "webp" => ImageFormat::Webp,
            "gif" => ImageFormat::Gif,
            _ => return Err("Unsupported image format".to_owned()),
        };
        let img = Arc::new(Image::from_bytes(format, data.bytes));
        if let Ok(mut cache) = self.image_cache.lock() {
            cache.insert(key, Arc::clone(&img));
        }
        Ok(img)
    }

    /// Evicts every decrypted private image from RAM (called on lock or auto-lock).
    pub fn clear_private_image_cache(&self) {
        if let Ok(mut cache) = self.image_cache.lock() {
            cache.retain(|k, _| !k.starts_with("private/"));
        }
    }

    pub fn toggle_checklist_item(&mut self, id: NoteId, index: usize, cx: &mut Context<Self>) {
        match self
            .engine
            .patch_note(id, NotePatch::ToggleChecklistItem { index })
        {
            Ok(updated) => {
                if self.selected_note_id == Some(id) {
                    self.active_note = Some(updated);
                    self.note_revision += 1;
                }
                self.save_error = false;
                self.save_status.clear();
                self.save_status.push_str("Saved locally");
                self.reload_notes_sync();
                cx.notify();
            }
            Err(err) => self.show_toast(format!("Checklist toggle failed: {err}"), cx),
        }
    }

    pub fn toggle_pin(&mut self, id: NoteId, cx: &mut Context<Self>) {
        if self.active_is_draft && self.selected_note_id == Some(id) {
            if let Some(ref mut draft) = self.active_note {
                draft.frontmatter.pinned = !draft.frontmatter.pinned;
                let pinned = draft.frontmatter.pinned;
                self.show_toast(
                    if pinned {
                        "Pinned note"
                    } else {
                        "Unpinned note"
                    },
                    cx,
                );
            }
            return;
        }
        match self.engine.toggle_pin(id) {
            Ok(updated) => {
                let pinned = updated.frontmatter.pinned;
                if self.selected_note_id == Some(id) {
                    self.active_note = Some(updated);
                }
                self.reload_notes_sync();
                self.show_toast(
                    if pinned {
                        "Pinned note"
                    } else {
                        "Unpinned note"
                    },
                    cx,
                );
            }
            Err(err) => self.show_toast(format!("Pin failed: {err}"), cx),
        }
    }

    pub fn toggle_done(&mut self, id: NoteId, cx: &mut Context<Self>) {
        if self.active_is_draft && self.selected_note_id == Some(id) {
            self.prune_active_if_empty();
            self.select_first_visible_note_if_missing();
            cx.notify();
            return;
        }
        self.rename_active_if_untitled();
        match self.engine.toggle_done(id) {
            Ok(updated) => {
                let done = updated.frontmatter.done;
                let moved_out_of_tab = (self.tab == NoteTab::Active && done)
                    || (self.tab == NoteTab::Archive && !done);
                if self.selected_note_id == Some(id) {
                    if moved_out_of_tab {
                        self.selected_note_id = None;
                        self.active_note = None;
                        self.compact_editing = false;
                        self.note_revision += 1;
                    } else {
                        self.active_note = Some(updated);
                    }
                }
                self.reload_notes_sync();
                if moved_out_of_tab {
                    self.select_first_visible_note_if_missing();
                }
                self.show_toast(
                    if done {
                        "Note archived"
                    } else {
                        "Note unarchived"
                    },
                    cx,
                );
            }
            Err(err) => self.show_toast(format!("Couldn’t update archive: {err}"), cx),
        }
    }

    pub fn delete_note(&mut self, id: NoteId, cx: &mut Context<Self>) {
        if self.active_is_draft && self.selected_note_id == Some(id) {
            self.dialog = None;
            self.prune_active_if_empty();
            self.select_first_visible_note_if_missing();
            cx.notify();
            return;
        }
        match self.engine.delete_note(id) {
            Ok(()) => {
                self.dialog = None;
                self.bulk_selected.remove(&id);
                if self.selected_note_id == Some(id) {
                    self.selected_note_id = None;
                    self.active_note = None;
                    self.compact_editing = false;
                    self.note_revision += 1;
                }
                self.reload_notes_sync();
                self.select_first_visible_note_if_missing();
                self.show_toast("Moved note to trash", cx);
            }
            Err(err) => self.show_toast(format!("Delete failed: {err}"), cx),
        }
    }

    pub fn add_tag_to_active(&mut self, tag: &str, cx: &mut Context<Self>) {
        let cleaned = tag.trim().trim_start_matches('#').to_lowercase();
        if cleaned.is_empty() {
            return;
        }
        let Some(id) = self.selected_note_id else {
            return;
        };
        if self.active_is_draft {
            if let Some(ref mut draft) = self.active_note
                && !draft.frontmatter.tags.contains(&cleaned)
            {
                draft.frontmatter.tags.push(cleaned);
            }
            self.show_toast("Added tag", cx);
            return;
        }
        match self.engine.set_tags(
            id,
            TagOperation::Add {
                tags: vec![cleaned],
            },
        ) {
            Ok(updated) => {
                self.active_note = Some(updated);
                self.reload_notes_sync();
                self.show_toast("Added tag", cx);
            }
            Err(err) => self.show_toast(format!("Tag failed: {err}"), cx),
        }
    }

    pub fn remove_tag_from_active(&mut self, tag: &str, cx: &mut Context<Self>) {
        let Some(id) = self.selected_note_id else {
            return;
        };
        if self.active_is_draft {
            if let Some(ref mut draft) = self.active_note {
                draft.frontmatter.tags.retain(|t| t != tag);
            }
            self.show_toast(format!("Removed #{tag}"), cx);
            return;
        }
        match self.engine.set_tags(
            id,
            TagOperation::Remove {
                tags: vec![tag.to_owned()],
            },
        ) {
            Ok(updated) => {
                self.active_note = Some(updated);
                self.reload_notes_sync();
                self.show_toast(format!("Removed #{tag}"), cx);
            }
            Err(err) => self.show_toast(format!("Remove tag failed: {err}"), cx),
        }
    }

    /// Copies a note's clean text (title + body, without internal YAML frontmatter)
    /// strictly to the clipboard.
    pub fn copy_note_by_id(&mut self, id: NoteId, cx: &mut Context<Self>) {
        let note = self
            .active_note
            .as_ref()
            .filter(|n| n.id() == id)
            .cloned()
            .or_else(|| self.engine.get_note(id).ok());
        let Some(note) = note else {
            return;
        };
        let mut clean = String::new();
        if !note.frontmatter.title.trim().is_empty() {
            clean.push_str(note.frontmatter.title.trim());
            if !note.body.is_empty() {
                clean.push_str("\n\n");
            }
        }
        clean.push_str(&note.body);
        cx.write_to_clipboard(ClipboardItem::new_string(clean));
        self.show_toast("Copied note", cx);
    }

    /// Copies the active note's clean text (title + body, without internal YAML frontmatter)
    /// strictly to the clipboard.
    pub fn copy_active_note(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_note_id {
            self.copy_note_by_id(id, cx);
        }
    }

    /// Exports a public note via the native OS Save dialog (with an "Open folder" toast action);
    /// for private notes, copies only to clipboard without touching disk.
    pub fn export_note_by_id(&mut self, id: NoteId, cx: &mut Context<Self>) {
        if self.active_is_draft && self.selected_note_id == Some(id) {
            self.show_toast("Nothing to export yet", cx);
            return;
        }
        if self.selected_note_id == Some(id) {
            self.rename_active_if_untitled();
        }
        let note = self
            .active_note
            .as_ref()
            .filter(|n| n.id() == id)
            .cloned()
            .or_else(|| self.engine.get_note(id).ok());
        let Some(note) = note else {
            return;
        };
        if note.is_private() {
            self.copy_note_by_id(id, cx);
            return;
        }
        let raw = match self
            .engine
            .read_raw_markdown(note.id(), self.vault_unlocked)
        {
            Ok(raw) => raw,
            Err(err) => {
                self.show_toast(format!("Export failed: {err}"), cx);
                return;
            }
        };

        self.prompt_single_note_export(note.filename, raw, false, cx);
    }

    /// Exports the active note via the native OS Save dialog (or copies to clipboard if private).
    pub fn export_active_note(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_note_id {
            self.export_note_by_id(id, cx);
        }
    }

    fn prompt_single_note_export(
        &mut self,
        export_name: String,
        raw: String,
        clear_multi: bool,
        cx: &mut Context<Self>,
    ) {
        if self.file_dialog_open {
            return;
        }
        let default_dir = default_export_directory(self.engine.vault_path());
        let fallback_dir = self.engine.vault_path().join(".aeronote").join("exports");
        self.file_dialog_open = true;
        let rx = cx.prompt_for_new_path(&default_dir, Some(&export_name));
        cx.spawn(async move |this, cx| {
            let picked = rx.await;
            let _ = this.update(cx, |s, cx| {
                s.finish_file_dialog();
                match picked {
                    Ok(Ok(Some(dest))) => {
                        if let Some(parent) = dest.parent()
                            && !parent.as_os_str().is_empty()
                        {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        match std::fs::write(&dest, raw.as_bytes()) {
                            Ok(()) => {
                                if clear_multi {
                                    s.multi_mode = false;
                                    s.bulk_selected.clear();
                                }
                                let name = dest
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or(&export_name);
                                let folder = dest.parent().unwrap_or(&dest).to_path_buf();
                                s.show_toast_with_folder(format!("Exported {name}"), folder, cx);
                            }
                            Err(err) => {
                                s.show_toast(format!("Export failed: {err}"), cx);
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(_)) | Err(_) => {
                        match write_exported_notes(&fallback_dir, &[(export_name.clone(), raw)]) {
                            Ok(_) => {
                                if clear_multi {
                                    s.multi_mode = false;
                                    s.bulk_selected.clear();
                                }
                                let _ = open_folder_in_file_manager(&fallback_dir);
                                s.show_toast_with_folder(
                                    format!("Exported {export_name}"),
                                    fallback_dir,
                                    cx,
                                );
                            }
                            Err(err) => {
                                s.show_toast(format!("Export failed: {err}"), cx);
                            }
                        }
                    }
                }
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Multi-select bulk actions
    // -------------------------------------------------------------------------

    pub fn toggle_multi_mode(&mut self, cx: &mut Context<Self>) {
        self.multi_mode = !self.multi_mode;
        if !self.multi_mode {
            self.bulk_selected.clear();
        }
        cx.notify();
    }

    pub fn toggle_bulk_select(&mut self, id: NoteId, cx: &mut Context<Self>) {
        self.multi_mode = true;
        if !self.bulk_selected.remove(&id) {
            self.bulk_selected.insert(id);
        }
        cx.notify();
    }

    pub fn bulk_select_all(&mut self, cx: &mut Context<Self>) {
        self.multi_mode = true;
        if !self.notes.is_empty()
            && self
                .notes
                .iter()
                .all(|n| self.bulk_selected.contains(&n.id))
        {
            self.bulk_selected.clear();
        } else {
            self.bulk_selected = self.notes.iter().map(|n| n.id).collect();
        }
        cx.notify();
    }

    pub fn clear_bulk_selection(&mut self, cx: &mut Context<Self>) {
        self.multi_mode = false;
        self.bulk_selected.clear();
        cx.notify();
    }

    pub fn bulk_toggle_pin(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<NoteId> = self.bulk_selected.iter().copied().collect();
        if ids.is_empty() {
            self.show_toast("Select at least one note", cx);
            return;
        }
        let all_pinned = ids.iter().all(|id| {
            self.notes
                .iter()
                .find(|n| n.id == *id)
                .is_some_and(|n| n.pinned)
        });
        let target_pinned = !all_pinned;
        let count = ids.len();
        for id in ids {
            let currently_pinned = self
                .notes
                .iter()
                .find(|n| n.id == id)
                .is_some_and(|n| n.pinned);
            if currently_pinned != target_pinned {
                let _ = self.engine.toggle_pin(id);
            }
        }
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.reload_notes_sync();
        self.show_toast(
            if target_pinned {
                format!("Pinned {count} note(s)")
            } else {
                format!("Unpinned {count} note(s)")
            },
            cx,
        );
    }

    pub fn bulk_toggle_done(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<NoteId> = self.bulk_selected.iter().copied().collect();
        if ids.is_empty() {
            self.show_toast("Select at least one note", cx);
            return;
        }
        let target_done = self.tab != NoteTab::Archive;
        let count = ids.len();
        for id in &ids {
            let currently_done = self
                .notes
                .iter()
                .find(|n| n.id == *id)
                .is_some_and(|n| n.done);
            if currently_done != target_done {
                let _ = self.engine.toggle_done(*id);
            }
            if self.selected_note_id == Some(*id) {
                self.selected_note_id = None;
                self.active_note = None;
                self.compact_editing = false;
                self.note_revision += 1;
            }
        }
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        let action = if target_done {
            "Archived"
        } else {
            "Unarchived"
        };
        let noun = if count == 1 { "note" } else { "notes" };
        self.show_toast(format!("{action} {count} {noun}"), cx);
    }

    /// Exports all selected public notes via the native OS Save / Folder picker.
    /// Private notes stay encrypted and are never written as plaintext to disk.
    #[allow(clippy::too_many_lines)]
    pub fn bulk_export(&mut self, cx: &mut Context<Self>) {
        if self.file_dialog_open {
            return;
        }
        let mut ids: Vec<NoteId> = self
            .notes
            .iter()
            .filter(|n| self.bulk_selected.contains(&n.id))
            .map(|n| n.id)
            .collect();
        for id in &self.bulk_selected {
            if !ids.contains(id) {
                ids.push(*id);
            }
        }
        if ids.is_empty() {
            self.show_toast("Select at least one note", cx);
            return;
        }
        if self
            .selected_note_id
            .is_some_and(|active_id| ids.contains(&active_id))
        {
            self.rename_active_if_untitled();
        }

        let mut exportable: Vec<(String, String)> = Vec::new();
        let mut skipped_private = 0_usize;
        for id in ids {
            let note = self
                .active_note
                .as_ref()
                .filter(|n| n.id() == id)
                .cloned()
                .or_else(|| self.engine.get_note(id).ok());
            let Some(note) = note else {
                continue;
            };
            if note.is_private() {
                skipped_private += 1;
                continue;
            }
            match self
                .engine
                .read_raw_markdown(note.id(), self.vault_unlocked)
            {
                Ok(raw) => exportable.push((note.filename, raw)),
                Err(err) => {
                    self.show_toast(format!("Export failed: {err}"), cx);
                    return;
                }
            }
        }

        if exportable.is_empty() {
            self.show_toast(
                if skipped_private > 0 {
                    "Locked notes stay encrypted and aren't exported to files"
                } else {
                    "Nothing to export"
                },
                cx,
            );
            return;
        }

        if exportable.len() == 1 && skipped_private == 0 {
            let (filename, raw) = exportable.remove(0);
            self.prompt_single_note_export(filename, raw, true, cx);
            return;
        }

        let fallback_dir = self.engine.vault_path().join(".aeronote").join("exports");
        self.file_dialog_open = true;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::from("Export here")),
        });
        cx.spawn(async move |this, cx| {
            let picked = rx.await;
            let _ = this.update(cx, |s, cx| {
                s.finish_file_dialog();
                let finish =
                    |s: &mut Self, dest_dir: PathBuf, open_now: bool, cx: &mut Context<Self>| {
                        match write_exported_notes(&dest_dir, &exportable) {
                            Ok(written) => {
                                s.multi_mode = false;
                                s.bulk_selected.clear();
                                if open_now {
                                    let _ = open_folder_in_file_manager(&dest_dir);
                                }
                                let msg = format_bulk_export_toast(written, skipped_private);
                                s.show_toast_with_folder(msg, dest_dir, cx);
                            }
                            Err(err) => {
                                s.show_toast(format!("Export failed: {err}"), cx);
                            }
                        }
                    };
                match picked {
                    Ok(Ok(Some(paths))) => {
                        if let Some(dest_dir) = paths.into_iter().next() {
                            finish(s, dest_dir, false, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(_)) | Err(_) => {
                        finish(s, fallback_dir, true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn request_bulk_delete(&mut self, cx: &mut Context<Self>) {
        if self.bulk_selected.is_empty() {
            self.show_toast("Select at least one note", cx);
            return;
        }
        self.open_dialog(ActiveDialog::ConfirmBulkDelete, cx);
    }

    pub fn bulk_delete(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<NoteId> = self.bulk_selected.iter().copied().collect();
        if ids.is_empty() {
            self.close_dialog(cx);
            return;
        }
        let count = ids.len();
        for id in ids {
            if self.selected_note_id == Some(id) {
                self.selected_note_id = None;
                self.active_note = None;
                self.compact_editing = false;
                self.note_revision += 1;
            }
            let _ = self.engine.delete_note(id);
        }
        self.dialog = None;
        self.multi_mode = false;
        self.bulk_selected.clear();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        self.show_toast(format!("Moved {count} note(s) to trash"), cx);
    }

    // -------------------------------------------------------------------------
    // Private Vault actions (4-digit PIN)
    // -------------------------------------------------------------------------

    pub fn vault_push_digit(&mut self, digit: char, cx: &mut Context<Self>) {
        self.vault_error = None;
        if self.vault_setup_confirming {
            if self.vault_pin_confirm.len() < 4 {
                self.vault_pin_confirm.push(digit);
            }
        } else if self.vault_pin_input.len() < 4 {
            self.vault_pin_input.push(digit);
        }
        cx.notify();
    }

    pub fn vault_backspace(&mut self, cx: &mut Context<Self>) {
        self.vault_error = None;
        if self.vault_setup_confirming {
            self.vault_pin_confirm.pop();
        } else {
            self.vault_pin_input.pop();
        }
        cx.notify();
    }

    #[allow(clippy::too_many_lines)]
    pub fn vault_submit_pin(&mut self, cx: &mut Context<Self>) {
        match self.vault_gate_mode {
            VaultGateMode::ChangePinCurrent => {
                if self.vault_pin_input.len() != 4 {
                    self.vault_error = Some("Enter your current 4-digit PIN".to_owned());
                    cx.notify();
                    return;
                }
                let pin = self.vault_pin_input.clone();
                match self.engine.verify_vault_pin(&pin) {
                    Ok(true) => {
                        self.vault_change_old_pin = pin;
                        self.vault_pin_input.clear();
                        self.vault_error = None;
                        self.vault_gate_mode = VaultGateMode::ChangePinNew;
                        cx.notify();
                    }
                    Ok(false) => {
                        self.vault_pin_input.clear();
                        self.vault_error = Some("Incorrect PIN".to_owned());
                        cx.notify();
                    }
                    Err(err) => {
                        self.vault_pin_input.clear();
                        self.vault_error = Some(err.to_string());
                        cx.notify();
                    }
                }
                return;
            }
            VaultGateMode::ChangePinNew => {
                if self.vault_pin_input.len() != 4 {
                    self.vault_error = Some("Enter a new 4-digit PIN".to_owned());
                    cx.notify();
                    return;
                }
                self.vault_change_new_pin = self.vault_pin_input.clone();
                self.vault_pin_input.clear();
                self.vault_error = None;
                self.vault_gate_mode = VaultGateMode::ChangePinConfirm;
                cx.notify();
                return;
            }
            VaultGateMode::ChangePinConfirm => {
                if self.vault_pin_input.len() != 4 {
                    self.vault_error = Some("Re-enter your new 4-digit PIN".to_owned());
                    cx.notify();
                    return;
                }
                if self.vault_pin_input != self.vault_change_new_pin {
                    self.vault_pin_input.clear();
                    self.vault_change_new_pin.clear();
                    self.vault_gate_mode = VaultGateMode::ChangePinNew;
                    self.vault_error = Some("PINs didn't match - try again".to_owned());
                    cx.notify();
                    return;
                }
                let old_pin = self.vault_change_old_pin.clone();
                let new_pin = self.vault_pin_input.clone();
                match self.engine.change_vault_pin(&old_pin, &new_pin) {
                    Ok(()) => {
                        self.close_dialog(cx);
                        self.show_toast("PIN updated", cx);
                    }
                    Err(err) => {
                        self.vault_pin_input.clear();
                        self.vault_change_old_pin.clear();
                        self.vault_change_new_pin.clear();
                        self.vault_gate_mode = VaultGateMode::ChangePinCurrent;
                        self.vault_error = Some(err.to_string());
                        cx.notify();
                    }
                }
                return;
            }
            VaultGateMode::UnlockOrSetup => {}
        }

        let create_after_unlock = matches!(
            self.dialog,
            Some(ActiveDialog::VaultGate {
                create_after_unlock: true
            })
        );

        if !self.vault_initialized {
            if !self.vault_setup_confirming {
                if self.vault_pin_input.len() != 4 {
                    self.vault_error = Some("Enter a 4-digit PIN".to_owned());
                    cx.notify();
                    return;
                }
                self.vault_setup_confirming = true;
                self.vault_error = None;
                cx.notify();
                return;
            }
            if self.vault_pin_confirm.len() != 4 {
                self.vault_error = Some("Enter all 4 digits to confirm".to_owned());
                cx.notify();
                return;
            }
            if self.vault_pin_input != self.vault_pin_confirm {
                self.vault_pin_confirm.clear();
                self.vault_error = Some("PINs didn't match - try again".to_owned());
                cx.notify();
                return;
            }
            let pin = self.vault_pin_input.clone();
            match self.engine.setup_vault(&pin) {
                Ok(()) => {
                    self.vault_pin_input.clear();
                    self.vault_pin_confirm.clear();
                    self.vault_setup_confirming = false;
                    self.vault_initialized = true;
                    self.vault_unlocked = true;
                    self.vault_error = None;
                    self.enter_private_view(create_after_unlock, cx);
                }
                Err(err) => {
                    self.vault_error = Some(err.to_string());
                    cx.notify();
                }
            }
            return;
        }

        let pin = self.vault_pin_input.clone();
        if pin.len() != 4 {
            self.vault_error = Some("Enter your 4-digit PIN".to_owned());
            cx.notify();
            return;
        }
        if let Ok(_count) = self.engine.unlock_vault(&pin) {
            self.vault_pin_input.clear();
            self.vault_error = None;
            self.vault_unlocked = true;
            self.enter_private_view(create_after_unlock, cx);
        } else {
            self.vault_pin_input.clear();
            self.vault_error = Some("Incorrect PIN".to_owned());
            cx.notify();
        }
    }

    pub fn lock_vault(&mut self, cx: &mut Context<Self>) {
        let _ = self.engine.lock_vault();
        self.vault_unlocked = false;
        self.mcp_private_allowed = false;
        self.vault_remaining_secs = None;
        self.clear_private_image_cache();
        if matches!(
            &self.dialog,
            Some(ActiveDialog::ImagePreview { path, .. }) if path.starts_with("private/")
        ) {
            self.dialog = None;
        }
        self.clear_inline_conflict_if_active();
        self.leave_private_view();
        self.reload_all_sync();
        self.select_first_visible_note_if_missing();
        refresh_tray_menu(cx);
        self.show_toast("Private notes locked", cx);
    }

    // -------------------------------------------------------------------------
    // Pure-LAN WiFi Sync actions
    // -------------------------------------------------------------------------

    pub fn start_lan_sync_bg(&mut self) {
        let engine = self.engine.clone();
        let tx = self.async_tx.clone();
        self.sync_running = true;
        self.tokio.spawn(async move {
            match engine.start_lan_sync(true).await {
                Ok(_) => {
                    let _ = tx.send(AsyncUiEvent::LanSyncStartResult {
                        ok: true,
                        error: None,
                    });
                }
                Err(err) => {
                    let _ = tx.send(AsyncUiEvent::LanSyncStartResult {
                        ok: false,
                        error: Some(err.to_string()),
                    });
                }
            }
        });
    }

    pub fn toggle_lan_sync(&mut self, cx: &mut Context<Self>) {
        if self.sync_running {
            let engine = self.engine.clone();
            let tx = self.async_tx.clone();
            self.sync_running = false;
            self.active_qr = None;
            self.active_pin = None;
            self.tokio.spawn(async move {
                engine.stop_lan_sync().await;
                let _ = tx.send(AsyncUiEvent::SyncStateUpdated { force: true });
            });
            self.show_toast("Local sync paused", cx);
        } else {
            self.start_lan_sync_bg();
            self.show_toast("Turning on local sync…", cx);
        }
    }

    pub fn open_show_pairing(&mut self, cx: &mut Context<Self>) {
        if !self.sync_running {
            self.show_toast("Turn on local sync first to pair devices", cx);
            return;
        }
        let need_refresh = self.active_qr.as_ref().is_none_or(|s| !s.is_valid())
            || self.active_pin.as_ref().is_none_or(|s| !s.is_valid());
        if need_refresh {
            match self.engine.start_qr_pairing() {
                Ok(session) => self.active_qr = Some(session),
                Err(err) => {
                    self.show_toast(format!("QR pairing error: {err}"), cx);
                    return;
                }
            }
            match self.engine.start_pin_pairing() {
                Ok(session) => self.active_pin = Some(session),
                Err(err) => {
                    self.show_toast(format!("PIN pairing error: {err}"), cx);
                    return;
                }
            }
        }
        self.open_dialog(ActiveDialog::ShowPairing, cx);
    }

    pub fn open_pair_with_peer(
        &mut self,
        peer_id: String,
        peer_name: String,
        short_id: String,
        cx: &mut Context<Self>,
    ) {
        if !self.sync_running {
            self.show_toast("Turn on local sync first to pair devices", cx);
            return;
        }
        self.pair_busy = false;
        self.open_dialog(
            ActiveDialog::PairWithPeer {
                peer_id,
                peer_name,
                short_id,
            },
            cx,
        );
    }

    pub fn regenerate_pairing_session(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.dialog, Some(ActiveDialog::ShowPairing)) {
            return;
        }
        self.pair_error = None;
        match self.engine.start_qr_pairing() {
            Ok(session) => self.active_qr = Some(session),
            Err(err) => {
                self.pair_error = Some(err.to_string());
            }
        }
        match self.engine.start_pin_pairing() {
            Ok(session) => self.active_pin = Some(session),
            Err(err) => {
                self.pair_error = Some(err.to_string());
            }
        }
        cx.notify();
    }

    pub fn pair_with_pin(&mut self, peer_id_raw: &str, pin: &str, cx: &mut Context<Self>) {
        if self.pair_busy {
            return;
        }
        let peer_id = match PeerId::new(peer_id_raw.trim().to_owned()) {
            Ok(id) => id,
            Err(err) => {
                self.pair_error = Some(format!("Invalid Peer ID: {err}"));
                cx.notify();
                return;
            }
        };
        let normalized_pin: String = pin
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect();
        if normalized_pin.len() != 6 || !normalized_pin.chars().all(|c| c.is_ascii_digit()) {
            self.pair_error = Some("Enter the 6-digit pairing PIN".to_owned());
            cx.notify();
            return;
        }
        let engine = self.engine.clone();
        let tx = self.async_tx.clone();
        self.pair_busy = true;
        self.pair_error = None;
        self.show_toast("Checking pairing code…", cx);
        self.tokio.spawn(async move {
            match engine.pair_with_pin(&peer_id, &normalized_pin, None).await {
                Ok(peer) => {
                    let _ = tx.send(AsyncUiEvent::PairResult {
                        ok: true,
                        message: format!("Paired with {}", peer.name),
                    });
                }
                Err(err) => {
                    let _ = tx.send(AsyncUiEvent::PairResult {
                        ok: false,
                        message: format!("PIN pairing failed: {err}"),
                    });
                }
            }
        });
    }

    pub fn sync_with_peer(&mut self, peer_id: PeerId, cx: &mut Context<Self>) {
        if !self.sync_running {
            self.show_toast("Turn on local sync first", cx);
            return;
        }
        let peer_name = self
            .peers
            .iter()
            .find(|p| p.id == peer_id)
            .map(|p| p.name.clone());
        self.sync_state = SyncState::Syncing { peer_name };
        self.sync_visual_until = Some(Instant::now() + MIN_SYNC_VISUAL_DURATION);
        cx.notify();

        let engine = self.engine.clone();
        let tx = self.async_tx.clone();
        self.tokio.spawn(async move {
            let started = Instant::now();
            let result = engine.sync_with_peer(&peer_id, None).await;
            let min_dur = if result.is_ok() {
                MIN_SYNC_VISUAL_DURATION
            } else {
                Duration::from_millis(350)
            };
            let remaining = min_dur.saturating_sub(started.elapsed());
            if !remaining.is_zero() {
                tokio::time::sleep(remaining).await;
            }
            match result {
                Ok(summary) => {
                    let _ = tx.send(AsyncUiEvent::SyncStateUpdated { force: true });
                    let total = summary.files_pulled
                        + summary.files_pushed
                        + summary.clean_merges
                        + summary.deletes_applied;
                    let msg = if total == 0 {
                        "Up to date".to_owned()
                    } else {
                        "Synced".to_owned()
                    };
                    let _ = tx.send(AsyncUiEvent::Toast(msg));
                }
                Err(err) => {
                    let _ = tx.send(AsyncUiEvent::SyncStateUpdated { force: true });
                    let _ = tx.send(AsyncUiEvent::Toast(format!("Sync failed: {err}")));
                }
            }
        });
    }

    pub fn sync_all_paired_peers(&mut self, cx: &mut Context<Self>) {
        let paired: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|p| p.paired)
            .map(|p| p.id.clone())
            .collect();
        if paired.is_empty() {
            self.show_toast("No paired devices yet", cx);
            return;
        }
        let need_start = !self.sync_running;
        if need_start {
            self.sync_running = true;
        }
        self.sync_state = SyncState::Syncing { peer_name: None };
        self.sync_visual_until = Some(Instant::now() + MIN_SYNC_VISUAL_DURATION);
        cx.notify();

        let engine = self.engine.clone();
        let tx = self.async_tx.clone();
        self.tokio.spawn(async move {
            let started = Instant::now();
            if need_start {
                if let Err(err) = engine.start_lan_sync(true).await {
                    let _ = tx.send(AsyncUiEvent::LanSyncStartResult {
                        ok: false,
                        error: Some(err.to_string()),
                    });
                    return;
                }
                let _ = tx.send(AsyncUiEvent::LanSyncStartResult {
                    ok: true,
                    error: None,
                });
                // Brief grace window for mDNS peer address discovery
                tokio::time::sleep(Duration::from_millis(450)).await;
            }
            let mut ok_count = 0usize;
            for peer_id in paired {
                if engine.sync_with_peer(&peer_id, None).await.is_ok() {
                    ok_count += 1;
                }
            }
            let min_dur = if ok_count > 0 {
                MIN_SYNC_VISUAL_DURATION
            } else {
                Duration::from_millis(350)
            };
            let remaining = min_dur.saturating_sub(started.elapsed());
            if !remaining.is_zero() {
                tokio::time::sleep(remaining).await;
            }
            let _ = tx.send(AsyncUiEvent::SyncStateUpdated { force: true });
            let msg = if ok_count == 0 {
                "Couldn't reach any paired devices".to_owned()
            } else {
                "Synced".to_owned()
            };
            let _ = tx.send(AsyncUiEvent::Toast(msg));
        });
    }

    pub fn unpair_peer(&mut self, peer_id: &PeerId, cx: &mut Context<Self>) {
        match self.engine.remove_paired_peer(peer_id) {
            Ok(_) => {
                self.reload_all_sync();
                self.show_toast("Unpaired device", cx);
            }
            Err(err) => self.show_toast(format!("Unpair failed: {err}"), cx),
        }
    }

    /// Enters the Supercharged Preview conflict resolver directly inside the current note view.
    pub fn enter_resolve_conflict(
        &mut self,
        note_id: NoteId,
        open_compact_editor: bool,
        cx: &mut Context<Self>,
    ) {
        self.dialog = None;
        if self.selected_note_id != Some(note_id) {
            self.finalize_leaving_active_note();
            match self.engine.get_note(note_id) {
                Ok(note) => {
                    self.selected_note_id = Some(note_id);
                    self.active_note = Some(note);
                    self.note_revision += 1;
                }
                Err(err) => {
                    self.show_toast(format!("Unable to open note: {err}"), cx);
                    return;
                }
            }
        }
        match self.engine.inline_conflict_view(note_id) {
            Ok(view) => {
                let selections = view.default_selections();
                let return_mode = if self.editor_mode == EditorViewMode::ResolveConflict {
                    EditorViewMode::Preview
                } else {
                    self.editor_mode
                };
                self.inline_conflict = Some(InlineConflictState {
                    view,
                    selections,
                    return_mode,
                });
                self.editor_mode = EditorViewMode::ResolveConflict;
                if open_compact_editor {
                    self.compact_editing = true;
                }
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("Unable to compare conflict: {err}"), cx);
            }
        }
    }

    /// Toggles whether a specific device variant in a conflict group is kept when saving.
    pub fn toggle_inline_conflict_variant(
        &mut self,
        group_index: usize,
        variant_index: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(ref mut state) = self.inline_conflict
            && let Some(group) = state.selections.get_mut(group_index)
            && let Some(slot) = group.get_mut(variant_index)
        {
            *slot = !*slot;
            cx.notify();
        }
    }

    /// Exits Resolve Conflict mode without modifying the note or conflict copies.
    pub fn cancel_resolve_conflict(&mut self, cx: &mut Context<Self>) {
        self.clear_inline_conflict_if_active();
        cx.notify();
    }

    /// Saves the assembled inline conflict choices, unions tags from all copies, and clears conflicts.
    pub fn save_resolve_conflict(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.inline_conflict.clone() else {
            return;
        };
        let merged = state.view.assemble(&state.selections);
        match self
            .engine
            .resolve_note_conflicts(state.view.note_id, merged)
        {
            Ok(updated) => {
                self.inline_conflict = None;
                self.editor_mode = EditorViewMode::Preview;
                self.active_note = Some(updated);
                self.note_revision += 1;
                self.reload_all_sync();
                self.show_toast("Conflict resolved", cx);
            }
            Err(err) => self.show_toast(format!("Conflict resolution failed: {err}"), cx),
        }
    }

    // -------------------------------------------------------------------------
    // MCP Server actions
    // -------------------------------------------------------------------------

    pub fn start_mcp_http_bg(&mut self) {
        let engine = self.engine.clone();
        let port = self.settings.mcp_http_port;
        let token = self.settings.mcp_http_token.clone();
        let handle_slot = Arc::clone(&self.mcp_http_handle);
        let tx = self.async_tx.clone();

        self.tokio.spawn(async move {
            match aeronote_mcp::start_http_server(engine, port, token).await {
                Ok(handle) => {
                    let url = handle.endpoint_url();
                    if let Ok(mut slot) = handle_slot.lock() {
                        *slot = Some(handle);
                    }
                    let _ = tx.send(AsyncUiEvent::McpHttpStateChanged {
                        running: true,
                        endpoint: Some(url),
                    });
                }
                Err(err) => {
                    let _ = tx.send(AsyncUiEvent::McpHttpStartFailed(err.to_string()));
                }
            }
        });
    }

    pub fn stop_mcp_http_bg(&mut self) {
        let maybe_handle = self
            .mcp_http_handle
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let tx = self.async_tx.clone();
        self.mcp_http_running = false;
        self.mcp_http_endpoint = None;
        if let Some(handle) = maybe_handle {
            self.tokio.spawn(async move {
                handle.shutdown().await;
                let _ = tx.send(AsyncUiEvent::McpHttpStateChanged {
                    running: false,
                    endpoint: None,
                });
            });
        }
    }

    pub fn toggle_mcp_enabled(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.mcp_enabled;
        if let Ok(updated) = self.engine.update_settings(|s| {
            s.mcp_enabled = next;
            if !next {
                s.mcp_http_enabled = false;
            }
        }) {
            self.settings = updated;
        }
        if !next {
            if self.mcp_http_running {
                self.stop_mcp_http_bg();
            }
            if self.mcp_private_allowed {
                let _ = self.engine.set_mcp_private_vault_access(false);
                self.mcp_private_allowed = false;
            }
        }
        self.show_toast(
            if next {
                "AI assistant enabled"
            } else {
                "AI assistant disabled"
            },
            cx,
        );
    }

    pub fn toggle_mcp_allow_writes(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.mcp_allow_writes;
        if let Ok(updated) = self.engine.update_settings(|s| s.mcp_allow_writes = next) {
            self.settings = updated;
        }
        self.show_toast(
            if next {
                "AI editing enabled"
            } else {
                "AI set to read-only"
            },
            cx,
        );
    }

    pub fn toggle_mcp_http(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.mcp_http_enabled;
        if let Ok(updated) = self.engine.update_settings(|s| {
            s.mcp_http_enabled = next;
            if next {
                s.mcp_enabled = true;
            }
        }) {
            self.settings = updated;
        }
        if next {
            self.start_mcp_http_bg();
            self.show_toast("Starting local web connection…", cx);
        } else {
            self.stop_mcp_http_bg();
            self.show_toast("Local web connection stopped", cx);
        }
    }

    pub fn toggle_mcp_private_vault(&mut self, cx: &mut Context<Self>) {
        if self.mcp_private_allowed {
            let _ = self.engine.set_mcp_private_vault_access(false);
            self.mcp_private_allowed = false;
            self.show_toast("AI access to private notes disabled", cx);
        } else if !self.vault_unlocked {
            self.show_toast("Unlock private notes with your PIN first", cx);
        } else {
            self.dialog = Some(ActiveDialog::ConfirmMcpVault);
            cx.notify();
        }
    }

    pub fn confirm_mcp_private_vault(&mut self, cx: &mut Context<Self>) {
        match self.engine.set_mcp_private_vault_access(true) {
            Ok(()) => {
                self.mcp_private_allowed = true;
                self.dialog = None;
                self.show_toast("AI access to private notes enabled for this session", cx);
            }
            Err(err) => {
                self.dialog = None;
                self.show_toast(format!("Couldn't enable AI access: {err}"), cx);
            }
        }
    }

    /// Generates the exact copyable stdio MCP client JSON configuration snippet.
    #[must_use]
    pub fn mcp_client_config_json(&self) -> String {
        let bin = crate::autostart::resolve_installed_binary()
            .and_then(|p| p.to_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "aeronote".to_owned());
        let vault = self.engine.vault_path().display().to_string();
        serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": {
                "aeronote": {
                    "command": bin,
                    "args": ["mcp", "--stdio", "--vault", vault]
                }
            }
        }))
        .unwrap_or_default()
    }

    /// Builds a self-contained, paste-into-chat prompt instructing any AI assistant
    /// to wire up the `AeroNote` MCP server safely without overwriting existing servers.
    #[must_use]
    pub fn mcp_agent_setup_prompt(&self) -> String {
        use std::fmt::Write as _;

        let json = self.mcp_client_config_json();
        let mut prompt = format!(
            "Add the AeroNote MCP server to your MCP configuration so you can work with my local AeroNote notes.\n\
             \n\
             Rules:\n\
             - Keep all existing MCP servers intact (merge into your MCP config rather than overwriting it).\n\
             - Use the exact command and arguments below:\n\
             \n\
             ```json\n\
             {json}\n\
             ```\n"
        );
        if self.settings.mcp_http_enabled || self.mcp_http_running {
            let endpoint = self
                .mcp_http_endpoint
                .clone()
                .unwrap_or_else(|| format!("http://127.0.0.1:{}/mcp", self.settings.mcp_http_port));
            let token = &self.settings.mcp_http_token;
            let _ = write!(
                prompt,
                "\nIf you prefer Streamable HTTP instead of stdio, connect to:\n\
                 - URL: {endpoint}\n\
                 - Header: Authorization: Bearer {token}\n"
            );
        }
        prompt.push_str(
            "\nAfter updating the config, confirm where you saved it and tell me if I need to restart you to activate the AeroNote tools.",
        );
        prompt
    }

    // -------------------------------------------------------------------------
    // Settings mutations
    // -------------------------------------------------------------------------

    pub fn set_preference(
        &mut self,
        change: impl FnOnce(&mut aeronote_app::AppSettings),
        cx: &mut Context<Self>,
    ) {
        match self.engine.update_settings(change) {
            Ok(settings) => self.settings = settings,
            Err(e) => self.show_toast(e.to_string(), cx),
        }
        self.dialog = None;
        cx.notify();
    }

    #[cfg(target_os = "linux")]
    pub fn toggle_matugen(&mut self, cx: &mut Context<Self>) {
        self.set_preference(|s| s.matugen = !s.matugen, cx);
        self.palette = if self.settings.matugen {
            crate::theme::dux_palette()
        } else {
            None
        };
        if self.settings.matugen && self.palette.is_none() {
            self.show_toast("Waiting for Dux colors", cx);
        }
        crate::theme::apply_palette(self.is_dark(), &self.theme(), cx);
    }
    pub fn toggle_dark_mode(&mut self, cx: &mut Context<Self>) {
        if self.settings.matugen {
            return;
        }
        let next_dark = !self.is_dark();
        let mode = if next_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        self.palette = None;
        if let Ok(updated) = self.engine.update_settings(|s| {
            s.theme_mode = mode;
        }) {
            self.settings = updated;
        }
        sync_gpui_component_theme(next_dark, cx);
        cx.notify();
    }

    pub fn set_auto_lock_minutes(&mut self, mins: u32, cx: &mut Context<Self>) {
        self.dialog = None;
        if let Ok(updated) = self.engine.update_settings(|s| s.auto_lock_minutes = mins) {
            self.settings = updated;
        }
        self.show_toast(format!("Auto-lock set to {mins} min"), cx);
    }

    pub fn toggle_hide_on_blur(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.hide_on_blur;
        if let Ok(updated) = self.engine.update_settings(|s| s.hide_on_blur = next) {
            self.settings = updated;
        }
        cx.notify();
    }

    pub fn toggle_start_on_startup(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.start_on_startup;
        match sync_startup_registration(next) {
            Ok(()) => {
                if let Ok(updated) = self.engine.update_settings(|s| s.start_on_startup = next) {
                    self.settings = updated;
                }
                self.show_toast(
                    if next {
                        "AeroNote will launch in the system tray on startup"
                    } else {
                        "Removed AeroNote from login startup"
                    },
                    cx,
                );
            }
            Err(err) => {
                self.show_toast(format!("Startup setting failed: {err}"), cx);
            }
        }
    }

    pub fn open_vault_folder(&mut self, cx: &mut Context<Self>) {
        let path = self.engine.vault_path().to_path_buf();
        match open_folder_in_file_manager(&path) {
            Ok(()) => self.show_toast("Opened vault folder", cx),
            Err(err) => self.show_toast(err, cx),
        }
    }

    pub fn toggle_auto_sync(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.auto_sync_wifi;
        if let Ok(updated) = self.engine.update_settings(|s| s.auto_sync_wifi = next) {
            self.settings = updated;
        }
        if next && !self.sync_running {
            self.start_lan_sync_bg();
        }
        cx.notify();
    }

    pub fn update_device_name(&mut self, name: &str, cx: &mut Context<Self>) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        match self.engine.set_device_name(trimmed) {
            Ok(id) => {
                self.device_name = id.device_name;
                self.show_toast("Device name updated", cx);
            }
            Err(err) => self.show_toast(format!("Rename failed: {err}"), cx),
        }
    }

    pub fn rebuild_fts_index(&mut self, cx: &mut Context<Self>) {
        match self.engine.rebuild_index() {
            Ok(count) => {
                self.reload_notes_sync();
                self.show_toast(format!("Search index updated ({count} notes)"), cx);
            }
            Err(err) => self.show_toast(format!("Search refresh failed: {err}"), cx),
        }
    }

    pub fn copy_text(&mut self, text: impl Into<String>, label: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        self.show_toast(format!("Copied {label}"), cx);
    }

    /// Handles a background `AsyncUiEvent` on the GPUI foreground thread.
    pub fn handle_async_event(&mut self, event: AsyncUiEvent, cx: &mut Context<Self>) {
        match event {
            AsyncUiEvent::EngineEventReceived(engine_ev) => match engine_ev {
                EngineEvent::McpAuditRecorded => {
                    self.mcp_audit = self.engine.recent_mcp_audit(40);
                    cx.notify();
                }
                EngineEvent::NoteUpdated { id } if self.selected_note_id == Some(id) => {
                    // Ignore only a byte-identical echo. A count can swallow remote updates
                    // after a no-op save or switching notes while events are queued.
                    if !self.active_note.as_ref().is_some_and(|active| {
                        self.engine
                            .get_note(id)
                            .is_ok_and(|fresh| fresh.content_hash == active.content_hash)
                    }) {
                        self.reload_notes_sync();
                        cx.notify();
                    }
                }
                EngineEvent::SyncStatusChanged { status } => {
                    if !self.is_sync_visual_held() || matches!(status, SyncState::Syncing { .. }) {
                        self.sync_state = status;
                        cx.notify();
                    }
                }
                EngineEvent::VaultLocked => {
                    self.clear_private_image_cache();
                    if matches!(
                        &self.dialog,
                        Some(ActiveDialog::ImagePreview { path, .. }) if path.starts_with("private/")
                    ) {
                        self.dialog = None;
                    }
                    self.reload_all_sync();
                    cx.notify();
                }
                _ => {
                    self.reload_all_sync();
                    cx.notify();
                }
            },
            AsyncUiEvent::Toast(msg) => {
                self.show_toast(msg, cx);
            }
            AsyncUiEvent::SyncStateUpdated { force } => {
                if force {
                    self.sync_visual_until = None;
                }
                if !self.is_sync_visual_held() {
                    self.sync_state = self.engine.sync_state();
                }
                self.peers = self.engine.all_lan_peers().unwrap_or_default();
                self.conflicts = self.engine.list_conflicts().unwrap_or_default();
                self.reload_notes_sync();
                cx.notify();
            }
            AsyncUiEvent::LanSyncStartResult { ok, error } => {
                self.sync_running = ok;
                if !ok {
                    self.sync_visual_until = None;
                }
                if !self.is_sync_visual_held() {
                    self.sync_state = self.engine.sync_state();
                }
                self.peers = self.engine.all_lan_peers().unwrap_or_default();
                if let Some(msg) = error {
                    self.show_toast(format!("LAN sync start error: {msg}"), cx);
                } else {
                    cx.notify();
                }
            }
            AsyncUiEvent::PairResult { ok, message } => {
                self.pair_busy = false;
                self.peers = self.engine.all_lan_peers().unwrap_or_default();
                if ok {
                    self.pair_error = None;
                    self.close_dialog(cx);
                    self.show_toast(message, cx);
                } else {
                    self.pair_error = Some(message);
                    cx.notify();
                }
            }
            AsyncUiEvent::McpHttpStateChanged { running, endpoint } => {
                self.mcp_http_running = running;
                self.mcp_http_endpoint = endpoint;
                cx.notify();
            }
            AsyncUiEvent::McpHttpStartFailed(err) => {
                self.mcp_http_running = false;
                self.mcp_http_endpoint = None;
                if let Ok(updated) = self.engine.update_settings(|s| s.mcp_http_enabled = false) {
                    self.settings = updated;
                }
                self.show_toast(format!("MCP HTTP start failed: {err}"), cx);
            }
            AsyncUiEvent::IpcToggle { .. }
            | AsyncUiEvent::IpcShow { .. }
            | AsyncUiEvent::IpcHide => {}
        }
    }
}

/// Formats time remaining until a trashed note is automatically purged based on `trash_days`.
/// Returns `None` when auto-empty is disabled (`trash_days == 0`) to avoid repetitive labels.
#[must_use]
pub fn format_trash_remaining(deleted_at: DateTime<Utc>, trash_days: u32) -> Option<String> {
    format_trash_remaining_at(deleted_at, trash_days, Utc::now())
}

#[must_use]
fn format_trash_remaining_at(
    deleted_at: DateTime<Utc>,
    trash_days: u32,
    now: DateTime<Utc>,
) -> Option<String> {
    if trash_days == 0 {
        return None;
    }
    let expires_at = deleted_at + chrono::TimeDelta::days(i64::from(trash_days.min(36500)));
    let rem = expires_at.signed_duration_since(now);
    let hours = rem.num_hours();
    Some(if hours <= 0 {
        "< 1 hour left".to_owned()
    } else if hours >= 48 {
        format!("{} days left", rem.num_days())
    } else if hours >= 24 {
        "1 day left".to_owned()
    } else if hours == 1 {
        "1 hour left".to_owned()
    } else {
        format!("{hours} hours left")
    })
}

/// Formats a UTC timestamp into Orbit's concise relative stamp (`Just now`, `5m`, `2h`, `Dec 14`).
#[must_use]
pub fn format_relative_time(ts: DateTime<Utc>) -> String {
    let delta = Utc::now().signed_duration_since(ts);
    let secs = delta.num_seconds();
    if secs < 60 {
        "Just now".to_owned()
    } else if secs < 3_600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3_600)
    } else if secs < 7 * 86_400 {
        format!("{}d", secs / 86_400)
    } else {
        ts.format("%b %d").to_string()
    }
}

/// Spawns a GPUI foreground listener bridging `EngineEvent`, background `AsyncUiEvent`,
/// and a 1-second UI ticker to `store` and optional window/IPC dispatch callbacks.
pub fn spawn_store_pump(
    store: &Entity<AppStore>,
    mut async_rx: tokio::sync::mpsc::UnboundedReceiver<AsyncUiEvent>,
    on_ipc_toggle: impl Fn(bool, &mut App) + 'static,
    on_ipc_show: impl Fn(bool, &mut App) + 'static,
    on_ipc_hide: impl Fn(&mut App) + 'static,
    cx: &mut App,
) {
    let weak_store: WeakEntity<AppStore> = store.downgrade();
    let engine = store.read(cx).engine.clone();
    let tx_for_events = store.read(cx).async_tx.clone();
    let tokio_handle = store.read(cx).tokio.clone();

    // Forward broadcast EngineEvents into async_tx
    tokio_handle.spawn(async move {
        let mut rx = engine.subscribe();
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if tx_for_events
                        .send(AsyncUiEvent::EngineEventReceived(ev))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if tx_for_events
                        .send(AsyncUiEvent::EngineEventReceived(
                            EngineEvent::IndexRebuilt { count: 0 },
                        ))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    // Foreground GPUI task draining async_rx every 30ms & ticking 1s vault/toast timer
    cx.spawn(async move |cx| {
        let mut last_tick = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;
            let mut batch = Vec::new();
            while let Ok(ev) = async_rx.try_recv() {
                batch.push(ev);
            }
            let do_tick = last_tick.elapsed() >= Duration::from_secs(1);
            if do_tick {
                last_tick = Instant::now();
            }
            if batch.is_empty() && !do_tick {
                continue;
            }
            let alive = cx.update(|cx| {
                let Some(entity) = weak_store.upgrade() else {
                    return false;
                };
                for ev in batch {
                    match ev {
                        AsyncUiEvent::IpcToggle { expanded } => on_ipc_toggle(expanded, cx),
                        AsyncUiEvent::IpcShow { expanded } => on_ipc_show(expanded, cx),
                        AsyncUiEvent::IpcHide => on_ipc_hide(cx),
                        other => {
                            entity.update(cx, |s, cx| s.handle_async_event(other, cx));
                        }
                    }
                }
                if do_tick {
                    entity.update(cx, AppStore::tick_1s);
                }
                true
            });
            if !alive {
                break;
            }
        }
    })
    .detach();
}

/// Returns `true` when an in-memory editor body matches the on-disk serialized body,
/// allowing for the single POSIX trailing `\n` appended by `serialize_markdown`.
#[must_use]
pub fn body_matches_disk(in_mem: &str, on_disk: &str) -> bool {
    in_mem == on_disk || (!in_mem.ends_with('\n') && on_disk.strip_suffix('\n') == Some(in_mem))
}

fn default_export_directory(vault_path: &Path) -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    if let Some(home) = home {
        for sub in ["Documents", "Downloads"] {
            let candidate = home.join(sub);
            if candidate.is_dir() {
                return candidate;
            }
        }
        if home.is_dir() {
            return home;
        }
    }
    vault_path
        .parent()
        .filter(|p| p.is_dir())
        .map_or_else(|| vault_path.to_path_buf(), Path::to_path_buf)
}

fn write_exported_notes(
    dest_dir: &Path,
    notes: &[(String, String)],
) -> Result<usize, std::io::Error> {
    std::fs::create_dir_all(dest_dir)?;
    let mut written = 0_usize;
    for (filename, raw) in notes {
        let dest = dest_dir.join(filename);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&dest, raw.as_bytes())?;
        written += 1;
    }
    Ok(written)
}

fn format_bulk_export_toast(written: usize, skipped_private: usize) -> String {
    let noun = if written == 1 { "note" } else { "notes" };
    if skipped_private > 0 {
        format!("Exported {written} {noun} ({skipped_private} locked skipped)")
    } else {
        format!("Exported {written} {noun}")
    }
}

#[cfg(test)]
mod tests {
    use super::format_trash_remaining_at;
    use chrono::{DateTime, TimeDelta};

    #[test]
    fn formats_auto_removal_countdown_clearly() {
        let now = DateTime::from_timestamp(1_700_000_000, 0).expect("ts");
        assert_eq!(format_trash_remaining_at(now, 0, now), None);
        assert_eq!(
            format_trash_remaining_at(now - TimeDelta::days(1), 30, now).as_deref(),
            Some("29 days left")
        );
        assert_eq!(
            format_trash_remaining_at(now - TimeDelta::days(29) + TimeDelta::hours(2), 30, now)
                .as_deref(),
            Some("1 day left")
        );
        assert_eq!(
            format_trash_remaining_at(now - TimeDelta::days(30) + TimeDelta::hours(5), 30, now)
                .as_deref(),
            Some("5 hours left")
        );
        assert_eq!(
            format_trash_remaining_at(now - TimeDelta::days(30) + TimeDelta::hours(1), 30, now)
                .as_deref(),
            Some("1 hour left")
        );
        assert_eq!(
            format_trash_remaining_at(now - TimeDelta::days(30) + TimeDelta::minutes(10), 30, now)
                .as_deref(),
            Some("< 1 hour left")
        );
        assert_eq!(
            format_trash_remaining_at(now - TimeDelta::days(31), 30, now).as_deref(),
            Some("< 1 hour left")
        );
    }
}
