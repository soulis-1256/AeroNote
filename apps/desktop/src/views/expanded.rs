use std::rc::Rc;

use aeronote_domain::{Note, NoteSummary};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, Context, CursorStyle, ElementId, Entity,
    ExternalPaths, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::Sizable as _;
use gpui_component::input::{Editor, EditorState, GutterStyle, Input, InputEvent, InputState};

use crate::markdown::FormatAction;
use crate::store::{
    ActiveDialog, AppStore, EditorViewMode, NavDestination, NoteTab, SHELF_VISIBLE_TILES,
    format_relative_time,
};
use crate::theme::{FONT_BRAND, FONT_DISPLAY, FONT_MONO, OrbitTheme, mix_hsla};
use crate::views::autoscroll::{self, MiddleScroll, MiddleScrollHost, ScrollContext};
use crate::views::morph_button::{
    MorphDirection, MorphMenuItem, MorphingSplitButtonSpec, render_anchored_morph_overlay,
    render_anchored_morph_rest,
};
use crate::views::motion::{
    EditorScrollBridge, EditorWheel, ExpressiveIconToggle, ExpressiveSearchBar, NoteCard,
    OrbitHorizontalScrollbar, SearchBarColors, SmoothHorizontalScroll, SmoothScroll, Transition,
    TypingMotion, entrance, install_editor_scrollbar, reveal,
};
use crate::views::panels::{
    render_active_dialog, render_mcp_panel, render_settings_panel, render_sync_panel,
};
use crate::views::tooltip::{
    OrbitTooltipExt as _, TooltipSide, dismiss_window_tooltip, render_orbit_tooltip,
};
use crate::views::{
    ModalInputs, active_formats_for_editor, apply_format_action, bind_editor_context_menu,
    bind_input_context_menu, clear_preview_selection, create_markdown_editor, empty_notes,
    handle_dropped_paths, handle_editor_paste, has_preview_selection, icon_btn_tip,
    icon_btn_tip_side, install_editor_keystroke_interceptor, orbit_icon, orbit_mark,
    pick_and_attach_images, preview_selected_text, px_to_i16, render_bulk_bar,
    render_editor_tag_chip, render_expanded_collection_tabs, render_inline_conflict_preview,
    render_markdown_preview, render_mode_toggle, render_resize_handles,
    render_resolve_conflict_bar, render_selectable_preview_title, render_toast,
    sync_smooth_caret_theme, update_editor_theme,
};
use crate::windows::WindowController;

/// Expanded window view (`1080 × 700 px`, min `850 × 550 px`), sharing the exact same `Entity<AppStore>` as the Compact Tray Popover.
///
/// Enforces the **Expanded Body-Only Vertical Scrolling Invariant**:
/// the Orbit rail, horizontal Notes Shelf, Inspector column, Title header, and Formatting strip
/// remain strictly pinned; ONLY the Markdown document body scrolls vertically.
pub struct ExpandedView {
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
    synced_body_private: bool,
    synced_device_name: String,
    synced_focus_title_nonce: u64,
    synced_dialog_open_nonce: u64,
    synced_dialog_close_nonce: u64,
    new_note_morph: Transition,
    lock_expand: Transition,
    shelf_scroll: ScrollHandle,
    synced_shelf_key: (NoteTab, String, Option<String>, bool),
    _subscriptions: Vec<Subscription>,
}

impl std::fmt::Debug for ExpandedView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExpandedView")
            .field("synced_revision", &self.synced_revision)
            .finish_non_exhaustive()
    }
}

impl Focusable for ExpandedView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MiddleScrollHost for ExpandedView {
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

impl ExpandedView {
    /// Creates a new Expanded window view bound to the single shared `Entity<AppStore>`.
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
            install_editor_scrollbar(&body_editor, "expanded-editor-scrollbar", &store, cx);
        let modal_inputs = ModalInputs::new(&device_name, &store, window, cx);

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe_window_activation(window, |view, window, cx| {
            if !window.is_window_active() {
                view.stop_middle_scroll(cx);
            }
        }));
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
            false,
            cx,
        ));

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
            synced_search: initial_search.clone(),
            synced_search_placeholder: "Search notes…".to_owned(),
            synced_body_private: false,
            synced_device_name: device_name,
            synced_focus_title_nonce: focus_title_nonce,
            synced_dialog_open_nonce: dialog_open_nonce,
            synced_dialog_close_nonce: dialog_close_nonce,
            new_note_morph: Transition::default(),
            lock_expand: Transition::default(),
            shelf_scroll: ScrollHandle::new(),
            synced_shelf_key: (NoteTab::Active, initial_search, None, false),
            _subscriptions: subscriptions,
        }
    }

    #[cfg(test)]
    pub fn editor_for_test(&self) -> Entity<EditorState> {
        self.body_editor.clone()
    }

    #[cfg(test)]
    pub fn focus_body_for_test(&self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.body_editor.update(cx, |ed, cx| {
            let pos = offset.min(ed.value().len());
            ed.set_selected_range(pos..pos, cx);
            ed.focus(window, cx);
        });
    }

    #[allow(clippy::too_many_lines)]
    fn sync_inputs_from_store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (
            rev,
            note_id,
            dark,
            tab,
            search_q,
            tag_filter,
            selected_idx,
            device_name,
            title_body,
            focus_title_nonce,
            dialog_open_nonce,
            dialog_close_nonce,
            active_dialog,
            editor_mode,
        ) = {
            let s = self.store.read(cx);
            let idx = s
                .selected_note_id
                .and_then(|id| s.notes.iter().position(|n| n.id == id));
            (
                s.note_revision,
                s.selected_note_id,
                s.is_dark(),
                s.tab,
                s.search_query.clone(),
                s.tag_filter.clone(),
                idx,
                s.device_name.clone(),
                s.active_note
                    .as_ref()
                    .map(|n| (n.frontmatter.title.clone(), n.body.clone())),
                s.focus_title_nonce,
                s.dialog_open_nonce,
                s.dialog_close_nonce,
                s.dialog.clone(),
                s.editor_mode,
            )
        };

        let (in_vault, note_is_private) = {
            let s = self.store.read(cx);
            (
                s.in_vault,
                s.active_note
                    .as_ref()
                    .map_or(s.in_vault, aeronote_domain::Note::is_private),
            )
        };
        let next_placeholder = super::search_placeholder(tab, in_vault, tag_filter.as_deref());
        if next_placeholder != self.synced_search_placeholder {
            self.synced_search_placeholder.clone_from(&next_placeholder);
            self.search_input.update(cx, |st, cx| {
                st.set_placeholder(next_placeholder, window, cx);
            });
        }
        if note_is_private != self.synced_body_private {
            self.synced_body_private = note_is_private;
            self.body_editor.update(cx, |st, cx| {
                st.set_placeholder(super::body_placeholder(note_is_private), window, cx);
            });
        }

        let shelf_key = (tab, search_q.clone(), tag_filter, in_vault);
        if shelf_key != self.synced_shelf_key {
            self.synced_shelf_key = shelf_key;
            self.shelf_scroll = ScrollHandle::new();
        }

        if dark != self.synced_dark {
            self.synced_dark = dark;
            update_editor_theme(&self.body_editor, dark, cx);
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
                if let Some(idx) = selected_idx {
                    self.shelf_scroll.scroll_to_item(idx);
                }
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
            if active_dialog.is_none() && editor_mode == EditorViewMode::Edit {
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

        // 2. Other blocking modals suppress app-wide shortcuts (Esc closes them cleanly).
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
                        WindowController::switch_to_compact(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "k" | "f" => {
                    self.store.update(cx, |s, cx| {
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
            self.store.update(cx, |s, cx| {
                if s.dialog.is_some() {
                    s.close_dialog(cx);
                } else if s.multi_mode {
                    s.clear_bulk_selection(cx);
                } else if s.nav != NavDestination::Notes {
                    s.set_nav(NavDestination::Notes, cx);
                } else if search_focused {
                    if !s.search_query.is_empty() {
                        s.set_search_query(String::new(), cx);
                    }
                    blur_search = true;
                } else if !s.search_query.is_empty() || s.tag_filter.is_some() {
                    s.clear_filters(cx);
                } else if s.tab == NoteTab::Archive {
                    s.set_tab(NoteTab::Active, cx);
                } else if s.editor_mode == EditorViewMode::ResolveConflict {
                    s.cancel_resolve_conflict(cx);
                } else if s.editor_mode == EditorViewMode::Preview {
                    s.set_editor_mode(EditorViewMode::Edit, cx);
                }
            });
            if blur_search {
                self.focus_handle.focus(window, cx);
            }
            cx.stop_propagation();
        }
    }

    /// Fixed left vertical Orbit navigation rail (`74px` wide, NEVER scrolls) matching `.orbitRail`.
    #[allow(clippy::too_many_lines)]
    fn render_orbit_rail(
        &mut self,
        theme: &OrbitTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent_hover;
        let panel = theme.panel;
        let (nav, vault_unlocked, vault_remaining, mcp_running, is_dark, matugen) = {
            let s = self.store.read(cx);
            (
                s.nav,
                s.vault_unlocked,
                s.vault_remaining_secs,
                s.mcp_http_running,
                s.is_dark(),
                s.settings.matugen,
            )
        };
        let lock_t = gpui::ease_in_out(self.lock_expand.advance(vault_unlocked, 260, window, cx));
        let timer_text = vault_remaining.map_or_else(
            || "Lock".to_owned(),
            |s| format!("{}:{:02}", s / 60, s % 60),
        );

        let destinations = [
            (NavDestination::Notes, "grid"),
            (NavDestination::Sync, "sync"),
            (NavDestination::Mcp, "mcp"),
            (NavDestination::Settings, "settings"),
        ];

        let mut nav_col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(15.0))
            .mt(px(12.0));

        let rail_bg = if vault_unlocked {
            theme.vault_strip
        } else {
            theme.surface
        };
        let rail_hover = if vault_unlocked {
            theme.surface.opacity(0.55)
        } else {
            panel
        };

        let (no_dialog, sync_running, sync_state, peers) = {
            let s = self.store.read(cx);
            (
                s.dialog.is_none(),
                s.sync_running,
                s.sync_state.clone(),
                s.peers.clone(),
            )
        };
        for (idx, (dest, icon_name)) in destinations.into_iter().enumerate() {
            let active = nav == dest;
            let store_nav = self.store.clone();
            let tip_label: SharedString = match dest {
                NavDestination::Notes => SharedString::from("Notes"),
                NavDestination::Sync => super::sync_nav_tooltip(sync_running, &sync_state, &peers),
                NavDestination::Mcp => SharedString::from(if mcp_running {
                    "AI Assistant (MCP) · Running"
                } else {
                    "AI Assistant (MCP)"
                }),
                NavDestination::Settings if self.store.read(cx).update_available() => {
                    SharedString::from("Settings · Update available")
                }
                NavDestination::Settings => SharedString::from("Settings"),
            };
            let badge_color = match dest {
                NavDestination::Sync => match sync_state {
                    aeronote_domain::SyncState::Error { .. } => Some(if active {
                        theme.on_accent
                    } else {
                        theme.danger
                    }),
                    aeronote_domain::SyncState::Syncing { .. } => Some(if active {
                        theme.on_accent
                    } else {
                        theme.accent
                    }),
                    _ => None,
                },
                NavDestination::Settings if self.store.read(cx).update_available() => {
                    Some(if active { theme.on_accent } else { theme.good })
                }
                NavDestination::Mcp if mcp_running => {
                    Some(if active { theme.on_accent } else { theme.good })
                }
                _ => None,
            };
            let badge_ring = if active { theme.accent } else { rail_bg };

            nav_col = nav_col.child(ExpressiveIconToggle {
                id: ("rail-nav", idx).into(),
                icon_name,
                tooltip: no_dialog.then_some(tip_label),
                tooltip_side: TooltipSide::Right,
                btn_size: 45.0,
                icon_size: 20.0,
                active_radius: 14.0,
                selected: active,
                idle_bg: None,
                hover_bg: rail_hover,
                active_bg: theme.accent,
                active_hover_bg: accent,
                idle_fg: theme.ink,
                active_fg: theme.on_accent,
                badge: badge_color.map(|c| (c, badge_ring)),
                on_click: Rc::new(move |_, _, cx| {
                    store_nav.update(cx, |s, cx| s.set_nav(dest, cx));
                }),
            });
        }

        // Pure 1-click Private Notes unlock / lock control in the bottom utility cluster.
        // State-based padlock: closed (`lock`) while locked, open (`unlock`) + countdown while unlocked.
        let store_vault = self.store.clone();
        let lock_h = 45.0 + 21.0 * lock_t;
        let lock_w = 45.0 + 5.0 * lock_t;
        let lock_radius = px(22.5 - 8.5 * lock_t);
        let lock_bg = vault_unlocked.then_some(theme.vault_accent);
        let lock_ink = if vault_unlocked {
            theme.vault_on_accent
        } else {
            theme.ink
        };
        let lock_hover = if vault_unlocked {
            theme.vault_accent_hover
        } else {
            rail_hover
        };
        let in_vault = self.store.read(cx).in_vault;
        let lock_tip = if in_vault {
            "Lock private notes (Ctrl+L)"
        } else if vault_unlocked {
            "Open private notes"
        } else {
            "Unlock private notes"
        };
        let lock_icon = if vault_unlocked { "unlock" } else { "lock" };
        let vault_btn = div()
            .id("rail-vault-toggle")
            .w(px(lock_w))
            .h(px(lock_h))
            .rounded(lock_radius)
            .overflow_hidden()
            .when_some(lock_bg, Styled::bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(3.0 * lock_t))
            .cursor_pointer()
            .hover(move |s| s.bg(lock_hover).rounded(px(15.0)))
            .active(|s| s.rounded(px(11.0)))
            .when(no_dialog, |el| {
                el.orbit_tooltip_side(TooltipSide::Right, lock_tip)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                store_vault.update(cx, AppStore::toggle_vault_lock);
            })
            .child(orbit_icon(lock_icon, 19.0, lock_ink))
            .when(lock_t > 0.05, |el| {
                el.child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .line_height(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(lock_ink)
                        .opacity(((lock_t - 0.25) / 0.75).clamp(0.0, 1.0))
                        .whitespace_nowrap()
                        .child(timer_text),
                )
            });

        let store_theme = self.store.clone();
        let theme_rail_btn: AnyElement = if matugen {
            div()
                .id("rail-toggle-theme")
                .w(px(45.0))
                .h(px(45.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.38)
                .cursor_default()
                .orbit_tooltip_side(
                    TooltipSide::Right,
                    "Managed by Dux Matugen - turn it off in Settings to switch manually",
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(orbit_icon(
                    if is_dark { "sun" } else { "moon" },
                    19.0,
                    theme.ink,
                ))
                .into_any_element()
        } else {
            icon_btn_tip_side(
                "rail-toggle-theme",
                if is_dark { "sun" } else { "moon" },
                no_dialog.then_some(if is_dark {
                    "Switch to light theme"
                } else {
                    "Switch to dark theme"
                }),
                TooltipSide::Right,
                45.0,
                19.0,
                theme.ink,
                None,
                rail_hover,
                move |_, _, cx| {
                    store_theme.update(cx, AppStore::toggle_dark_mode);
                },
            )
        };

        div()
            .id("expanded-orbit-rail")
            .debug_selector(|| "expanded-orbit-rail".to_owned())
            .w(px(74.0))
            .h_full()
            .py(px(16.0))
            .bg(rail_bg)
            .border_r_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(13.0))
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
            .child(orbit_mark(34.0, theme))
            .child(nav_col)
            .child(div().flex_1())
            .child(vault_btn)
            .child(theme_rail_btn)
            .child(icon_btn_tip_side(
                "rail-collapse-compact",
                "collapse",
                no_dialog.then_some("Switch to compact window (Ctrl+E)"),
                TooltipSide::Right,
                45.0,
                19.0,
                theme.ink,
                None,
                rail_hover,
                |_, window, cx| {
                    if cx.has_global::<WindowController>() {
                        WindowController::switch_to_compact(window, cx);
                    }
                },
            ))
            .into_any_element()
    }

    /// Fixed Top Horizontal Notes Shelf (`flex_none`, NEVER scrolls vertically) matching `.shelf`.
    /// Header bar supports left-drag to move the window and hosts the top-right `×` close button.
    #[allow(clippy::too_many_lines)]
    fn render_notes_shelf(
        &self,
        theme: &OrbitTheme,
        new_note_spec: &MorphingSplitButtonSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let window_w = f32::from(window.bounds().size.width);
        let narrow = window_w < 1020.0;
        let state = self.store.read(cx);
        let tab = state.tab;
        let multi_mode = state.multi_mode;
        let query_non_empty = !state.search_query.is_empty();
        let active_tag = state.tag_filter.clone();
        let selected_id = state.selected_note_id;
        let bulk_selected = state.bulk_selected.clone();
        let all_notes: Vec<NoteSummary> = state.notes.clone();
        let total_notes = all_notes.len();
        let search_focused = self
            .search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);

        let shelf_pad_x = if narrow { 18.0 } else { 30.0 };
        let inner_w = (window_w - 74.0 - 2.0 * shelf_pad_x).max(360.0);
        let tile_gap = 12.0_f32;
        let visible_cols = if inner_w >= 1120.0 { 5.0_f32 } else { 4.0_f32 };
        let tile_w =
            ((inner_w - tile_gap * (visible_cols - 1.0)) / visible_cols).clamp(196.0, 232.0);
        let page_step = (tile_w + tile_gap) * 2.0;

        let max_x = f32::from(self.shelf_scroll.max_offset().x.max(px(0.0)));
        let has_overflow = total_notes > 0 && (max_x > 1.0 || total_notes >= SHELF_VISIBLE_TILES);
        let can_prev = has_overflow;
        let can_next = has_overflow;

        let store_clear_q = self.store.clone();
        let store_multi = self.store.clone();
        let store_tags = self.store.clone();
        let store_clear_tag = self.store.clone();
        let scroll_prev = self.shelf_scroll.clone();
        let scroll_next = self.shelf_scroll.clone();

        // Keep the search bar's position and resting width stable across Active/Archived tabs and
        // shelf pagination (only scaling with window width or tightening if a narrow tag chip needs room).
        let header_gap = if narrow { 6.0 } else { 8.0 };
        let header_inner_w = (window_w - 74.0 - shelf_pad_x - 8.0).max(360.0);
        let left_est = if narrow { 312.0 } else { 348.0 };
        let slot_pad_l = 2.0;
        let slot_pad_r = 2.0;
        let slot_pad_x = slot_pad_l + slot_pad_r;
        let stable_right_est = 34.0
            + 4.0
            + 34.0
            + (58.0 + header_gap)
            + (146.0 + header_gap)
            + 34.0
            + 2.0
            + header_gap * 3.0;
        let tag_est = if active_tag.is_some() {
            if narrow { 96.0 } else { 136.0 }
        } else {
            34.0
        };
        let overflow_est = if has_overflow { 58.0 + header_gap } else { 0.0 };
        let new_note_est = if tab == NoteTab::Active {
            146.0 + header_gap
        } else {
            0.0
        };
        let actual_right_est =
            34.0 + 4.0 + tag_est + overflow_est + new_note_est + 34.0 + 2.0 + header_gap * 3.0;
        let stable_avail = (header_inner_w - left_est - stable_right_est - slot_pad_x).max(168.0);
        let actual_avail = (header_inner_w - left_est - actual_right_est - slot_pad_x).max(168.0);
        let rest_search_w = (262.0 + (stable_avail - 262.0).max(0.0) * 0.36)
            .clamp(240.0, 440.0)
            .min(stable_avail)
            .min(actual_avail);
        let expand_search_w = (rest_search_w + 84.0).min(540.0).min(actual_avail);
        let show_shortcut_hint = !narrow && rest_search_w >= 260.0;

        let search_slot: AnyElement = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_start()
            .pl(px(slot_pad_l))
            .pr(px(slot_pad_r))
            .child(ExpressiveSearchBar {
                id: ElementId::from("expanded-search"),
                debug_selector: Some("expanded-search-pill"),
                input: self.search_input.clone(),
                store: self.store.clone(),
                height: 38.0,
                pad_x: 12.0,
                icon_size: 16.0,
                focused: search_focused,
                has_query: query_non_empty,
                shortcut_hint: show_shortcut_hint.then_some("Ctrl+K"),
                clear_id: "expanded-clear-search",
                on_clear: Rc::new(move |_, _, cx| {
                    store_clear_q.update(cx, |s, cx| s.set_search_query(String::new(), cx));
                }),
                colors: SearchBarColors {
                    idle_bg: theme.surface,
                    hover_bg: mix_hsla(theme.surface, theme.soft, 0.48),
                    focus_bg: theme.surface,
                    query_bg: mix_hsla(theme.surface, theme.select, 0.32),
                    idle_border: theme.line.opacity(0.45),
                    hover_border: theme.frame,
                    focus_border: theme.accent,
                    query_border: mix_hsla(theme.line, theme.accent, 0.55),
                    muted_fg: theme.muted,
                    accent_fg: theme.accent,
                    hint_bg: theme.panel,
                    clear_hover_bg: theme.hover,
                },
                width_range: Some((rest_search_w, expand_search_w)),
            })
            .into_any_element();

        let shelf_tools: AnyElement = if multi_mode {
            div()
                .debug_selector(|| "expanded-shelf-tools".to_owned())
                .w(px(if narrow { 268.0 } else { 324.0 }))
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(render_bulk_bar(&self.store, theme, false, cx))
                .into_any_element()
        } else {
            div()
                .debug_selector(|| "expanded-shelf-tools".to_owned())
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon_btn_tip(
                    "expanded-multi-btn",
                    "select",
                    "Select multiple notes",
                    34.0,
                    17.0,
                    theme.ink,
                    None,
                    theme.hover,
                    move |_, _, cx| store_multi.update(cx, AppStore::toggle_multi_mode),
                ))
                .child(if let Some(tag) = active_tag.clone() {
                    div()
                        .id("expanded-active-tag-chip")
                        .debug_selector(|| "expanded-active-tag-chip".to_owned())
                        .h(px(30.0))
                        .max_w(px(if narrow { 96.0 } else { 136.0 }))
                        .overflow_hidden()
                        .px(px(10.0))
                        .rounded_full()
                        .bg(theme.select)
                        .text_color(theme.accent)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .flex_none()
                        .cursor_pointer()
                        .orbit_tooltip("Clear tag filter")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            store_clear_tag.update(cx, |s, cx| s.set_tag_filter(None, cx));
                        })
                        .child(div().min_w_0().truncate().child(format!("#{tag}")))
                        .child(
                            div()
                                .flex_none()
                                .child(orbit_icon("close", 12.0, theme.accent)),
                        )
                        .into_any_element()
                } else {
                    self.modal_inputs.menus.filter.wrap(icon_btn_tip(
                        "expanded-tag-filter-btn",
                        "filter",
                        state.dialog.is_none().then_some("Filter by tag"),
                        34.0,
                        17.0,
                        theme.ink,
                        None,
                        theme.hover,
                        move |_, _, cx| {
                            store_tags.update(cx, |s, cx| {
                                s.open_dialog(ActiveDialog::TagFilterMenu, cx);
                            });
                        },
                    ))
                })
                .into_any_element()
        };

        let new_note_overlay_active = new_note_spec.open || new_note_spec.time > 0.0;
        let new_note_btn = render_anchored_morph_rest(
            new_note_spec,
            &self.modal_inputs.menus.new_note,
            new_note_overlay_active,
        );

        let show_centered_search = !state.empty_collection() && !multi_mode;

        // Header row (fixed 38px height prevents vertical jump between populated, multi-select,
        // and empty collections; draggable empty space moves the window; top-right holds `×` close!)
        let header_row = div()
            .w_full()
            .h(px(38.0))
            .pl(px(shelf_pad_x))
            .pr(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(header_gap))
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
            .child(
                div()
                    .debug_selector(|| "expanded-brand-title".to_owned())
                    .font_family(FONT_BRAND)
                    .text_size(px(if narrow { 26.0 } else { 32.0 }))
                    .line_height(px(34.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.ink)
                    .flex_none()
                    .child("AeroNote"),
            )
            .child(
                div()
                    .ml(px(2.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .child(render_expanded_collection_tabs(
                        &self.store,
                        tab,
                        !all_notes.is_empty(),
                        theme,
                    )),
            )
            .when(show_centered_search, |row| row.child(search_slot))
            .when(!state.empty_collection(), |row| row.child(shelf_tools))
            .when(has_overflow, |row| {
                row.child(
                    div()
                        .debug_selector(|| "expanded-shelf-chevrons".to_owned())
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .flex_none()
                        .child(
                            div()
                                .id("expanded-shelf-prev")
                                .w(px(28.0))
                                .h(px(28.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_prev, |el| {
                                    let hover = theme.hover;
                                    el.cursor_pointer()
                                        .hover(move |s| s.bg(hover))
                                        .orbit_tooltip("Previous notes")
                                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                            window.prevent_default();
                                            cx.stop_propagation();
                                        })
                                        .on_click(move |_, window, _| {
                                            let mut off = scroll_prev.offset();
                                            off.x = (off.x + px(page_step)).min(px(0.0));
                                            scroll_prev.set_offset(off);
                                            window.refresh();
                                        })
                                })
                                .child(orbit_icon(
                                    "previous",
                                    16.0,
                                    if can_prev { theme.ink } else { theme.frame },
                                )),
                        )
                        .child(
                            div()
                                .id("expanded-shelf-next")
                                .w(px(28.0))
                                .h(px(28.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_next, |el| {
                                    let hover = theme.hover;
                                    el.cursor_pointer()
                                        .hover(move |s| s.bg(hover))
                                        .orbit_tooltip("More notes")
                                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                            window.prevent_default();
                                            cx.stop_propagation();
                                        })
                                        .on_click(move |_, window, _| {
                                            let max_x = scroll_next.max_offset().x.max(px(0.0));
                                            let mut off = scroll_next.offset();
                                            off.x = (off.x - px(page_step)).max(-max_x);
                                            scroll_next.set_offset(off);
                                            window.refresh();
                                        })
                                })
                                .child(orbit_icon(
                                    "right",
                                    16.0,
                                    if can_next { theme.ink } else { theme.frame },
                                )),
                        ),
                )
            })
            .child(div().flex_1().min_w(px(4.0)))
            .when(!state.empty_collection() && tab == NoteTab::Active, |row| {
                row.child(new_note_btn)
            })
            .child(div().ml(px(2.0)).child(icon_btn_tip(
                "expanded-close-btn",
                "close",
                "Hide to tray",
                34.0,
                16.0,
                theme.muted,
                None,
                theme.hover,
                |_, window, cx| {
                    WindowController::close_current(window, cx);
                },
            )));

        let mut tiles_strip = div()
            .id("expanded-shelf-tiles")
            .w_full()
            .h(px(112.0))
            .overflow_x_scroll()
            .flex()
            .flex_row()
            .gap(px(tile_gap));

        if all_notes.is_empty() {
            return div()
                .w_full()
                .flex_none()
                .pt(px(18.0))
                .pb(px(12.0))
                .child(header_row)
                .into_any_element();
        }
        for (idx, note) in all_notes.into_iter().enumerate() {
            let note_id = note.id;
            let is_current = if multi_mode {
                bulk_selected.contains(&note_id)
            } else {
                selected_id == Some(note_id)
            };
            let archived_card = note.done;
            let tile_bg = if archived_card {
                mix_hsla(theme.tile(note.color_index), theme.soft, 0.64)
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
                theme.ink.opacity(0.62)
            } else {
                theme.ink.opacity(0.76)
            };
            let title_str = if note.title.trim().is_empty() {
                "Untitled".to_owned()
            } else {
                note.title.clone()
            };
            let store_click = self.store.clone();
            let store_ctx = self.store.clone();

            let card_tag_bg = theme.card_tag_bg();
            let has_footer = !note.tags.is_empty() || note.task_total > 0;
            let visible_tags = note.tags.iter().take(2);
            let extra_tags = note.tags.len().saturating_sub(2);
            let bottom_row = has_footer.then(|| {
                let mut row = div()
                    .w_full()
                    .h(px(20.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .overflow_hidden()
                    .flex_none();

                for tag in visible_tags {
                    row = row.child(
                        div()
                            .h(px(20.0))
                            .px(px(7.0))
                            .rounded_full()
                            .bg(card_tag_bg)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .flex_none()
                            .child(
                                div()
                                    .w(px(5.5))
                                    .h(px(5.5))
                                    .rounded_full()
                                    .bg(theme.tag_fg(tag))
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.ink)
                                    .child(format!("#{tag}")),
                            ),
                    );
                }
                if extra_tags > 0 {
                    row = row.child(
                        div()
                            .h(px(20.0))
                            .px(px(6.0))
                            .rounded_full()
                            .bg(card_tag_bg)
                            .flex()
                            .items_center()
                            .flex_none()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.ink)
                            .child(format!("+{extra_tags}")),
                    );
                }
                if note.task_total > 0 {
                    row = row.child(
                        div()
                            .ml_auto()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(3.5))
                            .flex_none()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.ink)
                            .child(orbit_icon("tasks", 12.5, theme.ink))
                            .child(format!("{}/{}", note.task_done, note.task_total)),
                    );
                }
                row
            });

            let preview_str = note.preview.trim();
            let preview_text = (!preview_str.is_empty() && preview_str != "Empty note")
                .then(|| preview_str.to_owned());
            let show_pin_badge = note.pinned && !note.done;
            let meta_w = 52.0
                + if note.has_conflict { 11.0 } else { 0.0 }
                + if note.agent_written { 17.0 } else { 0.0 }
                + if show_pin_badge { 16.0 } else { 0.0 }
                + if note.kind.is_private() { 15.5 } else { 0.0 };
            let title_avail_w = (tile_w - 38.0 - meta_w).max(60.0);
            #[allow(clippy::cast_precision_loss)]
            let single_line_title = !title_str.contains('\n')
                && (title_str.chars().count() as f32) * 8.0 <= title_avail_w;

            let title_header = div()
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
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(px(20.0))
                        .max_h(px(40.0))
                        .text_color(title_ink)
                        .overflow_hidden()
                        .child(title_str),
                )
                .child(
                    div()
                        .pt(px(2.5))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_none()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(meta_ink)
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
                        .when(show_pin_badge, |el| {
                            el.child(orbit_icon("pin", 12.0, meta_ink))
                        })
                        .when(note.kind.is_private(), |el| {
                            el.child(orbit_icon("lock", 11.5, meta_ink))
                        })
                        .child(format_relative_time(note.updated_at)),
                );

            let preview_el = preview_text.map(|preview| {
                if has_footer {
                    div()
                        .w_full()
                        .h(px(16.0))
                        .text_size(px(12.0))
                        .line_height(px(16.0))
                        .text_color(preview_ink)
                        .whitespace_nowrap()
                        .truncate()
                        .child(preview)
                } else {
                    div()
                        .w_full()
                        .text_size(px(12.0))
                        .line_height(px(16.5))
                        .max_h(px(if single_line_title { 49.5 } else { 33.0 }))
                        .overflow_hidden()
                        .text_color(preview_ink)
                        .child(preview)
                }
            });

            let tile = div()
                .id(("expanded-tile", idx))
                .w(px(tile_w))
                .h_full()
                .flex_none()
                .px(px(14.0))
                .py(px(12.0))
                .bg(tile_bg)
                .border_2()
                .border_color(if is_current {
                    theme.accent
                } else if archived_card {
                    mix_hsla(tile_bg, theme.frame, 0.45)
                } else {
                    tile_bg
                })
                .overflow_hidden()
                .flex()
                .flex_col()
                .when(has_footer, Styled::justify_between)
                .cursor_pointer()
                .on_click(move |ev, _, cx| {
                    let mods = ev.modifiers();
                    let ctrl = mods.control || mods.platform;
                    let shift = mods.shift;
                    store_click.update(cx, |s, cx| {
                        s.handle_note_card_click(note_id, ctrl, shift, false, cx);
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
                        .flex_col()
                        .gap(px(if has_footer { 4.0 } else { 5.0 }))
                        .child(title_header)
                        .when_some(preview_el, ParentElement::child),
                )
                .when_some(bottom_row, ParentElement::child)
                .map(NoteCard);
            tiles_strip = tiles_strip.child(tile);
        }

        let shelf_scope_key = (usize::from(state.in_vault) << 1) | (tab as usize);
        div()
            .id("expanded-notes-shelf")
            .debug_selector(|| "expanded-notes-shelf".to_owned())
            .w_full()
            .pt(px(18.0))
            .pb(px(8.0))
            .bg(theme.panel)
            .border_b_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .gap(px(16.0))
            .flex_none()
            .child(header_row)
            .child(
                div()
                    .mx(px(shelf_pad_x))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(SmoothHorizontalScroll::retained(
                        tiles_strip,
                        &self.shelf_scroll,
                    ))
                    .child(OrbitHorizontalScrollbar::new(
                        "expanded-shelf-scrollbar",
                        &self.shelf_scroll,
                        theme,
                    ))
                    .with_animation(
                        ("expanded-shelf-tab", shelf_scope_key),
                        entrance(190),
                        |el, t| el.relative().top(px(6.0 * (1.0 - t))).opacity(t),
                    ),
            )
            .into_any_element()
    }

    /// Main Expanded view `.oBody`:
    /// - Left Inspector Column (pinned, NEVER scrolls, NO vertical border)
    /// - Right Document Canvas:
    ///   - Pinned Title header
    ///   - Pinned `.fmt` Formatting strip (Edit mode only)
    ///   - **ONLY vertical scroll viewport**: Markdown document body
    #[allow(clippy::too_many_lines)]
    fn render_editor_workspace(
        &self,
        theme: &OrbitTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (active_note, mode) = {
            let s = self.store.read(cx);
            (s.active_note.clone(), s.editor_mode)
        };

        let Some(note) = active_note else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.muted)
                .child("Select a note to open it.")
                .into_any_element();
        };

        let inspector = self.render_inspector(&note, mode, theme, cx);
        let canvas = self.render_document_canvas(&note, mode, theme, window, cx);

        div()
            .id("expanded-editor-split")
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(44.0))
            .pt(px(24.0))
            .overflow_hidden()
            .flex()
            .flex_row()
            .gap(px(48.0))
            .child(inspector)
            .child(reveal(note.id().to_string(), canvas))
            .into_any_element()
    }

    /// Fixed left Inspector column.
    #[allow(clippy::too_many_lines)]
    fn render_inspector(
        &self,
        note: &Note,
        mode: EditorViewMode,
        theme: &OrbitTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let note_id = note.id();
        let is_pinned = note.frontmatter.pinned;
        let is_done = note.frontmatter.done;
        let is_private = note.is_private();
        let updated_str = format_relative_time(note.frontmatter.updated_at);
        let tags = note.frontmatter.tags.clone();
        let (tags_expanded, save_error, has_conflict) = {
            let s = self.store.read(cx);
            (
                s.inspector_tags_expanded,
                s.save_error.clone(),
                s.note_has_conflict(note_id),
            )
        };

        let store_pin = self.store.clone();
        let store_done = self.store.clone();
        let store_more = self.store.clone();
        let store_add_tag = self.store.clone();
        let store_export_btn = self.store.clone();

        // Exact 3-icon actions row matching `noteActions(n)`: Pin, Archive, More (`···`)
        // No negative left margin so Pin button's circular hit/highlight ring is NEVER clipped!
        let actions_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .when(!is_done, |el| {
                el.child(ExpressiveIconToggle {
                    id: "insp-pin".into(),
                    icon_name: "pin",
                    tooltip: Some(SharedString::from(if is_pinned {
                        "Unpin note"
                    } else {
                        "Pin note"
                    })),
                    tooltip_side: TooltipSide::Bottom,
                    btn_size: 34.0,
                    icon_size: 18.0,
                    active_radius: 11.0,
                    selected: is_pinned,
                    idle_bg: None,
                    hover_bg: theme.hover,
                    active_bg: theme.pin_bg,
                    active_hover_bg: mix_hsla(theme.pin_bg, theme.pin_accent, 0.16),
                    idle_fg: theme.ink,
                    active_fg: theme.pin_accent,
                    badge: None,
                    on_click: Rc::new(move |_, _, cx| {
                        store_pin.update(cx, |s, cx| s.toggle_pin(note_id, cx));
                    }),
                })
            })
            .child(icon_btn_tip(
                "insp-done",
                if is_done { "restore" } else { "archive" },
                if is_done {
                    "Unarchive note"
                } else {
                    "Archive note"
                },
                34.0,
                18.0,
                theme.ink,
                None,
                theme.hover,
                move |_, _, cx| store_done.update(cx, |s, cx| s.toggle_done(note_id, cx)),
            ))
            .child(
                self.modal_inputs.menus.more.wrap(
                    div()
                        .relative()
                        .child(icon_btn_tip(
                            "insp-more",
                            "more",
                            self.store
                                .read(cx)
                                .dialog
                                .is_none()
                                .then_some("Note actions"),
                            34.0,
                            20.0,
                            theme.ink,
                            None,
                            theme.hover,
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
            );

        // Expressive `.inspector .tags`: up to 3 chips (or all when expanded) + `+N`/`Less` + `+ Tag`
        let visible_tag_count = if tags_expanded { tags.len() } else { 3 };
        let mut tags_wrap = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        for (idx, tag) in tags.iter().take(visible_tag_count).enumerate() {
            let store_filter = self.store.clone();
            let store_rm = self.store.clone();
            let tag_for_filter = tag.clone();
            let tag_for_rm = tag.clone();
            tags_wrap = tags_wrap.child(render_editor_tag_chip(
                "insp-tag",
                idx,
                tag,
                theme,
                Some(Rc::new(move |cx| {
                    let t = tag_for_filter.clone();
                    store_filter.update(cx, |s, cx| s.set_tag_filter(Some(t), cx));
                })),
                Rc::new(move |cx| {
                    let t = tag_for_rm.clone();
                    store_rm.update(cx, |s, cx| s.remove_tag_from_active(&t, cx));
                }),
            ));
        }
        if tags.len() > 3 {
            let extra = tags.len() - 3;
            let store_toggle_tags = self.store.clone();
            let hover_more = theme.soft;
            tags_wrap = tags_wrap.child(
                div()
                    .id("insp-more-tags")
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(theme.select)
                    .text_color(theme.accent)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_more))
                    .orbit_tooltip(if tags_expanded {
                        "Show fewer tags"
                    } else {
                        "Show all tags"
                    })
                    .on_click(move |_, _, cx| {
                        store_toggle_tags.update(cx, |s, cx| {
                            s.inspector_tags_expanded = !s.inspector_tags_expanded;
                            cx.notify();
                        });
                    })
                    .child(if tags_expanded {
                        "Less".to_owned()
                    } else {
                        format!("+{extra}")
                    }),
            );
        }
        let select_bg = theme.select;
        let accent_c = theme.accent;
        tags_wrap = tags_wrap.child(
            self.modal_inputs.menus.tag.wrap(
                div()
                    .id("insp-add-tag")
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
                    .hover(move |s| s.bg(select_bg).border_color(accent_c).text_color(accent_c))
                    .when(self.store.read(cx).dialog.is_none(), |el| {
                        el.orbit_tooltip("Add tag")
                    })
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

        let hover_bg = theme.hover;
        let accent = theme.accent;
        let export_btn = div()
            .id("insp-export-btn")
            .h(px(36.0))
            .px(px(15.0))
            .rounded_full()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.line)
            .text_color(theme.ink)
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.border_color(accent).bg(hover_bg))
            .active(|s| s.rounded(px(9.0)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                store_export_btn.update(cx, |s, cx| {
                    if is_private {
                        s.copy_active_note(cx);
                    } else {
                        s.export_active_note(cx);
                    }
                });
            })
            .child(orbit_icon(
                if is_private { "copy" } else { "download" },
                15.0,
                theme.accent,
            ))
            .child(if is_private { "Copy" } else { "Export" });

        div()
            .id("expanded-inspector")
            .debug_selector(|| "expanded-inspector".to_owned())
            .w(px(196.0))
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(18.0))
            .flex_none()
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(render_mode_toggle(&self.store, mode, theme, false, false)),
            )
            .child(actions_row)
            .when(is_private, |el| {
                el.child(
                    div()
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded_full()
                        .bg(theme.select)
                        .text_color(theme.accent)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(orbit_icon("lock", 12.0, theme.accent))
                        .child("Private note"),
                )
            })
            .child(div().w_full().h(px(1.0)).bg(theme.line))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(inspector_caption("LAST EDITED", theme))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.ink)
                            .child(updated_str),
                    ),
            )
            .when_some(save_error, |el, err| {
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
            .child(tags_wrap)
            .child(export_btn)
            .into_any_element()
    }

    /// Right Document Canvas (`.reading`) enforcing the **Expanded Body-Only Vertical Scrolling Invariant**:
    /// - Fixed Title Header (`flex_none`)
    /// - Fixed `.fmt` Formatting Strip (`flex_none`, shown in Edit mode)
    /// - **Scrollable Markdown Body (`flex_1 min_h_0`, THE ONLY vertical scroll region)**
    #[allow(clippy::too_many_lines)]
    fn render_document_canvas(
        &self,
        note: &Note,
        mode: EditorViewMode,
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
        let panel = theme.panel;
        let ink = theme.ink;
        let note_id = note.id();
        let title_focused = self
            .title_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let (is_dark, smooth_typing, inline_conflict) = {
            let s = self.store.read(cx);
            (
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

        // 1. Pinned Note Title Header in Edit mode (Preview & Resolve Conflict render the wrapping
        // title directly at the top of the scrollable reading area so long titles are never cut off).
        let edit_title_header = (mode == EditorViewMode::Edit).then(|| {
            div()
                .id("expanded-title-header")
                .debug_selector(|| "expanded-title-header".to_owned())
                .w_full()
                .pb(px(6.0))
                .mb(px(4.0))
                .border_b_1()
                .border_color(if title_focused {
                    theme.accent
                } else {
                    theme.line
                })
                .flex_none()
                .child(gpui::Styled::h(
                    bind_input_context_menu(
                        Input::new(&self.title_input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .px_0()
                            .py_0()
                            .line_height(px(48.0))
                            .font_family(FONT_DISPLAY)
                            .text_size(px(36.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.ink),
                        &self.title_input,
                        &self.store,
                    ),
                    px(58.0),
                ))
        });

        // 2. Bottom Bar (Edit formatting strip OR Resolve Conflict Save/Cancel bar)
        let format_strip: Option<AnyElement> = if mode == EditorViewMode::ResolveConflict {
            Some(render_resolve_conflict_bar(&self.store, theme, false))
        } else {
            (mode == EditorViewMode::Edit).then(|| {
                let active_fmt = active_formats_for_editor(&self.body_editor, cx);
                let select_hi = theme.select;
                let accent_hi = theme.accent;
                let mut row = div()
                    .id("expanded-format-strip")
                    .debug_selector(|| "expanded-format-strip".to_owned())
                    .p(px(5.0))
                    .rounded_full()
                    .bg(theme.soft)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .flex_none();

                let tools: &[Option<FormatToolSpec>] = &[
                    Some((FormatAction::H1, None, Some("H1"), "Heading 1")),
                    Some((FormatAction::H2, None, Some("H2"), "Heading 2")),
                    None,
                    Some((FormatAction::Bold, Some("bold"), None, "Bold (Ctrl+B)")),
                    Some((
                        FormatAction::Italic,
                        Some("italic"),
                        None,
                        "Italic (Ctrl+I)",
                    )),
                    Some((FormatAction::Strike, Some("strike"), None, "Strikethrough")),
                    None,
                    Some((FormatAction::Bullet, Some("list"), None, "Bullet list")),
                    Some((
                        FormatAction::NumberedList,
                        Some("list-ordered"),
                        None,
                        "Numbered list",
                    )),
                    Some((FormatAction::Checklist, Some("tasks"), None, "Checklist")),
                    Some((FormatAction::CodeBlock, Some("code"), None, "Code block")),
                    Some((FormatAction::Quote, Some("quote"), None, "Quote")),
                ];

                for (idx, item) in tools.iter().enumerate() {
                    if let Some((action, icon_name, text_label, tip)) = *item {
                        let is_on = active_fmt.is_active(action);
                        let fg = if is_on { accent_hi } else { ink };
                        let ed = self.body_editor.clone();
                        let st = self.store.clone();
                        row = row.child(
                            div()
                                .id(("expanded-fmt-btn", idx))
                                .w(px(32.0))
                                .h(px(30.0))
                                .rounded_full()
                                .when(is_on, |el| el.bg(select_hi))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(12.5))
                                .font_weight(if is_on {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_on { accent_hi } else { theme.muted })
                                .hover(move |s| {
                                    s.bg(if is_on { select_hi } else { panel })
                                        .text_color(if is_on { accent_hi } else { ink })
                                })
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
                    } else {
                        row = row.child(div().w(px(1.0)).h(px(18.0)).mx(px(3.0)).bg(theme.line));
                    }
                }
                let ed_img = self.body_editor.clone();
                let st_img = self.store.clone();
                row = row
                    .child(div().w(px(1.0)).h(px(18.0)).mx(px(3.0)).bg(theme.line))
                    .child(
                        div()
                            .id("expanded-fmt-btn-image")
                            .w(px(32.0))
                            .h(px(30.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(panel))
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
                div()
                    .w_full()
                    .pt(px(8.0))
                    .pb(px(10.0))
                    .flex()
                    .justify_center()
                    .flex_none()
                    .child(row)
                    .into_any_element()
            })
        };

        // 3. THE ONLY VERTICAL SCROLL REGION IN THE EDITOR PANE: document body
        let body_viewport: AnyElement = if mode == EditorViewMode::Edit {
            let paste_editor = self.body_editor.clone();
            let paste_store = self.store.clone();
            let drop_editor = self.body_editor.clone();
            let drop_store = self.store.clone();
            autoscroll::enable(
                div()
                    .id("expanded-body-scroll")
                    .debug_selector(|| "expanded-body-scroll".to_owned())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .pt(px(12.0))
                    .pb(px(8.0))
                    .ml(px(-4.0))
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
                            .text_size(px(16.0))
                            .line_height(px(16.0 * 1.6))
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
            let preview_title = div()
                .id("expanded-title-header")
                .debug_selector(|| "expanded-title-header".to_owned())
                .w_full()
                .pt(px(4.0))
                .pb(px(12.0))
                .mb(px(14.0))
                .border_b_1()
                .border_color(theme.line)
                .font_family(FONT_DISPLAY)
                .text_size(px(36.0))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(px(46.0))
                .text_color(theme.ink)
                .cursor(CursorStyle::IBeam)
                .child(render_selectable_preview_title(
                    note_id,
                    display_title,
                    theme,
                ));

            let reading_content = if mode == EditorViewMode::ResolveConflict
                && let Some(ref conflict_state) = inline_conflict
            {
                render_inline_conflict_preview(
                    note_id,
                    conflict_state,
                    theme,
                    is_dark,
                    false,
                    &self.store,
                    cx,
                )
            } else {
                render_markdown_preview(note_id, &note.body, theme, false, &self.store, cx)
            };

            let store_preview_ctx = self.store.clone();
            div()
                .id("expanded-body-scroll")
                .debug_selector(|| "expanded-body-scroll".to_owned())
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .pr(px(16.0))
                .pb(px(28.0))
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
                .child(preview_title)
                .child(reading_content)
                .map(|pane| SmoothScroll::new(pane, theme))
                .into_any_element()
        };

        div()
            .id("expanded-document-canvas")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when_some(edit_title_header, ParentElement::child)
            .child(reveal(("expanded-mode", mode as usize), body_viewport))
            .when_some(format_strip, ParentElement::child)
            .into_any_element()
    }

    /// Fixed draggable top header for non-notes panels (Sync, MCP, Settings).
    fn render_panel_page(&self, title: &str, body: AnyElement, theme: &OrbitTheme) -> AnyElement {
        let store_back = self.store.clone();
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .h(px(54.0))
                    .pl(px(24.0))
                    .pr(px(10.0))
                    .border_b_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    })
                    .child(icon_btn_tip(
                        "expanded-panel-back",
                        "left",
                        "Back to Notes (Esc)",
                        34.0,
                        16.0,
                        theme.ink,
                        None,
                        theme.hover,
                        move |_, _, cx| {
                            store_back.update(cx, |s, cx| s.set_nav(NavDestination::Notes, cx));
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(19.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.ink)
                            .child(title.to_owned()),
                    )
                    .child(icon_btn_tip(
                        "expanded-panel-close-btn",
                        "close",
                        "Hide to tray",
                        34.0,
                        16.0,
                        theme.muted,
                        None,
                        theme.hover,
                        |_, window, cx| {
                            WindowController::close_current(window, cx);
                        },
                    )),
            )
            .child(body)
            .into_any_element()
    }
}

impl Render for ExpandedView {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_inputs_from_store(window, cx);

        let (theme, nav, active_dialog, editor_mode, smooth_typing) = {
            let s = self.store.read(cx);
            (
                s.theme(),
                s.nav,
                s.dialog.clone(),
                s.editor_mode,
                s.settings.smooth_typing,
            )
        };
        sync_smooth_caret_theme(
            smooth_typing && nav == NavDestination::Notes,
            &self.body_editor,
            editor_mode,
            active_dialog.is_some(),
            &theme,
            window,
            cx,
        );
        let new_note_open = active_dialog == Some(ActiveDialog::NewNoteMenu);
        self.modal_inputs
            .advance_peer_sync(active_dialog.as_ref(), window, cx);
        let state = self.store.read(cx);
        let empty = state.notes.is_empty() && !state.active_is_draft;
        let show_new = state.tab == NoteTab::Active && (!empty || !state.has_filter());
        let in_notes_workspace = nav == NavDestination::Notes && show_new;
        let narrow = window.bounds().size.width < px(1020.0);

        let new_note_time = if in_notes_workspace {
            self.new_note_morph.advance(new_note_open, 280, window, cx)
        } else {
            self.new_note_morph = Transition::default();
            0.0
        };
        let new_note_spec = build_expanded_new_note_spec(
            &self.store,
            &theme,
            narrow && !empty,
            new_note_open,
            new_note_time,
            state.in_vault,
        );
        let new_note_overlay = if in_notes_workspace {
            render_anchored_morph_overlay(
                &new_note_spec,
                &self.modal_inputs.menus.new_note,
                true,
                22.0,
                &theme,
            )
        } else {
            None
        };

        let orbit_rail = self.render_orbit_rail(&theme, window, cx);

        let workspace: AnyElement = match nav {
            NavDestination::Notes => div()
                .id("expanded-notes-workspace")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(self.render_notes_shelf(&theme, &new_note_spec, window, cx))
                .child(if empty {
                    let create = show_new.then(|| {
                        render_anchored_morph_rest(
                            &new_note_spec,
                            &self.modal_inputs.menus.new_note,
                            new_note_overlay.is_some(),
                        )
                    });
                    empty_notes(&self.store, &theme, cx, create)
                } else {
                    self.render_editor_workspace(&theme, window, cx)
                })
                .into_any_element(),
            NavDestination::Sync => {
                let panel =
                    render_sync_panel(&self.store, &theme, false, &mut self.modal_inputs, cx);
                self.render_panel_page("Sync", panel, &theme)
            }
            NavDestination::Mcp => {
                let panel = render_mcp_panel(&self.store, &theme, false, cx);
                self.render_panel_page("AI Assistant", panel, &theme)
            }
            NavDestination::Settings => {
                let panel = render_settings_panel(
                    &self.store,
                    &theme,
                    false,
                    &self.modal_inputs,
                    window,
                    cx,
                );
                self.render_panel_page("Settings", panel, &theme)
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

        let tooltip_overlay = render_orbit_tooltip(&theme, active_dialog.is_some(), window, cx);

        div()
            .id("aeronote-expanded-root")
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
            .flex_row()
            .child(orbit_rail)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(reveal(("expanded-page", nav as usize), workspace)),
            )
            .children(render_resize_handles())
            .when_some(new_note_overlay, ParentElement::child)
            .when_some(
                render_active_dialog(
                    &self.store,
                    &theme,
                    &mut self.modal_inputs,
                    false,
                    window,
                    cx,
                ),
                ParentElement::child,
            )
            .when_some(
                render_toast(&self.store, &theme, false, cx),
                ParentElement::child,
            )
            .when_some(self.middle_scroll.as_ref(), |el, scroll| {
                el.child(scroll.overlay(&theme, cx))
            })
            .when_some(tooltip_overlay, ParentElement::child)
    }
}

fn build_expanded_new_note_spec(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    narrow: bool,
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
        primary_id: SharedString::from("expanded-new-note-btn"),
        toggle_id: SharedString::from("expanded-new-note-menu"),
        primary_icon: "plus",
        primary_label: (!narrow || open || time > 0.0).then(|| SharedString::from("New note")),
        primary_tooltip: Some("New note (Ctrl+N)"),
        height: 36.0,
        expanded_width: 204.0,
        direction: MorphDirection::Down,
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
                id: SharedString::from("expanded-menu-new-checklist"),
                icon: "tasks",
                label: SharedString::from("New checklist"),
                fg_override: None,
                hover_override: None,
                on_click: Rc::new(move |_, cx| {
                    st_check.update(cx, |s, cx| s.create_note(s.in_vault, true, cx));
                }),
            },
            MorphMenuItem {
                id: SharedString::from("expanded-menu-new-private"),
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

fn inspector_caption(label: &str, theme: &OrbitTheme) -> AnyElement {
    div()
        .font_family(FONT_DISPLAY)
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted)
        .child(label.to_owned())
        .into_any_element()
}
