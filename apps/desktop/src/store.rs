use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aeronote_app::{
    ActionReceipt, AeroNoteEngine, AppSettings, CreateNoteRequest, McpAuditEntry, NoteAction,
    NotePatch, TagOperation, ThemeMode, UpdateNoteRequest,
};
use aeronote_domain::{
    ConflictRecord, EngineEvent, Frontmatter, Note, NoteFilter, NoteId, NoteKind, NoteScopeFilter,
    NoteSort, NoteSummary, PeerId, PeerInfo, SyncState,
};
use aeronote_mcp::McpHttpHandle;
use aeronote_sync::{InlineConflictView, PinPairingSession, QrPairingSession};
use chrono::{DateTime, Utc};
use gpui::{
    App, ClipboardItem, Context, Entity, FocusHandle, Image, ImageFormat, PathPromptOptions,
    SharedString, WeakEntity,
};

use crate::autostart::{
    open_file_in_system_viewer, open_folder_in_file_manager, sync_startup_registration,
};
use crate::theme::{OrbitTheme, sync_gpui_component_theme};
use crate::tray::refresh_tray_menu;
use crate::update::{self, Status as UpdateStatus};

/// Number of note color tiles visible simultaneously in the Expanded window shelf.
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

pub const MCP_ACTIVITY_LIMIT: usize = 40;

/// Archive keeps the existing `done` flag in files and sync messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoteTab {
    #[default]
    Active,
    Archive,
}

/// Expanded can show a highlighted note while the user is browsing or selecting cards.
/// Compact follows the same activity, independent of which note is highlighted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum NotesActivity {
    #[default]
    Browse,
    Document,
    Select,
}

#[derive(Default)]
pub struct CollectionScroll {
    pub list: gpui::ScrollHandle,
    pub shelf: gpui::ScrollHandle,
}

#[derive(Default)]
struct NotesScroll {
    active: CollectionScroll,
    archive: CollectionScroll,
    filtered: CollectionScroll,
}

/// Note editor display mode (`Edit` | `Preview` | inline `ResolveConflict`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorViewMode {
    #[default]
    Edit,
    Preview,
    ResolveConflict,
}

/// Reason the previously opened note left the active desktop view after a reload/sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveNoteDeparture {
    Archived { title: String },
    Unarchived { title: String },
    Deleted { title: String },
    ScopeChanged,
}

/// Formats a single-note action or sync toast with the note title truncated cleanly inside quotes
/// so the trailing action verb (`archived`, `moved to trash`, `moved to Archive`, etc.) is never clipped.
#[must_use]
pub fn format_note_toast(title: &str, action: &str, max_title_chars: usize) -> String {
    let cleaned = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return format!("Note {action}");
    }
    let display = if cleaned.chars().count() > max_title_chars {
        let prefix: String = cleaned
            .chars()
            .take(max_title_chars.saturating_sub(1))
            .collect();
        format!("{}…", prefix.trim_end())
    } else {
        cleaned
    };
    format!("\"{display}\" {action}")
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
    Undo(ActionReceipt),
    OpenFolder { label: String, path: PathBuf },
}

/// Transient Orbit toast notification state.
#[derive(Debug, Clone)]
pub struct ToastNotice {
    pub id: u64,
    pub message: String,
    pub shown_at: Instant,
    pub duration: Duration,
    pub action: Option<ToastAction>,
}

/// Active inline conflict-resolution state for the current note.
#[derive(Debug, Clone)]
pub struct InlineConflictState {
    pub view: InlineConflictView,
    pub selections: Vec<Vec<bool>>,
    pub return_mode: EditorViewMode,
    return_activity: NotesActivity,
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
    /// Paired device actions.
    PeerSyncMenu(PeerId),
    /// Filter-by-tag popover menu.
    TagFilterMenu,
    /// Confirm deleting a note.
    ConfirmDelete(NoteId),
    /// Confirm deleting multiple selected notes in bulk.
    ConfirmBulkDelete,
    ConfirmEmptyArchive {
        ids: Vec<NoteId>,
        private: bool,
        retained: usize,
    },
    /// Note actions overflow dropdown (`Pin` / `Archive` / `Copy` / `Export` / `Add tag` / `Delete`).
    NoteMoreMenu(NoteId),
    /// Right-click context menu on a note card in Compact or Expanded.
    CardContextMenu {
        note_id: NoteId,
        pos: (i16, i16),
    },
    /// Right-click context menu on any text input or the Markdown body editor.
    TextContextMenu {
        pos: (i16, i16),
        has_selection: bool,
        has_text: bool,
        is_editor: bool,
    },
    /// Right-click context menu on Markdown Preview prose or a fenced code block.
    PreviewContextMenu {
        pos: (i16, i16),
        selected_text: String,
        code_block: Option<String>,
    },
    /// Right-click context menu on an inline Preview image attachment.
    ImageContextMenu {
        pos: (i16, i16),
        path: String,
        alt: String,
    },
    /// Inline Settings dropdown picker.
    SettingsPicker(SettingsPickerKind),
    /// 4-digit PIN setup / unlock / change-PIN dialpad modal dialog.
    VaultGate {
        create_after_unlock: bool,
    },
}

/// Cached decoded image attachment alongside lightweight format and pixel metadata.
#[derive(Clone)]
pub struct ImageAttachmentInfo {
    pub image: Arc<Image>,
    pub format_label: &'static str,
    #[cfg(target_os = "linux")]
    pub mime_type: &'static str,
    pub extension: String,
    pub byte_len: usize,
    pub dimensions: Option<(u32, u32)>,
    pub is_private: bool,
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
                | Self::ConfirmEmptyArchive { .. }
                | Self::ConfirmBulkDelete
        )
    }
}

/// Which Settings dropdown picker is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPickerKind {
    AutoLock,
    Retention,
    Attachments,
}

/// Commands dispatched from background Tokio tasks (LAN sync, IPC server, MCP HTTP) back
/// onto the GPUI foreground thread cleanly.
#[derive(Debug)]
pub enum AsyncUiEvent {
    EngineEventReceived(EngineEvent),
    UpdateFinished(UpdateStatus),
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
/// both the Compact Tray Popover and the Expanded window.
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
    activity: NotesActivity,
    pub inputs: Option<crate::views::DocumentInputs>,
    pub preview_scroll: gpui::ScrollHandle,
    pub handoff: Option<crate::views::DocumentHandoff>,
    notes_scroll: NotesScroll,
    pub resolver_scroll: gpui::ScrollHandle,

    pub settings: AppSettings,
    pub update: UpdateStatus,
    next_update_check: Instant,
    palette: Option<(bool, OrbitTheme)>,
    pub trash: Vec<aeronote_app::TrashItem>,
    pub trash_count: usize,
    pub device_name: String,

    pub search_query: String,
    pub tag_filter: Option<String>,
    pub notes: Vec<NoteSummary>,
    pub tags: Vec<(String, usize)>,
    pub bulk_selected: HashSet<NoteId>,
    pub bulk_anchor: Option<NoteId>,

    pub selected_note_id: Option<NoteId>,
    pub active_note: Option<Note>,
    /// True when `active_note` is a brand-new blank draft kept purely in memory until first edit.
    pub active_is_draft: bool,
    /// Incremented whenever `active_note` is loaded/replaced externally so text inputs resync.
    pub note_revision: u64,
    pub save_error: Option<String>,
    pub inspector_tags_expanded: bool,

    // Focus & modal synchronization nonces observed by CompactView / ExpandedView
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
    pub vault_error_at: Option<Instant>,
    pub vault_last_key: Option<(char, Instant)>,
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
    pub mcp_scroll: gpui::ScrollHandle,
    pub mcp_audit_expanded: bool,
    pub mcp_audit: Vec<McpAuditEntry>,

    // Transient UI overlays
    pub dialog: Option<ActiveDialog>,
    pub text_menu_focus: Option<FocusHandle>,
    pub inline_conflict: Option<InlineConflictState>,
    pub window_is_compact: bool,
    pub toast: Option<ToastNotice>,
    toast_seq: u64,
    copied_code_block: Option<(NoteId, usize, Instant)>,
    pub file_dialog_open: bool,
    file_dialog_closed_at: Option<Instant>,
    /// In-memory decoded image cache keyed by normalized vault-relative attachment path.
    /// Private entries are purged immediately when the Private Vault locks.
    image_cache: Mutex<HashMap<String, ImageAttachmentInfo>>,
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
    #[allow(clippy::too_many_lines)]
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
            activity: NotesActivity::Browse,
            handoff: None,
            inputs: None,
            preview_scroll: gpui::ScrollHandle::new(),
            notes_scroll: NotesScroll::default(),
            resolver_scroll: gpui::ScrollHandle::new(),
            palette: if settings.matugen {
                crate::theme::dux_palette()
            } else {
                None
            },
            trash: Vec::new(),
            trash_count: 0,
            update: UpdateStatus::Idle,
            next_update_check: Instant::now(),
            settings,
            device_name,
            search_query: String::new(),
            tag_filter: None,
            notes: Vec::new(),
            tags: Vec::new(),
            bulk_selected: HashSet::new(),
            bulk_anchor: None,
            selected_note_id: None,
            active_note: None,
            active_is_draft: false,
            note_revision: 1,
            save_error: None,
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
            vault_error_at: None,
            vault_last_key: None,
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
            mcp_scroll: gpui::ScrollHandle::new(),
            mcp_audit_expanded: false,
            mcp_audit: Vec::new(),
            dialog: None,
            text_menu_focus: None,
            inline_conflict: None,
            window_is_compact: initial_compact,
            toast: None,
            toast_seq: 0,
            copied_code_block: None,
            file_dialog_open: false,
            file_dialog_closed_at: None,
            image_cache: Mutex::new(HashMap::new()),
        };
        store.reload_all_sync();
        // Auto-select first note in Expanded view if vault already has notes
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
                Ok(items) => {
                    self.trash_count = items.len();
                    self.trash = items;
                }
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
        self.vault_error_at = None;
        self.vault_last_key = None;
        self.vault_gate_mode = VaultGateMode::UnlockOrSetup;
        self.vault_pin_input.clear();
        self.vault_pin_confirm.clear();
        self.vault_setup_confirming = false;
        self.vault_change_old_pin.clear();
        self.vault_change_new_pin.clear();
        self.text_menu_focus = None;
        self.dialog = None;
        self.dialog_close_nonce = self.dialog_close_nonce.wrapping_add(1);
        cx.notify();
    }

    /// Opens the Material 3 Expressive right-click menu for a text input or the Markdown editor.
    pub fn open_text_context_menu(
        &mut self,
        pos: (i16, i16),
        focus: FocusHandle,
        has_selection: bool,
        has_text: bool,
        is_editor: bool,
        cx: &mut Context<Self>,
    ) {
        self.text_menu_focus = Some(focus);
        self.open_dialog(
            ActiveDialog::TextContextMenu {
                pos,
                has_selection,
                has_text,
                is_editor,
            },
            cx,
        );
    }

    /// Opens the Material 3 Expressive right-click menu in Preview mode.
    pub fn open_preview_context_menu(
        &mut self,
        pos: (i16, i16),
        selected_text: String,
        code_block: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.text_menu_focus = None;
        self.open_dialog(
            ActiveDialog::PreviewContextMenu {
                pos,
                selected_text,
                code_block,
            },
            cx,
        );
    }

    /// Opens the Material 3 Expressive right-click menu for an inline Preview image.
    pub fn open_image_context_menu(
        &mut self,
        pos: (i16, i16),
        path: String,
        alt: String,
        cx: &mut Context<Self>,
    ) {
        self.text_menu_focus = None;
        self.open_dialog(ActiveDialog::ImageContextMenu { pos, path, alt }, cx);
    }

    fn set_toast(&mut self, message: String, duration: Duration, action: Option<ToastAction>) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        self.toast = Some(ToastNotice {
            id: self.toast_seq,
            message,
            shown_at: Instant::now(),
            duration,
            action,
        });
    }

    /// Displays a transient Orbit toast notification.
    pub fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        if self.toast.as_ref().is_some_and(|t| {
            matches!(t.action, Some(ToastAction::Undo(_))) && t.shown_at.elapsed() < t.duration
        }) {
            cx.notify();
            return;
        }
        self.set_toast(msg.into(), Duration::from_millis(2600), None);
        cx.notify();
    }

    /// Displays a transient Orbit toast with an "Open folder" shortcut button.
    pub fn show_toast_with_folder(
        &mut self,
        msg: impl Into<String>,
        folder: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.set_toast(
            msg.into(),
            Duration::from_millis(4800),
            Some(ToastAction::OpenFolder {
                label: "Open folder".to_owned(),
                path: folder,
            }),
        );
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
        if self.settings.check_for_updates && Instant::now() >= self.next_update_check {
            self.check_for_updates(cx);
        }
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
        if self
            .copied_code_block
            .is_some_and(|(_, _, at)| at.elapsed() >= Duration::from_millis(1600))
        {
            self.copied_code_block = None;
            changed = true;
        }

        let unlocked = self.engine.is_vault_unlocked();
        if unlocked != self.vault_unlocked {
            self.vault_unlocked = unlocked;
            if !unlocked {
                self.mcp_private_allowed = false;
                self.clear_private_image_cache();
                self.dismiss_private_image_overlays();
                self.trash.retain(|t| !t.private);
                self.leave_private_view();
                self.reload_notes_sync();
                self.select_first_visible_note_if_missing();
                self.set_toast(
                    "Private notes locked".to_owned(),
                    Duration::from_millis(2600),
                    None,
                );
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
        let _ = self.reload_all_tracking_departure();
    }

    fn reload_all_tracking_departure(&mut self) -> Option<ActiveNoteDeparture> {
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
        self.mcp_audit = self.engine.recent_mcp_audit(MCP_ACTIVITY_LIMIT);
        self.trash_count = self.engine.list_trash().map_or(0, |items| items.len());
        let departure = self.reload_notes_tracking_departure();
        if just_locked {
            self.select_first_visible_note_if_missing();
        }
        departure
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
            sort: if self.tab == NoteTab::Archive {
                NoteSort::UpdatedDesc
            } else {
                NoteSort::PinnedThenUpdatedDesc
            },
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
            if !self.multi_mode() {
                self.activity = NotesActivity::Browse;
            }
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

    fn dismiss_active_note_dialogs(&mut self, departed_id: NoteId) {
        let should_close = matches!(
            &self.dialog,
            Some(
                ActiveDialog::AddTag
                    | ActiveDialog::TextContextMenu { .. }
                    | ActiveDialog::PreviewContextMenu { .. }
                    | ActiveDialog::ImageContextMenu { .. }
            )
        ) || matches!(
            &self.dialog,
            Some(ActiveDialog::NoteMoreMenu(id) | ActiveDialog::ConfirmDelete(id))
                if *id == departed_id
        );
        if should_close {
            self.text_menu_focus = None;
            self.dialog = None;
            self.dialog_close_nonce = self.dialog_close_nonce.wrapping_add(1);
        }
    }

    const fn is_viewing_active_note(&self) -> bool {
        matches!(self.nav, NavDestination::Notes)
            && self.selected_note_id.is_some()
            && !self.active_is_draft
            && (!self.window_is_compact || self.document_open())
    }

    /// Formats a single-note toast using the current window width's title truncation budget.
    #[must_use]
    pub fn note_toast(&self, title: &str, action: &str) -> String {
        let max_chars = if self.window_is_compact { 30 } else { 42 };
        format_note_toast(title, action, max_chars)
    }

    fn note_title_for(&self, id: NoteId) -> String {
        if let Some(active) = self.active_note.as_ref().filter(|n| n.id() == id) {
            return active.frontmatter.title.clone();
        }
        if let Some(summary) = self.notes.iter().find(|n| n.id == id) {
            return summary.title.clone();
        }
        self.engine
            .get_note(id)
            .ok()
            .map_or_default(|n| n.frontmatter.title)
    }

    fn notify_active_note_departure(
        &mut self,
        was_viewing: bool,
        departure: Option<ActiveNoteDeparture>,
        cx: &mut Context<Self>,
    ) {
        if was_viewing && let Some(dep) = departure {
            let msg = match dep {
                ActiveNoteDeparture::Archived { title } => {
                    Some(self.note_toast(&title, "moved to Archive"))
                }
                ActiveNoteDeparture::Unarchived { title } => {
                    Some(self.note_toast(&title, "moved to Active"))
                }
                ActiveNoteDeparture::Deleted { title } => {
                    Some(self.note_toast(&title, "was deleted"))
                }
                ActiveNoteDeparture::ScopeChanged => None,
            };
            if let Some(msg) = msg {
                self.show_toast(msg, cx);
                return;
            }
        }
        cx.notify();
    }

    fn reload_from_async(&mut self, reload_all: bool, cx: &mut Context<Self>) {
        let was_viewing = self.is_viewing_active_note();
        let reviewed = self
            .inline_conflict
            .as_ref()
            .map(|state| (state.view.note_id, state.view.revision.clone()));
        let dep = if reload_all {
            self.reload_all_tracking_departure()
        } else {
            self.reload_notes_tracking_departure()
        };
        if let Some((id, revision)) = reviewed
            && self.inline_conflict.is_some()
            && let Ok(view) = self.engine.inline_conflict_view(id)
            && view.revision != revision
        {
            self.clear_inline_conflict_if_active();
            self.show_toast(
                if view.conflict_note_ids.is_empty() {
                    "Conflict resolved on another device"
                } else {
                    "Note changed. Review the new differences."
                },
                cx,
            );
        }
        self.notify_active_note_departure(was_viewing, dep, cx);
    }

    /// Reloads filtered notes, tags, and synchronizes `active_note` against external disk/sync/MCP
    /// updates without disturbing the active editor caret for POSIX trailing-newline normalization.
    ///
    /// If the open note was archived/unarchived out of the current tab, moved out of scope, or
    /// deleted remotely, replaces it cleanly with the top note from the updated list (or exits
    /// the compact editor back to the list).
    pub fn reload_notes_sync(&mut self) {
        let _ = self.reload_notes_tracking_departure();
    }

    fn reload_notes_tracking_departure(&mut self) -> Option<ActiveNoteDeparture> {
        if let Ok(records) = self.engine.list_conflicts() {
            self.conflicts = records;
        }
        self.refresh_note_list_only();
        let mut departure = None;

        if !self.active_is_draft
            && let Some(sel_id) = self.selected_note_id
        {
            let expected_done = self.tab == NoteTab::Archive;
            let expected_private = self.in_vault && self.vault_unlocked;
            let prev_title = self
                .active_note
                .as_ref()
                .map_or_default(|n| n.frontmatter.title.clone());
            let result = self.engine.get_note(sel_id);
            if let Ok(fresh) = result {
                if fresh.is_private() != expected_private {
                    departure = Some(ActiveNoteDeparture::ScopeChanged);
                } else if fresh.frontmatter.done != expected_done {
                    let title = if fresh.frontmatter.title.trim().is_empty() {
                        prev_title
                    } else {
                        fresh.frontmatter.title.clone()
                    };
                    departure = Some(if fresh.frontmatter.done {
                        ActiveNoteDeparture::Archived { title }
                    } else {
                        ActiveNoteDeparture::Unarchived { title }
                    });
                } else {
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
                }
            } else if matches!(result, Err(aeronote_domain::DomainError::NoteNotFound(_))) {
                departure = Some(ActiveNoteDeparture::Deleted { title: prev_title });
            }

            if departure.is_some() {
                self.clear_inline_conflict_if_active();
                self.dismiss_active_note_dialogs(sel_id);
                self.selected_note_id = None;
                self.active_note = None;
                self.select_first_visible_note_if_missing();
            }
        }
        departure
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
        self.clear_inline_conflict_if_active();
        self.finish_selection();
        self.activity = NotesActivity::Browse;
        self.inspector_tags_expanded = false;
        self.reload_all_sync();
        if dest == NavDestination::Notes {
            self.select_first_visible_note_if_missing();
        }
        cx.notify();
    }

    fn reset_collection(&mut self, private: bool) {
        self.clear_inline_conflict_if_active();
        self.handoff = None;
        self.notes_scroll = NotesScroll::default();
        self.in_vault = private;
        self.tab = NoteTab::Active;
        self.search_query.clear();
        self.tag_filter = None;
        self.finish_selection();
        self.active_note = None;
        self.selected_note_id = None;
        self.active_is_draft = false;
        self.activity = NotesActivity::Browse;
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
            self.create_note(true, cx);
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

    pub fn collection_scroll(&self) -> &CollectionScroll {
        if self.has_filter() {
            &self.notes_scroll.filtered
        } else {
            match self.tab {
                NoteTab::Active => &self.notes_scroll.active,
                NoteTab::Archive => &self.notes_scroll.archive,
            }
        }
    }

    pub const fn document_open(&self) -> bool {
        matches!(self.activity, NotesActivity::Document)
    }

    pub const fn multi_mode(&self) -> bool {
        matches!(self.activity, NotesActivity::Select)
    }

    fn finish_selection(&mut self) {
        if self.multi_mode() {
            self.activity = NotesActivity::Browse;
        }
        self.bulk_selected.clear();
        self.bulk_anchor = None;
    }

    pub fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.tag_filter = None;
        self.search_query.clear();
        self.finish_selection();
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
        self.vault_error_at = None;
        self.vault_last_key = None;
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
        self.vault_error_at = None;
        self.vault_last_key = None;
        self.open_dialog(
            ActiveDialog::VaultGate {
                create_after_unlock: false,
            },
            cx,
        );
    }

    /// Tracks which desktop window form factor is currently active so opening a note
    /// respects the separate Compact vs. Full "Open in preview" toggle.
    pub fn set_window_is_compact(&mut self, compact: bool) {
        // Keep the AI Assistant view anchored to the bottom across layout switches when
        // the user was already scrolled down to Recent AI activity.
        if self.window_is_compact != compact
            && self.nav == NavDestination::Mcp
            && !self.mcp_audit.is_empty()
            && self.mcp_scroll.max_offset().y + self.mcp_scroll.offset().y <= gpui::px(1.)
        {
            self.mcp_scroll.scroll_to_bottom();
        }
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
                self.activity = state.return_activity;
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
        self.clear_inline_conflict_if_active();
        self.finish_selection();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        cx.notify();
    }

    pub fn set_editor_mode(&mut self, mode: EditorViewMode, cx: &mut Context<Self>) {
        self.rename_active_if_untitled();
        if mode != EditorViewMode::ResolveConflict {
            self.inline_conflict = None;
        }
        if self.active_note.is_some() && !self.multi_mode() {
            self.activity = NotesActivity::Document;
        }
        self.editor_mode = mode;
        self.note_revision += 1;
        cx.notify();
    }

    pub fn set_search_query(&mut self, query: String, cx: &mut Context<Self>) {
        if self.search_query == query {
            return;
        }
        self.notes_scroll.filtered = CollectionScroll::default();
        self.search_query = query;
        self.finish_selection();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        cx.notify();
    }

    pub fn set_tag_filter(&mut self, tag: Option<String>, cx: &mut Context<Self>) {
        if self.tag_filter != tag {
            self.notes_scroll.filtered = CollectionScroll::default();
        }
        self.tag_filter = tag;
        self.finish_selection();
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
                self.save_error = None;
                self.activity = NotesActivity::Document;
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

    pub fn create_note(&mut self, private: bool, cx: &mut Context<Self>) {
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

        self.clear_inline_conflict_if_active();
        self.notes_scroll.filtered = CollectionScroll::default();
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
        self.finish_selection();
        self.dialog = None;
        self.active_is_draft = true;
        self.selected_note_id = Some(id);
        self.active_note = Some(draft);
        self.note_revision += 1;
        self.inspector_tags_expanded = false;
        self.activity = NotesActivity::Document;
        self.editor_mode = EditorViewMode::Edit;
        self.save_error = None;
        self.focus_title_nonce = self.focus_title_nonce.wrapping_add(1);
        self.refresh_note_list_only();
        cx.notify();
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
                self.save_error = None;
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
        if self.inline_conflict.is_some() || (!title_changed && !body_changed) {
            return;
        }

        if !self.multi_mode() {
            self.activity = NotesActivity::Document;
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
                    self.save_error = Some(format!("Save error: {err}"));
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
                self.save_error = None;
                self.refresh_note_list_only();
                cx.notify();
            }
            Err(err) => {
                self.save_error = Some(format!("Save error: {err}"));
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
            self.activity = NotesActivity::Browse;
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
        self.activity = NotesActivity::Browse;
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
        self.activity = NotesActivity::Browse;
        cx.notify();
    }

    /// Resolves a note's display title (falling back to `"Untitled"` if blank).
    #[must_use]
    pub fn note_display_title(&self, id: NoteId) -> String {
        let raw = if let Some(active) = self.active_note.as_ref().filter(|n| n.id() == id) {
            Some(active.frontmatter.title.as_str())
        } else {
            self.notes
                .iter()
                .find(|n| n.id == id)
                .map(|n| n.title.as_str())
        };
        if let Some(title) = raw {
            let trimmed = title.trim();
            return if trimmed.is_empty() {
                "Untitled".to_owned()
            } else {
                trimmed.to_owned()
            };
        }
        self.engine
            .get_note(id)
            .ok()
            .map(|n| n.frontmatter.title.trim().to_owned())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Untitled".to_owned())
    }

    /// Handles `Ctrl+S` / `Cmd+S`: flushes any pending untitled rename and reassures the user
    /// that edits are saved automatically.
    pub fn handle_manual_save_shortcut(&mut self, cx: &mut Context<Self>) {
        self.rename_active_if_untitled();
        self.show_toast("AeroNote autosaves - no need to save manually", cx);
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

    /// Loads (and caches in RAM) a vault-local image attachment along with format/pixel metadata.
    /// Private attachments are decrypted strictly while unlocked and cleared immediately on lock.
    pub fn load_preview_image_info(&self, raw_ref: &str) -> Result<ImageAttachmentInfo, String> {
        let Some(key) = aeronote_app::storage::normalize_attachment_ref(raw_ref) else {
            return Err("External or unsupported image path".to_owned());
        };
        let is_private = key.starts_with("private/");
        if is_private && !self.vault_unlocked {
            return Err("Unlock private notes to view image".to_owned());
        }
        if let Ok(cache) = self.image_cache.lock()
            && let Some(cached) = cache.get(&key)
        {
            return Ok(cached.clone());
        }
        let data = self.engine.read_attachment(&key).map_err(|e| match e {
            aeronote_domain::DomainError::VaultLocked => {
                "Unlock private notes to view image".to_owned()
            }
            _ => "Image file not found".to_owned(),
        })?;
        let (format, format_label, mime_type) = match data.extension.as_str() {
            "png" => (ImageFormat::Png, "PNG", "image/png"),
            "jpg" | "jpeg" => (ImageFormat::Jpeg, "JPEG", "image/jpeg"),
            "webp" => (ImageFormat::Webp, "WebP", "image/webp"),
            "gif" => (ImageFormat::Gif, "GIF", "image/gif"),
            _ => return Err("Unsupported image format".to_owned()),
        };
        let _ = mime_type;
        let byte_len = data.bytes.len();
        let dimensions = parse_image_dimensions(&data.bytes);
        let info = ImageAttachmentInfo {
            image: Arc::new(Image::from_bytes(format, data.bytes)),
            format_label,
            #[cfg(target_os = "linux")]
            mime_type,
            extension: data.extension,
            byte_len,
            dimensions,
            is_private,
        };
        if let Ok(mut cache) = self.image_cache.lock() {
            cache.insert(key, info.clone());
        }
        Ok(info)
    }

    /// Copies a vault-local image attachment to the OS clipboard (including external Linux
    /// Wayland/X11 clipboard servers via `wl-copy` / `xclip` where GPUI's native backend only
    /// forwards text).
    pub fn copy_image_to_clipboard(&mut self, raw_ref: &str, cx: &mut Context<Self>) {
        let info = match self.load_preview_image_info(raw_ref) {
            Ok(info) => info,
            Err(err) => {
                self.show_toast(err, cx);
                return;
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_image(&info.image));
        #[cfg(target_os = "linux")]
        copy_image_bytes_linux(info.image.bytes().to_vec(), info.mime_type);
        self.show_toast("Copied image", cx);
    }

    /// Exports a vault-local image attachment (public or unlocked private) via the OS Save dialog.
    pub fn save_image_as(&mut self, raw_ref: &str, alt: &str, cx: &mut Context<Self>) {
        if self.file_dialog_open {
            return;
        }
        let info = match self.load_preview_image_info(raw_ref) {
            Ok(info) => info,
            Err(err) => {
                self.show_toast(err, cx);
                return;
            }
        };
        let bytes = info.image.bytes().to_vec();
        let suggested = sanitize_image_export_name(alt, &info.extension);
        let default_dir = default_export_directory(self.engine.vault_path());
        self.file_dialog_open = true;
        let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested));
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
                        match std::fs::write(&dest, &bytes) {
                            Ok(()) => {
                                let name = dest
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or(&suggested);
                                let folder = dest.parent().unwrap_or(&dest).to_path_buf();
                                s.show_toast_with_folder(format!("Saved {name}"), folder, cx);
                            }
                            Err(err) => s.show_toast(format!("Save failed: {err}"), cx),
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(_)) | Err(_) => {
                        s.show_toast("Couldn't open save dialog", cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Opens a public vault image directly in the OS default viewer. Refuses private attachments
    /// so decrypted private files are never written to temporary directories.
    pub fn open_image_externally(&mut self, raw_ref: &str, cx: &mut Context<Self>) {
        let Some(key) = aeronote_app::storage::normalize_attachment_ref(raw_ref) else {
            self.show_toast("Unsupported image path", cx);
            return;
        };
        if key.starts_with("private/") {
            self.show_toast("Use Save as to export private images", cx);
            return;
        }
        let full_path = self.engine.vault_path().join(&key);
        if !full_path.is_file() {
            self.show_toast("Image file not found", cx);
            return;
        }
        if let Err(err) = open_file_in_system_viewer(&full_path) {
            self.show_toast(err, cx);
        }
    }

    /// Evicts every decrypted private image from RAM (called on lock or auto-lock).
    pub fn clear_private_image_cache(&self) {
        if let Ok(mut cache) = self.image_cache.lock() {
            cache.retain(|k, _| !k.starts_with("private/"));
        }
    }

    /// Closes any open image context menu pointing at a private attachment.
    fn dismiss_private_image_overlays(&mut self) {
        let is_private_overlay = matches!(
            &self.dialog,
            Some(ActiveDialog::ImageContextMenu { path, .. })
                if aeronote_app::storage::normalize_attachment_ref(path)
                    .is_some_and(|k| k.starts_with("private/"))
        );
        if is_private_overlay {
            self.dialog = None;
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
                self.save_error = None;
                self.reload_notes_sync();
                cx.notify();
            }
            Err(err) => self.show_toast(format!("Checklist toggle failed: {err}"), cx),
        }
    }

    pub fn toggle_pin(&mut self, id: NoteId, cx: &mut Context<Self>) {
        if self.tab == NoteTab::Archive {
            return;
        }
        if self.active_is_draft && self.selected_note_id == Some(id) {
            if let Some(ref mut draft) = self.active_note {
                draft.frontmatter.pinned = !draft.frontmatter.pinned;
                let pinned = draft.frontmatter.pinned;
                let title = draft.frontmatter.title.clone();
                let msg = self.note_toast(&title, if pinned { "pinned" } else { "unpinned" });
                self.show_toast(msg, cx);
            }
            return;
        }
        match self.engine.toggle_pin(id) {
            Ok(updated) => {
                let pinned = updated.frontmatter.pinned;
                let title = updated.frontmatter.title.clone();
                if self.selected_note_id == Some(id) {
                    self.active_note = Some(updated);
                }
                self.reload_notes_sync();
                let msg = self.note_toast(&title, if pinned { "pinned" } else { "unpinned" });
                self.show_toast(msg, cx);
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
        self.run_action(&[id], self.archive_action(), cx);
    }

    fn archive_action(&self) -> NoteAction {
        if self.tab == NoteTab::Active {
            NoteAction::Archive
        } else {
            NoteAction::Unarchive
        }
    }

    fn run_action(&mut self, ids: &[NoteId], action: NoteAction, cx: &mut Context<Self>) {
        let single = (ids.len() == 1 && !self.in_vault).then(|| self.note_title_for(ids[0]));
        let receipt = self.engine.apply_note_action(ids, action, self.in_vault);
        self.dialog = None;
        self.finish_selection();
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        let count = receipt.count();
        let noun = if count == 1 { "note" } else { "notes" };
        let mut message = if let Some(title) = single
            && count == 1
        {
            let verb = match action {
                NoteAction::Archive => "archived",
                NoteAction::Unarchive => "unarchived",
                NoteAction::Trash | NoteAction::EmptyArchive => "moved to Trash",
            };
            self.note_toast(&title, verb)
        } else {
            match action {
                NoteAction::Archive => format!("Archived {count} {noun}"),
                NoteAction::Unarchive => format!("Unarchived {count} {noun}"),
                NoteAction::Trash | NoteAction::EmptyArchive => {
                    format!("Moved {count} {noun} to Trash")
                }
            }
        };
        if receipt.skipped > 0 {
            let _ = write!(message, " · {} skipped", receipt.skipped);
        }
        self.set_toast(
            message,
            Duration::from_secs(8),
            (count > 0).then_some(ToastAction::Undo(receipt)),
        );
        cx.notify();
    }

    pub fn undo_last_action(&mut self, cx: &mut Context<Self>) {
        let Some(ToastAction::Undo(receipt)) = self.toast.take().and_then(|t| t.action) else {
            return;
        };
        let count = self.engine.undo_note_action(&receipt);
        self.reload_notes_sync();
        self.select_first_visible_note_if_missing();
        self.show_toast(
            if count == receipt.count() {
                "Undone".to_owned()
            } else {
                format!("Restored {count} · {} skipped", receipt.count() - count)
            },
            cx,
        );
    }

    pub fn confirm_empty_archive(&mut self, cx: &mut Context<Self>) {
        if self.tab == NoteTab::Archive && !self.has_filter() && !self.notes.is_empty() {
            let ids: Vec<_> = self
                .notes
                .iter()
                .filter(|n| !n.has_conflict)
                .map(|n| n.id)
                .collect();
            let retained = self.notes.len() - ids.len();
            if ids.is_empty() {
                self.show_toast("Review the different versions of these notes first", cx);
                return;
            }
            self.open_dialog(
                ActiveDialog::ConfirmEmptyArchive {
                    ids,
                    private: self.in_vault,
                    retained,
                },
                cx,
            );
        }
    }

    pub fn empty_archive(&mut self, cx: &mut Context<Self>) {
        if let Some(ActiveDialog::ConfirmEmptyArchive { ids, private, .. }) = self.dialog.take()
            && private == self.in_vault
            && self.tab == NoteTab::Archive
            && !self.has_filter()
        {
            self.run_action(&ids, NoteAction::EmptyArchive, cx);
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
        self.run_action(&[id], NoteAction::Trash, cx);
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
                                    s.finish_selection();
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
                                    s.finish_selection();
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
        if self.multi_mode() {
            self.finish_selection();
        } else {
            self.activity = NotesActivity::Select;
        }
        cx.notify();
    }

    pub fn toggle_bulk_select(&mut self, id: NoteId, cx: &mut Context<Self>) {
        self.activity = NotesActivity::Select;
        if !self.bulk_selected.remove(&id) {
            self.bulk_selected.insert(id);
        }
        self.bulk_anchor = Some(id);
        cx.notify();
    }

    /// Handles a note card click with file-manager modifier support:
    /// - `Shift+Click`: selects the contiguous visual range from the last anchor (or active note)
    ///   to `id` (`Ctrl+Shift+Click` adds that range to the existing selection).
    /// - `Ctrl+Click` / `Cmd+Click`: enters multi-select and toggles `id`, exiting multi-select
    ///   when the last checked note is unchecked.
    /// - Plain click in `multi_mode`: toggles `id` in the bulk selection.
    /// - Plain click normally: opens `id` and records it as the anchor for subsequent `Shift+Click`.
    pub fn handle_note_card_click(
        &mut self,
        id: NoteId,
        ctrl: bool,
        shift: bool,
        open_compact_editor: bool,
        cx: &mut Context<Self>,
    ) {
        if shift {
            let ordered: Vec<NoteId> = if self.tab == NoteTab::Archive {
                self.notes.iter().map(|n| n.id).collect()
            } else {
                self.notes
                    .iter()
                    .filter(|n| n.pinned)
                    .chain(self.notes.iter().filter(|n| !n.pinned))
                    .map(|n| n.id)
                    .collect()
            };
            let anchor = self.bulk_anchor.or(self.selected_note_id).unwrap_or(id);
            self.activity = NotesActivity::Select;
            if !ctrl {
                self.bulk_selected.clear();
            }
            if let (Some(a_idx), Some(b_idx)) = (
                ordered.iter().position(|n| *n == anchor),
                ordered.iter().position(|n| *n == id),
            ) {
                let (lo, hi) = if a_idx <= b_idx {
                    (a_idx, b_idx)
                } else {
                    (b_idx, a_idx)
                };
                for nid in &ordered[lo..=hi] {
                    self.bulk_selected.insert(*nid);
                }
            } else {
                self.bulk_selected.insert(id);
            }
            self.bulk_anchor = Some(anchor);
            cx.notify();
            return;
        }
        if ctrl {
            self.activity = NotesActivity::Select;
            if !self.bulk_selected.remove(&id) {
                self.bulk_selected.insert(id);
            }
            self.bulk_anchor = Some(id);
            if self.bulk_selected.is_empty() {
                self.activity = NotesActivity::Browse;
                self.bulk_anchor = None;
            }
            cx.notify();
            return;
        }
        if self.multi_mode() {
            self.toggle_bulk_select(id, cx);
            return;
        }
        self.bulk_anchor = Some(id);
        self.select_note(id, open_compact_editor, cx);
    }

    pub fn bulk_select_all(&mut self, cx: &mut Context<Self>) {
        self.activity = NotesActivity::Select;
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
        self.finish_selection();
        cx.notify();
    }

    pub fn bulk_toggle_pin(&mut self, cx: &mut Context<Self>) {
        if self.tab == NoteTab::Archive {
            return;
        }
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
        let single_title = (count == 1).then(|| self.note_title_for(ids[0]));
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
        self.finish_selection();
        self.reload_notes_sync();
        let msg = if let Some(title) = single_title {
            self.note_toast(&title, if target_pinned { "pinned" } else { "unpinned" })
        } else if target_pinned {
            format!("Pinned {count} notes")
        } else {
            format!("Unpinned {count} notes")
        };
        self.show_toast(msg, cx);
    }

    pub fn bulk_toggle_done(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<NoteId> = self.bulk_selected.iter().copied().collect();
        if ids.is_empty() {
            self.show_toast("Select at least one note", cx);
            return;
        }
        self.run_action(&ids, self.archive_action(), cx);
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
                                s.finish_selection();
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
        self.run_action(&ids, NoteAction::Trash, cx);
    }

    // -------------------------------------------------------------------------
    // Private Vault actions (4-digit PIN)
    // -------------------------------------------------------------------------

    fn set_vault_error(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.vault_error = Some(msg.into());
        self.vault_error_at = Some(Instant::now());
        cx.notify();
    }

    pub fn vault_push_digit(&mut self, digit: char, cx: &mut Context<Self>) {
        self.vault_error = None;
        self.vault_error_at = None;
        self.vault_last_key = Some((digit, Instant::now()));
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
        self.vault_error_at = None;
        self.vault_last_key = Some(('\x08', Instant::now()));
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
                    self.set_vault_error("Enter your current 4-digit PIN", cx);
                    return;
                }
                let pin = self.vault_pin_input.clone();
                match self.engine.verify_vault_pin(&pin) {
                    Ok(true) => {
                        self.vault_change_old_pin = pin;
                        self.vault_pin_input.clear();
                        self.vault_error = None;
                        self.vault_error_at = None;
                        self.vault_gate_mode = VaultGateMode::ChangePinNew;
                        cx.notify();
                    }
                    Ok(false) => {
                        self.vault_pin_input.clear();
                        self.set_vault_error("Incorrect PIN", cx);
                    }
                    Err(err) => {
                        self.vault_pin_input.clear();
                        self.set_vault_error(err.to_string(), cx);
                    }
                }
                return;
            }
            VaultGateMode::ChangePinNew => {
                if self.vault_pin_input.len() != 4 {
                    self.set_vault_error("Enter a new 4-digit PIN", cx);
                    return;
                }
                self.vault_change_new_pin = self.vault_pin_input.clone();
                self.vault_pin_input.clear();
                self.vault_error = None;
                self.vault_error_at = None;
                self.vault_gate_mode = VaultGateMode::ChangePinConfirm;
                cx.notify();
                return;
            }
            VaultGateMode::ChangePinConfirm => {
                if self.vault_pin_input.len() != 4 {
                    self.set_vault_error("Re-enter your new 4-digit PIN", cx);
                    return;
                }
                if self.vault_pin_input != self.vault_change_new_pin {
                    self.vault_pin_input.clear();
                    self.vault_change_new_pin.clear();
                    self.vault_gate_mode = VaultGateMode::ChangePinNew;
                    self.set_vault_error("PINs didn't match - try again", cx);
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
                        self.set_vault_error(err.to_string(), cx);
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
                    self.set_vault_error("Enter a 4-digit PIN", cx);
                    return;
                }
                self.vault_setup_confirming = true;
                self.vault_error = None;
                self.vault_error_at = None;
                cx.notify();
                return;
            }
            if self.vault_pin_confirm.len() != 4 {
                self.set_vault_error("Enter all 4 digits to confirm", cx);
                return;
            }
            if self.vault_pin_input != self.vault_pin_confirm {
                self.vault_pin_confirm.clear();
                self.set_vault_error("PINs didn't match - try again", cx);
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
                    self.vault_error_at = None;
                    self.enter_private_view(create_after_unlock, cx);
                }
                Err(err) => {
                    self.set_vault_error(err.to_string(), cx);
                }
            }
            return;
        }

        let pin = self.vault_pin_input.clone();
        if pin.len() != 4 {
            self.set_vault_error("Enter your 4-digit PIN", cx);
            return;
        }
        if let Ok(_count) = self.engine.unlock_vault(&pin) {
            self.vault_pin_input.clear();
            self.vault_error = None;
            self.vault_error_at = None;
            self.vault_unlocked = true;
            self.enter_private_view(create_after_unlock, cx);
        } else {
            self.vault_pin_input.clear();
            self.set_vault_error("Incorrect PIN", cx);
        }
    }

    pub fn lock_vault(&mut self, cx: &mut Context<Self>) {
        let _ = self.engine.lock_vault();
        self.vault_unlocked = false;
        self.mcp_private_allowed = false;
        self.vault_remaining_secs = None;
        self.clear_private_image_cache();
        self.dismiss_private_image_overlays();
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
            self.show_toast("Sync paused", cx);
        } else {
            self.start_lan_sync_bg();
            self.show_toast("Turning on sync…", cx);
        }
    }

    pub fn clear_sync_error(&mut self, cx: &mut Context<Self>) {
        self.engine.clear_sync_error();
        if matches!(self.sync_state, SyncState::Error { .. }) {
            self.sync_state = SyncState::Idle;
            cx.notify();
        }
    }

    pub fn open_show_pairing(&mut self, cx: &mut Context<Self>) {
        if !self.sync_running {
            self.show_toast("Turn on sync first to pair devices", cx);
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
            self.show_toast("Turn on sync first to pair devices", cx);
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
            self.show_toast("Turn on sync first", cx);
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
                    let msg = match err {
                        aeronote_domain::DomainError::PeerUnreachable(reason) => reason,
                        aeronote_domain::DomainError::SyncFailure(reason) => {
                            format!("Couldn't sync: {reason}")
                        }
                        other => format!("Couldn't sync: {other}"),
                    };
                    let _ = tx.send(AsyncUiEvent::Toast(msg));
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

    /// Opens the inline conflict resolver for `note_id`.
    pub fn enter_resolve_conflict(&mut self, note_id: NoteId, cx: &mut Context<Self>) {
        let return_activity = if self.document_open() && self.selected_note_id != Some(note_id) {
            NotesActivity::Browse
        } else {
            self.activity
        };
        if self.inline_conflict.is_some() {
            return;
        }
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
                if view.conflict_note_ids.is_empty() {
                    self.reload_notes_sync();
                    self.show_toast("Already resolved", cx);
                    return;
                }
                self.resolver_scroll = gpui::ScrollHandle::new();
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
                    return_activity,
                });
                self.editor_mode = EditorViewMode::ResolveConflict;
                self.activity = NotesActivity::Document;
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
            .resolve_note_conflicts(state.view.note_id, &state.view.revision, merged)
        {
            Ok(updated) => {
                self.clear_inline_conflict_if_active();
                self.active_note = Some(updated);
                self.note_revision += 1;
                self.reload_all_sync();
                self.show_toast("Conflict resolved", cx);
            }
            Err(aeronote_domain::DomainError::OptimisticLockFailed { .. }) => {
                self.reload_from_async(true, cx);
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

    pub const fn update_available(&self) -> bool {
        matches!(
            self.update,
            UpdateStatus::Available(_) | UpdateStatus::Managed(_)
        )
    }

    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.update,
            UpdateStatus::Checking | UpdateStatus::Installing | UpdateStatus::Installed(_)
        ) {
            return;
        }
        self.next_update_check = Instant::now() + Duration::from_hours(24);
        self.update = UpdateStatus::Checking;
        let tx = self.async_tx.clone();
        self.tokio.spawn_blocking(move || {
            let _ = tx.send(AsyncUiEvent::UpdateFinished(UpdateStatus::check()));
        });
        cx.notify();
    }

    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::Available(release) = &self.update else {
            return;
        };
        let release = release.clone();
        self.update = UpdateStatus::Installing;
        let tx = self.async_tx.clone();
        self.tokio.spawn_blocking(move || {
            let status = match update::install(&release) {
                Ok(()) => UpdateStatus::Installed(release.tag().into()),
                Err(error) => {
                    tracing::warn!("Update failed: {error}");
                    UpdateStatus::Failed(
                        "Couldn’t install the update. Check your connection and folder permissions.",
                    )
                }
            };
            let _ = tx.send(AsyncUiEvent::UpdateFinished(status));
        });
        cx.notify();
    }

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

    pub fn toggle_pin_expanded_window(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.pin_expanded_window;
        if let Ok(updated) = self
            .engine
            .update_settings(|s| s.pin_expanded_window = next)
        {
            self.settings = updated;
        }
        crate::hyprland::apply_expanded_pinned_async(next, &self.tokio);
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

    /// Copies a preview code block and activates brief inline `"Copied"` pill feedback.
    pub fn copy_code_block(
        &mut self,
        note_id: NoteId,
        block_idx: usize,
        code: String,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        self.copied_code_block = Some((note_id, block_idx, Instant::now()));
        cx.notify();
    }

    #[must_use]
    pub fn is_code_block_copied(&self, note_id: NoteId, block_idx: usize) -> bool {
        self.copied_code_block.is_some_and(|(id, idx, at)| {
            id == note_id && idx == block_idx && at.elapsed() < Duration::from_millis(1600)
        })
    }

    /// Handles a background `AsyncUiEvent` on the GPUI foreground thread.
    pub fn handle_async_event(&mut self, event: AsyncUiEvent, cx: &mut Context<Self>) {
        match event {
            AsyncUiEvent::EngineEventReceived(engine_ev) => match engine_ev {
                EngineEvent::McpAuditRecorded => {
                    self.mcp_audit = self.engine.recent_mcp_audit(MCP_ACTIVITY_LIMIT);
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
                        self.reload_from_async(false, cx);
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
                    self.dismiss_private_image_overlays();
                    self.reload_all_sync();
                    cx.notify();
                }
                _ => self.reload_from_async(true, cx),
            },
            AsyncUiEvent::UpdateFinished(status) => {
                self.update = status;
                if self.update_available() && self.nav != NavDestination::Settings {
                    self.show_toast("Update available in Settings", cx);
                }
                cx.notify();
            }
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
                self.reload_from_async(false, cx);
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

/// Formats a byte count cleanly for attachment metadata badges (`412 B`, `18 KB`, `1.4 MB`).
#[must_use]
pub fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        let tenths = (bytes * 10 + 524_288) / (1024 * 1024);
        format!("{}.{} MB", tenths / 10, tenths % 10)
    }
}

/// Parses natural pixel dimensions `(width, height)` directly from PNG, GIF, JPEG, or WebP headers.
#[must_use]
pub fn parse_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG: 8-byte signature + IHDR chunk (width at 16..20, height at 20..24).
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (width > 0 && height > 0).then_some((width, height));
    }
    // GIF87a / GIF89a: little-endian u16 width & height at 6..10.
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        return (width > 0 && height > 0).then_some((width, height));
    }
    // WebP (RIFF....WEBP)
    if bytes.len() >= 25 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8X" if bytes.len() >= 30 => {
                let width = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1;
                let height = u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1;
                return Some((width, height));
            }
            b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
                let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                let width = (bits & 0x3FFF) + 1;
                let height = ((bits >> 14) & 0x3FFF) + 1;
                return Some((width, height));
            }
            b"VP8 " if bytes.len() >= 30 && bytes[23..26] == [0x9d, 0x01, 0x2a] => {
                let width = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
                let height = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
                return (width > 0 && height > 0).then_some((width, height));
            }
            _ => return None,
        }
    }
    // JPEG: scan markers until any SOF frame header.
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut offset = 2usize;
        while offset + 3 < bytes.len() {
            if bytes[offset] != 0xFF {
                offset += 1;
                continue;
            }
            while offset < bytes.len() && bytes[offset] == 0xFF {
                offset += 1;
            }
            let Some(&marker) = bytes.get(offset) else {
                break;
            };
            offset += 1;
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
                continue;
            }
            let (Some(&len_hi), Some(&len_lo)) = (bytes.get(offset), bytes.get(offset + 1)) else {
                break;
            };
            let seg_len = usize::from(u16::from_be_bytes([len_hi, len_lo]));
            if seg_len < 2 || offset + seg_len > bytes.len() {
                break;
            }
            let is_sof = matches!(
                marker,
                0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
            );
            if is_sof && seg_len >= 7 {
                let height = u32::from(u16::from_be_bytes([bytes[offset + 3], bytes[offset + 4]]));
                let width = u32::from(u16::from_be_bytes([bytes[offset + 5], bytes[offset + 6]]));
                return (width > 0 && height > 0).then_some((width, height));
            }
            offset += seg_len;
        }
    }
    None
}

fn sanitize_image_export_name(alt: &str, ext: &str) -> String {
    let mut stem = String::new();
    for ch in alt.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            stem.push(ch);
        } else if ch.is_whitespace() && !stem.ends_with('-') && !stem.is_empty() {
            stem.push('-');
        }
    }
    let stem = stem.trim_matches(|c| c == '.' || c == '-');
    let clean_ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let ext_suffix = if clean_ext.is_empty() {
        "png"
    } else {
        clean_ext.as_str()
    };
    if stem.is_empty() {
        return format!("image.{ext_suffix}");
    }
    let lower = stem.to_ascii_lowercase();
    if lower.ends_with(&format!(".{ext_suffix}")) {
        stem.to_owned()
    } else {
        format!("{stem}.{ext_suffix}")
    }
}

#[cfg(target_os = "linux")]
fn copy_image_bytes_linux(bytes: Vec<u8>, mime_type: &'static str) {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    let _ = std::thread::Builder::new()
        .name("aeronote-img-clip".to_owned())
        .spawn(move || {
            let try_pipe = |program: &str, args: &[&str]| -> bool {
                let Ok(mut child) = Command::new(program)
                    .args(args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    return false;
                };
                if let Some(mut stdin) = child.stdin.take()
                    && stdin.write_all(&bytes).is_err()
                {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                child.wait().is_ok_and(|s| s.success())
            };

            if has_wayland && try_pipe("wl-copy", &["--type", mime_type]) {
                return;
            }
            if has_x11 {
                let _ = try_pipe("xclip", &["-selection", "clipboard", "-t", mime_type, "-i"]);
            }
        });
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
    use super::{
        format_byte_size, format_trash_remaining_at, parse_image_dimensions,
        sanitize_image_export_name,
    };
    use chrono::{DateTime, TimeDelta};

    #[test]
    fn parses_png_gif_jpeg_and_webp_dimensions() {
        let mut png = vec![0u8; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[16..20].copy_from_slice(&1920u32.to_be_bytes());
        png[20..24].copy_from_slice(&1080u32.to_be_bytes());
        assert_eq!(parse_image_dimensions(&png), Some((1920, 1080)));

        let mut gif = *b"GIF89a\x40\x01\xf0\x00";
        assert_eq!(parse_image_dimensions(&gif), Some((320, 240)));
        gif[4] = b'7';
        assert_eq!(parse_image_dimensions(&gif), Some((320, 240)));

        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x02,
            0x58, 0x03, 0x20, 0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9,
        ];
        assert_eq!(parse_image_dimensions(&jpeg), Some((800, 600)));

        let mut webp_vp8x = vec![0u8; 30];
        webp_vp8x[..4].copy_from_slice(b"RIFF");
        webp_vp8x[8..16].copy_from_slice(b"WEBPVP8X");
        webp_vp8x[24..27].copy_from_slice(&[0x7F, 0x02, 0x00]); // 639 + 1 = 640
        webp_vp8x[27..30].copy_from_slice(&[0xDF, 0x01, 0x00]); // 479 + 1 = 480
        assert_eq!(parse_image_dimensions(&webp_vp8x), Some((640, 480)));

        assert_eq!(format_byte_size(412), "412 B");
        assert_eq!(format_byte_size(18_432), "18 KB");
        assert_eq!(format_byte_size(1_500_000), "1.4 MB");
        assert_eq!(
            sanitize_image_export_name("Architecture diagram", "png"),
            "Architecture-diagram.png"
        );
        assert_eq!(sanitize_image_export_name("   ", "jpg"), "image.jpg");
    }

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
