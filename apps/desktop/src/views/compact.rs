use std::rc::Rc;
use std::time::{Duration, Instant};

use aeronote_domain::{Note, NoteSummary};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, Context, CursorStyle, Entity, ExternalPaths,
    FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::Sizable as _;
use gpui_component::input::{Editor, EditorState, GutterStyle, Input, InputEvent, InputState};

use crate::markdown::FormatAction;
use crate::store::{
    ActiveDialog, AppStore, EditorViewMode, NavDestination, NoteTab, format_relative_time,
};
use crate::theme::{FONT_BRAND, FONT_DISPLAY, FONT_MONO, OrbitTheme, mix_hsla};
use crate::views::autoscroll::{self, MiddleScroll, MiddleScrollHost, ScrollContext};
use crate::views::morph_button::{
    MorphDirection, MorphMenuItem, MorphingSplitButtonSpec, render_anchored_morph_overlay,
    render_anchored_morph_rest, render_floating_morph_button,
};
use crate::views::motion::{
    EditorScrollBridge, EditorWheel, ExpressiveIconToggle, ExpressiveSearchBar, NoteCard,
    SearchBarColors, SmoothScroll, Transition, TypingMotion, entrance, install_editor_scrollbar,
    reveal,
};
use crate::views::panels::{
    render_active_dialog, render_mcp_panel, render_settings_panel, render_sync_panel,
};
use crate::views::tooltip::{
    OrbitTooltipExt as _, TooltipSide, dismiss_window_tooltip, render_orbit_tooltip,
};
use crate::views::{
    ModalInputs, active_formats_for_editor, apply_format_action, archive_button,
    bind_editor_context_menu, bind_input_context_menu, clear_preview_selection,
    create_markdown_editor, empty_notes, handle_dropped_paths, handle_editor_paste,
    has_preview_selection, icon_btn_tip, install_editor_keystroke_interceptor, menu_chevron,
    orbit_icon, orbit_mark, pick_and_attach_images, preview_selected_text, px_to_i16,
    render_bulk_bar, render_editor_tag_chip, render_inline_conflict_preview,
    render_markdown_preview, render_mode_toggle, render_resolve_conflict_bar,
    render_selectable_preview_title, render_toast, sync_smooth_caret_theme, update_editor_theme,
};
use crate::windows::{COMPACT_HEIGHT, COMPACT_WIDTH, WindowController};

/// Compact Tray Popover view (`396 × 550 px`) sharing the single `Entity<AppStore>` with
/// the Expanded window.
pub struct CompactView {
    store: Entity<AppStore>,
    focus_handle: FocusHandle,
    search_input: Entity<InputState>,
    title_input: Entity<InputState>,
    body_editor: Entity<EditorState>,
    editor_scroll: EditorScrollBridge,
    modal_inputs: ModalInputs,
    middle_scroll: Option<MiddleScroll>,
    synced_note_id: Option<aeronote_domain::NoteId>,
    synced_revision: u64,
    synced_dark: bool,
    synced_search: String,
    synced_search_placeholder: String,
    synced_body_placeholder: &'static str,
    list_scroll: ScrollHandle,
    list_scope: Option<(NoteTab, Option<String>, bool)>,
    synced_device_name: String,
    synced_focus_title_nonce: u64,
    synced_dialog_open_nonce: u64,
    synced_dialog_close_nonce: u64,
    fab: Transition,
    lock_expand: Transition,
    fmt_text_open: bool,
    has_been_activated: bool,
    _subscriptions: Vec<Subscription>,
}

impl std::fmt::Debug for CompactView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompactView")
            .field("synced_revision", &self.synced_revision)
            .finish_non_exhaustive()
    }
}

impl Focusable for CompactView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MiddleScrollHost for CompactView {
    fn middle_scroll_mut(&mut self) -> &mut Option<MiddleScroll> {
        &mut self.middle_scroll
    }

    fn scroll_context(&self, cx: &App) -> ScrollContext {
        ScrollContext::from_store(self.store.read(cx))
    }

    fn focus_for_middle_scroll(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }
}

impl CompactView {
    /// Creates a new Compact Tray Popover bound to the shared `Entity<AppStore>`.
    #[allow(clippy::too_many_lines)]
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (
            device_name,
            dark,
            initial_search,
            initial_note_id,
            initial_title,
            initial_body,
            rev,
            focus_title_nonce,
            dialog_open_nonce,
            dialog_close_nonce,
        ) = {
            let s = store.read(cx);
            (
                s.device_name.clone(),
                s.is_dark(),
                s.search_query.clone(),
                s.selected_note_id,
                s.active_note
                    .as_ref()
                    .map_or_else(String::new, |n| n.frontmatter.title.clone()),
                s.active_note
                    .as_ref()
                    .map_or_else(String::new, |n| n.body.clone()),
                s.note_revision,
                s.focus_title_nonce,
                s.dialog_open_nonce,
                s.dialog_close_nonce,
            )
        };

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let search_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Search notes…");
            if !initial_search.is_empty() {
                st.set_value(initial_search.clone(), window, cx);
            }
            st
        });
        let title_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Untitled");
            if !initial_title.is_empty() {
                st.set_value(initial_title, window, cx);
            }
            st
        });
        let body_editor = create_markdown_editor(dark, &initial_body, window, cx);
        let editor_scroll =
            install_editor_scrollbar(&body_editor, "compact-editor-scrollbar", &store, cx);
        let modal_inputs = ModalInputs::new(&device_name, &store, window, cx);

        let mut subscriptions = Vec::new();

        subscriptions.push(cx.observe(&store, |_this, _, cx| {
            cx.notify();
        }));
        subscriptions.extend(modal_inputs.subscribe_submit_handlers(&store, window, cx));

        let store_search = store.clone();
        subscriptions.push(cx.subscribe_in(
            &search_input,
            window,
            move |this, entity, ev: &InputEvent, _window, cx| match ev {
                InputEvent::Change => {
                    let val = entity.read(cx).value().to_string();
                    this.synced_search.clone_from(&val);
                    store_search.update(cx, |s, cx| s.set_search_query(val, cx));
                }
                InputEvent::Focus | InputEvent::Blur => {
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {}
            },
        ));

        let store_title = store.clone();
        let body_for_title_enter = body_editor.clone();
        subscriptions.push(cx.subscribe_in(
            &title_input,
            window,
            move |_this, entity, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let val = entity.read(cx).value().to_string();
                    store_title.update(cx, |s, cx| s.save_active_edits(Some(val), None, cx));
                }
                InputEvent::PressEnter { .. } => {
                    store_title.update(cx, |s, _| s.rename_active_if_untitled());
                    body_for_title_enter.update(cx, |ed, cx| ed.focus(window, cx));
                }
                InputEvent::Blur => {
                    store_title.update(cx, |s, _| s.rename_active_if_untitled());
                }
                InputEvent::Focus => {}
            },
        ));

        let store_body = store.clone();
        subscriptions.push(cx.subscribe_in(
            &body_editor,
            window,
            move |_this, entity, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    let val = entity.read(cx).value().to_string();
                    store_body.update(cx, |s, cx| s.save_active_edits(None, Some(val), cx));
                }
            },
        ));

        subscriptions.push(install_editor_keystroke_interceptor(
            window,
            body_editor.clone(),
            store.clone(),
            true,
            cx,
        ));

        // Hyprland enforces the size before mapping. Handle forced resize events that
        // bypass compositor hints without spawning a correction for every drag frame.
        let hyprland = crate::hyprland::is_hyprland();
        let mut _correction = None;
        subscriptions.push(cx.observe_window_bounds(window, move |_, window, cx| {
            let pad = gpui_component::window_paddings(window);
            let target = gpui::size(
                px(COMPACT_WIDTH) + pad.left + pad.right,
                px(COMPACT_HEIGHT) + pad.top + pad.bottom,
            );
            if window.is_fullscreen() || window.viewport_size() == target {
                return;
            }
            window.resize(target);
            if hyprland {
                // Replacing the task cancels the previous timer. Closing drops it too.
                let delay = cx.background_executor().timer(Duration::from_millis(40));
                _correction = Some(cx.background_executor().spawn(async move {
                    delay.await;
                    crate::hyprland::restore_popover_size();
                }));
            }
        }));

        // Hide Compact Tray Popover on blur when configured, tracking activation reliably.
        let store_blur = store.clone();
        let opened_at = Instant::now();
        let initial_active = window.is_window_active();
        subscriptions.push(
            cx.observe_window_activation(window, move |this, window, cx| {
                if window.is_window_active() {
                    this.has_been_activated = true;
                    return;
                }
                this.stop_middle_scroll(cx);
                if this.has_been_activated || opened_at.elapsed() >= Duration::from_millis(350) {
                    let should_hide = {
                        let s = store_blur.read(cx);
                        s.settings.hide_on_blur
                            && !s.is_file_dialog_guard_active()
                            && !s
                                .dialog
                                .as_ref()
                                .is_some_and(ActiveDialog::is_blocking_modal)
                    };
                    if should_hide && cx.has_global::<WindowController>() {
                        store_blur.update(cx, |s, cx| {
                            s.rename_active_if_untitled();
                            if s.dialog.is_some() {
                                s.close_dialog(cx);
                            }
                        });
                        WindowController::close_from_blur(window, cx);
                    }
                }
            }),
        );

        Self {
            store,
            focus_handle,
            search_input,
            title_input,
            body_editor,
            editor_scroll,
            modal_inputs,
            middle_scroll: None,
            synced_note_id: initial_note_id,
            synced_revision: rev,
            synced_dark: dark,
            synced_search: initial_search,
            synced_search_placeholder: "Search notes…".to_owned(),
            synced_body_placeholder: super::body_placeholder(false),
            list_scroll: ScrollHandle::new(),
            list_scope: None,
            synced_device_name: device_name,
            synced_focus_title_nonce: focus_title_nonce,
            synced_dialog_open_nonce: dialog_open_nonce,
            synced_dialog_close_nonce: dialog_close_nonce,
            fab: Transition::default(),
            lock_expand: Transition::default(),
            fmt_text_open: false,
            has_been_activated: initial_active,
            _subscriptions: subscriptions,
        }
    }

    #[cfg(test)]
    pub fn list_scroll_for_test(&self) -> ScrollHandle {
        self.list_scroll.clone()
    }

    #[allow(clippy::too_many_lines)]
    fn sync_inputs_from_store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (
            rev,
            note_id,
            dark,
            search_q,
            device_name,
            title_body,
            focus_title_nonce,
            dialog_open_nonce,
            dialog_close_nonce,
            active_dialog,
            compact_editing,
            editor_mode,
        ) = {
            let s = self.store.read(cx);
            (
                s.note_revision,
                s.selected_note_id,
                s.is_dark(),
                s.search_query.clone(),
                s.device_name.clone(),
                s.active_note
                    .as_ref()
                    .map(|n| (n.frontmatter.title.clone(), n.body.clone())),
                s.focus_title_nonce,
                s.dialog_open_nonce,
                s.dialog_close_nonce,
                s.dialog.clone(),
                s.compact_editing,
                s.editor_mode,
            )
        };

        if dark != self.synced_dark {
            self.synced_dark = dark;
            update_editor_theme(&self.body_editor, dark, cx);
        }

        let (scope, note_is_private) = {
            let state = self.store.read(cx);
            (
                (state.tab, state.tag_filter.clone(), state.in_vault),
                state
                    .active_note
                    .as_ref()
                    .map_or(state.in_vault, aeronote_domain::Note::is_private),
            )
        };
        let next_placeholder = super::search_placeholder(scope.0, scope.2, scope.1.as_deref());
        if next_placeholder != self.synced_search_placeholder {
            self.synced_search_placeholder.clone_from(&next_placeholder);
            self.search_input.update(cx, |st, cx| {
                st.set_placeholder(next_placeholder, window, cx);
            });
        }
        let next_body_placeholder = super::body_placeholder(note_is_private);
        if next_body_placeholder != self.synced_body_placeholder {
            self.synced_body_placeholder = next_body_placeholder;
            self.body_editor.update(cx, |st, cx| {
                st.set_placeholder(next_body_placeholder, window, cx);
            });
        }
        if search_q != self.synced_search || self.list_scope.as_ref() != Some(&scope) {
            self.list_scope = Some(scope);
            self.list_scroll = ScrollHandle::new();
        }
        if search_q != self.synced_search {
            self.synced_search.clone_from(&search_q);
            self.search_input.update(cx, |st, cx| {
                st.set_value(search_q, window, cx);
            });
        }

        if device_name != self.synced_device_name {
            self.synced_device_name.clone_from(&device_name);
            self.modal_inputs.device_name_input.update(cx, |st, cx| {
                st.set_value(device_name, window, cx);
            });
        }

        if rev != self.synced_revision {
            let switched_note = note_id != self.synced_note_id;
            self.synced_note_id = note_id;
            self.synced_revision = rev;
            if switched_note {
                clear_preview_selection(window, cx);
            }
            let (title, body) = title_body.unwrap_or_default();
            self.title_input.update(cx, |st, cx| {
                if switched_note || st.value().as_ref() != title {
                    st.set_value(title, window, cx);
                }
            });
            super::sync_editor_body(&self.body_editor, body, switched_note, window, cx);
        } else if note_id != self.synced_note_id {
            // Draft materialized into a persisted note in place without bumping `note_revision`:
            // update tracked ID silently without resetting live editor text or caret position.
            self.synced_note_id = note_id;
        }

        if dialog_close_nonce != self.synced_dialog_close_nonce {
            self.synced_dialog_close_nonce = dialog_close_nonce;
            self.modal_inputs.clear_transient(window, cx);
            if active_dialog.is_none() {
                self.focus_handle.focus(window, cx);
            }
        }

        if dialog_open_nonce != self.synced_dialog_open_nonce {
            self.synced_dialog_open_nonce = dialog_open_nonce;
            if let Some(ref dlg) = active_dialog {
                self.modal_inputs.focus_for_dialog(
                    dlg,
                    &self.focus_handle,
                    &self.store,
                    window,
                    cx,
                );
            }
        }

        if focus_title_nonce != self.synced_focus_title_nonce {
            self.synced_focus_title_nonce = focus_title_nonce;
            if active_dialog.is_none() && compact_editing && editor_mode == EditorViewMode::Edit {
                self.title_input.update(cx, |st, cx| st.focus(window, cx));
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.default_prevented() {
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape" && self.middle_scroll.is_some() {
            self.stop_middle_scroll(cx);
            cx.stop_propagation();
            return;
        }
        let ctrl = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let active_dialog = self.store.read(cx).dialog.clone();

        // 1. Private Vault 4-digit keypad modal intercepts all keys before background inputs.
        if matches!(active_dialog, Some(ActiveDialog::VaultGate { .. })) {
            if key == "escape" {
                self.store.update(cx, AppStore::close_dialog);
                cx.stop_propagation();
                return;
            }
            if !ctrl {
                if matches!(key, "enter" | "return" | "kp_enter") {
                    self.store.update(cx, AppStore::vault_submit_pin);
                    cx.stop_propagation();
                    return;
                }
                if key == "backspace" {
                    self.store.update(cx, AppStore::vault_backspace);
                    cx.stop_propagation();
                    return;
                }
                if key.len() == 1
                    && let Some(ch) = key.chars().next()
                    && ch.is_ascii_digit()
                {
                    self.store.update(cx, |s, cx| s.vault_push_digit(ch, cx));
                    cx.stop_propagation();
                    return;
                }
            }
            cx.stop_propagation();
            return;
        }

        // 2. Other blocking modal dialogs block app-wide shortcuts (only Esc dismisses).
        if active_dialog
            .as_ref()
            .is_some_and(ActiveDialog::is_blocking_modal)
        {
            if key == "escape" {
                self.store.update(cx, AppStore::close_dialog);
                cx.stop_propagation();
            }
            return;
        }

        // 4. Global shortcuts when no blocking modal is open
        if ctrl {
            match key {
                "a" if self.store.read(cx).multi_mode
                    && !self
                        .search_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    && !self
                        .title_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    && !self
                        .body_editor
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window) =>
                {
                    self.store.update(cx, AppStore::bulk_select_all);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                "n" => {
                    self.store
                        .update(cx, |s, cx| s.create_note(s.in_vault, false, cx));
                    cx.stop_propagation();
                    return;
                }
                "e" => {
                    self.store.update(cx, |s, _| s.rename_active_if_untitled());
                    if cx.has_global::<WindowController>() {
                        WindowController::switch_to_expanded(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "k" | "f" => {
                    self.store.update(cx, |s, cx| {
                        s.leave_compact_editor(cx);
                        if s.nav != NavDestination::Notes {
                            s.set_nav(NavDestination::Notes, cx);
                        }
                    });
                    if !self.store.read(cx).empty_collection() {
                        self.search_input.update(cx, |st, cx| st.focus(window, cx));
                    }
                    cx.stop_propagation();
                    return;
                }
                "l" if self.store.read(cx).vault_unlocked => {
                    self.store.update(cx, AppStore::lock_vault);
                    cx.stop_propagation();
                    return;
                }
                "s" => {
                    self.store.update(cx, AppStore::handle_manual_save_shortcut);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if key == "escape" {
            if has_preview_selection(window, cx) {
                clear_preview_selection(window, cx);
                cx.stop_propagation();
                return;
            }
            let search_focused = self
                .search_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            let mut blur_search = false;
            let close_popover = self.store.update(cx, |s, cx| {
                if s.dialog.is_some() {
                    s.close_dialog(cx);
                    return false;
                }
                if s.multi_mode {
                    s.clear_bulk_selection(cx);
                    return false;
                }
                if s.compact_editing && s.editor_mode == EditorViewMode::ResolveConflict {
                    s.cancel_resolve_conflict(cx);
                    return false;
                }
                if s.compact_editing {
                    s.leave_compact_editor(cx);
                    return false;
                }
                if s.nav != NavDestination::Notes {
                    s.set_nav(NavDestination::Notes, cx);
                    return false;
                }
                if search_focused {
                    if !s.search_query.is_empty() {
                        s.set_search_query(String::new(), cx);
                    }
                    blur_search = true;
                    return false;
                }
                if !s.search_query.is_empty() || s.tag_filter.is_some() {
                    s.clear_filters(cx);
                    return false;
                }
                if s.tab == NoteTab::Archive {
                    s.set_tab(NoteTab::Active, cx);
                    return false;
                }
                true
            });
            if blur_search {
                self.focus_handle.focus(window, cx);
            }
            if close_popover && cx.has_global::<WindowController>() {
                WindowController::close_current(window, cx);
            }
            cx.stop_propagation();
        }
    }

    /// Persistent Compact top bar rendered identically across Notes, Note Editor, Vault, Sync,
    /// MCP, Settings, and Multi-select so navigation never shifts height, margins, or button slots.
    #[allow(clippy::too_many_lines)]
    fn render_top_bar(
        &mut self,
        theme: &OrbitTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = self.store.read(cx);
        let nav = state.nav;
        let vault_unlocked = state.vault_unlocked;
        let vault_remaining = state.vault_remaining_secs;
        let sync_error = matches!(state.sync_state, aeronote_domain::SyncState::Error { .. });
        let sync_busy = matches!(state.sync_state, aeronote_domain::SyncState::Syncing { .. });
        let sync_tooltip =
            super::sync_nav_tooltip(state.sync_running, &state.sync_state, &state.peers);
        let mcp_tooltip = SharedString::from(if state.mcp_http_running {
            "AI Assistant (MCP) · Running"
        } else {
            "AI Assistant (MCP)"
        });
        let lock_t = gpui::ease_in_out(self.lock_expand.advance(vault_unlocked, 260, window, cx));
        let timer_text = vault_remaining.map_or_else(
            || "Lock".to_owned(),
            |s| format!("{}:{:02}", s / 60, s % 60),
        );

        let title = match nav {
            NavDestination::Notes => "AeroNote",
            NavDestination::Sync => "Sync",
            NavDestination::Mcp => "MCP",
            NavDestination::Settings => "Settings",
        };
        let nested_back_tip = if state.in_vault {
            "Back to Private (Esc)"
        } else {
            "Back to Notes (Esc)"
        };

        let store_brand = self.store.clone();
        let store_vault = self.store.clone();
        let store_sync = self.store.clone();
        let store_mcp = self.store.clone();
        let store_settings = self.store.clone();
        let update_available = store_settings.read(cx).update_available();

        let idle_btn_bg = if vault_unlocked {
            theme.surface.opacity(0.68)
        } else {
            theme.panel
        };

        let in_nested_view = matches!(
            nav,
            NavDestination::Sync | NavDestination::Mcp | NavDestination::Settings
        );
        let left_slot: AnyElement = if in_nested_view {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(icon_btn_tip(
                    "compact-nested-back",
                    "left",
                    nested_back_tip,
                    32.0,
                    16.0,
                    theme.ink,
                    Some(idle_btn_bg),
                    theme.soft,
                    move |_, _, cx| {
                        store_brand.update(cx, |s, cx| {
                            s.compact_editing = false;
                            s.set_nav(NavDestination::Notes, cx);
                        });
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(19.0))
                        .line_height(px(23.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.ink)
                        .child(title),
                )
                .into_any_element()
        } else {
            div()
                .id("compact-brand-slot")
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(7.0))
                .when(!vault_unlocked, |el| el.child(orbit_mark(24.0, theme)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(FONT_BRAND)
                        .text_size(px(if vault_unlocked { 19.0 } else { 23.0 }))
                        .line_height(px(if vault_unlocked { 23.0 } else { 27.0 }))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.ink)
                        .child(title),
                )
                .into_any_element()
        };

        let show_vault_pill = !in_nested_view || vault_unlocked;

        div()
            .w_full()
            .h(px(60.0))
            .pl(px(14.0))
            .pr(px(10.0))
            .when(vault_unlocked, |el| el.bg(theme.vault_strip))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
            .child(left_slot)
            .when(show_vault_pill, |el| {
                // Pure 1-click Private Notes unlock/lock pill: closed padlock when locked,
                // expands into `[ 🔓 4:59 ]` while unlocked.
                let lock_w = 34.0 + 44.0 * lock_t;
                let lock_bg = if vault_unlocked {
                    theme.vault_accent
                } else {
                    idle_btn_bg
                };
                let lock_ink = if vault_unlocked {
                    theme.vault_on_accent
                } else {
                    theme.ink
                };
                let lock_hover = if vault_unlocked {
                    theme.vault_accent_hover
                } else {
                    theme.soft
                };
                let tip = state.dialog.is_none().then_some(if state.in_vault {
                    "Lock private notes (Ctrl+L)"
                } else if vault_unlocked {
                    "Open private notes"
                } else {
                    "Unlock private notes"
                });
                let lock_icon = if vault_unlocked { "unlock" } else { "lock" };
                el.child(
                    div()
                        .id("compact-nav-vault")
                        .w(px(lock_w))
                        .h(px(34.0))
                        .rounded_full()
                        .bg(lock_bg)
                        .text_color(lock_ink)
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0 * lock_t))
                        .flex_none()
                        .cursor_pointer()
                        .hover(move |s| s.bg(lock_hover))
                        .active(|s| s.rounded(px(10.0)))
                        .when_some(tip, super::tooltip::OrbitTooltipExt::orbit_tooltip)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(move |_, _, cx| {
                            store_vault.update(cx, AppStore::toggle_vault_lock);
                        })
                        .child(orbit_icon(lock_icon, 15.0, lock_ink))
                        .when(lock_t > 0.05, |el| {
                            el.child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(lock_ink)
                                    .opacity(((lock_t - 0.25) / 0.75).clamp(0.0, 1.0))
                                    .whitespace_nowrap()
                                    .child(timer_text),
                            )
                        }),
                )
            })
            .when(!in_nested_view, |el| {
                el.child(super::icon_btn_dyn_tip(
                    "compact-nav-sync",
                    "sync",
                    Some(sync_tooltip),
                    34.0,
                    16.0,
                    if sync_error {
                        theme.danger
                    } else if sync_busy {
                        theme.accent
                    } else {
                        theme.ink
                    },
                    Some(if sync_error {
                        theme.danger_bg
                    } else {
                        idle_btn_bg
                    }),
                    theme.soft,
                    move |_, _, cx| {
                        store_sync.update(cx, |s, cx| {
                            s.compact_editing = false;
                            s.set_nav(NavDestination::Sync, cx);
                        });
                    },
                ))
                .child(super::icon_btn_dyn_tip(
                    "compact-nav-mcp",
                    "mcp",
                    Some(mcp_tooltip),
                    34.0,
                    16.0,
                    theme.ink,
                    Some(idle_btn_bg),
                    theme.soft,
                    move |_, _, cx| {
                        store_mcp.update(cx, |s, cx| {
                            s.compact_editing = false;
                            s.set_nav(NavDestination::Mcp, cx);
                        });
                    },
                ))
                .child(icon_btn_tip(
                    "compact-nav-settings",
                    "settings",
                    if update_available {
                        "Settings · Update available"
                    } else {
                        "Settings"
                    },
                    34.0,
                    16.0,
                    if update_available {
                        theme.good
                    } else {
                        theme.ink
                    },
                    Some(idle_btn_bg),
                    theme.soft,
                    move |_, _, cx| {
                        store_settings.update(cx, |s, cx| {
                            s.compact_editing = false;
                            s.set_nav(NavDestination::Settings, cx);
                        });
                    },
                ))
            })
            .child(icon_btn_tip(
                "compact-expand-window",
                "expand",
                "Switch to expanded window (Ctrl+E)",
                34.0,
                16.0,
                theme.ink,
                Some(idle_btn_bg),
                theme.soft,
                |_, window, cx| {
                    if cx.has_global::<WindowController>() {
                        WindowController::switch_to_expanded(window, cx);
                    }
                },
            ))
            .child(icon_btn_tip(
                "compact-close-btn",
                "close",
                "Hide popover (Esc)",
                34.0,
                16.0,
                theme.muted,
                Some(idle_btn_bg),
                theme.soft,
                |_, window, cx| {
                    WindowController::close_current(window, cx);
                },
            ))
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)]
    fn render_home(&self, theme: &OrbitTheme, window: &Window, cx: &Context<Self>) -> AnyElement {
        let state = self.store.read(cx);
        let tab = state.tab;
        let multi_mode = state.multi_mode;
        let query_non_empty = !state.search_query.is_empty();
        let active_tag = state.tag_filter.clone();
        let notes = state.notes.clone();
        let bulk_selected = state.bulk_selected.clone();
        let search_focused = self
            .search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);

        let store_clear_q = self.store.clone();
        let store_tags = self.store.clone();
        let store_multi = self.store.clone();

        // Fixed 42px action/search slot: swaps cleanly in-place with bulk actions (ZERO layout shift!)
        let search_or_bulk: AnyElement = if multi_mode {
            render_bulk_bar(&self.store, theme, true, cx)
        } else {
            ExpressiveSearchBar {
                id: gpui::ElementId::from("compact-search"),
                debug_selector: Some("compact-search-pill"),
                input: self.search_input.clone(),
                store: self.store.clone(),
                height: 42.0,
                pad_x: 14.0,
                icon_size: 17.0,
                focused: search_focused,
                has_query: query_non_empty,
                shortcut_hint: None,
                clear_id: "compact-clear-search",
                on_clear: Rc::new(move |_, _, cx| {
                    store_clear_q.update(cx, |s, cx| s.set_search_query(String::new(), cx));
                }),
                colors: SearchBarColors {
                    idle_bg: theme.soft,
                    hover_bg: mix_hsla(theme.soft, theme.select, 0.34),
                    focus_bg: theme.surface,
                    query_bg: mix_hsla(theme.soft, theme.select, 0.48),
                    idle_border: theme.line.opacity(0.0),
                    hover_border: theme.line,
                    focus_border: theme.accent,
                    query_border: mix_hsla(theme.line, theme.accent, 0.55),
                    muted_fg: theme.muted,
                    accent_fg: theme.accent,
                    hint_bg: theme.panel,
                    clear_hover_bg: theme.hover,
                },
                width_range: None,
            }
            .into_any_element()
        };

        // Collection navigation and list actions.
        let tag_label = active_tag
            .as_ref()
            .map_or_else(|| "Tags".to_owned(), |t| format!("#{t}"));
        let menu_open = state.dialog == Some(ActiveDialog::TagFilterMenu);
        let selected = active_tag.is_some();
        let (bg, fg) = if selected {
            (theme.accent, theme.on_accent)
        } else if menu_open {
            (theme.select, theme.accent)
        } else {
            (theme.soft, theme.muted)
        };
        let hover = if selected {
            theme.accent_hover
        } else {
            theme.select
        };
        let filters_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(archive_button(&self.store, tab, state.in_vault, theme))
            .child(
                self.modal_inputs.menus.filter.wrap(
                    div()
                        .id("compact-filter-tags")
                        .h(px(36.0))
                        .max_w(px(136.0))
                        .px(px(12.0))
                        .rounded(px(if selected || menu_open { 10.0 } else { 18.0 }))
                        .bg(bg)
                        .text_color(fg)
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, _, cx| {
                            store_tags
                                .update(cx, |s, cx| s.open_dialog(ActiveDialog::TagFilterMenu, cx));
                        })
                        .child(orbit_icon("tag", 15.0, fg))
                        .child(div().min_w_0().truncate().child(tag_label))
                        .child(menu_chevron("tag-arrow", menu_open, fg)),
                ),
            )
            .child(div().flex_1())
            .child(ExpressiveIconToggle {
                id: "compact-multi-toggle".into(),
                icon_name: "select",
                tooltip: Some(SharedString::from("Select multiple notes")),
                tooltip_side: TooltipSide::Bottom,
                btn_size: 34.0,
                icon_size: 16.0,
                active_radius: 11.0,
                selected: multi_mode,
                idle_bg: None,
                hover_bg: theme.hover,
                active_bg: theme.select,
                active_hover_bg: mix_hsla(theme.select, theme.accent, 0.14),
                idle_fg: theme.muted,
                active_fg: theme.accent,
                badge: None,
                on_click: Rc::new(move |_, _, cx| {
                    store_multi.update(cx, AppStore::toggle_multi_mode);
                }),
            });

        // Grouped note cards (Pinned / Recent or Completed)
        let mut list_content = div()
            .debug_selector(|| "compact-feed".to_owned())
            .w_full()
            .flex()
            .flex_col()
            .gap(px(9.0))
            .pb(px(76.0));

        if !notes.is_empty() {
            let (pinned, others): (Vec<NoteSummary>, Vec<NoteSummary>) = if tab == NoteTab::Archive
            {
                (Vec::new(), notes.clone())
            } else {
                (
                    notes.iter().filter(|n| n.pinned).cloned().collect(),
                    notes.iter().filter(|n| !n.pinned).cloned().collect(),
                )
            };

            if !pinned.is_empty() {
                list_content = list_content.child(group_header("pin", "Pinned", theme));
                for (i, note) in pinned.into_iter().enumerate() {
                    let is_sel = bulk_selected.contains(&note.id);
                    list_content =
                        list_content.child(self.render_note_card(note, i, is_sel, theme));
                }
            }
            if !others.is_empty() {
                let (icon_name, label) = if tab == NoteTab::Archive {
                    ("archive", "Archived")
                } else {
                    ("clock", "Recent")
                };
                list_content = list_content.child(group_header(icon_name, label, theme));
                for (i, note) in others.into_iter().enumerate() {
                    let is_sel = bulk_selected.contains(&note.id);
                    list_content =
                        list_content.child(self.render_note_card(note, 10_000 + i, is_sel, theme));
                }
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .pt(px(12.0))
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .flex_none()
                    .child(search_or_bulk)
                    .child(filters_row),
            )
            .when(state.notes.is_empty(), |el| {
                el.child(empty_notes(&self.store, theme, cx, None))
            })
            .when(!state.notes.is_empty(), |el| {
                el.child(
                    div()
                        .id("compact-list-scroll")
                        .debug_selector(|| "compact-list-scroll".to_owned())
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scroll()
                        .px(px(14.0))
                        .child(list_content.with_animation(
                            (
                                "note-tab",
                                (usize::from(state.in_vault) << 1) | (tab as usize),
                            ),
                            entrance(190),
                            |el, t| el.relative().top(px(6.0 * (1.0 - t))).opacity(t),
                        ))
                        .map(|pane| SmoothScroll::retained(pane, &self.list_scroll, theme)),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)]
    fn render_note_card(
        &self,
        note: NoteSummary,
        card_key: usize,
        is_selected: bool,
        theme: &OrbitTheme,
    ) -> AnyElement {
        let archived_card = note.done;
        let tile_bg = if archived_card {
            mix_hsla(theme.tile(note.color_index), theme.panel, 0.64)
        } else {
            theme.tile(note.color_index)
        };
        let title_ink = if archived_card {
            theme.ink.opacity(0.84)
        } else {
            theme.ink
        };
        let meta_ink = if archived_card {
            theme.muted
        } else {
            theme.ink
        };
        let preview_ink = if archived_card {
            theme.ink.opacity(0.66)
        } else {
            theme.ink
        };
        let title_str = if note.title.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            note.title.clone()
        };
        let store_click = self.store.clone();
        let store_ctx = self.store.clone();
        let note_id = note.id;

        let mut tags_row = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0));

        for tag in note.tags.iter().take(4) {
            tags_row = tags_row.child(
                div()
                    .px(px(8.0))
                    .h(px(22.0))
                    .max_w(px(110.0))
                    .overflow_hidden()
                    .rounded_full()
                    .bg(theme.card_tag_bg())
                    .flex()
                    .items_center()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.ink)
                    .child(format!("#{tag}")),
            );
        }
        if note.task_total > 0 {
            tags_row = tags_row.child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.ink)
                    .child(orbit_icon("tasks", 13.0, theme.ink))
                    .child(format!("{}/{}", note.task_done, note.task_total)),
            );
        }

        let mut tasks_col = div().w_full().flex().flex_col().gap(px(3.0));
        for item in &note.task_previews {
            tasks_col = tasks_col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded_full()
                            .border_1()
                            .border_color(if item.checked {
                                theme.accent
                            } else {
                                theme.ink
                            })
                            .when(item.checked, |el| el.bg(theme.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .when(item.checked, |el| {
                                el.child(orbit_icon("check", 9.0, theme.on_accent))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_h(px(18.0))
                            .overflow_hidden()
                            .text_size(px(12.5))
                            .line_height(px(17.5))
                            .text_color(if item.checked { theme.muted } else { theme.ink })
                            .when(item.checked, Styled::line_through)
                            .child(item.label.clone()),
                    ),
            );
        }

        div()
            .id(("compact-note-card", card_key))
            .w_full()
            .px(px(14.0))
            .py(px(12.0))
            .bg(tile_bg)
            .border_1()
            .border_color(if is_selected {
                theme.accent
            } else if archived_card {
                theme.line
            } else {
                tile_bg
            })
            .flex()
            .flex_col()
            .gap(px(6.0))
            .cursor_pointer()
            .on_click(move |ev, _, cx| {
                let mods = ev.modifiers();
                let ctrl = mods.control || mods.platform;
                let shift = mods.shift;
                store_click.update(cx, |s, cx| {
                    s.handle_note_card_click(note_id, ctrl, shift, true, cx);
                });
            })
            .on_mouse_down(MouseButton::Right, move |ev, _, cx| {
                cx.stop_propagation();
                let pos = (px_to_i16(ev.position.x), px_to_i16(ev.position.y));
                store_ctx.update(cx, |s, cx| {
                    s.open_dialog(ActiveDialog::CardContextMenu { note_id, pos }, cx);
                });
            })
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(16.5))
                            .line_height(px(21.0))
                            .max_h(px(42.0))
                            .overflow_hidden()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(title_ink)
                            .child(title_str),
                    )
                    .child(
                        div()
                            .pt(px(3.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.5))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(meta_ink)
                            .flex_none()
                            .when(note.has_conflict, |el| {
                                el.child(
                                    div()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded_full()
                                        .bg(theme.warn)
                                        .flex_none(),
                                )
                            })
                            .when(note.agent_written, |el| {
                                el.child(orbit_icon("mcp", 13.0, meta_ink))
                            })
                            .when(note.kind.is_private(), |el| {
                                el.child(orbit_icon("lock", 11.5, meta_ink))
                            })
                            .child(format_relative_time(note.updated_at)),
                    ),
            )
            .when(!note.preview.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .text_size(px(12.5))
                        .line_height(px(17.5))
                        .max_h(px(35.0))
                        .overflow_hidden()
                        .text_color(preview_ink)
                        .child(note.preview),
                )
            })
            .when(!note.task_previews.is_empty(), |el| el.child(tasks_col))
            .when(!note.tags.is_empty() || note.task_total > 0, |el| {
                el.child(tags_row)
            })
            .map(NoteCard)
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)]
    fn render_compact_editor(
        &self,
        note: &Note,
        theme: &OrbitTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        type FormatToolSpec = (
            FormatAction,
            Option<&'static str>,
            Option<&'static str>,
            &'static str,
        );
        let select_bg = theme.select;
        let accent = theme.accent;
        let (mode, save_error, vault_unlocked) = {
            let s = self.store.read(cx);
            (s.editor_mode, s.save_error.clone(), s.vault_unlocked)
        };
        let show_vault_strip = vault_unlocked || note.is_private();
        let note_id = note.id();
        let tags = note.frontmatter.tags.clone();
        let title_focused = self
            .title_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);

        let store_back = self.store.clone();
        let store_more = self.store.clone();
        let store_add_tag = self.store.clone();

        let (has_conflict, is_dark, smooth_typing, inline_conflict) = {
            let s = self.store.read(cx);
            (
                s.note_has_conflict(note_id),
                s.is_dark(),
                s.settings.smooth_typing,
                s.inline_conflict.clone(),
            )
        };
        let display_title = if note.frontmatter.title.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            note.frontmatter.title.clone()
        };

        let top_btn_bg = if show_vault_strip {
            theme.surface.opacity(0.68)
        } else {
            theme.panel
        };

        let editor_top_bar = div()
            .relative()
            .w_full()
            .h(px(56.0))
            .px(px(12.0))
            .when(show_vault_strip, |el| el.bg(theme.vault_strip))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
            // Dead-center Edit | Preview pill regardless of asymmetric side buttons (matches Android)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(render_mode_toggle(
                        &self.store,
                        mode,
                        theme,
                        true,
                        show_vault_strip,
                    )),
            )
            .child(icon_btn_tip(
                "compact-ed-back",
                "left",
                "Back to notes (Esc)",
                32.0,
                16.0,
                theme.ink,
                Some(top_btn_bg),
                theme.soft,
                move |_, _, cx| {
                    store_back.update(cx, AppStore::leave_compact_editor);
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        self.modal_inputs.menus.more.wrap(
                            div()
                                .relative()
                                .child(icon_btn_tip(
                                    "compact-ed-more",
                                    "more",
                                    self.store
                                        .read(cx)
                                        .dialog
                                        .is_none()
                                        .then_some("Note actions"),
                                    32.0,
                                    16.0,
                                    theme.ink,
                                    Some(top_btn_bg),
                                    theme.soft,
                                    move |_, _, cx| {
                                        store_more.update(cx, |s, cx| {
                                            s.open_dialog(ActiveDialog::NoteMoreMenu(note_id), cx);
                                        });
                                    },
                                ))
                                .when(has_conflict, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .top(px(4.0))
                                            .right(px(4.0))
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .rounded_full()
                                            .bg(theme.warn),
                                    )
                                }),
                        ),
                    )
                    .child(icon_btn_tip(
                        "compact-ed-expand",
                        "expand",
                        "Switch to expanded window (Ctrl+E)",
                        32.0,
                        15.0,
                        theme.ink,
                        Some(top_btn_bg),
                        theme.soft,
                        |_, window, cx| {
                            if cx.has_global::<WindowController>() {
                                WindowController::switch_to_expanded(window, cx);
                            }
                        },
                    ))
                    .child(icon_btn_tip(
                        "compact-ed-close",
                        "close",
                        "Hide popover",
                        32.0,
                        15.0,
                        theme.muted,
                        Some(top_btn_bg),
                        theme.soft,
                        |_, window, cx| {
                            WindowController::close_current(window, cx);
                        },
                    )),
            );

        // Redesigned expressive Tags row
        let mut tags_row = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        for (idx, tag) in tags.into_iter().enumerate() {
            let store_rm = self.store.clone();
            let tag_clone = tag.clone();
            tags_row = tags_row.child(render_editor_tag_chip(
                "compact-tag",
                idx,
                &tag,
                theme,
                None,
                Rc::new(move |cx| {
                    let t = tag_clone.clone();
                    store_rm.update(cx, |s, cx| s.remove_tag_from_active(&t, cx));
                }),
            ));
        }
        tags_row = tags_row.child(
            self.modal_inputs.menus.tag.wrap(
                div()
                    .id("compact-add-tag")
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(select_bg).border_color(accent).text_color(accent))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        store_add_tag.update(cx, |s, cx| {
                            s.open_dialog(ActiveDialog::AddTag, cx);
                        });
                    })
                    .child(orbit_icon("plus", 12.0, theme.muted))
                    .child("Tag"),
            ),
        );

        let edit_title_header = (mode == EditorViewMode::Edit).then(|| {
            div()
                .w_full()
                .px(px(18.0))
                .pt(px(10.0))
                .pb(px(10.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .flex_none()
                .when_some(save_error.clone(), |el, err| {
                    el.child(
                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(theme.danger_bg)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.danger)
                            .child(err),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .pb(px(4.0))
                        .border_b_1()
                        .border_color(if title_focused {
                            theme.accent
                        } else {
                            gpui::transparent_black()
                        })
                        .child(gpui::Styled::h(
                            bind_input_context_menu(
                                Input::new(&self.title_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false)
                                    .px_0()
                                    .py_0()
                                    .line_height(px(34.0))
                                    .font_family(FONT_DISPLAY)
                                    .text_size(px(26.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.ink),
                                &self.title_input,
                                &self.store,
                            ),
                            px(42.0),
                        )),
                )
                .child(tags_row)
        });

        // Scrollable note body (Preview & Resolve Conflict keep wrapping title + tags inside scroll viewport!)
        let body_area: AnyElement = if mode == EditorViewMode::Edit {
            let paste_editor = self.body_editor.clone();
            let paste_store = self.store.clone();
            let drop_editor = self.body_editor.clone();
            let drop_store = self.store.clone();
            autoscroll::enable(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pl(px(14.0))
                    .pr(px(14.0))
                    .pt(px(2.0))
                    .pb(px(68.0))
                    .on_drop::<ExternalPaths>(move |paths, window, cx| {
                        handle_dropped_paths(paths, &drop_editor, &drop_store, window, cx);
                    })
                    .child(bind_editor_context_menu(
                        Editor::new(&self.body_editor)
                            .with_size(gpui_component::Size::XSmall)
                            .gutter_style(GutterStyle::default().with_gap(px(0.0)))
                            .appearance(false)
                            .bordered(false)
                            .h(relative(1.0))
                            .w_full()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(14.5))
                            .line_height(px(14.5 * 1.6))
                            .text_color(theme.ink)
                            .on_paste(move |item, window, cx| {
                                handle_editor_paste(item, &paste_editor, &paste_store, window, cx)
                            }),
                        &self.body_editor,
                        &self.store,
                    ))
                    .child(TypingMotion {
                        editor: self.body_editor.clone(),
                        note_id: note.id(),
                        color: theme.accent,
                        enabled: smooth_typing,
                    })
                    .child(EditorWheel(
                        self.body_editor.clone(),
                        self.editor_scroll.clone(),
                    )),
                &self.editor_scroll,
            )
            .into_any_element()
        } else {
            let mut preview_tags_row = div()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0));
            for (idx, tag) in note.frontmatter.tags.iter().enumerate() {
                let store_rm = self.store.clone();
                let tag_clone = tag.clone();
                preview_tags_row = preview_tags_row.child(render_editor_tag_chip(
                    "compact-preview-tag",
                    idx,
                    tag,
                    theme,
                    None,
                    Rc::new(move |cx| {
                        let t = tag_clone.clone();
                        store_rm.update(cx, |s, cx| s.remove_tag_from_active(&t, cx));
                    }),
                ));
            }
            if mode == EditorViewMode::Preview {
                let store_add_preview_tag = self.store.clone();
                preview_tags_row = preview_tags_row.child(
                    self.modal_inputs.menus.tag.wrap(
                        div()
                            .id("compact-preview-add-tag")
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded_full()
                            .bg(theme.panel)
                            .border_1()
                            .border_color(theme.line)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(select_bg).border_color(accent).text_color(accent))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                store_add_preview_tag.update(cx, |s, cx| {
                                    s.open_dialog(ActiveDialog::AddTag, cx);
                                });
                            })
                            .child(orbit_icon("plus", 12.0, theme.muted))
                            .child("Tag"),
                    ),
                );
            }

            let reading_content = if mode == EditorViewMode::ResolveConflict
                && let Some(ref conflict_state) = inline_conflict
            {
                render_inline_conflict_preview(
                    note_id,
                    conflict_state,
                    theme,
                    is_dark,
                    true,
                    &self.store,
                    cx,
                )
            } else {
                render_markdown_preview(note_id, &note.body, theme, true, &self.store, cx)
            };

            let store_preview_ctx = self.store.clone();
            div()
                .id("compact-preview-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .px(px(18.0))
                .pt(px(10.0))
                .pb(px(if mode == EditorViewMode::ResolveConflict {
                    76.0
                } else {
                    24.0
                }))
                .when(mode == EditorViewMode::Preview, |el| {
                    el.on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                        cx.stop_propagation();
                        let pos = (px_to_i16(ev.position.x), px_to_i16(ev.position.y));
                        let selected = preview_selected_text(window, cx);
                        store_preview_ctx.update(cx, |s, cx| {
                            s.open_preview_context_menu(pos, selected, None, cx);
                        });
                    })
                })
                .when_some(save_error, |el, err| {
                    el.child(
                        div()
                            .w_full()
                            .mb(px(8.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(theme.danger_bg)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.danger)
                            .child(err),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .mb(px(10.0))
                        .font_family(FONT_DISPLAY)
                        .text_size(px(26.0))
                        .line_height(px(34.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.ink)
                        .cursor(CursorStyle::IBeam)
                        .child(render_selectable_preview_title(
                            note_id,
                            display_title,
                            theme,
                        )),
                )
                .when(
                    mode == EditorViewMode::Preview || !note.frontmatter.tags.is_empty(),
                    |el| el.child(div().w_full().mb(px(12.0)).child(preview_tags_row)),
                )
                .child(reading_content)
                .map(|pane| SmoothScroll::new(pane, theme))
                .into_any_element()
        };

        // Bottom floating toolbar when editing, or Save/Cancel bar in Resolve Conflict mode.
        let floating_bar: Option<AnyElement> = if mode == EditorViewMode::ResolveConflict {
            Some(render_resolve_conflict_bar(&self.store, theme, true))
        } else {
            (mode == EditorViewMode::Edit).then(|| {
                let active_fmt = active_formats_for_editor(&self.body_editor, cx);
                let text_open = self.fmt_text_open;
                let hover_bg = theme.hover;
                let ink = theme.ink;
                let select_hi = theme.select;
                let accent_hi = theme.accent;

                let tools: &[FormatToolSpec] = if text_open {
                    &[
                        (FormatAction::H1, None, Some("H1"), "Heading 1"),
                        (FormatAction::H2, None, Some("H2"), "Heading 2"),
                        (FormatAction::Bold, Some("bold"), None, "Bold (Ctrl+B)"),
                        (
                            FormatAction::Italic,
                            Some("italic"),
                            None,
                            "Italic (Ctrl+I)",
                        ),
                        (FormatAction::Strike, Some("strike"), None, "Strikethrough"),
                    ]
                } else {
                    &[
                        (FormatAction::Bullet, Some("list"), None, "Bullet list"),
                        (
                            FormatAction::NumberedList,
                            Some("list-ordered"),
                            None,
                            "Numbered list",
                        ),
                        (FormatAction::Checklist, Some("tasks"), None, "Checklist"),
                        (FormatAction::CodeBlock, Some("code"), None, "Code block"),
                        (FormatAction::Quote, Some("quote"), None, "Quote"),
                    ]
                };

                let t_active = text_open || active_fmt.any_text_style();
                let t_btn = div()
                    .id("c-fmt-text-toggle")
                    .w(px(34.0))
                    .h(px(34.0))
                    .rounded_full()
                    .when(t_active, |el| el.bg(select_hi))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .font_family(FONT_DISPLAY)
                    .text_size(px(14.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(if t_active { accent_hi } else { ink })
                    .hover(move |s| s.bg(if t_active { select_hi } else { hover_bg }))
                    .active(|s| s.rounded(px(10.0)))
                    .orbit_tooltip_side(
                        TooltipSide::Top,
                        if text_open {
                            "Back to list & block tools"
                        } else {
                            "Text formatting"
                        },
                    )
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fmt_text_open = !this.fmt_text_open;
                        cx.notify();
                    }))
                    .child(if text_open {
                        orbit_icon("close", 15.0, accent_hi)
                    } else {
                        div().child("T").into_any_element()
                    });

                let mut tools_row = div()
                    .id(("c-fmt-page", usize::from(text_open)))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0));

                for (idx, (action, icon_name, text_label, tip)) in tools.iter().copied().enumerate()
                {
                    let is_on = active_fmt.is_active(action);
                    let ed = self.body_editor.clone();
                    let st = self.store.clone();
                    let fg = if is_on { accent_hi } else { ink };
                    tools_row = tools_row.child(
                        div()
                            .id(("c-fmt-btn", idx + if text_open { 100 } else { 0 }))
                            .w(px(34.0))
                            .h(px(34.0))
                            .rounded_full()
                            .when(is_on, |el| el.bg(select_hi))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .hover(move |s| s.bg(if is_on { select_hi } else { hover_bg }))
                            .active(|s| s.rounded(px(9.0)))
                            .orbit_tooltip_side(TooltipSide::Top, tip)
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(move |_, window, cx| {
                                apply_format_action(action, &ed, &st, window, cx);
                            })
                            .when_some(icon_name, |el, ic| el.child(orbit_icon(ic, 16.0, fg)))
                            .when_some(text_label, ParentElement::child),
                    );
                }

                if !text_open {
                    let ed_img = self.body_editor.clone();
                    let st_img = self.store.clone();
                    tools_row = tools_row.child(
                        div()
                            .id("c-fmt-btn-image")
                            .w(px(34.0))
                            .h(px(34.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .active(|s| s.rounded(px(9.0)))
                            .orbit_tooltip_side(TooltipSide::Top, "Attach image")
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(move |_, window, cx| {
                                pick_and_attach_images(ed_img.clone(), st_img.clone(), window, cx);
                            })
                            .child(orbit_icon("image", 16.0, ink)),
                    );
                }

                let pill = div()
                    .p(px(5.0))
                    .rounded_full()
                    .bg(theme.soft)
                    .border_1()
                    .border_color(theme.frame)
                    .shadow_md()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(t_btn)
                    .child(div().w(px(1.0)).h(px(18.0)).mx(px(2.0)).bg(theme.line))
                    .child(tools_row.with_animation(
                        ("c-fmt-anim", usize::from(text_open)),
                        entrance(165),
                        |el, t| el.opacity(t).relative().left(px(5.0 * (1.0 - t))),
                    ));

                div()
                    .absolute()
                    .bottom(px(12.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(pill)
                    .into_any_element()
            })
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .flex()
            .flex_col()
            .child(editor_top_bar)
            .when_some(edit_title_header, ParentElement::child)
            .child(reveal(("editor-mode", mode as usize), body_area))
            .when_some(floating_bar, ParentElement::child)
            .into_any_element()
    }

    fn new_note_controls(
        &mut self,
        in_note_editor: bool,
        theme: &OrbitTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let state = self.store.read(cx);
        let empty = state.empty_collection();
        let menu_open = state.dialog == Some(ActiveDialog::NewNoteMenu);
        let show_fab = !in_note_editor
            && !state.multi_mode
            && state.nav == NavDestination::Notes
            && state.tab == NoteTab::Active
            && (empty || !state.notes.is_empty());
        let mut create = None;
        let fab = if show_fab {
            let time = self.fab.advance(menu_open, 280, window, cx);
            let mut spec =
                build_new_note_morph_spec(&self.store, theme, menu_open, time, state.in_vault);
            if empty {
                spec.direction = MorphDirection::Down;
                let anchor = &self.modal_inputs.menus.new_note;
                let layer = render_anchored_morph_overlay(&spec, anchor, true, 22.0, theme);
                create = Some(render_anchored_morph_rest(&spec, anchor, layer.is_some()));
                layer
            } else {
                Some(
                    render_floating_morph_button(&spec, 164.0, 13.0, 14.0, 22.0, theme)
                        .into_any_element(),
                )
            }
        } else {
            self.fab = Transition::default();
            None
        };

        (create, fab)
    }
}

impl Render for CompactView {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_inputs_from_store(window, cx);

        let (theme, nav, compact_editing, active_note, active_dialog, editor_mode, smooth_typing) = {
            let s = self.store.read(cx);
            (
                s.theme(),
                s.nav,
                s.compact_editing,
                s.active_note.clone(),
                s.dialog.clone(),
                s.editor_mode,
                s.settings.smooth_typing,
            )
        };
        let in_note_editor =
            compact_editing && active_note.is_some() && nav == NavDestination::Notes;
        sync_smooth_caret_theme(
            smooth_typing && in_note_editor,
            &self.body_editor,
            editor_mode,
            active_dialog.is_some(),
            &theme,
            window,
            cx,
        );
        self.modal_inputs
            .advance_peer_sync(active_dialog.as_ref(), window, cx);

        let empty = self.store.read(cx).empty_collection();
        let (create, fab) = self.new_note_controls(in_note_editor, &theme, window, cx);

        let content: AnyElement = match nav {
            NavDestination::Notes => {
                if in_note_editor && let Some(ref note) = active_note {
                    self.render_compact_editor(note, &theme, window, cx)
                } else if empty {
                    let state = self.store.read(cx);
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(empty_notes(&self.store, &theme, cx, create))
                        .when(state.tab == NoteTab::Active, |row| {
                            row.child(
                                div()
                                    .mb(px(18.0))
                                    .child(archive_button(
                                        &self.store,
                                        state.tab,
                                        state.in_vault,
                                        &theme,
                                    ))
                                    .with_animation(
                                        ("compact-empty-archive", usize::from(state.in_vault)),
                                        entrance(230),
                                        |el, t| el.relative().top(px(12.0 * (1.0 - t))).opacity(t),
                                    ),
                            )
                        })
                        .into_any_element()
                } else {
                    self.render_home(&theme, window, cx)
                }
            }
            NavDestination::Sync => {
                render_sync_panel(&self.store, &theme, true, &mut self.modal_inputs, cx)
            }
            NavDestination::Mcp => render_mcp_panel(&self.store, &theme, true, cx),
            NavDestination::Settings => {
                render_settings_panel(&self.store, &theme, true, &self.modal_inputs, window, cx)
            }
        };

        let scroll_ctx = self.scroll_context(cx);
        if self
            .middle_scroll
            .as_ref()
            .is_some_and(|s| !s.valid(&scroll_ctx))
        {
            self.middle_scroll = None;
        }

        let top_bar = (!in_note_editor).then(|| self.render_top_bar(&theme, window, cx));

        let tooltip_overlay = render_orbit_tooltip(&theme, active_dialog.is_some(), window, cx);

        div()
            .id("aeronote-compact-root")
            .track_focus(&self.focus_handle)
            .capture_any_mouse_down(|_, window, cx| {
                dismiss_window_tooltip(window, cx);
            })
            .capture_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .rounded(px(23.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.frame)
            .overflow_hidden()
            .relative()
            .font_family(FONT_DISPLAY)
            .text_color(theme.ink)
            .flex()
            .flex_col()
            .when_some(top_bar, ParentElement::child)
            .child(reveal(
                if in_note_editor {
                    "compact-editor"
                } else {
                    match nav {
                        NavDestination::Notes => "notes",
                        NavDestination::Settings => "settings",
                        NavDestination::Sync => "sync",
                        NavDestination::Mcp => "mcp",
                    }
                },
                content,
            ))
            .when_some(fab, ParentElement::child)
            .when_some(
                render_active_dialog(
                    &self.store,
                    &theme,
                    &mut self.modal_inputs,
                    true,
                    window,
                    cx,
                ),
                ParentElement::child,
            )
            .when_some(
                render_toast(&self.store, &theme, true, cx),
                ParentElement::child,
            )
            .when_some(self.middle_scroll.as_ref(), |el, scroll| {
                el.child(scroll.overlay(&theme, cx))
            })
            .when_some(tooltip_overlay, ParentElement::child)
    }
}

fn build_new_note_morph_spec(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    open: bool,
    time: f32,
    private: bool,
) -> MorphingSplitButtonSpec {
    let st_create = store.clone();
    let st_toggle = store.clone();
    let st_dismiss = store.clone();
    let st_check = store.clone();
    let st_alt = store.clone();

    MorphingSplitButtonSpec {
        primary_id: SharedString::from("compact-fab-new"),
        toggle_id: SharedString::from("compact-fab-menu"),
        primary_icon: "plus",
        primary_label: Some(SharedString::from("New note")),
        primary_tooltip: None,
        height: 44.0,
        expanded_width: 208.0,
        direction: MorphDirection::Up,
        open,
        time,
        bg: theme.accent,
        hover_bg: theme.accent_hover,
        fg: theme.on_accent,
        on_primary: Rc::new(move |_, cx| {
            st_create.update(cx, |s, cx| s.create_note(s.in_vault, false, cx));
        }),
        on_toggle: Rc::new(move |_, cx| {
            if open {
                st_toggle.update(cx, AppStore::close_dialog);
            } else {
                st_toggle.update(cx, |s, cx| s.open_dialog(ActiveDialog::NewNoteMenu, cx));
            }
        }),
        on_dismiss: Rc::new(move |_, cx| {
            st_dismiss.update(cx, AppStore::close_dialog);
        }),
        items: vec![
            MorphMenuItem {
                id: SharedString::from("menu-new-checklist"),
                icon: "tasks",
                label: SharedString::from("New checklist"),
                fg_override: None,
                hover_override: None,
                on_click: Rc::new(move |_, cx| {
                    st_check.update(cx, |s, cx| s.create_note(s.in_vault, true, cx));
                }),
            },
            MorphMenuItem {
                id: SharedString::from("menu-new-private"),
                icon: if private { "file" } else { "lock" },
                label: SharedString::from(if private {
                    "New regular note"
                } else {
                    "New private note"
                }),
                fg_override: None,
                hover_override: None,
                on_click: Rc::new(move |_, cx| {
                    st_alt.update(cx, |s, cx| s.create_note(!private, false, cx));
                }),
            },
        ],
    }
}

fn group_header(icon_name: &str, label: &str, theme: &OrbitTheme) -> AnyElement {
    let color = if icon_name == "pin" {
        theme.pin_accent
    } else {
        theme.accent
    };
    div()
        .w_full()
        .pt(px(6.0))
        .pb(px(2.0))
        .px(px(4.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(orbit_icon(icon_name, 13.0, color))
        .child(
            div()
                .font_family(FONT_DISPLAY)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(label.to_owned()),
        )
        .into_any_element()
}
