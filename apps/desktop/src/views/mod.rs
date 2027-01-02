mod activity;
mod autoscroll;
pub mod compact;
pub mod expanded;
mod motion;
pub mod panels;
pub mod tooltip;

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;
use std::time::Instant;

use aeronote_domain::NoteId;
use aeronote_sync::{InlineConflictSegment, QrMatrix};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, ClickEvent, ClipboardEntry, ClipboardItem,
    CursorStyle, Div, ElementId, Entity, ExternalPaths, Focusable, FontStyle, FontWeight,
    HighlightStyle, Hsla, InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement,
    PathPromptOptions, RenderOnce, ResizeEdge, SharedString, SpringAnimation, SpringConfig,
    StatefulInteractiveElement, StrikethroughStyle, Styled, StyledImage, Subscription, Window, div,
    img, prelude::FluentBuilder as _, px, svg,
};
use gpui_base::{SelectableText, TextSelection};
use gpui_component::input::{EditorState, InputEvent, InputHighlighterFactory, InputState};
use gpui_component::theme::Theme;

use crate::markdown::{
    ActiveFormats, CodeTokenKind, FormatAction, InlineSpan, MdBlock, OrbitMarkdownHighlighter,
    compute_list_enter_edit, compute_markdown_format, detect_active_formats, parse_inline_spans,
    parse_markdown_blocks, tokenize_code_line,
};
use crate::store::{
    ActiveDialog, AppStore, EditorViewMode, InlineConflictState, NavDestination, NoteTab,
    ToastAction, ToastNotice, format_byte_size,
};
use crate::theme::{FONT_DISPLAY, FONT_MONO, OrbitTheme, mix_hsla};
use crate::views::tooltip::OrbitTooltipExt as _;

/// Keep the live inputs through a window swap, including selection and undo history.
/// The store holds weak references except during the actual swap.
pub struct DocumentInputs {
    search: gpui::WeakEntity<InputState>,
    title: gpui::WeakEntity<InputState>,
    body: gpui::WeakEntity<EditorState>,
}

pub struct DocumentHandoff {
    search: Entity<InputState>,
    title: Entity<InputState>,
    body: Entity<EditorState>,
    focus: Option<gpui::FocusHandle>,
}

impl DocumentInputs {
    /// Reuses live inputs handed off across a layout switch, or creates fresh ones and
    /// registers weak handles on `store` for the next switch.
    pub fn init_or_take(
        store: &Entity<AppStore>,
        dark: bool,
        initial_search: &str,
        initial_title: &str,
        initial_body: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<InputState>, Entity<InputState>, Entity<EditorState>) {
        let (search_input, title_input, body_editor) =
            if let Some(inputs) = store.update(cx, |s, _| s.handoff.take()) {
                if let Some(focus) = inputs.focus {
                    focus.focus(window, cx);
                }
                (inputs.search, inputs.title, inputs.body)
            } else {
                let search_input = cx.new(|cx| {
                    let mut st = InputState::new(window, cx).placeholder("Search notes…");
                    if !initial_search.is_empty() {
                        st.set_value(initial_search.to_owned(), window, cx);
                    }
                    st
                });
                let title_input = cx.new(|cx| {
                    let mut st = InputState::new(window, cx).placeholder("Untitled");
                    if !initial_title.is_empty() {
                        st.set_value(initial_title.to_owned(), window, cx);
                    }
                    st
                });
                let body_editor = create_markdown_editor(dark, initial_body, window, cx);
                (search_input, title_input, body_editor)
            };
        store.update(cx, |s, _| {
            s.inputs = Some(Self {
                search: search_input.downgrade(),
                title: title_input.downgrade(),
                body: body_editor.downgrade(),
            });
        });
        (search_input, title_input, body_editor)
    }

    pub fn capture(&self, window: &Window, cx: &App) -> Option<DocumentHandoff> {
        let search = self.search.upgrade()?;
        let title = self.title.upgrade()?;
        let body = self.body.upgrade()?;
        let focus = [
            search.read(cx).focus_handle(cx),
            title.read(cx).focus_handle(cx),
            body.read(cx).focus_handle(cx),
        ]
        .into_iter()
        .find(|f| f.is_focused(window));
        Some(DocumentHandoff {
            search,
            title,
            body,
            focus,
        })
    }
}

/// Shared input entities for modal dialogs (owned per window so GPUI text fields work cleanly).
#[allow(clippy::struct_field_names)]
pub struct ModalInputs {
    menus: panels::Dropdowns,
    pub tag_input: Entity<InputState>,
    pub pair_pin_input: Entity<InputState>,
    pub remote_input: Entity<InputState>,
    pub device_name_input: Entity<InputState>,
}

impl ModalInputs {
    /// Creates all modal & settings `InputState` entities for a window.
    pub fn new(
        device_name: &str,
        _store: &Entity<AppStore>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let tag_input = cx.new(|cx| InputState::new(window, cx).placeholder("New tag name…"));
        let pair_pin_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Enter 6-digit PIN"));
        let device_name_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Device name");
            st.set_value(device_name.to_owned(), window, cx);
            st
        });
        Self {
            menus: panels::Dropdowns::default(),
            remote_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("Tailscale IP or hostname")),
            tag_input,
            pair_pin_input,
            device_name_input,
        }
    }

    /// Clears sensitive/transient modal text buffers whenever a modal closes or cancels.
    pub fn clear_transient(&self, window: &mut Window, cx: &mut App) {
        for input in [&self.tag_input, &self.pair_pin_input] {
            input.update(cx, |i, cx| {
                if !i.value().is_empty() {
                    i.set_value("", window, cx);
                }
            });
        }
    }

    /// Focuses the primary input for newly opened dialogs (or `root_focus` for keypad modals).
    pub fn focus_for_dialog(
        &self,
        dialog: &ActiveDialog,
        root_focus: &gpui::FocusHandle,
        store: &Entity<AppStore>,
        window: &mut Window,
        cx: &mut App,
    ) {
        match dialog {
            ActiveDialog::AddTag => {
                self.tag_input.update(cx, |i, cx| i.focus(window, cx));
            }
            ActiveDialog::PairWithPeer { .. } => {
                self.pair_pin_input.update(cx, |i, cx| i.focus(window, cx));
            }
            ActiveDialog::PeerInfo(peer) => {
                let address = store
                    .read(cx)
                    .settings
                    .remote_addresses
                    .get(peer.as_str())
                    .cloned()
                    .unwrap_or_default();
                self.remote_input
                    .update(cx, |field, cx| field.set_value(address, window, cx));
                root_focus.focus(window, cx);
            }
            ActiveDialog::ShowPairing
            | ActiveDialog::Trash
            | ActiveDialog::Purge(_)
            | ActiveDialog::VaultGate { .. }
            | ActiveDialog::ConfirmMcpVault
            | ActiveDialog::ConfirmDelete(_)
            | ActiveDialog::ConfirmEmptyArchive { .. }
            | ActiveDialog::ConfirmBulkDelete => {
                root_focus.focus(window, cx);
            }
            ActiveDialog::PeerSyncMenu(_)
            | ActiveDialog::TagFilterMenu
            | ActiveDialog::NoteMoreMenu(_)
            | ActiveDialog::CardContextMenu { .. }
            | ActiveDialog::TextContextMenu { .. }
            | ActiveDialog::PreviewContextMenu { .. }
            | ActiveDialog::ImageContextMenu { .. }
            | ActiveDialog::SettingsPicker(_) => {}
        }
    }

    /// Subscribes `Enter` key submission across modal and settings inputs.
    pub fn subscribe_submit_handlers<V: 'static>(
        &self,
        store: &Entity<AppStore>,
        window: &mut Window,
        cx: &mut gpui::Context<V>,
    ) -> Vec<Subscription> {
        let mut subs = Vec::new();

        // AddTag: Enter submits tag
        let st_tag = store.clone();
        subs.push(cx.subscribe_in(
            &self.tag_input,
            window,
            move |_this, entity, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    let val = entity.read(cx).value().to_string();
                    entity.update(cx, |i, cx| i.set_value("", window, cx));
                    st_tag.update(cx, |s, cx| s.add_tag_to_active(&val, cx));
                }
            },
        ));

        // PairWithPeer PIN: Enter submits
        let st_pair_pin = store.clone();
        subs.push(cx.subscribe_in(
            &self.pair_pin_input,
            window,
            move |_this, entity, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    let peer_id = match &st_pair_pin.read(cx).dialog {
                        Some(ActiveDialog::PairWithPeer { peer_id, .. }) => Some(peer_id.clone()),
                        _ => None,
                    };
                    if let Some(pid) = peer_id {
                        let pin_val = entity.read(cx).value().to_string();
                        st_pair_pin.update(cx, |s, cx| s.pair_with_pin(&pid, &pin_val, cx));
                    }
                }
            },
        ));

        // Settings device name: Enter saves
        let st_dev = store.clone();
        subs.push(cx.subscribe_in(
            &self.device_name_input,
            window,
            move |_this, entity, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    let val = entity.read(cx).value().to_string();
                    st_dev.update(cx, |s, cx| s.update_device_name(&val, cx));
                }
            },
        ));

        subs
    }
}

/// Builds a rope-backed `EditorState` configured for Orbit Markdown editing with
/// real-time `OrbitMarkdownHighlighter` syntax highlighting, soft wrapping, and no line gutter.
pub fn create_markdown_editor(
    dark: bool,
    initial_body: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let initial = initial_body.to_owned();
    cx.new(|cx| {
        let mut state = EditorState::new(window, cx)
            .language("markdown")
            .line_number(false)
            .folding(false)
            .soft_wrap(true)
            .placeholder("What’s on your mind?");
        let factory: InputHighlighterFactory =
            Rc::new(move |_| Some(Box::new(OrbitMarkdownHighlighter::new(dark))));
        state.set_highlighter_factory(factory, cx);
        state.set_highlighter("markdown", cx);
        if !initial.is_empty() {
            state.set_value(initial, window, cx);
        }
        state
    })
}

/// A synced revision replaces the editor buffer without emitting a local edit.
/// GPUI resets both the caret and viewport on `set_value`, so restore them together.
fn sync_editor_body(
    editor: &Entity<EditorState>,
    body: String,
    switched_note: bool,
    window: &mut Window,
    cx: &mut App,
) {
    editor.update(cx, |state, cx| {
        if switched_note {
            state.set_value(body, window, cx);
            state.set_scroll_offset(gpui::Point::default(), cx);
            return;
        }
        let old = state.value();
        if crate::store::body_matches_disk(old.as_ref(), &body) {
            return;
        }

        let mut offset = state.scroll_offset();
        let selection = state.selected_range();
        let reversed = state.is_selection_reversed();
        let prefix = old
            .bytes()
            .zip(body.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let prefix = old.floor_char_boundary(prefix);
        let suffix = old[prefix..]
            .bytes()
            .rev()
            .zip(body[prefix..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let old_end = old.ceil_char_boundary(old.len() - suffix);
        let new_end = body.len() - (old.len() - old_end);
        let project = |pos: usize| {
            if pos <= prefix {
                pos
            } else if pos >= old_end {
                new_end + (pos - old_end)
            } else {
                body.floor_char_boundary(pos.min(new_end))
            }
        };
        let start = if !selection.is_empty() && prefix == old_end && selection.start == prefix {
            new_end
        } else {
            project(selection.start)
        };
        let mapped = start..project(selection.end);

        // A remote insertion/deletion above the viewport moves the same lines vertically.
        if let (Some(rows), Some(height)) = (state.visible_row_range(), state.line_height())
            && rows.start > 0
            && old[..old_end].bytes().filter(|&b| b == b'\n').count() < rows.start
        {
            let lines = |s: &str| s.bytes().filter(|&b| b == b'\n').count();
            let removed = lines(&old[prefix..old_end]);
            let inserted = lines(&body[prefix..new_end]);
            offset.y += height * removed - height * inserted;
        }
        state.set_value(body, window, cx);
        state.set_selected_range_with_direction(mapped, reversed, cx);
        state.set_scroll_offset(offset, cx);
    });
}

/// Refreshes the Markdown syntax highlighter colors when toggling Orbit Light ↔ Dark mode.
pub fn update_editor_theme(editor: &Entity<EditorState>, dark: bool, cx: &mut App) {
    editor.update(cx, |state, cx| {
        let factory: InputHighlighterFactory =
            Rc::new(move |_| Some(Box::new(OrbitMarkdownHighlighter::new(dark))));
        state.set_highlighter_factory(factory, cx);
        state.set_highlighter("markdown", cx);
    });
}

/// Inserts one or more attached `(alt, rel_path)` Markdown image links at the current
/// cursor position in `editor`, persists the note, and shows a confirmation toast.
pub fn insert_markdown_images_in_editor(
    attachments: &[(String, String)],
    editor: &Entity<EditorState>,
    store: &Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    if attachments.is_empty() {
        return;
    }
    let updated_body = editor.update(cx, |state, cx| {
        let text = state.value().to_string();
        let sel = state.selected_range();
        let start = sel.start.min(text.len());
        let needs_leading_nl = start > 0 && !text[..start].ends_with('\n');
        let mut snippet = String::new();
        if needs_leading_nl {
            snippet.push('\n');
        }
        for (idx, (alt, rel_path)) in attachments.iter().enumerate() {
            if idx > 0 {
                snippet.push('\n');
            }
            let safe_alt = alt.replace(['[', ']', '\n', '\r'], " ");
            let _ = write!(snippet, "![{safe_alt}]({rel_path})");
        }
        snippet.push('\n');
        let caret = start + snippet.len();
        state.set_selected_range(sel, cx);
        state.replace(snippet, window, cx);
        state.set_selected_range(caret..caret, cx);
        state.focus(window, cx);
        state.value().to_string()
    });
    let count = attachments.len();
    store.update(cx, |s, cx| {
        s.save_active_edits(None, Some(updated_body), cx);
        s.show_toast(
            if count == 1 {
                "Image attached"
            } else {
                "Images attached"
            },
            cx,
        );
    });
}

/// Intercepts `Editor::on_paste` for clipboard images or copied image file paths.
/// Returns `true` when image(s) were handled so plain-text pastes continue natively.
pub fn handle_editor_paste(
    item: &ClipboardItem,
    editor: &Entity<EditorState>,
    store: &Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let mut attached: Vec<(String, String)> = Vec::new();
    let mut first_err: Option<String> = None;
    let mut saw_image_entry = false;

    for entry in &item.entries {
        match entry {
            ClipboardEntry::Image(clip_img) => {
                saw_image_entry = true;
                match store.update(cx, |s, _| s.import_image_bytes(&clip_img.bytes, "image")) {
                    Ok(pair) => attached.push(pair),
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }
            ClipboardEntry::ExternalPaths(ext_paths) => {
                for path in ext_paths.paths() {
                    if is_supported_image_file_path(path) {
                        saw_image_entry = true;
                        match store.update(cx, |s, _| s.import_image_file(path)) {
                            Ok(pair) => attached.push(pair),
                            Err(err) => {
                                if first_err.is_none() {
                                    first_err = Some(err);
                                }
                            }
                        }
                    }
                }
            }
            ClipboardEntry::String(_) => {}
        }
    }

    if !attached.is_empty() {
        insert_markdown_images_in_editor(&attached, editor, store, window, cx);
        return true;
    }
    if saw_image_entry {
        if let Some(err) = first_err {
            store.update(cx, |s, cx| s.show_toast(err, cx));
        }
        return true;
    }
    false
}

/// Imports image files dropped onto the desktop editor canvas via drag-and-drop.
pub fn handle_dropped_paths(
    paths: &ExternalPaths,
    editor: &Entity<EditorState>,
    store: &Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut attached = Vec::new();
    let mut first_err = None;
    for path in paths.paths() {
        if !is_supported_image_file_path(path) {
            continue;
        }
        match store.update(cx, |s, _| s.import_image_file(path)) {
            Ok(pair) => attached.push(pair),
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if !attached.is_empty() {
        insert_markdown_images_in_editor(&attached, editor, store, window, cx);
    } else if let Some(err) = first_err {
        store.update(cx, |s, cx| s.show_toast(err, cx));
    }
}

/// Opens the native OS file picker to attach one or more image files into the active note.
pub fn pick_and_attach_images(
    editor: Entity<EditorState>,
    store: Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    if store.read(cx).file_dialog_open {
        return;
    }
    store.update(cx, |s, _| s.file_dialog_open = true);
    let prompt = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some(SharedString::from("Attach image")),
    });
    let window_handle = window.window_handle();
    cx.spawn(async move |cx| {
        let selected = prompt.await.ok().and_then(Result::ok).flatten();
        cx.update(|cx| {
            store.update(cx, |s, _| s.finish_file_dialog());
            let Some(paths) = selected else {
                return;
            };
            let mut attached = Vec::new();
            let mut first_err = None;
            for path in &paths {
                match store.update(cx, |s, _| s.import_image_file(path)) {
                    Ok(pair) => attached.push(pair),
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }
            if !attached.is_empty() {
                let _ = window_handle.update(cx, |_, window, cx| {
                    insert_markdown_images_in_editor(&attached, &editor, &store, window, cx);
                });
            } else if let Some(err) = first_err {
                store.update(cx, |s, cx| s.show_toast(err, cx));
            }
        });
    })
    .detach();
}

fn is_supported_image_file_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| aeronote_app::storage::AttachmentFormat::from_extension(ext).is_some())
}

/// Applies an Orbit Markdown `FormatAction` to `editor` using minimal UTF-8 byte-range edits
/// (wrapping/unwrapping inline delimiters with centered caret, toggling/swapping block prefixes)
/// while preserving native undo history, scroll offset, and persisting via `AppStore`.
pub fn apply_format_action(
    action: FormatAction,
    editor: &Entity<EditorState>,
    store: &Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) {
    let updated_body = editor.update(cx, |state, cx| {
        let text = state.value().to_string();
        let selection = state.selected_range();
        let edit = compute_markdown_format(&text, selection, action);
        state.set_selected_range(edit.replace_range, cx);
        state.replace(edit.replacement, window, cx);
        state.set_selected_range(edit.new_selection, cx);
        state.focus(window, cx);
        state.value().to_string()
    });
    store.update(cx, |s, cx| {
        s.save_active_edits(None, Some(updated_body), cx);
    });
}

/// Handles pressing Enter inside a numbered list, bullet list, or checklist line in `editor`.
/// Returns `true` if the Enter key was handled by list auto-continuation / exit.
pub fn apply_list_enter(
    editor: &Entity<EditorState>,
    store: &Entity<AppStore>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let maybe_updated = editor.update(cx, |state, cx| {
        let text = state.value().to_string();
        let selection = state.selected_range();
        let edit = compute_list_enter_edit(&text, selection)?;
        state.set_selected_range(edit.replace_range, cx);
        state.replace(edit.replacement, window, cx);
        state.set_selected_range(edit.new_selection, cx);
        Some(state.value().to_string())
    });
    if let Some(updated_body) = maybe_updated {
        store.update(cx, |s, cx| {
            s.save_active_edits(None, Some(updated_body), cx);
        });
        return true;
    }
    false
}

/// Intercepts `Enter` (list continuation/exit) and `Ctrl+B`/`Ctrl+I` (inline Markdown)
/// BEFORE `gpui-component`'s built-in `Input` keybindings (`Enter`, `MoveLeft`) consume them.
pub fn install_editor_keystroke_interceptor(
    window: &Window,
    body_editor: Entity<EditorState>,
    store: Entity<AppStore>,
    is_compact: bool,
    cx: &mut App,
) -> Subscription {
    let my_window_id = window.window_handle().window_id();
    cx.intercept_keystrokes(move |event, window, cx| {
        if window.window_handle().window_id() != my_window_id {
            return;
        }
        let ks = &event.keystroke;
        let key = ks.key.as_str();
        let ctrl = ks.modifiers.control || ks.modifiers.platform;
        let body_focused = body_editor.read(cx).focus_handle(cx).is_focused(window);
        if !body_focused {
            return;
        }
        let can_edit_body = {
            let s = store.read(cx);
            s.dialog.is_none()
                && s.nav == NavDestination::Notes
                && s.active_note.is_some()
                && s.editor_mode == EditorViewMode::Edit
                && (!is_compact || s.document_open())
        };
        if !can_edit_body {
            return;
        }

        if !ctrl && !ks.modifiers.alt && !ks.modifiers.shift && key == "enter" {
            if apply_list_enter(&body_editor, &store, window, cx) {
                window.prevent_default();
                cx.stop_propagation();
            }
            return;
        }

        if ctrl && !ks.modifiers.alt && !ks.modifiers.shift {
            let action = match key {
                "b" => Some(FormatAction::Bold),
                "i" => Some(FormatAction::Italic),
                _ => None,
            };
            if let Some(action) = action {
                apply_format_action(action, &body_editor, &store, window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }
        }
    })
}

/// Renders the multi-select bulk actions bar shared by Compact Popover and Expanded window.
#[allow(clippy::too_many_lines)]
pub fn render_bulk_bar(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    compact: bool,
    cx: &App,
) -> AnyElement {
    let state = store.read(cx);
    let count = state.bulk_selected.len();
    let is_done_tab = state.tab == NoteTab::Archive;
    let store_cancel = store.clone();
    let store_all = store.clone();
    let store_pin = store.clone();
    let store_done = store.clone();
    let store_export = store.clone();
    let store_del = store.clone();

    div()
        .w_full()
        .h(px(if compact { 42.0 } else { 37.0 }))
        .px(px(if compact { 10.0 } else { 8.0 }))
        .rounded_full()
        .bg(theme.select)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(if compact { 4.0 } else { 2.0 }))
        .child(icon_btn_tip(
            "bulk-cancel",
            "close",
            "Cancel selection (Esc)",
            28.0,
            15.0,
            theme.ink,
            None,
            theme.hover,
            move |_, _, cx| store_cancel.update(cx, AppStore::clear_bulk_selection),
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_nowrap()
                .truncate()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent)
                .child(format!("{count} selected")),
        )
        .child(icon_btn_tip(
            "bulk-select-all",
            "select",
            "Select all",
            28.0,
            15.0,
            theme.ink,
            None,
            theme.hover,
            move |_, _, cx| store_all.update(cx, AppStore::bulk_select_all),
        ))
        .when(!is_done_tab, |el| {
            el.child(icon_btn_tip(
                "bulk-pin",
                "pin",
                "Pin selected",
                28.0,
                15.0,
                theme.ink,
                None,
                theme.hover,
                move |_, _, cx| store_pin.update(cx, AppStore::bulk_toggle_pin),
            ))
        })
        .child(icon_btn_tip(
            "bulk-done",
            if is_done_tab { "restore" } else { "archive" },
            if is_done_tab {
                "Unarchive selected"
            } else {
                "Archive selected"
            },
            28.0,
            15.0,
            theme.good,
            None,
            theme.hover,
            move |_, _, cx| store_done.update(cx, AppStore::bulk_toggle_done),
        ))
        .child(icon_btn_tip(
            "bulk-export",
            "download",
            "Export selected",
            28.0,
            15.0,
            theme.ink,
            None,
            theme.hover,
            move |_, _, cx| store_export.update(cx, AppStore::bulk_export),
        ))
        .child(icon_btn_tip(
            "bulk-delete",
            "trash",
            "Delete selected",
            28.0,
            15.0,
            theme.danger,
            None,
            theme.danger_bg,
            move |_, _, cx| store_del.update(cx, AppStore::request_bulk_delete),
        ))
        .with_animation(
            ("bulk-bar-enter", usize::from(compact)),
            motion::entrance(185),
            |el, t| el.relative().top(px(5.0 * (1.0 - t))).opacity(t),
        )
        .into_any_element()
}

/// Renders one of the canonical 24×24 Orbit SVG icons tinted with `color`.
pub fn orbit_icon(name: &str, size_px: f32, color: Hsla) -> AnyElement {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size_px))
        .text_color(color)
        .flex_none()
        .into_any_element()
}

/// Renders the canonical `AeroNote` "Folio" brand mark:
/// - Default Cobalt theme: vanilla 3-color layered SVG (`#FF7754` coral, `#FFC243` marigold,
///   `#3D4DE5` cobalt, and white bookmark notch) matching `assets/aeronote-logo.svg`.
/// - Dux Matugen enabled: monochrome Folio silhouette tinted to the active Matugen accent.
pub fn orbit_mark(size_px: f32, theme: &OrbitTheme) -> AnyElement {
    if theme.is_matugen {
        return svg()
            .path("icons/aeronote-mark.svg")
            .size(px(size_px))
            .text_color(theme.accent)
            .flex_none()
            .into_any_element();
    }
    let layer = |path: &'static str, color_hex: u32| {
        svg()
            .path(path)
            .absolute()
            .inset_0()
            .size_full()
            .text_color(gpui::rgb(color_hex))
    };
    div()
        .relative()
        .size(px(size_px))
        .flex_none()
        .child(layer("icons/aeronote-mark-coral.svg", 0x00ff_7754))
        .child(layer("icons/aeronote-mark-amber.svg", 0x00ff_c243))
        .child(layer("icons/aeronote-mark-cobalt.svg", 0x003d_4de5))
        .child(layer("icons/aeronote-mark-notch.svg", 0x00ff_ffff))
        .into_any_element()
}

/// Renders the circular Orbit icon button without a tooltip.
#[allow(clippy::too_many_arguments)]
pub fn icon_btn(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    btn_size: f32,
    icon_size: f32,
    fg: Hsla,
    bg: Option<Hsla>,
    hover_bg: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    icon_btn_tip(
        id, icon_name, None, btn_size, icon_size, fg, bg, hover_bg, on_click,
    )
}

/// Renders a circular Material 3 Expressive Orbit icon button with spring corner & tint morphing.
#[allow(clippy::too_many_arguments)]
pub fn icon_btn_tip(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    tooltip: impl Into<Option<&'static str>>,
    btn_size: f32,
    icon_size: f32,
    fg: Hsla,
    bg: Option<Hsla>,
    hover_bg: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    icon_btn_tip_side(
        id,
        icon_name,
        tooltip,
        tooltip::TooltipSide::Bottom,
        btn_size,
        icon_size,
        fg,
        bg,
        hover_bg,
        on_click,
    )
}

/// Builds a concise, human-readable hover tooltip for the Sync navigation button.
#[must_use]
pub fn sync_nav_tooltip(
    sync_running: bool,
    sync_state: &aeronote_domain::SyncState,
    peers: &[aeronote_domain::PeerInfo],
) -> SharedString {
    match sync_state {
        aeronote_domain::SyncState::Syncing {
            peer_name: Some(name),
        } => SharedString::from(format!("Sync · Syncing with {name}…")),
        aeronote_domain::SyncState::Syncing { peer_name: None } => {
            SharedString::from("Sync · Syncing…")
        }
        aeronote_domain::SyncState::Error { message } => {
            SharedString::from(format!("Sync · Couldn't sync: {message}"))
        }
        aeronote_domain::SyncState::Idle | aeronote_domain::SyncState::Completed { .. } => {
            if !sync_running {
                return SharedString::from("Sync · Off");
            }
            let online: Vec<&aeronote_domain::PeerInfo> =
                peers.iter().filter(|p| p.paired && p.online).collect();
            match online.as_slice() {
                [] => SharedString::from("Sync · Ready"),
                [only] => SharedString::from(format!("Sync · {} online", only.name)),
                many => SharedString::from(format!("Sync · {} devices online", many.len())),
            }
        }
    }
}

/// Renders a circular Material 3 Expressive Orbit icon button with a dynamic `SharedString` tooltip.
#[allow(clippy::too_many_arguments)]
pub fn icon_btn_dyn_tip(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    tooltip: Option<SharedString>,
    btn_size: f32,
    icon_size: f32,
    fg: Hsla,
    bg: Option<Hsla>,
    hover_bg: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    icon_btn_dyn_tip_spin(
        id, icon_name, tooltip, btn_size, icon_size, fg, bg, hover_bg, false, on_click,
    )
}

/// Renders a circular Material 3 Expressive Orbit icon button with dynamic tooltip and optional continuous spin.
#[allow(clippy::too_many_arguments)]
pub fn icon_btn_dyn_tip_spin(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    tooltip: Option<SharedString>,
    btn_size: f32,
    icon_size: f32,
    fg: Hsla,
    bg: Option<Hsla>,
    hover_bg: Hsla,
    spinning: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    motion::ExpressiveIconButton {
        id: id.into(),
        icon_name,
        tooltip,
        tooltip_side: tooltip::TooltipSide::Bottom,
        btn_size,
        icon_size,
        fg,
        bg,
        hover_bg,
        spinning,
        on_click: Rc::new(on_click),
    }
    .into_any_element()
}

/// Renders a circular Material 3 Expressive Orbit icon button with explicit tooltip placement.
#[allow(clippy::too_many_arguments)]
pub fn icon_btn_tip_side(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    tooltip: impl Into<Option<&'static str>>,
    tooltip_side: tooltip::TooltipSide,
    btn_size: f32,
    icon_size: f32,
    fg: Hsla,
    bg: Option<Hsla>,
    hover_bg: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    motion::ExpressiveIconButton {
        id: id.into(),
        icon_name,
        tooltip: tooltip.into().map(SharedString::from),
        tooltip_side,
        btn_size,
        icon_size,
        fg,
        bg,
        hover_bg,
        spinning: false,
        on_click: Rc::new(on_click),
    }
    .into_any_element()
}

/// Renders an Orbit pill button (`.btn` / `.btn.primary`) with spring hover & alive icon motion.
#[allow(clippy::too_many_arguments)]
pub fn pill_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon_name: Option<&str>,
    height: f32,
    bg: Hsla,
    fg: Hsla,
    border: Option<Hsla>,
    hover_bg: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    pill_btn_spin(
        id, label, icon_name, height, bg, fg, border, hover_bg, false, on_click,
    )
}

/// Renders an Orbit pill button with optional continuous icon spin (e.g. while syncing).
#[allow(clippy::too_many_arguments)]
pub fn pill_btn_spin(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon_name: Option<&str>,
    height: f32,
    bg: Hsla,
    fg: Hsla,
    border: Option<Hsla>,
    hover_bg: Hsla,
    spinning: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    motion::ExpressivePillButton {
        id: id.into(),
        label: label.into(),
        icon_name: icon_name.map(|s| SharedString::from(s.to_owned())),
        icon_size: 15.0,
        icon_fg: None,
        height,
        pad_x: 14.0,
        gap: 6.0,
        text_size: 13.0,
        font_weight: FontWeight::MEDIUM,
        idle_radius: height * 0.5,
        hover_radius: (height * 0.36).max(11.0),
        bg,
        fg,
        hover_fg: None,
        border,
        hover_border: None,
        hover_bg,
        tooltip: None,
        enter_icon: false,
        spinning,
        on_click: Rc::new(on_click),
    }
    .into_any_element()
}

/// Returns a context-aware search bar placeholder reflecting archive, private vault, and tag scope.
#[must_use]
pub fn search_placeholder(tab: NoteTab, in_vault: bool, tag_filter: Option<&str>) -> String {
    let archived = tab == NoteTab::Archive;
    if let Some(tag) = tag_filter {
        match (archived, in_vault) {
            (true, true) => format!("Search private archive in #{tag}…"),
            (true, false) => format!("Search archive in #{tag}…"),
            (false, true) => format!("Search private notes in #{tag}…"),
            (false, false) => format!("Search in #{tag}…"),
        }
    } else {
        match (archived, in_vault) {
            (true, true) => "Search private archive…".to_owned(),
            (true, false) => "Search archive…".to_owned(),
            (false, true) => "Search private notes…".to_owned(),
            (false, false) => "Search notes…".to_owned(),
        }
    }
}

/// Returns a context-aware placeholder for an empty note body.
#[must_use]
pub const fn body_placeholder(is_private: bool) -> &'static str {
    if is_private {
        "Write something private…"
    } else {
        "What’s on your mind?"
    }
}

/// Returns a context-aware label for clearing the active tag filter in the tag menu.
#[must_use]
pub const fn all_notes_filter_label(tab: NoteTab, in_vault: bool) -> &'static str {
    match (tab, in_vault) {
        (NoteTab::Archive, true) => "All private archived notes",
        (NoteTab::Archive, false) => "All archived notes",
        (NoteTab::Active, true) => "All private notes",
        (NoteTab::Active, false) => "All notes",
    }
}

fn empty_notes_copy(
    filtered: bool,
    archived: bool,
    in_vault: bool,
    query: &str,
    tag: Option<&str>,
) -> (&'static str, String, String, &'static str) {
    if filtered {
        match (!query.is_empty(), tag) {
            (true, None) => (
                "search",
                format!("No notes matching \"{query}\""),
                "Try a different search term.".to_owned(),
                "Clear search",
            ),
            (false, Some(tag)) => (
                "tag",
                format!("No notes tagged #{tag}"),
                "Try another tag or clear the filter.".to_owned(),
                "Clear tag",
            ),
            (true, Some(_)) | (false, None) => (
                "search",
                "No matching notes".to_owned(),
                "Try another search or clear your filters.".to_owned(),
                "Clear filters",
            ),
        }
    } else if archived && in_vault {
        (
            "archive",
            "Your private archive is empty".to_owned(),
            "Private notes you archive will appear here.".to_owned(),
            "",
        )
    } else if archived {
        (
            "archive",
            "Your archive is empty".to_owned(),
            "Notes you archive will appear here.".to_owned(),
            "",
        )
    } else if in_vault {
        (
            "lock",
            "No private notes yet".to_owned(),
            "Notes you create here stay private.".to_owned(),
            "",
        )
    } else {
        (
            "file",
            "No notes yet".to_owned(),
            "What’s on your mind?".to_owned(),
            "",
        )
    }
}

/// Shared collection actions on the shelf and the compact list.
fn collection_action(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    compact: bool,
    cx: &App,
) -> Option<AnyElement> {
    let state = store.read(cx);
    let target = store.clone();
    if state.multi_mode() {
        return None;
    }
    let in_vault = state.in_vault;
    if state.tab == NoteTab::Archive {
        let height = if compact { 46. } else { 36. };
        return (!state.has_filter() && !state.notes.is_empty()).then(|| {
            motion::ExpressivePillButton {
                id: if in_vault {
                    "empty-private-archive"
                } else {
                    "empty-archive"
                }
                .into(),
                label: if in_vault {
                    "Empty private archive"
                } else {
                    "Empty archive"
                }
                .into(),
                icon_name: Some("trash".into()),
                icon_size: 16.0,
                icon_fg: None,
                height,
                pad_x: if compact { 18.0 } else { 14.0 },
                gap: 7.0,
                text_size: 13.5,
                font_weight: FontWeight::SEMIBOLD,
                idle_radius: if compact { 18.0 } else { 14.0 },
                hover_radius: height * 0.5,
                bg: theme.soft,
                fg: theme.danger,
                hover_fg: None,
                border: None,
                hover_border: None,
                hover_bg: theme.select,
                tooltip: None,
                enter_icon: true,
                spinning: false,
                on_click: Rc::new(move |_, _, cx| {
                    target.update(cx, AppStore::confirm_empty_archive);
                }),
            }
            .into_any_element()
        });
    }
    let height = if compact { 50. } else { 36. };
    Some(
        motion::ExpressivePillButton {
            id: if in_vault {
                "new-private-note"
            } else {
                "new-note"
            }
            .into(),
            label: if in_vault {
                "New private note"
            } else {
                "New note"
            }
            .into(),
            icon_name: Some("plus".into()),
            icon_size: 19.0,
            icon_fg: None,
            height,
            pad_x: if compact { 20.0 } else { 15.0 },
            gap: 8.0,
            text_size: 14.0,
            font_weight: FontWeight::SEMIBOLD,
            idle_radius: if compact { 18.0 } else { 14.0 },
            hover_radius: height * 0.5,
            bg: theme.accent,
            fg: theme.on_accent,
            hover_fg: None,
            border: None,
            hover_border: None,
            hover_bg: theme.accent_hover,
            tooltip: None,
            enter_icon: true,
            spinning: false,
            on_click: Rc::new(move |_, _, cx| {
                target.update(cx, |s, cx| s.create_note(s.in_vault, cx));
            }),
        }
        .into_any_element(),
    )
}

fn collection_tabs(
    store: &Entity<AppStore>,
    tab: NoteTab,
    on_panel: bool,
    theme: &OrbitTheme,
) -> AnyElement {
    let height = 34.0;
    let outer_r = height * 0.5;
    let idle_bg = if on_panel { theme.surface } else { theme.panel };
    let hover_idle = theme.soft;
    let active_bg = theme.select;
    let hover_active = mix_hsla(theme.select, theme.accent, 0.14);
    let (muted, accent) = (theme.muted, theme.accent);

    let mut row = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.5));

    for (idx, (target, id, label, tab_w, tip)) in [
        (
            NoteTab::Active,
            "expanded-tab-active",
            "Active",
            68.0_f32,
            "Show active notes",
        ),
        (
            NoteTab::Archive,
            "expanded-tab-archived",
            "Archived",
            84.0_f32,
            "Show archived notes",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let store_click = store.clone();
        let selected = tab == target;
        let is_first = idx == 0;
        let hover_bg = if selected { hover_active } else { hover_idle };

        row = row.child(
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .w(px(tab_w))
                .h(px(height))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(|s| s.rounded(px(10.0)))
                .orbit_tooltip(tip)
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(move |_, _, cx| {
                    store_click.update(cx, |s, cx| s.set_tab(target, cx));
                })
                .child(label)
                .with_spring(
                    id,
                    SpringAnimation::new(SpringConfig::new(720.0, 46.0, 1.0)).to(selected),
                    move |el, phase| {
                        let p = phase.0.clamp(0.0, 1.0);
                        let inner_r = 6.0 + (outer_r - 6.0) * p;
                        let left_r = if is_first { outer_r } else { inner_r };
                        let right_r = if is_first { inner_r } else { outer_r };
                        el.rounded_tl(px(left_r))
                            .rounded_bl(px(left_r))
                            .rounded_tr(px(right_r))
                            .rounded_br(px(right_r))
                            .bg(mix_hsla(idle_bg, active_bg, p))
                            .text_color(mix_hsla(muted, accent, p))
                    },
                ),
        );
    }

    row.into_any_element()
}

fn empty_notes(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    cx: &App,
    create: Option<AnyElement>,
) -> AnyElement {
    let state = store.read(cx);
    let filtered = state.has_filter();
    let archived = state.tab == NoteTab::Archive;
    let in_vault = state.in_vault;
    let query = state.search_query.trim().to_owned();
    let tag = state.tag_filter.clone();
    let (icon, title, detail, clear_label) =
        empty_notes_copy(filtered, archived, in_vault, &query, tag.as_deref());
    let store = store.clone();
    let action = if filtered {
        Some(pill_btn(
            "empty-clear",
            clear_label,
            Some("close"),
            38.0,
            theme.soft,
            theme.ink,
            None,
            theme.select,
            move |_, _, cx| store.update(cx, AppStore::clear_filters),
        ))
    } else if archived {
        None
    } else {
        create
    };
    let scope_key =
        (usize::from(in_vault) << 2) | (usize::from(archived) << 1) | usize::from(filtered);
    let icon_badge = div()
        .size(px(62.0))
        .mb(px(8.0))
        .bg(theme.select)
        .flex()
        .items_center()
        .justify_center()
        .child(orbit_icon(icon, 28.0, theme.accent))
        .with_animation(
            ("empty-notes-badge", scope_key),
            motion::entrance(260),
            |el, t| el.rounded(px(31.0 - 9.0 * t)),
        );
    div()
        .id("empty-notes")
        .debug_selector(|| "empty-notes".to_owned())
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .pb(px(28.0))
        .child(icon_badge)
        .child(
            div()
                .text_size(px(21.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_size(px(14.0))
                .text_color(theme.muted)
                .mb(px(12.0))
                .child(detail),
        )
        .when_some(action, ParentElement::child)
        .with_animation(
            ("empty-notes-enter", scope_key),
            motion::entrance(230),
            |el, t| el.relative().top(px(12.0 * (1.0 - t))).opacity(t),
        )
        .into_any_element()
}

fn menu_chevron(id: &'static str, open: bool, color: Hsla) -> impl IntoElement {
    div().w(px(15.0)).h(px(15.0)).flex_none().with_spring(
        id,
        SpringAnimation::new(SpringConfig::new(1024.0, 64.0, 1.0)).to(open),
        move |el, phase| {
            el.child(motion::render_padded_svg(
                "down",
                15.0,
                color,
                Some(gpui::Transformation::rotate(gpui::radians(
                    std::f32::consts::PI * phase.0,
                ))),
                None,
            ))
        },
    )
}

pub fn orbit_switch(
    id: impl Into<ElementId>,
    is_on: bool,
    theme: &OrbitTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (soft, muted) = (theme.soft, theme.muted);
    let (accent, on_accent) = (theme.accent, theme.on_accent);
    let id = id.into();
    div()
        .id(id.clone())
        .group("switch")
        .w(px(46.0))
        .h(px(28.0))
        .rounded_full()
        .border_2()
        .flex()
        .items_center()
        .flex_none()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx);
        })
        .with_spring(
            id,
            SpringAnimation::new(SpringConfig::new(1024.0, 64.0, 1.0)).to(is_on),
            move |track, phase| {
                let p = phase.0.clamp(0.0, 1.0);
                // Both thumb sizes stay centered on the circular ends of the track.
                let center = px(12.0 + 18.0 * phase.0);
                let radius = px(7.0 + 3.5 * phase.0);
                track
                    .bg(mix_hsla(soft, accent, p))
                    .border_color(mix_hsla(muted, accent, p))
                    .child(
                        div()
                            .id("thumb")
                            .relative()
                            .left(center - radius)
                            .size(radius * 2.0)
                            .rounded_full()
                            .bg(mix_hsla(muted, on_accent, p))
                            .group_hover("switch", move |s| {
                                s.left(center - radius - px(1.0))
                                    .size(radius * 2.0 + px(2.0))
                            })
                            .group_active("switch", move |s| {
                                s.left(center - px(12.0)).size(px(24.0))
                            }),
                    )
            },
        )
        .into_any_element()
}

pub fn orbit_switch_disabled(
    id: impl Into<ElementId>,
    is_on: bool,
    tooltip: impl Into<SharedString>,
    theme: &OrbitTheme,
) -> AnyElement {
    let (soft, muted) = (theme.soft, theme.muted);
    let (accent, on_accent) = (theme.accent, theme.on_accent);
    let center = if is_on { px(30.0) } else { px(12.0) };
    let radius = if is_on { px(10.5) } else { px(7.0) };
    let id_el = id.into();
    let id_debug = id_el.to_string();
    div()
        .id(id_el)
        .debug_selector(move || id_debug.clone())
        .w(px(46.0))
        .h(px(28.0))
        .rounded_full()
        .border_2()
        .bg(if is_on { accent } else { soft })
        .border_color(if is_on { accent } else { muted })
        .opacity(0.42)
        .flex()
        .items_center()
        .flex_none()
        .cursor_default()
        .orbit_tooltip(tooltip)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .relative()
                .left(center - radius)
                .size(radius * 2.0)
                .rounded_full()
                .bg(if is_on { on_accent } else { muted }),
        )
        .into_any_element()
}

/// Suppresses the native snapping editor caret ONLY while the smooth-caret-owned body editor is
/// focused with an empty selection and Smooth Typing is enabled. Every other input (Search, Title,
/// Tag, Settings, Modals, or range selections) keeps its crisp native Orbit caret.
pub fn sync_smooth_caret_theme(
    smooth_typing: bool,
    editor: &Entity<EditorState>,
    editor_mode: EditorViewMode,
    has_dialog: bool,
    theme: &OrbitTheme,
    window: &Window,
    cx: &mut App,
) {
    let editor_state = editor.read(cx);
    let suppress_native = smooth_typing
        && !cx.reduce_motion()
        && editor_mode == EditorViewMode::Edit
        && !has_dialog
        && editor_state.focus_handle(cx).is_focused(window)
        && editor_state.selected_range().is_empty();
    // Note: `gpui-base` treats `alpha == 0.0` as unset and falls back to foreground; `0.001`
    // passes the non-zero check while quantizing to 0/255 alpha (completely invisible).
    Theme::global_mut(cx).colors.caret = if suppress_native {
        gpui::hsla(0.0, 0.0, 0.0, 0.001)
    } else {
        theme.accent
    };
}

/// Material 3 Expressive single-select Connected Button Group for `Edit | Preview`
/// (with solid accent active fill for crisp contrast on both normal and Private Vault strips,
/// swapping cleanly into the flat `"Resolving conflict"` pill during conflict resolution).
fn render_mode_toggle(
    store: &Entity<AppStore>,
    mode: EditorViewMode,
    theme: &OrbitTheme,
    compact: bool,
    tinted_surface: bool,
) -> AnyElement {
    let height = if compact { 33.0 } else { 36.0 };
    if mode == EditorViewMode::ResolveConflict {
        let pill_bg = if tinted_surface {
            theme.surface.opacity(0.76)
        } else {
            theme.warn_bg
        };
        return div()
            .flex_none()
            .h(px(height))
            .px(px(14.0))
            .rounded_full()
            .bg(pill_bg)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.warn)
            .child("Resolving conflict")
            .into_any_element();
    }

    let outer_r = height * 0.5;
    let base_pad = if compact { 14.0 } else { 18.0 };
    let idle_bg = if tinted_surface {
        theme.surface.opacity(0.68)
    } else {
        theme.panel
    };
    let hover_idle = theme.soft;
    let active_bg = theme.accent;
    let hover_active = theme.accent_hover;
    let (muted, on_accent) = (theme.muted, theme.on_accent);

    let mut row = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.5));

    for (idx, (target, id, label)) in [
        (EditorViewMode::Edit, "mode-seg-edit", "Edit"),
        (EditorViewMode::Preview, "mode-seg-preview", "Preview"),
    ]
    .into_iter()
    .enumerate()
    {
        let store_click = store.clone();
        let selected = mode == target;
        let is_first = idx == 0;
        let hover_bg = if selected { hover_active } else { hover_idle };

        row = row.child(
            div()
                .id(id)
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .active(|s| s.rounded(px(10.0)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    store_click.update(cx, |s, cx| s.set_editor_mode(target, cx));
                })
                .child(label)
                .with_spring(
                    id,
                    SpringAnimation::new(SpringConfig::new(720.0, 46.0, 1.0)).to(selected),
                    move |el, phase| {
                        let p = phase.0.clamp(0.0, 1.0);
                        let inner_r = 6.0 + (outer_r - 6.0) * p;
                        let left_r = if is_first { outer_r } else { inner_r };
                        let right_r = if is_first { inner_r } else { outer_r };
                        el.px(px(base_pad + 2.5 * p))
                            .rounded_tl(px(left_r))
                            .rounded_bl(px(left_r))
                            .rounded_tr(px(right_r))
                            .rounded_br(px(right_r))
                            .bg(mix_hsla(idle_bg, active_bg, p))
                            .text_color(mix_hsla(muted, on_accent, p))
                    },
                ),
        );
    }

    row.into_any_element()
}

/// Returns the active formatting flags at the current cursor/selection in `editor`.
#[must_use]
pub fn active_formats_for_editor(editor: &Entity<EditorState>, cx: &App) -> ActiveFormats {
    let state = editor.read(cx);
    let text = state.value();
    let sel = state.selected_range();
    detect_active_formats(&text, sel)
}

/// Clamps a GPUI pixel coordinate into a compact `i16` for cursor-anchored context menus.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn px_to_i16(coord: gpui::Pixels) -> i16 {
    let raw: f32 = coord.into();
    raw.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}

/// Replaces `gpui-component`'s default IDE right-click menu on a single-line [`Input`] with
/// `AeroNote`'s Material 3 Expressive text context menu (`Cut` / `Copy` / `Paste` / `Select all`).
pub fn bind_input_context_menu(
    input: gpui_component::input::Input,
    state: &Entity<InputState>,
    store: &Entity<AppStore>,
) -> gpui_component::input::Input {
    let state = state.clone();
    let store = store.clone();
    input.context_menu(move |menu, window, cx| {
        let pos = window.mouse_position();
        let coords = (px_to_i16(pos.x), px_to_i16(pos.y));
        let (focus, has_selection, has_text) = {
            let st = state.read(cx);
            (
                st.focus_handle(cx),
                !st.selected_range().is_empty(),
                !st.value().is_empty(),
            )
        };
        store.update(cx, |s, cx| {
            s.open_text_context_menu(coords, focus, has_selection, has_text, false, cx);
        });
        menu
    })
}

/// Replaces `gpui-component`'s default IDE right-click menu on the Markdown [`Editor`] with
/// `AeroNote`'s Material 3 Expressive editor context menu.
pub fn bind_editor_context_menu(
    editor: gpui_component::input::Editor,
    state: &Entity<EditorState>,
    store: &Entity<AppStore>,
) -> gpui_component::input::Editor {
    let state = state.clone();
    let store = store.clone();
    editor.context_menu(move |menu, window, cx| {
        let pos = window.mouse_position();
        let coords = (px_to_i16(pos.x), px_to_i16(pos.y));
        let (focus, has_selection, has_text) = {
            let st = state.read(cx);
            (
                st.focus_handle(cx),
                !st.selected_range().is_empty(),
                !st.value().is_empty(),
            )
        };
        store.update(cx, |s, cx| {
            s.open_text_context_menu(coords, focus, has_selection, has_text, true, cx);
        });
        menu
    })
}

/// Returns `Some(caption)` only when an image's alt text looks like a meaningful human caption
/// rather than a generic auto-pasted label or raw filename (`image`, `pasted-*`, `Screenshot_*`).
#[must_use]
pub fn meaningful_image_caption(alt: &str) -> Option<&str> {
    let trimmed = alt.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "image" | "img" | "photo" | "picture" | "pasted image" | "screenshot"
    ) {
        return None;
    }
    if [
        "pasted-",
        "pasted_",
        "img_",
        "img-",
        "pxl_",
        "screenshot_",
        "screenshot-",
        "uploaded_media_",
        "image-",
        "image_",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
    {
        return None;
    }
    if [".png", ".jpg", ".jpeg", ".webp", ".gif"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        return None;
    }
    Some(trimmed)
}

/// Renders a borderless Material 3 Expressive filled tonal text field:
/// soft tonal container at rest (zero wireframe border) with a crisp accent focus ring while typing.
pub fn orbit_text_field(
    input: &Entity<InputState>,
    prefix: Option<&'static str>,
    height: f32,
    theme: &OrbitTheme,
    store: &Entity<AppStore>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    div()
        .w_full()
        .h(px(height))
        .px(px(14.0))
        .rounded(px(if focused { 12.0 } else { 18.0 }))
        .bg(theme.soft)
        .border_2()
        .border_color(if focused {
            theme.accent
        } else {
            gpui::transparent_black()
        })
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .when_some(prefix, |el, p| {
            el.child(
                div()
                    .font_family(FONT_DISPLAY)
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if focused { theme.accent } else { theme.muted })
                    .child(p),
            )
        })
        .child(
            div().flex_1().min_w_0().child(bind_input_context_menu(
                gpui_component::input::Input::new(input)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .cleanable(false)
                    .px_0()
                    .py_0()
                    .text_size(px(13.5))
                    .text_color(theme.ink),
                input,
                store,
            )),
        )
        .into_any_element()
}

/// Callback invoked with `&mut App` from reusable Orbit UI chips/buttons.
pub type AppCallback = Rc<dyn Fn(&mut App)>;

/// Renders an expressive Orbit note tag pill with a semantic color dot, `#label`, and dedicated
/// hoverable `×` remove action matching the polish of Orbit switches and dropdowns.
#[allow(clippy::too_many_arguments)]
pub fn render_editor_tag_chip(
    id_prefix: &'static str,
    idx: usize,
    tag: &str,
    theme: &OrbitTheme,
    on_filter: Option<AppCallback>,
    on_remove: AppCallback,
) -> AnyElement {
    let dot_color = theme.tag_fg(tag);
    let hover_chip = theme.select;
    let hover_rm = theme.hover;
    let fg = theme.ink;
    let muted = theme.muted;

    div()
        .id((id_prefix, idx))
        .h(px(28.0))
        .pl(px(10.0))
        .pr(px(5.0))
        .rounded_full()
        .bg(theme.panel)
        .border_1()
        .border_color(theme.line)
        .text_color(fg)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .font_family(FONT_DISPLAY)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .when_some(on_filter, |el, cb| {
            el.cursor_pointer()
                .hover(move |s| s.bg(hover_chip))
                .orbit_tooltip("Filter by tag")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| cb(cx))
        })
        .child(
            div()
                .w(px(7.0))
                .h(px(7.0))
                .rounded_full()
                .bg(dot_color)
                .flex_none(),
        )
        .child(format!("#{tag}"))
        .child(icon_btn_tip(
            (id_prefix, 10_000 + idx),
            "close",
            "Remove tag",
            18.0,
            10.0,
            muted,
            None,
            hover_rm,
            move |_, _, cx| {
                cx.stop_propagation();
                on_remove(cx);
            },
        ))
        .into_any_element()
}

/// Renders a selectable preview note title participating in window-scoped text selection
/// (`document_order = 0`) so dragging from the title into the body copies cleanly as one document.
pub fn render_selectable_preview_title(
    note_id: NoteId,
    title: impl Into<SharedString>,
    theme: &OrbitTheme,
) -> SelectableText {
    SelectableText::new(
        SharedString::from(format!("md-title-{note_id}")),
        title.into(),
    )
    .document_order(0)
    .selection_color(theme.accent.opacity(0.28))
}

/// Clears any active preview text selection (e.g. on note switch, mode toggle, or Escape).
pub fn clear_preview_selection(window: &mut Window, cx: &mut App) {
    TextSelection::clear(window, cx);
}

/// Returns `true` when the window currently has an active preview text selection.
#[must_use]
pub fn has_preview_selection(window: &mut Window, cx: &mut App) -> bool {
    TextSelection::has_selection(window, cx)
}

/// Returns the currently selected preview text (empty when nothing is highlighted).
#[must_use]
pub fn preview_selected_text(window: &mut Window, cx: &mut App) -> String {
    TextSelection::selected_text(window, cx)
}

/// Selects all selectable preview text currently rendered in the window.
pub fn select_all_preview_text(window: &mut Window, cx: &mut App) {
    TextSelection::select_all(window, cx);
}

/// Renders rich interactive Orbit Markdown blocks (headings, selectable inline styled paragraphs,
/// bullets, clickable circular `.todoBox` checkboxes with selectable labels, inline local/encrypted
/// images with click-to-zoom, accent blockquotes, and syntax-highlighted fenced code blocks).
pub fn render_markdown_preview(
    note_id: NoteId,
    body: &str,
    theme: &OrbitTheme,
    compact: bool,
    store: &Entity<AppStore>,
    cx: &App,
) -> Div {
    render_markdown_preview_inner(note_id, body, theme, compact, false, 0, store, cx)
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn render_markdown_preview_inner(
    note_id: NoteId,
    body: &str,
    theme: &OrbitTheme,
    compact: bool,
    read_only: bool,
    id_salt: usize,
    store: &Entity<AppStore>,
    cx: &App,
) -> Div {
    let blocks = parse_markdown_blocks(body);
    let prose_size = if compact { 14.5 } else { 16.0 };

    if blocks.is_empty() {
        if read_only {
            return div().w_full();
        }
        return div()
            .text_size(px(prose_size))
            .text_color(theme.muted)
            .font_family(FONT_DISPLAY)
            .child("Empty note");
    }

    let mut container = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(if compact { 8.0 } else { 11.0 }))
        .font_family(FONT_DISPLAY)
        .text_color(theme.ink);

    let mut next_order = (id_salt as u64).saturating_mul(10_000).saturating_add(1);
    let mut take_order = || {
        let cur = next_order;
        next_order = next_order.saturating_add(1);
        cur
    };

    for (raw_idx, block) in blocks.into_iter().enumerate() {
        let block_idx = id_salt.saturating_mul(10_000).saturating_add(raw_idx);
        let text_id = SharedString::from(format!("md-sel-{note_id}-{block_idx}"));
        match block {
            MdBlock::Blank => {
                container = container.child(div().h(px(if compact { 15.0 } else { 14.0 })));
            }
            MdBlock::Heading { level, text } => {
                let sz = match (level, compact) {
                    (1, false) => 30.0,
                    (1, true) | (2, false) => 24.0,
                    (2, true) => 20.0,
                    (_, false) => 18.0,
                    (_, true) => 16.5,
                };
                container = container.child(
                    div()
                        .pt(px(if block_idx == 0 { 0.0 } else { 8.0 }))
                        .text_size(px(sz))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.ink)
                        .line_height(px(sz * 1.25))
                        .cursor(CursorStyle::IBeam)
                        .child(render_selectable_inline_text(
                            text_id,
                            take_order(),
                            parse_inline_spans(&text),
                            theme.ink,
                            false,
                            theme,
                        )),
                );
            }
            MdBlock::Paragraph { spans } => {
                container = container.child(render_inline_row(
                    text_id,
                    take_order(),
                    spans,
                    prose_size,
                    theme,
                ));
            }
            MdBlock::Bullet { spans } => {
                container = container.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(10.0))
                        .pl(px(4.0))
                        .child(
                            div()
                                .text_size(px(prose_size))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.accent)
                                .child("•"),
                        )
                        .child(div().flex_1().min_w_0().child(render_inline_row(
                            text_id,
                            take_order(),
                            spans,
                            prose_size,
                            theme,
                        ))),
                );
            }
            MdBlock::OrderedItem { number, spans } => {
                container = container.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(8.0))
                        .pl(px(4.0))
                        .child(
                            div()
                                .min_w(px(20.0))
                                .text_size(px(prose_size))
                                .line_height(px(prose_size * 1.6))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.accent)
                                .flex_none()
                                .child(format!("{number}.")),
                        )
                        .child(div().flex_1().min_w_0().child(render_inline_row(
                            text_id,
                            take_order(),
                            spans,
                            prose_size,
                            theme,
                        ))),
                );
            }
            MdBlock::Checklist {
                index,
                checked,
                text,
            } => {
                let store_click = store.clone();
                let box_sz = if compact { 18.0 } else { 19.0 };
                let accent = theme.accent;
                let accent_clear = accent.opacity(0.0);
                let muted = theme.muted;
                let on_accent = theme.on_accent;
                let hover_bg = theme.hover;
                let press_bg = theme.select;

                let checkbox = div()
                    .w(px(box_sz))
                    .h(px(box_sz))
                    .border_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .with_spring(
                        ("md-task-box", block_idx),
                        SpringAnimation::new(SpringConfig::new(760.0, 40.0, 1.0)).to(checked),
                        move |el, phase| {
                            let p = phase.0.clamp(0.0, 1.0);
                            // Subtle mid-flight squircle bounce while settling cleanly as a circle.
                            let bounce = 4.0 * p * (1.0 - p);
                            let radius = (box_sz * 0.5) - 3.0 * bounce;
                            el.rounded(px(radius))
                                .border_color(mix_hsla(muted, accent, p))
                                .bg(mix_hsla(accent_clear, accent, p))
                                .when(p > 0.02, |el| {
                                    let sc = 0.80 + 0.20 * p;
                                    let rot = -0.35 * (1.0 - p);
                                    el.child(motion::render_padded_svg(
                                        "check",
                                        11.0,
                                        on_accent,
                                        Some(
                                            gpui::Transformation::scale(gpui::size(sc, sc))
                                                .with_rotation(gpui::radians(rot))
                                                .with_alpha(p),
                                        ),
                                        None,
                                    ))
                                })
                        },
                    );

                // Toggle strictly on the checkbox target so dragging checklist text selects
                // cleanly without accidentally checking/unchecking the task.
                let checkbox_target = div()
                    .id(("md-task", block_idx))
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .when(!read_only, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .active(move |s| s.bg(press_bg).rounded(px(8.0)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                store_click.update(cx, |s, cx| {
                                    s.toggle_checklist_item(note_id, index, cx);
                                });
                            })
                    })
                    .child(checkbox);

                container = container.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(6.0))
                        .py(px(1.0))
                        .child(checkbox_target)
                        .child(div().flex_1().min_w_0().child(render_inline_row_colored(
                            text_id,
                            take_order(),
                            parse_inline_spans(&text),
                            prose_size,
                            if checked { theme.muted } else { theme.ink },
                            checked,
                            theme,
                        ))),
                );
            }
            MdBlock::Image { alt, path } => {
                let loaded = store.read(cx).load_preview_image_info(&path);
                let card = match loaded {
                    Ok(info) => {
                        let store_ctx = store.clone();
                        let store_copy = store.clone();
                        let store_save = store.clone();
                        let store_open = store.clone();
                        let ctx_path = path.clone();
                        let ctx_alt = alt.clone();
                        let copy_path = path.clone();
                        let save_path = path.clone();
                        let save_alt = alt.clone();
                        let open_path = path.clone();
                        let is_private = info.is_private;
                        let caption = meaningful_image_caption(&alt).map(ToOwned::to_owned);
                        let meta_label = {
                            let size_str = format_byte_size(info.byte_len);
                            match info.dimensions {
                                Some((w, h)) => {
                                    format!("{} · {w}×{h} · {size_str}", info.format_label)
                                }
                                None => format!("{} · {size_str}", info.format_label),
                            }
                        };
                        let open_hover_bg = theme.accent_hover;
                        let max_h = if compact { 240.0_f32 } else { 440.0_f32 };
                        let min_card_w = if compact { 240.0_f32 } else { 320.0_f32 };

                        // Compute aspect-locked media frame so GPUI's `img` never allocates
                        // empty letterbox bars above or below wide/tall images.
                        let (card_max_w, media_frame): (Option<f32>, AnyElement) =
                            if let Some((nat_w, nat_h)) = info.dimensions {
                                let nw = f32::from(
                                    u16::try_from(nat_w.min(u32::from(u16::MAX)))
                                        .unwrap_or(u16::MAX),
                                );
                                let nh = f32::from(
                                    u16::try_from(nat_h.min(u32::from(u16::MAX)))
                                        .unwrap_or(u16::MAX),
                                );
                                let ratio = (nw / nh).max(0.05);
                                let natural_fit_w = nw.min(max_h * ratio);
                                let card_w = natural_fit_w.max(min_card_w);
                                let frame = div()
                                    .w_full()
                                    .flex()
                                    .justify_center()
                                    .bg(theme.soft.opacity(0.45))
                                    .child(
                                        div()
                                            .w_full()
                                            .max_w(px(natural_fit_w))
                                            .aspect_ratio(ratio)
                                            .overflow_hidden()
                                            .child(
                                                img(info.image)
                                                    .size_full()
                                                    .object_fit(ObjectFit::Contain),
                                            ),
                                    )
                                    .into_any_element();
                                (Some(card_w), frame)
                            } else {
                                let frame = div()
                                    .w_full()
                                    .overflow_hidden()
                                    .child(
                                        img(info.image)
                                            .max_w_full()
                                            .max_h(px(max_h))
                                            .object_fit(ObjectFit::Contain),
                                    )
                                    .into_any_element();
                                (None, frame)
                            };

                        // Single unified Material 3 Expressive bottom bar: info on left, actions on right.
                        let bottom_bar = div()
                            .w_full()
                            .px(px(12.0))
                            .py(px(8.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .when_some(caption, |el, text| {
                                        el.child(
                                            div()
                                                .truncate()
                                                .font_family(FONT_DISPLAY)
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.ink)
                                                .child(text),
                                        )
                                    })
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.0))
                                            .text_color(theme.muted)
                                            .child(meta_label),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .when(!is_private, |el| {
                                        el.child(motion::ExpressivePillButton {
                                            id: ("md-img-open", block_idx).into(),
                                            label: "Open".into(),
                                            icon_name: Some("external-link".into()),
                                            icon_size: 13.5,
                                            icon_fg: None,
                                            height: 30.0,
                                            pad_x: 11.0,
                                            gap: 5.0,
                                            text_size: 12.0,
                                            font_weight: FontWeight::SEMIBOLD,
                                            idle_radius: 15.0,
                                            hover_radius: 11.0,
                                            bg: theme.accent,
                                            fg: theme.on_accent,
                                            hover_fg: None,
                                            border: None,
                                            hover_border: None,
                                            hover_bg: open_hover_bg,
                                            tooltip: Some("Open in image viewer".into()),
                                            enter_icon: false,
                                            spinning: false,
                                            on_click: Rc::new(move |_, _, cx| {
                                                cx.stop_propagation();
                                                store_open.update(cx, |s, cx| {
                                                    s.open_image_externally(&open_path, cx);
                                                });
                                            }),
                                        })
                                    })
                                    .child(icon_btn_tip(
                                        ("md-img-copy", block_idx),
                                        "copy",
                                        "Copy image",
                                        30.0,
                                        14.5,
                                        theme.ink,
                                        Some(theme.soft),
                                        theme.select,
                                        move |_, _, cx| {
                                            cx.stop_propagation();
                                            store_copy.update(cx, |s, cx| {
                                                s.copy_image_to_clipboard(&copy_path, cx);
                                            });
                                        },
                                    ))
                                    .child(icon_btn_tip(
                                        ("md-img-save", block_idx),
                                        "download",
                                        "Save image as…",
                                        30.0,
                                        14.5,
                                        theme.ink,
                                        Some(theme.soft),
                                        theme.select,
                                        move |_, _, cx| {
                                            cx.stop_propagation();
                                            store_save.update(cx, |s, cx| {
                                                s.save_image_as(&save_path, &save_alt, cx);
                                            });
                                        },
                                    )),
                            );

                        div()
                            .id(("md-image-wrap", block_idx))
                            .w_full()
                            .my(px(6.0))
                            .flex()
                            .flex_row()
                            .child(
                                div()
                                    .id(("md-image", block_idx))
                                    .w_full()
                                    .when_some(card_max_w, |el, w| el.max_w(px(w)))
                                    .rounded(px(20.0))
                                    .bg(theme.panel)
                                    .overflow_hidden()
                                    .on_mouse_down(MouseButton::Right, move |ev, _, cx| {
                                        cx.stop_propagation();
                                        let pos =
                                            (px_to_i16(ev.position.x), px_to_i16(ev.position.y));
                                        store_ctx.update(cx, |s, cx| {
                                            s.open_image_context_menu(
                                                pos,
                                                ctx_path.clone(),
                                                ctx_alt.clone(),
                                                cx,
                                            );
                                        });
                                    })
                                    .flex()
                                    .flex_col()
                                    .child(media_frame)
                                    .child(bottom_bar),
                            )
                    }
                    Err(reason) => div()
                        .id(("md-image-missing", block_idx))
                        .w_full()
                        .my(px(4.0))
                        .px(px(14.0))
                        .py(px(12.0))
                        .rounded(px(18.0))
                        .bg(theme.panel)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(orbit_icon("image", 18.0, theme.muted))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.ink)
                                        .truncate()
                                        .child(if alt.trim().is_empty() { path } else { alt }),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.muted)
                                        .child(reason),
                                ),
                        ),
                };
                container = container.child(card);
            }
            MdBlock::Blockquote { text } => {
                container = container.child(
                    div()
                        .my(px(4.0))
                        .pl(px(18.0))
                        .py(px(4.0))
                        .border_l_3()
                        .border_color(theme.accent)
                        .text_size(px(if compact { 16.0 } else { 19.0 }))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.accent)
                        .cursor(CursorStyle::IBeam)
                        .child(render_selectable_inline_text(
                            text_id,
                            take_order(),
                            parse_inline_spans(&text),
                            theme.accent,
                            false,
                            theme,
                        )),
                );
            }
            MdBlock::CodeBlock { lang, code } => {
                let store_copy = store.clone();
                let store_code_ctx = store.clone();
                let code_for_copy = code.clone();
                let code_for_ctx = code.clone();
                let mut full_code = String::with_capacity(code.len() + 16);
                let mut highlights = Vec::new();
                for (line_idx, line) in code.lines().enumerate() {
                    if line_idx > 0 {
                        full_code.push('\n');
                    }
                    let tokens = tokenize_code_line(line);
                    for (kind, text) in tokens {
                        let start = full_code.len();
                        full_code.push_str(&text);
                        let end = full_code.len();
                        if kind != CodeTokenKind::Plain && end > start {
                            let color = match kind {
                                CodeTokenKind::Key => theme.code_key,
                                CodeTokenKind::Value => theme.code_value,
                                CodeTokenKind::Command => theme.code_command,
                                CodeTokenKind::Identifier => theme.code_identifier,
                                CodeTokenKind::Plain => theme.ink,
                            };
                            highlights.push((
                                start..end,
                                HighlightStyle {
                                    color: Some(color),
                                    ..HighlightStyle::default()
                                },
                            ));
                        }
                    }
                }
                if full_code.is_empty() {
                    full_code.push(' ');
                }

                let is_copied = store.read(cx).is_code_block_copied(note_id, block_idx);
                let lang_label = if lang.trim().is_empty() {
                    "Code".to_owned()
                } else {
                    lang
                };
                let copy_soft = theme.soft;
                let copy_select = theme.select;
                let copy_idle_ink = theme.ink;
                let copy_active_ink = theme.accent;
                let copy_hover_bg = theme.select;
                let copy_hover_ink = theme.accent;

                let code_lines = div()
                    .id(("code-scroll", block_idx))
                    .w_full()
                    .overflow_x_scroll()
                    .px(px(14.0))
                    .py(px(12.0))
                    .font_family(FONT_MONO)
                    .text_size(px(13.0))
                    .line_height(px(20.5))
                    .text_color(theme.ink)
                    .whitespace_nowrap()
                    .cursor(CursorStyle::IBeam)
                    .child(
                        SelectableText::new(text_id, full_code)
                            .document_order(take_order())
                            .highlights(highlights)
                            .selection_color(theme.accent.opacity(0.28)),
                    );

                container = container.child(
                    div()
                        .w_full()
                        .my(px(6.0))
                        .p(px(6.0))
                        .rounded(px(18.0))
                        .bg(theme.panel)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .when(!read_only, |el| {
                            el.on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                                cx.stop_propagation();
                                let pos = (px_to_i16(ev.position.x), px_to_i16(ev.position.y));
                                let selected = preview_selected_text(window, cx);
                                store_code_ctx.update(cx, |s, cx| {
                                    s.open_preview_context_menu(
                                        pos,
                                        selected,
                                        Some(code_for_ctx.clone()),
                                        cx,
                                    );
                                });
                            })
                        })
                        .child(
                            div()
                                .w_full()
                                .px(px(6.0))
                                .pt(px(2.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .h(px(24.0))
                                        .px(px(9.0))
                                        .rounded_full()
                                        .bg(theme.soft)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.muted)
                                        .child(orbit_icon("code", 13.0, theme.accent))
                                        .child(lang_label),
                                )
                                .child(
                                    div()
                                        .id(("copy-code", block_idx))
                                        .h(px(26.0))
                                        .px(px(10.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .font_family(FONT_DISPLAY)
                                        .hover(move |s| {
                                            s.bg(copy_hover_bg).text_color(copy_hover_ink)
                                        })
                                        .active(|s| s.rounded(px(9.0)))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(move |_, _, cx| {
                                            store_copy.update(cx, |s, cx| {
                                                s.copy_code_block(
                                                    note_id,
                                                    block_idx,
                                                    code_for_copy.clone(),
                                                    cx,
                                                );
                                            });
                                        })
                                        .with_spring(
                                            ("copy-code-spring", block_idx),
                                            SpringAnimation::new(SpringConfig::new(
                                                760.0, 44.0, 1.0,
                                            ))
                                            .to(is_copied),
                                            move |btn, phase| {
                                                let p = phase.0.clamp(0.0, 1.0);
                                                let fg =
                                                    mix_hsla(copy_idle_ink, copy_active_ink, p);
                                                btn.rounded(px(13.0 - 4.0 * p))
                                                    .bg(mix_hsla(copy_soft, copy_select, p))
                                                    .text_color(fg)
                                                    .child(motion::AliveSwapIcon {
                                                        id: ("copy-code-icon", block_idx).into(),
                                                        icon_name: if is_copied {
                                                            "check"
                                                        } else {
                                                            "copy"
                                                        },
                                                        size_px: 13.0,
                                                        color: fg,
                                                        spinning: false,
                                                    })
                                                    .child(if is_copied {
                                                        "Copied"
                                                    } else {
                                                        "Copy"
                                                    })
                                            },
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .rounded(px(13.0))
                                .bg(theme.code_bg)
                                .overflow_hidden()
                                .child(code_lines),
                        ),
                );
            }
        }
    }

    container
}

/// Renders the inline conflict resolver: unchanged text alongside selectable per-device
/// cards for each conflicting section.
#[allow(clippy::too_many_lines)]
fn render_inline_conflict_preview(
    conflict: &InlineConflictState,
    theme: &OrbitTheme,
    dark: bool,
    compact: bool,
    store: &Entity<AppStore>,
) -> Div {
    let mut col = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(if compact { 10.0 } else { 12.0 }))
        .font_family(FONT_DISPLAY)
        .text_color(theme.ink);

    for segment in &conflict.view.segments {
        match segment {
            InlineConflictSegment::Unchanged { markdown } => {
                if !markdown.trim().is_empty() {
                    col = col.child(div().w_full().cursor_default().child(markdown.clone()));
                }
            }
            InlineConflictSegment::Conflict {
                group_index,
                variants,
            } => {
                let g_idx = *group_index as usize;
                let mut stack = div().w_full().flex().flex_col().gap(px(6.0));
                for (v_idx, variant) in variants.iter().enumerate() {
                    let selected = conflict
                        .selections
                        .get(g_idx)
                        .and_then(|g| g.get(v_idx).copied())
                        .unwrap_or(variant.default_selected);
                    let colors = OrbitTheme::conflict_device_colors(variant.device_index, dark);
                    let hover_bg = if selected {
                        Hsla {
                            l: if dark {
                                (colors.bg_selected.l + 0.04).min(1.0)
                            } else {
                                (colors.bg_selected.l - 0.035).max(0.0)
                            },
                            a: if dark {
                                (colors.bg_selected.a + 0.08).min(1.0)
                            } else {
                                colors.bg_selected.a
                            },
                            ..colors.bg_selected
                        }
                    } else {
                        colors.bg_selected
                    };
                    let store_toggle = store.clone();
                    let variant_md = variant.lines.join("\n");
                    let card_id = g_idx.saturating_mul(100).saturating_add(v_idx);
                    let check_sz = if compact { 18.0 } else { 19.0 };
                    let fg = colors.fg;
                    let fg_clear = fg.opacity(0.0);
                    let fg_idle = fg.opacity(0.72);
                    let surface = theme.surface;

                    let selection_box = div()
                        .w(px(check_sz))
                        .h(px(check_sz))
                        .border_2()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_none()
                        .with_spring(
                            ("conflict-check", card_id),
                            SpringAnimation::new(SpringConfig::new(760.0, 38.0, 1.0)).to(selected),
                            move |el, phase| {
                                let p = phase.0.clamp(0.0, 1.0);
                                el.rounded(px(5.0 + 1.5 * p))
                                    .border_color(mix_hsla(fg_idle, fg, p))
                                    .bg(mix_hsla(fg_clear, fg, p))
                                    .when(p > 0.02, |el| {
                                        el.child(
                                            div()
                                                .opacity(p)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(orbit_icon("check", 11.5, surface)),
                                        )
                                    })
                            },
                        );

                    stack = stack.child(
                        div()
                            .id(("conflict-variant", card_id))
                            .w_full()
                            .px(px(if compact { 12.0 } else { 14.0 }))
                            .py(px(if compact { 10.0 } else { 11.0 }))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).opacity(0.96))
                            .active(|s| s.rounded(px(9.0)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                store_toggle.update(cx, |s, cx| {
                                    s.toggle_inline_conflict_variant(g_idx, v_idx, cx);
                                });
                            })
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(colors.fg)
                                            .child(variant.device_label.clone()),
                                    )
                                    .child(selection_box),
                            )
                            .child(div().w_full().child(if variant_md.is_empty() {
                                "(Delete this section)".to_owned()
                            } else {
                                variant_md
                            }))
                            .with_spring(
                                ("conflict-card", card_id),
                                SpringAnimation::new(SpringConfig::new(680.0, 42.0, 1.0))
                                    .to(selected),
                                move |el, phase| {
                                    let p = phase.0.clamp(0.0, 1.0);
                                    el.rounded(px(12.0 + 8.0 * p))
                                        .bg(mix_hsla(colors.bg, colors.bg_selected, p))
                                        .opacity(0.66 + 0.34 * p)
                                },
                            ),
                    );
                }
                col = col.child(stack);
            }
        }
    }

    col
}

fn resolver_keys(
    keys: Entity<AppStore>,
    compact: bool,
) -> impl Fn(&gpui::KeyDownEvent, &mut Window, &mut App) {
    move |event, window, cx| {
        use crate::windows::WindowController;
        let modifiers = event.keystroke.modifiers;
        let ctrl = modifiers.control || modifiers.platform;
        match event.keystroke.key.as_str() {
            "escape" => keys.update(cx, AppStore::cancel_resolve_conflict),
            "l" if ctrl && keys.read(cx).vault_unlocked => {
                keys.update(cx, AppStore::lock_vault);
            }
            "e" if ctrl && cx.has_global::<WindowController>() => {
                if compact {
                    WindowController::switch_to_expanded(window, cx);
                } else {
                    WindowController::switch_to_compact(window, cx);
                }
            }
            _ => {}
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

fn resolver(
    store: &Entity<AppStore>,
    compact: bool,
    window: &Window,
    fallback: &gpui::FocusHandle,
    cx: &App,
) -> Option<AnyElement> {
    let state = store.read(cx);
    let conflict = state.inline_conflict.as_ref()?;
    let theme = state.theme();
    let title = state.note_display_title(conflict.view.note_id);
    let cancel = store.clone();
    let save = store.clone();
    let header = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .py(px(12.))
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
        .when(compact, |el| {
            el.child(pill_btn(
                "resolver-back",
                "Back",
                Some("left"),
                38.,
                theme.soft,
                theme.ink,
                None,
                theme.select,
                move |_, _, cx| cancel.update(cx, AppStore::cancel_resolve_conflict),
            ))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .when(compact, |el| {
            el.child(pill_btn(
                "resolver-save",
                "Save",
                Some("check"),
                38.,
                theme.accent,
                theme.on_accent,
                None,
                theme.accent_hover,
                move |_, _, cx| save.update(cx, AppStore::save_resolve_conflict),
            ))
        });
    let pane = div()
        .id("resolver-body")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(18.))
        .pb(px(24.))
        .child(
            div()
                .max_w(px(800.))
                .mx_auto()
                .child(render_inline_conflict_preview(
                    conflict,
                    &theme,
                    state.is_dark(),
                    compact,
                    store,
                )),
        );
    // Keep the focused editor's handle in the dispatch tree while its input is hidden.
    // Escape and layout shortcuts still work, and Cancel restores the original caret.
    let focus = window.focused(cx).unwrap_or_else(|| fallback.clone());
    Some(
        div()
            .id("resolver")
            .track_focus(&focus)
            .capture_key_down(resolver_keys(store.clone(), compact))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.surface)
            .text_color(theme.ink)
            .font_family(FONT_DISPLAY)
            .child(header)
            .child(motion::SmoothScroll::retained(
                pane,
                &state.resolver_scroll,
                &theme,
            ))
            .when(!compact, |el| {
                el.child(render_resolve_conflict_bar(store, &theme))
            })
            .child(render_toast(store, &theme, compact, cx))
            .into_any_element(),
    )
}

fn render_resolve_conflict_bar(store: &Entity<AppStore>, theme: &OrbitTheme) -> AnyElement {
    let cancel = store.clone();
    let save = store.clone();
    div()
        .w_full()
        .py(px(14.))
        .flex()
        .justify_center()
        .items_center()
        .gap(px(8.))
        .flex_none()
        .child(pill_btn(
            "expanded-conflict-cancel",
            "Cancel",
            None,
            40.,
            theme.soft,
            theme.ink,
            None,
            theme.select,
            move |_, _, cx| cancel.update(cx, AppStore::cancel_resolve_conflict),
        ))
        .child(pill_btn(
            "expanded-conflict-save",
            "Save",
            Some("check"),
            40.,
            theme.accent,
            theme.on_accent,
            None,
            theme.accent_hover,
            move |_, _, cx| save.update(cx, AppStore::save_resolve_conflict),
        ))
        .into_any_element()
}

fn render_inline_row(
    id: impl Into<ElementId>,
    document_order: u64,
    spans: Vec<InlineSpan>,
    font_size: f32,
    theme: &OrbitTheme,
) -> Div {
    render_inline_row_colored(
        id,
        document_order,
        spans,
        font_size,
        theme.ink,
        false,
        theme,
    )
}

fn render_inline_row_colored(
    id: impl Into<ElementId>,
    document_order: u64,
    spans: Vec<InlineSpan>,
    font_size: f32,
    text_color: Hsla,
    strike_all: bool,
    theme: &OrbitTheme,
) -> Div {
    div()
        .w_full()
        .text_size(px(font_size))
        .line_height(px(font_size * 1.6))
        .text_color(text_color)
        .cursor(CursorStyle::IBeam)
        .child(render_selectable_inline_text(
            id,
            document_order,
            spans,
            text_color,
            strike_all,
            theme,
        ))
}

/// Builds a single flowing selectable GPUI text run with highlight ranges for bold, italic,
/// strikethrough, and inline code so wrapped prose selects smoothly across blocks.
fn render_selectable_inline_text(
    id: impl Into<ElementId>,
    document_order: u64,
    spans: Vec<InlineSpan>,
    base_color: Hsla,
    strike_all: bool,
    theme: &OrbitTheme,
) -> SelectableText {
    let mut full = String::new();
    let mut highlights = Vec::new();
    let base_strike = strike_all.then(|| StrikethroughStyle {
        thickness: px(1.0),
        color: Some(base_color),
    });
    for span in spans {
        match span {
            InlineSpan::Plain(t) => {
                let start = full.len();
                full.push_str(&t);
                let end = full.len();
                if end > start
                    && let Some(strike) = base_strike
                {
                    highlights.push((
                        start..end,
                        HighlightStyle {
                            strikethrough: Some(strike),
                            ..HighlightStyle::default()
                        },
                    ));
                }
            }
            InlineSpan::Bold(t) => {
                let start = full.len();
                full.push_str(&t);
                let end = full.len();
                if end > start {
                    highlights.push((
                        start..end,
                        HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            strikethrough: base_strike,
                            ..HighlightStyle::default()
                        },
                    ));
                }
            }
            InlineSpan::Italic(t) => {
                let start = full.len();
                full.push_str(&t);
                let end = full.len();
                if end > start {
                    highlights.push((
                        start..end,
                        HighlightStyle {
                            font_style: Some(FontStyle::Italic),
                            strikethrough: base_strike,
                            ..HighlightStyle::default()
                        },
                    ));
                }
            }
            InlineSpan::Strike(t) => {
                let start = full.len();
                full.push_str(&t);
                let end = full.len();
                if end > start {
                    highlights.push((
                        start..end,
                        HighlightStyle {
                            color: Some(theme.muted),
                            strikethrough: Some(StrikethroughStyle {
                                thickness: px(1.0),
                                color: Some(theme.muted),
                            }),
                            ..HighlightStyle::default()
                        },
                    ));
                }
            }
            InlineSpan::Code(t) => {
                let start = full.len();
                full.push(' ');
                full.push_str(&t);
                full.push(' ');
                let end = full.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(if base_color == theme.muted {
                            theme.muted
                        } else {
                            theme.accent
                        }),
                        background_color: Some(theme.select),
                        strikethrough: base_strike,
                        ..HighlightStyle::default()
                    },
                ));
            }
        }
    }
    SelectableText::new(id, full)
        .document_order(document_order)
        .highlights(highlights)
        .selection_color(theme.accent.opacity(0.28))
}

/// Renders a crisp black-on-white QR code matrix with integer pixel cells (zero subpixel seams).
pub fn render_qr_matrix(matrix: &QrMatrix, target_px: f32) -> AnyElement {
    let width = matrix.width.max(1);
    let width_f32 = f32::from(u16::try_from(width).unwrap_or(u16::MAX));
    let cell = (target_px / width_f32).floor().max(2.0);
    let dark_color: Hsla = gpui::rgb(0x0011_1322).into();
    let white: Hsla = gpui::rgb(0x00ff_ffff).into();

    let mut grid = div()
        .p(px(14.0))
        .rounded(px(22.0))
        .bg(white)
        .shadow_sm()
        .flex()
        .flex_col()
        .flex_none();

    for y in 0..width {
        let mut row = div().flex().flex_row();
        for x in 0..width {
            let is_dark = matrix.modules.get(y * width + x).copied().unwrap_or(false);
            row = row.child(div().w(px(cell)).h(px(cell)).bg(if is_dark {
                dark_color
            } else {
                white
            }));
        }
        grid = grid.child(row);
    }
    grid.into_any_element()
}

#[derive(Default)]
struct ToastMotionState {
    last_shown: Option<(ToastNotice, f32)>,
    exiting: Option<(ToastNotice, f32, Instant)>,
}

#[derive(IntoElement)]
struct OrbitToastHost {
    store: Entity<AppStore>,
    theme: OrbitTheme,
    compact: bool,
    bottom: f32,
    active: Option<ToastNotice>,
}

impl RenderOnce for OrbitToastHost {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const EXIT_SECS: f32 = 0.16;

        let motion_state = window.use_keyed_state(
            if self.compact {
                "orbit-toast-host-compact"
            } else {
                "orbit-toast-host-expanded"
            },
            cx,
            |_, _| ToastMotionState::default(),
        );

        let reduce_motion = cx.reduce_motion();
        let exiting_snapshot = motion_state.update(cx, |st, _| {
            if let Some(ref cur) = self.active {
                st.last_shown = Some((cur.clone(), self.bottom));
                st.exiting = None;
                None
            } else {
                if let Some((prev, prev_bottom)) = st.last_shown.take()
                    && !reduce_motion
                {
                    st.exiting = Some((prev, prev_bottom, Instant::now()));
                }
                if let Some((ref old, old_bottom, started)) = st.exiting {
                    let progress = (started.elapsed().as_secs_f32() / EXIT_SECS).clamp(0.0, 1.0);
                    if progress >= 1.0 || reduce_motion {
                        st.exiting = None;
                        None
                    } else {
                        Some((old.clone(), old_bottom, progress))
                    }
                } else {
                    None
                }
            }
        });

        let theme = self.theme;
        let max_w = if self.compact { 352.0 } else { 480.0 };

        if let Some(toast) = self.active {
            let bottom = self.bottom;
            let surface_hover = theme.surface.opacity(0.28);
            let toast_id = toast.id;
            let action_btn = toast.action.map(|action| {
                let (label, icon) = match &action {
                    ToastAction::OpenFolder { label, .. } => (label.clone(), "folder"),
                    ToastAction::Undo(_) => ("Undo".to_owned(), "restore"),
                };
                let store_action = self.store.clone();
                motion::ExpressivePillButton {
                    id: ("toast-action", toast_id).into(),
                    label: label.into(),
                    icon_name: Some(icon.into()),
                    icon_size: 15.0,
                    icon_fg: None,
                    height: 34.0,
                    pad_x: 14.0,
                    gap: 5.0,
                    text_size: 11.5,
                    font_weight: FontWeight::SEMIBOLD,
                    idle_radius: 17.0,
                    hover_radius: 12.0,
                    bg: theme.surface.opacity(0.16),
                    fg: theme.surface,
                    hover_fg: None,
                    border: None,
                    hover_border: None,
                    hover_bg: surface_hover,
                    tooltip: None,
                    enter_icon: false,
                    spinning: false,
                    on_click: Rc::new(move |_, _, cx| {
                        store_action.update(cx, |s, cx| match &action {
                            ToastAction::OpenFolder { path, .. } => {
                                s.open_exported_folder(path, cx);
                            }
                            ToastAction::Undo(_) => s.undo_last_action(cx),
                        });
                    }),
                }
                .into_any_element()
            });

            return div()
                .absolute()
                .bottom(px(bottom))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id(("toast-pill", toast_id))
                        .debug_selector(|| "orbit-toast-pill".to_owned())
                        .max_w(px(max_w))
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(14.0))
                        .bg(theme.ink)
                        .text_color(theme.surface)
                        .shadow_md()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(px(12.5))
                        .line_height(px(17.5))
                        .font_weight(FontWeight::MEDIUM)
                        .font_family(FONT_DISPLAY)
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().min_w_0().child(toast.message))
                        .when_some(action_btn, ParentElement::child),
                )
                .with_animation(
                    ("toast-enter", toast_id),
                    motion::entrance(210),
                    move |el, t| el.opacity(t).bottom(px(bottom - 10.0 * (1.0 - t))),
                )
                .into_any_element();
        }

        if let Some((old_toast, old_bottom, progress)) = exiting_snapshot {
            window.request_animation_frame();
            let eased = 1.0 - (1.0 - progress).powi(3);
            let opacity = (1.0 - eased).clamp(0.0, 1.0);
            let action_stub = old_toast.action.map(|action| {
                let (label, icon) = match &action {
                    ToastAction::OpenFolder { label, .. } => (label.clone(), "folder"),
                    ToastAction::Undo(_) => ("Undo".to_owned(), "restore"),
                };
                div()
                    .h(px(34.0))
                    .px(px(14.0))
                    .rounded_full()
                    .bg(theme.surface.opacity(0.16))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .flex_none()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.surface)
                    .child(orbit_icon(icon, 15.0, theme.surface))
                    .child(label)
            });

            return div()
                .absolute()
                .bottom(px(old_bottom - 8.0 * eased))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .opacity(opacity)
                .child(
                    div()
                        .max_w(px(max_w))
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(14.0))
                        .bg(theme.ink)
                        .text_color(theme.surface)
                        .shadow_md()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(px(12.5))
                        .line_height(px(17.5))
                        .font_weight(FontWeight::MEDIUM)
                        .font_family(FONT_DISPLAY)
                        .child(div().min_w_0().child(old_toast.message))
                        .when_some(action_stub, ParentElement::child),
                )
                .into_any_element();
        }

        div().into_any_element()
    }
}

/// Renders the transient Orbit toast notification centered along the bottom edge with full
/// pointer occlusion, smooth enter/swap/exit motion, and clearance above the Edit toolbar.
pub fn render_toast(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    compact: bool,
    cx: &App,
) -> AnyElement {
    let state = store.read(cx);
    let active = state.toast.clone();
    let bottom =
        if (compact && state.nav == NavDestination::Notes) || state.inline_conflict.is_some() {
            72.0
        } else if !compact
            && state.nav == NavDestination::Notes
            && state.editor_mode == EditorViewMode::Edit
            && state.active_note.is_some()
        {
            62.0
        } else {
            16.0
        };
    OrbitToastHost {
        store: store.clone(),
        theme: *theme,
        compact,
        bottom,
        active,
    }
    .into_any_element()
}

/// Renders invisible 8-direction client-side resize handles around the outer 6px window border
/// so frameless `WindowDecorations::Client` windows resize smoothly on Wayland, X11, and Windows.
#[allow(clippy::too_many_lines)]
pub fn render_resize_handles() -> Vec<AnyElement> {
    const EDGE: f32 = 6.0;
    const CORNER: f32 = 12.0;

    vec![
        // Top edge
        div()
            .id("resize-n")
            .absolute()
            .top_0()
            .left(px(CORNER))
            .right(px(CORNER))
            .h(px(EDGE))
            .cursor(CursorStyle::ResizeUpDown)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(ResizeEdge::Top);
            })
            .into_any_element(),
        // Bottom edge
        div()
            .id("resize-s")
            .absolute()
            .bottom_0()
            .left(px(CORNER))
            .right(px(CORNER))
            .h(px(EDGE))
            .cursor(CursorStyle::ResizeUpDown)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(ResizeEdge::Bottom);
            })
            .into_any_element(),
        // Left edge
        div()
            .id("resize-w")
            .absolute()
            .left_0()
            .top(px(CORNER))
            .bottom(px(CORNER))
            .w(px(EDGE))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(ResizeEdge::Left);
            })
            .into_any_element(),
        // Right edge
        div()
            .id("resize-e")
            .absolute()
            .right_0()
            .top(px(CORNER))
            .bottom(px(CORNER))
            .w(px(EDGE))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(ResizeEdge::Right);
            })
            .into_any_element(),
        // Top-left corner
        div()
            .id("resize-nw")
            .absolute()
            .top_0()
            .left_0()
            .w(px(CORNER))
            .h(px(CORNER))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(ResizeEdge::TopLeft);
            })
            .into_any_element(),
        // Top-right corner
        div()
            .id("resize-ne")
            .absolute()
            .top_0()
            .right_0()
            .w(px(CORNER))
            .h(px(CORNER))
            .cursor(CursorStyle::ResizeUpRightDownLeft)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(ResizeEdge::TopRight);
            })
            .into_any_element(),
        // Bottom-left corner
        div()
            .id("resize-sw")
            .absolute()
            .bottom_0()
            .left_0()
            .w(px(CORNER))
            .h(px(CORNER))
            .cursor(CursorStyle::ResizeUpRightDownLeft)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(ResizeEdge::BottomLeft);
            })
            .into_any_element(),
        // Bottom-right corner
        div()
            .id("resize-se")
            .absolute()
            .bottom_0()
            .right_0()
            .w(px(CORNER))
            .h(px(CORNER))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(ResizeEdge::BottomRight);
            })
            .into_any_element(),
    ]
}

/// Marker entity owned by [`PointerEntranceGuard`] so `observe_window_bounds` never re-borrows
/// the root view while resetting a stale Wayland pointer position.
struct PointerGuardMarker;

/// Prevents newly opened Wayland windows from inheriting the previous closed window's stale
/// cursor coordinates across both initial creation and subsequent `xdg_toplevel::configure` /
/// `Window::bounds_changed` events until the compositor delivers a real pointer event.
///
/// GPUI's Wayland backend clears `mouse_focused_window` on `drop_window()` without clearing
/// `mouse_location`, and `Window::bounds_changed()` unconditionally reloads `self.mouse_position`
/// from `platform_window.mouse_position()` on every configure/resize.
pub(super) struct PointerEntranceGuard {
    seen_real_pointer: Rc<Cell<bool>>,
    in_synthetic_reset: Rc<Cell<bool>>,
    _marker: Entity<PointerGuardMarker>,
    _bounds_sub: Subscription,
}

impl PointerEntranceGuard {
    /// Installs the guard for `window`, suppressing stale hover coordinates until real pointer
    /// input arrives.
    pub(super) fn install(window: &mut Window, cx: &mut App) -> Self {
        let seen_real_pointer = Rc::new(Cell::new(false));
        let in_synthetic_reset = Rc::new(Cell::new(false));
        let marker = cx.new(|_| PointerGuardMarker);

        let seen_for_bounds = Rc::clone(&seen_real_pointer);
        let reset_for_bounds = Rc::clone(&in_synthetic_reset);
        let bounds_sub = marker.update(cx, |_, cx| {
            cx.observe_window_bounds(window, move |_, window, cx| {
                if !seen_for_bounds.get() {
                    reset_window_pointer_offscreen_guarded(window, &reset_for_bounds, cx);
                }
            })
        });

        let seen_for_defer = Rc::clone(&seen_real_pointer);
        let reset_for_defer = Rc::clone(&in_synthetic_reset);
        window.defer(cx, move |window, cx| {
            if !seen_for_defer.get() {
                reset_window_pointer_offscreen_guarded(window, &reset_for_defer, cx);
            }
        });

        Self {
            seen_real_pointer,
            in_synthetic_reset,
            _marker: marker,
            _bounds_sub: bounds_sub,
        }
    }

    /// Zero-footprint paint-phase probe mounted on the root element to detect real pointer entry,
    /// interaction, and leave events without intercepting or altering event dispatch.
    pub(super) fn probe(&self) -> AnyElement {
        let seen_move = Rc::clone(&self.seen_real_pointer);
        let reset_move = Rc::clone(&self.in_synthetic_reset);
        let seen_down = Rc::clone(&self.seen_real_pointer);
        let reset_down = Rc::clone(&self.in_synthetic_reset);
        let seen_scroll = Rc::clone(&self.seen_real_pointer);
        let reset_scroll = Rc::clone(&self.in_synthetic_reset);
        let seen_exit = Rc::clone(&self.seen_real_pointer);
        let reset_exit = Rc::clone(&self.in_synthetic_reset);

        gpui::canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let seen = Rc::clone(&seen_move);
                let resetting = Rc::clone(&reset_move);
                window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _window, _cx| {
                    if phase == gpui::DispatchPhase::Capture
                        && !resetting.get()
                        && ev.position.x > px(-5_000.0)
                    {
                        seen.set(true);
                    }
                });
                let seen = Rc::clone(&seen_down);
                let resetting = Rc::clone(&reset_down);
                window.on_mouse_event(move |ev: &gpui::MouseDownEvent, phase, _window, _cx| {
                    if phase == gpui::DispatchPhase::Capture
                        && !resetting.get()
                        && ev.position.x > px(-5_000.0)
                    {
                        seen.set(true);
                    }
                });
                let seen = Rc::clone(&seen_scroll);
                let resetting = Rc::clone(&reset_scroll);
                window.on_mouse_event(move |ev: &gpui::ScrollEvent, phase, _window, _cx| {
                    if phase == gpui::DispatchPhase::Capture
                        && !resetting.get()
                        && ev.position.x > px(-5_000.0)
                    {
                        seen.set(true);
                    }
                });
                let seen = Rc::clone(&seen_exit);
                let resetting = Rc::clone(&reset_exit);
                window.on_mouse_event(move |_ev: &gpui::MouseExitEvent, phase, _window, _cx| {
                    if phase == gpui::DispatchPhase::Capture && !resetting.get() {
                        seen.set(false);
                    }
                });
            },
        )
        .size_0()
        .into_any_element()
    }
}

/// Resets a newly mapped window's pointer state offscreen so stale platform coordinates cannot
/// trigger phantom hover highlights or tooltips before the pointer actually enters the window.
pub fn reset_window_pointer_offscreen(window: &mut Window, cx: &mut App) {
    let offscreen = gpui::point(px(-10_000.0), px(-10_000.0));
    window.dispatch_event(
        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: offscreen,
            pressed_button: None,
            modifiers: gpui::Modifiers::default(),
        }),
        cx,
    );
    window.dispatch_event(
        gpui::PlatformInput::MouseExited(gpui::MouseExitEvent {
            position: offscreen,
            pressed_button: None,
            modifiers: gpui::Modifiers::default(),
        }),
        cx,
    );
}

fn reset_window_pointer_offscreen_guarded(
    window: &mut Window,
    in_synthetic_reset: &Cell<bool>,
    cx: &mut App,
) {
    if in_synthetic_reset.get() {
        return;
    }
    in_synthetic_reset.set(true);
    reset_window_pointer_offscreen(window, cx);
    in_synthetic_reset.set(false);
}
