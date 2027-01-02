//! Custom Material 3 Expressive + Orbit hover tooltip system for `AeroNote` Desktop.
//!
//! Replaces GPUI's native `.tooltip()` and `gpui_component::tooltip::Tooltip` everywhere so
//! every hover hint renders in Orbit's high-contrast inverse pill style (`theme.ink` surface,
//! `theme.surface` text, DM Mono keycap chips for shortcuts, expressive corner morph, and
//! smart viewport-clamped placement).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, Bounds, Div, Element, ElementId, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Pixels, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Task, Window, WindowId, anchored, canvas, deferred, div,
    point, prelude::FluentBuilder as _, px,
};

use crate::theme::{FONT_DISPLAY, FONT_MONO, OrbitTheme};

/// Initial hover dwell before showing a tooltip when moving from idle space.
const SHOW_DELAY: Duration = Duration::from_millis(280);
/// Moving between nearby triggers within this window switches tooltips immediately.
const GRACE_PERIOD: Duration = Duration::from_millis(320);
/// Duration of the Material 3 Expressive entrance animation (emphasized decelerate).
const ENTER_DURATION_MS: f32 = 165.0;

/// Preferred side for anchoring an Orbit tooltip relative to its trigger element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TooltipSide {
    /// Picks `Right` for the left Orbit rail, `Top` near the bottom edge, otherwise `Bottom`.
    #[default]
    Auto,
    /// Directly above the trigger, horizontally centered.
    Top,
    /// Directly below the trigger, horizontally centered.
    Bottom,
    /// Directly to the right of the trigger, vertically centered.
    Right,
}

#[derive(Clone)]
struct HoverEntry {
    id: ElementId,
    label: SharedString,
    side: TooltipSide,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

struct ActiveTooltip {
    id: ElementId,
    label: SharedString,
    side: TooltipSide,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    shown_at: Instant,
}

#[derive(Default)]
struct WindowTooltipState {
    hovered: Vec<HoverEntry>,
    active: Option<ActiveTooltip>,
    pressed_id: Option<ElementId>,
    last_hidden_at: Option<Instant>,
    show_task: Option<Task<()>>,
    generation: u64,
}

/// Global per-window coordinator for Material 3 Expressive Orbit hover tooltips.
#[derive(Default)]
pub struct OrbitTooltipHub {
    windows: HashMap<WindowId, WindowTooltipState>,
}

impl std::fmt::Debug for OrbitTooltipHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OrbitTooltipHub")
            .field("window_count", &self.windows.len())
            .finish()
    }
}

impl Global for OrbitTooltipHub {}

/// Extension trait attaching a Material 3 Expressive Orbit tooltip to any keyed `Stateful<Div>`
/// with zero wrapper divs and zero native GPUI `.tooltip()` popups.
pub trait OrbitTooltipExt: Sized {
    /// Attaches an auto-positioned Material Expressive tooltip.
    fn orbit_tooltip(self, tip: impl Into<SharedString>) -> Self {
        self.orbit_tooltip_side(TooltipSide::Auto, tip)
    }

    /// Attaches a Material Expressive tooltip anchored to a preferred side.
    fn orbit_tooltip_side(self, side: TooltipSide, tip: impl Into<SharedString>) -> Self;
}

impl OrbitTooltipExt for Stateful<Div> {
    fn orbit_tooltip_side(self, side: TooltipSide, tip: impl Into<SharedString>) -> Self {
        let label: SharedString = tip.into();
        if label.trim().is_empty() {
            return self;
        }
        let id = Element::id(&self).unwrap_or_else(|| ElementId::Name(label.clone()));
        let bounds_cell = Rc::new(Cell::new(Bounds::default()));
        let bounds_for_canvas = Rc::clone(&bounds_cell);
        let bounds_for_hover = Rc::clone(&bounds_cell);
        let id_for_hover = id.clone();
        let id_for_press = id.clone();
        let label_for_hover = label.clone();

        let probe = canvas(
            move |bounds, window, cx| {
                bounds_for_canvas.set(bounds);
                // Keep live text synchronized if a hovered toggle button updates its label.
                if cx.has_global::<OrbitTooltipHub>()
                    && let Some(st) = cx
                        .global_mut::<OrbitTooltipHub>()
                        .windows
                        .get_mut(&window.window_handle().window_id())
                {
                    if let Some(active) = st.active.as_mut()
                        && active.id == id
                    {
                        active.label = label.clone();
                        active.bounds = Rc::clone(&bounds_for_canvas);
                    }
                    if let Some(entry) = st.hovered.iter_mut().find(|e| e.id == id) {
                        entry.label = label.clone();
                        entry.bounds = Rc::clone(&bounds_for_canvas);
                    }
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0();

        self.relative()
            .child(probe)
            .capture_any_mouse_down(move |_, window, cx| {
                on_trigger_pressed(window, &id_for_press, cx);
            })
            .on_hover(move |hovered, window, cx| {
                if *hovered {
                    on_trigger_enter(
                        window,
                        HoverEntry {
                            id: id_for_hover.clone(),
                            label: label_for_hover.clone(),
                            side,
                            bounds: Rc::clone(&bounds_for_hover),
                        },
                        cx,
                    );
                } else {
                    on_trigger_leave(window, &id_for_hover, cx);
                }
            })
    }
}

/// Immediately dismisses any visible or pending tooltip for `window` (e.g. on root click or
/// when a modal/dropdown opens).
pub fn dismiss_window_tooltip(window: &mut Window, cx: &mut App) {
    let win_id = window.window_handle().window_id();
    if cx.has_global::<OrbitTooltipHub>()
        && let Some(st) = cx.global_mut::<OrbitTooltipHub>().windows.get_mut(&win_id)
    {
        let had = st.active.is_some();
        st.generation = st.generation.wrapping_add(1);
        st.show_task = None;
        st.active = None;
        if had {
            window.refresh();
        }
    }
}

fn on_trigger_pressed(window: &mut Window, id: &ElementId, cx: &mut App) {
    let win_id = window.window_handle().window_id();
    let hub = cx.default_global::<OrbitTooltipHub>();
    let st = hub.windows.entry(win_id).or_default();
    let had = st.active.is_some();
    st.pressed_id = Some(id.clone());
    st.generation = st.generation.wrapping_add(1);
    st.show_task = None;
    st.active = None;
    if had {
        window.refresh();
    }
}

fn on_trigger_enter(window: &mut Window, entry: HoverEntry, cx: &mut App) {
    let win_id = window.window_handle().window_id();
    let entry_id = entry.id.clone();
    let schedule_gen = {
        let hub = cx.default_global::<OrbitTooltipHub>();
        let st = hub.windows.entry(win_id).or_default();

        st.hovered.retain(|e| e.id != entry.id);
        st.hovered.push(entry.clone());

        if st.pressed_id.as_ref() == Some(&entry.id) {
            return;
        }

        let immediate = st.active.is_some()
            || st
                .last_hidden_at
                .is_some_and(|t| t.elapsed() <= GRACE_PERIOD);

        st.generation = st.generation.wrapping_add(1);
        if immediate {
            st.show_task = None;
            st.active = Some(ActiveTooltip {
                id: entry.id,
                label: entry.label,
                side: entry.side,
                bounds: entry.bounds,
                shown_at: Instant::now(),
            });
            window.refresh();
            None
        } else {
            Some(st.generation)
        }
    };

    if let Some(expected_gen) = schedule_gen {
        let task = window.spawn(cx, async move |cx| {
            cx.background_executor().timer(SHOW_DELAY).await;
            let _ = cx.update(|window, cx| {
                if !cx.has_global::<OrbitTooltipHub>() {
                    return;
                }
                let Some(st) = cx.global_mut::<OrbitTooltipHub>().windows.get_mut(&win_id) else {
                    return;
                };
                if st.generation != expected_gen {
                    return;
                }
                if let Some(top) = st.hovered.last().cloned()
                    && top.id == entry_id
                    && st.pressed_id.as_ref() != Some(&entry_id)
                {
                    st.active = Some(ActiveTooltip {
                        id: top.id,
                        label: top.label,
                        side: top.side,
                        bounds: top.bounds,
                        shown_at: Instant::now(),
                    });
                    window.refresh();
                }
            });
        });
        if cx.has_global::<OrbitTooltipHub>()
            && let Some(st) = cx.global_mut::<OrbitTooltipHub>().windows.get_mut(&win_id)
        {
            st.show_task = Some(task);
        }
    }
}

fn on_trigger_leave(window: &mut Window, id: &ElementId, cx: &mut App) {
    let win_id = window.window_handle().window_id();
    if !cx.has_global::<OrbitTooltipHub>() {
        return;
    }
    let Some(st) = cx.global_mut::<OrbitTooltipHub>().windows.get_mut(&win_id) else {
        return;
    };

    st.hovered.retain(|e| &e.id != id);
    if st.pressed_id.as_ref() == Some(id) {
        st.pressed_id = None;
    }

    if let Some(parent) = st.hovered.last().cloned() {
        if st.active.is_some() && st.pressed_id.as_ref() != Some(&parent.id) {
            st.active = Some(ActiveTooltip {
                id: parent.id,
                label: parent.label,
                side: parent.side,
                bounds: parent.bounds,
                shown_at: Instant::now(),
            });
            window.refresh();
        }
    } else {
        let was_visible = st.active.is_some();
        st.generation = st.generation.wrapping_add(1);
        st.show_task = None;
        st.active = None;
        if was_visible {
            st.last_hidden_at = Some(Instant::now());
            window.refresh();
        }
    }
}

/// Renders the active Material 3 Expressive Orbit tooltip overlay for `window`, if any.
///
/// Pass `suppress = true` whenever a modal dialog or dropdown popover is open so tooltips
/// never compete with menus.
#[allow(clippy::too_many_lines)]
pub fn render_orbit_tooltip(
    theme: &OrbitTheme,
    suppress: bool,
    window: &Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let win_id = window.window_handle().window_id();
    let mouse = window.mouse_position();

    let (label, side, bounds, shown_at) = {
        if !cx.has_global::<OrbitTooltipHub>() {
            return None;
        }
        let st = cx
            .global_mut::<OrbitTooltipHub>()
            .windows
            .get_mut(&win_id)?;
        if suppress {
            st.generation = st.generation.wrapping_add(1);
            st.show_task = None;
            st.active = None;
            return None;
        }
        let active = st.active.as_ref()?;
        let bounds = active.bounds.get();
        if bounds.size.width <= px(0.0) || bounds.size.height <= px(0.0) || !bounds.contains(&mouse)
        {
            st.generation = st.generation.wrapping_add(1);
            st.show_task = None;
            st.active = None;
            st.hovered.clear();
            return None;
        }
        (active.label.clone(), active.side, bounds, active.shown_at)
    };

    let progress: f32 = if cx.reduce_motion() {
        1.0
    } else {
        let raw = (shown_at.elapsed().as_secs_f32() * 1000.0 / ENTER_DURATION_MS).clamp(0.0, 1.0);
        if raw < 1.0 {
            window.request_animation_frame();
        }
        1.0 - (1.0 - raw).powi(3)
    };

    let win_size = window.viewport_size();
    let pad = gpui_component::window_paddings(window);
    let client_inset = window.client_inset().unwrap_or(px(0.0));
    let visible = Bounds::new(
        point(pad.left, pad.top),
        gpui::size(
            (win_size.width - pad.left - pad.right).max(px(1.0)),
            (win_size.height - pad.top - pad.bottom).max(px(1.0)),
        ),
    );
    let resolved_side = resolve_side(side, bounds, visible);
    let (attach_anchor, tip_anchor, offset) =
        resolve_anchors(resolved_side, bounds, visible, progress);

    let (text, shortcut) = split_tooltip_shortcut(label.as_ref());
    let keycap_bg = theme.surface.opacity(0.15);
    let keycap_ink = theme.surface.opacity(0.92);
    let max_w = compute_tooltip_max_width(resolved_side, bounds, visible);

    let pill = div()
        .debug_selector(|| "orbit-tooltip-pill".to_owned())
        .max_w(px(max_w))
        .px(px(11.0))
        .py(px(6.0))
        .rounded(px(8.0 + 4.0 * progress))
        .bg(theme.ink)
        .text_color(theme.surface)
        .shadow_md()
        .opacity(progress)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(
            div()
                .min_w_0()
                .flex_shrink(1.0)
                .font_family(FONT_DISPLAY)
                .text_size(px(12.0))
                .line_height(px(15.5))
                .font_weight(FontWeight::MEDIUM)
                .child(text.to_owned()),
        )
        .when_some(shortcut, |el, key| {
            el.child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(6.0))
                    .bg(keycap_bg)
                    .font_family(FONT_MONO)
                    .text_size(px(10.5))
                    .line_height(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(keycap_ink)
                    .child(key.to_owned()),
            )
        });

    // Compensate for GPUI's `anchored()` unconditionally adding `window.client_inset` to the
    // snap margin even when a Linux tiled window draws zero shadow padding (`pad == 0`).
    let snap_edges = gpui::Edges {
        top: pad.top + px(TOOLTIP_MARGIN) - client_inset,
        right: pad.right + px(TOOLTIP_MARGIN) - client_inset,
        bottom: pad.bottom + px(TOOLTIP_MARGIN) - client_inset,
        left: pad.left + px(TOOLTIP_MARGIN) - client_inset,
    };

    Some(
        deferred(
            anchored()
                .attach(bounds, attach_anchor)
                .anchor(tip_anchor)
                .offset(offset)
                .snap_to_window_with_margin(snap_edges)
                .child(pill),
        )
        .with_priority(300)
        .into_any_element(),
    )
}

const TOOLTIP_MARGIN: f32 = 10.0;
const TOOLTIP_MAX_WIDTH: f32 = 280.0;

fn compute_tooltip_max_width(
    side: TooltipSide,
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
) -> f32 {
    let available = match side {
        TooltipSide::Right => f32::from(visible.right() - bounds.right()) - TOOLTIP_MARGIN - 12.0,
        TooltipSide::Top | TooltipSide::Bottom | TooltipSide::Auto => {
            f32::from(visible.size.width) - 2.0 * TOOLTIP_MARGIN
        }
    };
    available.clamp(120.0, TOOLTIP_MAX_WIDTH)
}

fn resolve_anchors(
    side: TooltipSide,
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    progress: f32,
) -> (Anchor, Anchor, gpui::Point<Pixels>) {
    // Edge-hugging buttons align flush with their own edge within the visible frame so tooltips
    // stay visually locked to their trigger without overflowing or over-clamping.
    let near_right = bounds.right() >= visible.right() - px(72.0);
    let near_left = bounds.left() <= visible.left() + px(72.0);
    match side {
        TooltipSide::Top => {
            let (attach, tip) = if near_right {
                (Anchor::TopRight, Anchor::BottomRight)
            } else if near_left {
                (Anchor::TopLeft, Anchor::BottomLeft)
            } else {
                (Anchor::TopCenter, Anchor::BottomCenter)
            };
            (attach, tip, point(px(0.0), px(-3.0 - 5.0 * progress)))
        }
        TooltipSide::Bottom | TooltipSide::Auto => {
            let (attach, tip) = if near_right {
                (Anchor::BottomRight, Anchor::TopRight)
            } else if near_left {
                (Anchor::BottomLeft, Anchor::TopLeft)
            } else {
                (Anchor::BottomCenter, Anchor::TopCenter)
            };
            (attach, tip, point(px(0.0), px(3.0 + 5.0 * progress)))
        }
        TooltipSide::Right => (
            Anchor::RightCenter,
            Anchor::LeftCenter,
            point(px(5.0 + 5.0 * progress), px(0.0)),
        ),
    }
}

fn resolve_side(side: TooltipSide, bounds: Bounds<Pixels>, visible: Bounds<Pixels>) -> TooltipSide {
    match side {
        TooltipSide::Auto => {
            if visible.size.width >= px(640.0) && bounds.right() <= visible.left() + px(86.0) {
                TooltipSide::Right
            } else if bounds.bottom() >= visible.bottom() - px(72.0) {
                TooltipSide::Top
            } else {
                TooltipSide::Bottom
            }
        }
        explicit => explicit,
    }
}

/// Splits trailing shortcut hints like `"Lock private notes (Ctrl+L)"` into
/// `("Lock private notes", Some("Ctrl+L"))` so shortcuts render as DM Mono keycaps.
#[must_use]
pub fn split_tooltip_shortcut(raw: &str) -> (&str, Option<&str>) {
    if let Some(trimmed) = raw.strip_suffix(')')
        && let Some((head, tail)) = trimmed.rsplit_once(" (")
        && !head.is_empty()
        && is_shortcut_hint(tail)
    {
        return (head, Some(tail));
    }
    (raw, None)
}

fn is_shortcut_hint(s: &str) -> bool {
    matches!(s, "Esc" | "Enter" | "Tab")
        || s.starts_with("Ctrl+")
        || s.starts_with("Cmd+")
        || s.starts_with("Alt+")
        || s.starts_with("Shift+")
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    #[test]
    fn splits_keyboard_shortcuts_but_preserves_descriptive_parentheses() {
        assert_eq!(
            split_tooltip_shortcut("Lock private notes (Ctrl+L)"),
            ("Lock private notes", Some("Ctrl+L"))
        );
        assert_eq!(
            split_tooltip_shortcut("Back to Notes (Esc)"),
            ("Back to Notes", Some("Esc"))
        );
        assert_eq!(
            split_tooltip_shortcut("AI Assistant (MCP)"),
            ("AI Assistant (MCP)", None)
        );
        assert_eq!(
            split_tooltip_shortcut("Sync (conflicts pending)"),
            ("Sync (conflicts pending)", None)
        );
    }

    #[test]
    fn tooltip_max_width_clamps_for_compact_and_right_anchored_bounds() {
        let compact = Bounds::new(point(px(0.0), px(0.0)), size(px(396.0), px(550.0)));
        let right_edge_switch = Bounds::new(point(px(320.0), px(120.0)), size(px(46.0), px(28.0)));
        let max_w = compute_tooltip_max_width(TooltipSide::Bottom, right_edge_switch, compact);
        assert!((max_w - 280.0).abs() < 0.01);
        let tiny = Bounds::new(point(px(0.0), px(0.0)), size(px(220.0), px(400.0)));
        assert!(
            (compute_tooltip_max_width(TooltipSide::Bottom, right_edge_switch, tiny) - 200.0).abs()
                < 0.01
        );

        let tight_right = Bounds::new(point(px(200.0), px(120.0)), size(px(45.0), px(45.0)));
        let max_right = compute_tooltip_max_width(TooltipSide::Right, tight_right, compact);
        assert!(max_right <= 396.0 - 245.0 - 22.0 + 0.01);
    }

    #[test]
    fn auto_side_places_left_rail_right_and_bottom_toolbar_above() {
        let expanded = Bounds::new(point(px(0.0), px(0.0)), size(px(1080.0), px(700.0)));
        let rail_btn = Bounds::new(point(px(14.0), px(120.0)), size(px(45.0), px(45.0)));
        assert_eq!(
            resolve_side(TooltipSide::Auto, rail_btn, expanded),
            TooltipSide::Right
        );

        let bottom_fmt = Bounds::new(point(px(500.0), px(652.0)), size(px(32.0), px(30.0)));
        assert_eq!(
            resolve_side(TooltipSide::Auto, bottom_fmt, expanded),
            TooltipSide::Top
        );

        let top_btn = Bounds::new(point(px(900.0), px(18.0)), size(px(34.0), px(34.0)));
        assert_eq!(
            resolve_side(TooltipSide::Auto, top_btn, expanded),
            TooltipSide::Bottom
        );

        let right_edge_btn = Bounds::new(point(px(1038.0), px(18.0)), size(px(34.0), px(34.0)));
        assert_eq!(
            resolve_anchors(TooltipSide::Bottom, right_edge_btn, expanded, 1.0).0,
            Anchor::BottomRight
        );
        assert_eq!(
            resolve_anchors(TooltipSide::Bottom, right_edge_btn, expanded, 1.0).1,
            Anchor::TopRight
        );

        // Floating window with 20px Wayland shadow padding on each side.
        let floating = Bounds::new(point(px(20.0), px(20.0)), size(px(1080.0), px(700.0)));
        let floating_right_btn = Bounds::new(point(px(1055.0), px(31.0)), size(px(34.0), px(34.0)));
        assert_eq!(
            resolve_anchors(TooltipSide::Bottom, floating_right_btn, floating, 1.0).0,
            Anchor::BottomRight
        );

        let center_btn = Bounds::new(point(px(500.0), px(18.0)), size(px(34.0), px(34.0)));
        assert_eq!(
            resolve_anchors(TooltipSide::Bottom, center_btn, expanded, 1.0).0,
            Anchor::BottomCenter
        );
    }
}
