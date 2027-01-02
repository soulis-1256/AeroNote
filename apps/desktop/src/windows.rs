use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, Bounds, Entity, Global, Pixels, Point, Size, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions, px, size,
};
use gpui_component::Root;

use crate::hyprland::{
    EXPANDED_APP_ID, POPOVER_APP_ID, compute_tray_popover_pos, ensure_expanded_window_async,
    install_window_rules, is_hyprland, snap_popover_window_async,
};
use crate::store::AppStore;
use crate::views::compact::CompactView;
use crate::views::expanded::ExpandedView;

/// Exact Compact Tray Popover dimensions.
pub const COMPACT_WIDTH: f32 = 396.0;
pub const COMPACT_HEIGHT: f32 = 550.0;

/// Exact Expanded window dimensions.
pub const EXPANDED_WIDTH: f32 = 1080.0;
pub const EXPANDED_HEIGHT: f32 = 700.0;
pub const EXPANDED_MIN_WIDTH: f32 = 850.0;
pub const EXPANDED_MIN_HEIGHT: f32 = 550.0;

/// Debounce window so clicking the system tray icon while Compact is open closes it cleanly
/// (via blur-to-hide) without immediately reopening it on the tray activation signal.
const TRAY_BLUR_DEBOUNCE: Duration = Duration::from_millis(280);

/// Active desktop surface mode (mutually exclusive: at most ONE window is open at any time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowMode {
    Compact,
    Expanded,
}

/// Global coordinator enforcing strict single-window presentation (Compact Tray Popover XOR
/// Expanded window) backed by ONE shared `Entity<AppStore>`.
pub struct WindowController {
    pub store: Entity<AppStore>,
    active_mode: Option<WindowMode>,
    active_window: Option<WindowHandle<Root>>,
    transition_seq: u64,
    last_blur_close: Option<Instant>,
    remembered_tray_pos: Option<(i32, i32)>,
}

impl std::fmt::Debug for WindowController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowController")
            .field("active_mode", &self.active_mode)
            .field("has_window", &self.active_window.is_some())
            .field("transition_seq", &self.transition_seq)
            .finish_non_exhaustive()
    }
}

impl Global for WindowController {}

impl WindowController {
    /// Initializes the global `WindowController` bound to the single shared `Entity<AppStore>`.
    pub fn init(store: Entity<AppStore>, cx: &mut App) {
        cx.set_global(Self {
            store,
            active_mode: None,
            active_window: None,
            transition_seq: 0,
            last_blur_close: None,
            remembered_tray_pos: None,
        });
    }

    /// Closes the currently executing window immediately from inside its own click/key handler.
    ///
    /// Calls `window.remove_window()` directly on the live `&mut Window` so it NEVER hits GPUI's
    /// re-entrant window borrow check.
    pub fn close_current(window: &mut gpui::Window, cx: &mut App) {
        window.remove_window();
        if cx.has_global::<Self>() {
            let ctrl = cx.global_mut::<Self>();
            ctrl.transition_seq = ctrl.transition_seq.wrapping_add(1);
            ctrl.active_mode = None;
            ctrl.active_window = None;
        }
    }

    /// Closes the Compact Popover on blur and records the timestamp so clicking the tray icon
    /// toggles it closed cleanly instead of bouncing back open.
    ///
    /// Strictly guarded so a blur fired during `switch_to_expanded` NEVER tears down the
    /// newly spawned Expanded window.
    pub fn close_from_blur(window: &mut gpui::Window, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let is_active_compact = {
            let ctrl = cx.global::<Self>();
            ctrl.active_mode == Some(WindowMode::Compact)
                && ctrl
                    .active_window
                    .is_some_and(|h| h.window_id() == window.window_handle().window_id())
        };
        if !is_active_compact {
            return;
        }
        window.remove_window();
        let ctrl = cx.global_mut::<Self>();
        ctrl.transition_seq = ctrl.transition_seq.wrapping_add(1);
        ctrl.active_mode = None;
        ctrl.active_window = None;
        ctrl.last_blur_close = Some(Instant::now());
    }

    fn active_open_mode(cx: &App) -> Option<WindowMode> {
        let ctrl = cx.global::<Self>();
        ctrl.active_mode
            .filter(|_| ctrl.active_window.is_some() && !cx.windows().is_empty())
    }

    // Resolve at activation, including when a tray-only process has been running for hours.
    fn preferred_mode(explicit_full: bool, cx: &App) -> WindowMode {
        let settings = &cx.global::<Self>().store.read(cx).settings;
        resolve_preferred_mode(settings.window_mode, settings.last_expanded, explicit_full)
    }

    pub fn show(explicit_full: bool, cx: &mut App) {
        let open_mode = Self::active_open_mode(cx);
        let (pref, last_expanded) = {
            let s = &cx.global::<Self>().store.read(cx).settings;
            (s.window_mode, s.last_expanded)
        };
        match decide_show(open_mode, pref, last_expanded, explicit_full) {
            ShowAction::Focus(mode) => {
                if !Self::try_focus_existing(mode, cx) {
                    Self::open_mode(mode, false, cx);
                }
            }
            ShowAction::Open(WindowMode::Expanded) => Self::show_expanded(cx),
            ShowAction::Open(WindowMode::Compact) => Self::show_compact(cx),
        }
    }

    pub fn show_for_new_note(cx: &mut App) {
        match Self::active_open_mode(cx).unwrap_or_else(|| Self::preferred_mode(false, cx)) {
            WindowMode::Expanded => Self::show_expanded(cx),
            WindowMode::Compact => Self::show_compact_from_tray(cx),
        }
    }

    /// Swaps directly from the currently open Expanded window into the Compact
    /// Tray Popover (anchored to the tray icon) with zero overlap and zero state loss.
    pub fn switch_to_compact(current_window: &mut gpui::Window, cx: &mut App) {
        cx.global::<Self>().store.clone().update(cx, |s, cx| {
            s.handoff = s
                .inputs
                .as_ref()
                .and_then(|i| i.capture(current_window, cx));
        });
        current_window.remove_window();
        Self::open_mode(WindowMode::Compact, false, cx);
    }

    /// Swaps directly from the currently open Compact Tray Popover into the
    /// Expanded window with zero overlap and zero state loss.
    pub fn switch_to_expanded(current_window: &mut gpui::Window, cx: &mut App) {
        cx.global::<Self>().store.clone().update(cx, |s, cx| {
            s.handoff = s
                .inputs
                .as_ref()
                .and_then(|i| i.capture(current_window, cx));
        });
        current_window.remove_window();
        Self::open_mode(WindowMode::Expanded, false, cx);
    }

    pub fn toggle(explicit_full: bool, from_tray: bool, cx: &mut App) {
        let open_mode = Self::active_open_mode(cx);
        let (recent_blur, pref, last_expanded) = {
            let ctrl = cx.global::<Self>();
            let blur = ctrl
                .last_blur_close
                .is_some_and(|t| t.elapsed() < TRAY_BLUR_DEBOUNCE);
            let s = &ctrl.store.read(cx).settings;
            (blur, s.window_mode, s.last_expanded)
        };
        let source = if from_tray {
            ToggleSource::Tray { recent_blur }
        } else {
            ToggleSource::Command
        };
        match decide_toggle(open_mode, source, pref, last_expanded, explicit_full) {
            ToggleAction::Hide => Self::hide_all(cx),
            ToggleAction::IgnoreBlurBounce => {
                cx.global_mut::<Self>().last_blur_close = None;
            }
            ToggleAction::Open(WindowMode::Expanded) => Self::show_expanded(cx),
            ToggleAction::Open(WindowMode::Compact) => {
                if from_tray {
                    Self::show_compact_from_tray(cx);
                } else {
                    Self::show_compact(cx);
                }
            }
        }
    }

    /// Opens (or focuses) the Compact Tray Popover, closing any existing Expanded window first.
    pub fn show_compact(cx: &mut App) {
        if Self::try_focus_existing(WindowMode::Compact, cx) {
            return;
        }
        Self::open_mode(WindowMode::Compact, false, cx);
    }

    /// Opens (or focuses) the Compact Tray Popover directly at the tray icon click position.
    pub fn show_compact_from_tray(cx: &mut App) {
        if Self::try_focus_existing(WindowMode::Compact, cx) {
            return;
        }
        Self::open_mode(WindowMode::Compact, true, cx);
    }

    /// Opens (or focuses) the Expanded window, closing any existing Compact window first.
    pub fn show_expanded(cx: &mut App) {
        if Self::try_focus_existing(WindowMode::Expanded, cx) {
            return;
        }
        Self::open_mode(WindowMode::Expanded, false, cx);
    }

    /// Closes any open `AeroNote` window (keeps process and native tray icon alive).
    pub fn hide_all(cx: &mut App) {
        {
            let ctrl = cx.global_mut::<Self>();
            ctrl.transition_seq = ctrl.transition_seq.wrapping_add(1);
            ctrl.active_mode = None;
            ctrl.active_window = None;
        }
        cx.defer(|cx| {
            close_all_open_windows(cx);
        });
    }

    fn try_focus_existing(mode: WindowMode, cx: &mut App) -> bool {
        let existing = {
            let ctrl = cx.global::<Self>();
            if ctrl.active_mode == Some(mode) {
                ctrl.active_window
            } else {
                None
            }
        };
        if let Some(handle) = existing {
            let ok = handle
                .update(cx, |_, window, _| {
                    window.activate_window();
                })
                .is_ok();
            if ok {
                cx.activate(true);
                return true;
            }
            let ctrl = cx.global_mut::<Self>();
            ctrl.active_window = None;
            ctrl.active_mode = None;
        }
        false
    }

    #[allow(clippy::too_many_lines)]
    fn open_mode(mode: WindowMode, from_tray: bool, cx: &mut App) {
        let (store, my_seq, remembered_tray) = {
            let ctrl = cx.global_mut::<Self>();
            ctrl.transition_seq = ctrl.transition_seq.wrapping_add(1);
            ctrl.active_mode = Some(mode);
            ctrl.active_window = None;
            ctrl.last_blur_close = None;
            (
                ctrl.store.clone(),
                ctrl.transition_seq,
                ctrl.remembered_tray_pos,
            )
        };
        let tokio = store.read(cx).tokio.clone();
        store.update(cx, |s, _| {
            s.set_window_is_compact(mode == WindowMode::Compact);
        });

        // Capture exact tray click coordinates synchronously before yielding so fast pointer
        // motion right after clicking the tray icon never drifts placement.
        let initial_placement = if mode == WindowMode::Compact && is_hyprland() {
            let placement = compute_tray_popover_pos(remembered_tray, from_tray);
            if let Some(p) = placement
                && let Some(click) = p.tray_click_pos
            {
                cx.global_mut::<Self>().remembered_tray_pos = Some(click);
            }
            placement
        } else {
            None
        };

        cx.spawn(async move |cx| {
            // 1. Ensure ZERO other AeroNote windows remain open before mapping the new surface.
            let should_continue = cx.update(|cx| {
                close_all_open_windows(cx);
                cx.global::<Self>().transition_seq == my_seq
            });
            if !should_continue {
                return;
            }

            // 2. On Hyprland, install Lua rules with the exact tray-anchored coordinates BEFORE map.
            let hypr_popover_pos = if mode == WindowMode::Compact && is_hyprland() {
                if let Some(p) = initial_placement {
                    install_window_rules(Some(p.pos));
                    Some(p.pos)
                } else {
                    install_window_rules(None);
                    None
                }
            } else {
                if is_hyprland() {
                    install_window_rules(None);
                }
                None
            };

            // 3. Build surface options and open the single new window.
            let opts = cx.update(|cx| match mode {
                WindowMode::Compact => compact_window_options(cx),
                WindowMode::Expanded => expanded_window_options(cx),
            });

            let store_primary = store.clone();
            let first = cx
                .open_window(opts, move |window, cx| {
                    register_wm_close_hook(&store_primary, window, cx);
                    match mode {
                        WindowMode::Compact => {
                            let view = cx.new(|cx| CompactView::new(store_primary, window, cx));
                            cx.new(|cx| Root::new(view, window, cx))
                        }
                        WindowMode::Expanded => {
                            let view = cx.new(|cx| ExpandedView::new(store_primary, window, cx));
                            cx.new(|cx| Root::new(view, window, cx))
                        }
                    }
                })
                .await;

            let opened = match first {
                Ok(handle) => Ok(handle),
                Err(err) => {
                    tracing::debug!("primary window surface unavailable ({err}); using fallback");
                    let fallback_opts = cx.update(|cx| match mode {
                        WindowMode::Compact => compact_fallback_options(cx),
                        WindowMode::Expanded => expanded_window_options(cx),
                    });
                    cx.open_window(fallback_opts, move |window, cx| {
                        register_wm_close_hook(&store, window, cx);
                        match mode {
                            WindowMode::Compact => {
                                let view = cx.new(|cx| CompactView::new(store, window, cx));
                                cx.new(|cx| Root::new(view, window, cx))
                            }
                            WindowMode::Expanded => {
                                let view = cx.new(|cx| ExpandedView::new(store, window, cx));
                                cx.new(|cx| Root::new(view, window, cx))
                            }
                        }
                    })
                    .await
                }
            };

            match opened {
                Ok(handle) => {
                    let committed = cx.update(|cx| {
                        let ctrl = cx.global_mut::<Self>();
                        if ctrl.transition_seq != my_seq {
                            // Superseded while awaiting open_window - discard immediately!
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                            return false;
                        }
                        ctrl.active_mode = Some(mode);
                        ctrl.active_window = Some(handle);
                        let store = ctrl.store.clone();
                        // GPUI's Wayland backend clears `mouse_focused_window` on `drop_window()`
                        // without clearing `mouse_location`. Reset immediately here as well as in
                        // `PointerEntranceGuard` on subsequent `bounds_changed()` configure events.
                        let _ = handle.update(cx, |_, window, cx| {
                            crate::views::reset_window_pointer_offscreen(window, cx);
                        });
                        let expanded = mode == WindowMode::Expanded;
                        if store.read(cx).settings.last_expanded != expanded {
                            store.update(cx, |s, _| {
                                if let Ok(settings) = s
                                    .engine
                                    .update_settings(|prefs| prefs.last_expanded = expanded)
                                {
                                    s.settings = settings;
                                }
                            });
                        }
                        cx.activate(true);
                        true
                    });
                    if committed && is_hyprland() {
                        match mode {
                            WindowMode::Compact => {
                                if let Some(pos) = hypr_popover_pos {
                                    snap_popover_window_async(pos, &tokio);
                                }
                            }
                            WindowMode::Expanded => {
                                ensure_expanded_window_async(&tokio);
                            }
                        }
                    }
                }
                Err(err) => {
                    tracing::error!("failed to open {mode:?} window: {err}");
                    cx.update(|cx| {
                        let ctrl = cx.global_mut::<Self>();
                        if ctrl.transition_seq == my_seq {
                            ctrl.active_mode = None;
                            ctrl.active_window = None;
                        }
                    });
                }
            }
        })
        .detach();
    }
}

fn register_wm_close_hook(store: &Entity<AppStore>, window: &mut gpui::Window, cx: &App) {
    let store_close = store.clone();
    window.on_window_should_close(cx, move |window, cx| {
        store_close.update(cx, |s, _| s.rename_active_if_untitled());
        if cx.has_global::<WindowController>() {
            let ctrl = cx.global_mut::<WindowController>();
            if ctrl
                .active_window
                .is_some_and(|h| h.window_id() == window.window_handle().window_id())
            {
                ctrl.active_mode = None;
                ctrl.active_window = None;
            }
        }
        true
    });
}

fn close_all_open_windows(cx: &mut App) {
    let handles = cx.windows();
    for handle in handles {
        let _ = handle.update(cx, |_, window, _| {
            window.remove_window();
        });
    }
}

/// Compact Tray Popover window options:
/// - Hyprland: floating, pinned `WindowKind::Normal` (`app_id = "aeronote-popover"`) snapped
///   deterministically beside the tray icon via `hyprland.rs` (supports drag-to-move!).
/// - Other Linux/Wayland compositors: `WindowKind::LayerShell` overlay anchored to the tray corner.
/// - Windows/macOS: frameless `WindowKind::PopUp` positioned adjacent to the OS taskbar/tray work area.
fn compact_window_options(cx: &App) -> WindowOptions {
    #[cfg(target_os = "linux")]
    {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        let _ = cx;
        if is_hyprland() || std::env::var_os("AERONOTE_COMPACT_NORMAL_WINDOW").is_some() {
            return WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Point::default(),
                    size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)),
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("AeroNote".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                focus: true,
                show: true,
                kind: WindowKind::Normal,
                is_movable: true,
                is_resizable: false,
                window_min_size: Some(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT))),
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: Some(POPOVER_APP_ID.to_owned()),
                window_decorations: Some(WindowDecorations::Client),
                ..WindowOptions::default()
            };
        }

        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                Point::default(),
                size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT)),
            ))),
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::LayerShell(LayerShellOptions {
                namespace: POPOVER_APP_ID.to_owned(),
                layer: Layer::Overlay,
                anchor: Anchor::TOP | Anchor::RIGHT,
                exclusive_zone: None,
                exclusive_edge: None,
                margin: Some((px(12.0), px(12.0), px(0.0), px(12.0))),
                keyboard_interactivity: KeyboardInteractivity::OnDemand,
            }),
            is_movable: false,
            is_resizable: false,
            window_min_size: Some(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT))),
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some(POPOVER_APP_ID.to_owned()),
            window_decorations: Some(WindowDecorations::Client),
            ..WindowOptions::default()
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        compact_fallback_options(cx)
    }
}

fn compact_fallback_options(cx: &App) -> WindowOptions {
    let win_size = size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT));
    let bounds = compute_tray_bounds(win_size, cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        window_min_size: Some(size(px(COMPACT_WIDTH), px(COMPACT_HEIGHT))),
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some(POPOVER_APP_ID.to_owned()),
        window_decorations: Some(WindowDecorations::Client),
        ..WindowOptions::default()
    }
}

/// Expanded window options:
/// Always uses a standard floating, movable, resizable `WindowKind::Normal` (`xdg_toplevel` on
/// Wayland with `app_id = "aeronote-expanded"`, centered on Windows/macOS) with client-side
/// Orbit chrome, drag-to-move header, and 8-edge resize handles.
fn expanded_window_options(cx: &App) -> WindowOptions {
    let win_size = size(px(EXPANDED_WIDTH), px(EXPANDED_HEIGHT));
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, win_size, cx)),
        titlebar: Some(TitlebarOptions {
            title: Some("AeroNote".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        focus: true,
        show: true,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some(EXPANDED_APP_ID.to_owned()),
        window_min_size: Some(size(px(EXPANDED_MIN_WIDTH), px(EXPANDED_MIN_HEIGHT))),
        window_decorations: Some(WindowDecorations::Client),
        ..WindowOptions::default()
    }
}

/// Deterministically positions the compact popover beside the host OS tray/taskbar work area.
fn compute_tray_bounds(win_size: Size<Pixels>, cx: &App) -> Bounds<Pixels> {
    if let Some(display) = cx.primary_display() {
        let full = display.bounds();
        let vis = display.visible_bounds();
        let gap = px(12.0);
        let right_x = (vis.right() - win_size.width - gap).max(vis.left() + gap);
        let left_x = vis.left() + gap;
        let top_y = vis.top() + gap;
        let bottom_y = (vis.bottom() - win_size.height - gap).max(vis.top() + gap);

        let top_bar = vis.top() > full.top() && vis.bottom() == full.bottom();
        let left_bar = vis.left() > full.left() && vis.right() == full.right();

        let (x, y) = if top_bar {
            (right_x, top_y)
        } else if left_bar {
            (left_x, bottom_y)
        } else {
            (right_x, bottom_y)
        };
        Bounds::new(Point::new(x, y), win_size)
    } else {
        Bounds::new(Point::new(px(40.0), px(40.0)), win_size)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowAction {
    Focus(WindowMode),
    Open(WindowMode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToggleSource {
    Tray { recent_blur: bool },
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToggleAction {
    Hide,
    IgnoreBlurBounce,
    Open(WindowMode),
}

const fn resolve_preferred_mode(
    pref: aeronote_app::WindowPreference,
    last_expanded: bool,
    explicit_full: bool,
) -> WindowMode {
    use aeronote_app::WindowPreference;
    if explicit_full
        || matches!(pref, WindowPreference::Full)
        || (matches!(pref, WindowPreference::Last) && last_expanded)
    {
        WindowMode::Expanded
    } else {
        WindowMode::Compact
    }
}

const fn decide_show(
    open_mode: Option<WindowMode>,
    pref: aeronote_app::WindowPreference,
    last_expanded: bool,
    explicit_full: bool,
) -> ShowAction {
    if explicit_full {
        return ShowAction::Open(WindowMode::Expanded);
    }
    if let Some(current) = open_mode {
        return ShowAction::Focus(current);
    }
    ShowAction::Open(resolve_preferred_mode(pref, last_expanded, false))
}

const fn decide_toggle(
    open_mode: Option<WindowMode>,
    source: ToggleSource,
    pref: aeronote_app::WindowPreference,
    last_expanded: bool,
    explicit_full: bool,
) -> ToggleAction {
    if explicit_full {
        return if matches!(open_mode, Some(WindowMode::Expanded)) {
            ToggleAction::Hide
        } else {
            ToggleAction::Open(WindowMode::Expanded)
        };
    }
    if open_mode.is_some() {
        return ToggleAction::Hide;
    }
    if matches!(source, ToggleSource::Tray { recent_blur: true }) {
        return ToggleAction::IgnoreBlurBounce;
    }
    ToggleAction::Open(resolve_preferred_mode(pref, last_expanded, false))
}

#[cfg(test)]
mod tests {
    use aeronote_app::WindowPreference;

    use super::*;

    #[test]
    fn preferred_mode_respects_compact_full_and_last() {
        assert_eq!(
            resolve_preferred_mode(WindowPreference::Compact, true, false),
            WindowMode::Compact
        );
        assert_eq!(
            resolve_preferred_mode(WindowPreference::Full, false, false),
            WindowMode::Expanded
        );
        assert_eq!(
            resolve_preferred_mode(WindowPreference::Last, false, false),
            WindowMode::Compact
        );
        assert_eq!(
            resolve_preferred_mode(WindowPreference::Last, true, false),
            WindowMode::Expanded
        );
        assert_eq!(
            resolve_preferred_mode(WindowPreference::Compact, false, true),
            WindowMode::Expanded
        );
    }

    #[test]
    fn toggle_hides_any_open_window_and_debounces_blur_even_under_full() {
        let tray = ToggleSource::Tray { recent_blur: false };
        let tray_blur = ToggleSource::Tray { recent_blur: true };
        // Under Full, toggling while Compact is open hides it instead of switching to Expanded.
        assert_eq!(
            decide_toggle(
                Some(WindowMode::Compact),
                tray,
                WindowPreference::Full,
                false,
                false,
            ),
            ToggleAction::Hide
        );
        // Under Compact, toggling while Expanded is open hides it instead of switching to Compact.
        assert_eq!(
            decide_toggle(
                Some(WindowMode::Expanded),
                tray,
                WindowPreference::Compact,
                true,
                false,
            ),
            ToggleAction::Hide
        );
        // Blur-close debounce prevents tray click from bouncing Expanded back open under Full.
        assert_eq!(
            decide_toggle(None, tray_blur, WindowPreference::Full, false, false),
            ToggleAction::IgnoreBlurBounce
        );
        // When closed (and not a blur bounce), opens according to Full / Last.
        assert_eq!(
            decide_toggle(None, tray, WindowPreference::Full, false, false),
            ToggleAction::Open(WindowMode::Expanded)
        );
        assert_eq!(
            decide_toggle(
                None,
                ToggleSource::Command,
                WindowPreference::Last,
                true,
                false,
            ),
            ToggleAction::Open(WindowMode::Expanded)
        );
        assert_eq!(
            decide_toggle(
                None,
                ToggleSource::Command,
                WindowPreference::Last,
                false,
                false,
            ),
            ToggleAction::Open(WindowMode::Compact)
        );
        // Explicit `--expanded` switches Compact -> Expanded and hides Expanded.
        assert_eq!(
            decide_toggle(
                Some(WindowMode::Compact),
                ToggleSource::Command,
                WindowPreference::Compact,
                false,
                true,
            ),
            ToggleAction::Open(WindowMode::Expanded)
        );
        assert_eq!(
            decide_toggle(
                Some(WindowMode::Expanded),
                ToggleSource::Command,
                WindowPreference::Compact,
                true,
                true,
            ),
            ToggleAction::Hide
        );
    }

    #[test]
    fn show_focuses_open_window_and_uses_preference_when_hidden() {
        assert_eq!(
            decide_show(
                Some(WindowMode::Expanded),
                WindowPreference::Compact,
                true,
                false,
            ),
            ShowAction::Focus(WindowMode::Expanded)
        );
        assert_eq!(
            decide_show(None, WindowPreference::Full, false, false),
            ShowAction::Open(WindowMode::Expanded)
        );
        assert_eq!(
            decide_show(None, WindowPreference::Last, true, false),
            ShowAction::Open(WindowMode::Expanded)
        );
        assert_eq!(
            decide_show(None, WindowPreference::Last, false, false),
            ShowAction::Open(WindowMode::Compact)
        );
        assert_eq!(
            decide_show(
                Some(WindowMode::Compact),
                WindowPreference::Compact,
                false,
                true,
            ),
            ShowAction::Open(WindowMode::Expanded)
        );
    }
}
