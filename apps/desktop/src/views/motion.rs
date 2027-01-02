use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use aeronote_domain::NoteId;
use gpui::prelude::FluentBuilder as _;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, ClickEvent, ContentMask, Corners,
    DispatchPhase, Div, Element, ElementId, Entity, Focusable as _, FontWeight, GlobalElementId,
    Hsla, InspectorElementId, InteractiveElement, IntoElement, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels, Point,
    RenderOnce, ScrollHandle, SharedString, SpringAnimation, SpringConfig, SpringPlayback,
    SpringState, Stateful, StatefulInteractiveElement, Styled, TimedTransformation, Transformation,
    Window, canvas, div, fill, point, px, radians, size, svg,
};
use gpui_component::input::{EditorState, Input, InputState};
use gpui_component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};

use crate::store::AppStore;
use crate::theme::{FONT_DISPLAY, FONT_MONO, OrbitTheme, mix_hsla};

const WHEEL_SPRING: SpringConfig = SpringConfig::new(1600.0, 80.0, 1.0);

/// A normalized timeline that can reverse in place while a surface is moving.
#[derive(Default)]
pub(super) struct Transition {
    value: f32,
    last: Option<Instant>,
}

impl Transition {
    pub(super) fn advance(
        &mut self,
        open: bool,
        duration_ms: u64,
        window: &Window,
        cx: &App,
    ) -> f32 {
        let target = if open { 1.0 } else { 0.0 };
        let now = Instant::now();
        let delta = self.last.take().map_or(0.0, |last| {
            (now - last).div_duration_f32(Duration::from_millis(duration_ms))
        });
        self.value = if cx.reduce_motion() {
            target
        } else if open {
            (self.value + delta).min(1.0)
        } else {
            (self.value - delta).max(0.0)
        };
        if (self.value - target).abs() > f32::EPSILON {
            self.last = Some(now);
            window.request_animation_frame();
        }
        self.value
    }
}

pub(super) fn entrance(duration_ms: u64) -> Animation {
    Animation::new(Duration::from_millis(duration_ms)).with_easing(|t| 1.0 - (1.0 - t).powi(3))
}

/// Only animate a new destination. A resolver temporarily replaces the entire
/// workspace, so its original page, note and editor must remount fully visible.
pub(super) fn reveal(
    id: impl Into<ElementId>,
    content: AnyElement,
    playback: SpringPlayback,
) -> impl IntoElement {
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .relative()
        .child(content)
        .with_spring(
            id,
            SpringAnimation::new(SpringConfig::new(1024., 64., 1.))
                .to(true)
                .from(false)
                .playback(playback),
            |el, phase| el.opacity(phase.0).left(px(8.0 * (1.0 - phase.0))),
        )
}

/// Keep the hit area fixed while the corners respond to the pointer.
#[derive(IntoElement)]
pub(super) struct NoteCard(pub Stateful<Div>);

impl RenderOnce for NoteCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = Element::id(&self.0).unwrap_or_else(|| ElementId::from("card"));
        let hover = window.use_keyed_state(id, cx, |_, _| false);
        let hovered = *hover.read(cx);
        let spring_id = ("card-shape", hover.entity_id());
        self.0
            .on_hover(move |over, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *over;
                    cx.notify();
                });
            })
            .hover(Styled::shadow_sm)
            .active(|style| style.rounded(px(10.0)))
            .with_spring(
                spring_id,
                SpringAnimation::new(SpringConfig::new(1024.0, 64.0, 1.0)).to(hovered),
                |card, phase| card.rounded(px(20.0 - 6.0 * phase.0)),
            )
    }
}

/// Click callback shared by expressive icon controls.
pub(super) type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

const ICON_SWAP_SECS: f32 = 0.22;

struct IconSwapState {
    last_icon: &'static str,
    swapped_at: Option<Instant>,
}

/// Computes `(scale, rotation_radians, dx_px, dy_px)` for a canonical Orbit icon given
/// normalized hover (`0..1`) and active/selected (`0..1`) spring phases.
fn icon_motion_parts(icon_name: &str, hover: f32, active: f32) -> (f32, f32, f32, f32) {
    let h = hover.clamp(0.0, 1.0);
    let s = active.clamp(0.0, 1.0);
    match icon_name {
        // Plus spins a crisp quarter-turn into symmetry on hover.
        "plus" => (1.0 + 0.08 * h, std::f32::consts::FRAC_PI_2 * h, 0.0, 0.0),
        // Settings gear turns smoothly on hover and locks turned when selected.
        "settings" | "settings-filled" => (1.0 + 0.05 * h, 0.56 * h + 0.78 * s, 0.0, 0.0),
        // Pushpin tilts into a pinned angle when selected, with a gentle hover lean.
        "pin" | "pin-filled" => (
            1.0 + 0.07 * h,
            -0.56 * s - 0.18 * h * (1.0 - s),
            0.0,
            1.0 * s - 0.8 * h * (1.0 - s),
        ),
        // Close / clear X does a crisp quarter-turn on hover.
        "close" => (1.0 + 0.07 * h, std::f32::consts::FRAC_PI_2 * h, 0.0, 0.0),
        // Sync turns clockwise on hover; Restore (Undo/Unarchive) turns counter-clockwise.
        "sync" => (1.0 + 0.06 * h, 0.65 * h, 0.0, 0.0),
        "restore" => (1.0 + 0.06 * h, -0.55 * h, 0.0, 0.0),
        // Trash rocks slightly upward like lifting a lid.
        "trash" => (1.0 + 0.07 * h, -0.18 * h, 0.0, -0.8 * h),
        // Archive tucks neatly downward.
        "archive" => (1.0 + 0.05 * h, 0.0, 0.0, 1.6 * h),
        // Directional navigation nudges in the direction of travel.
        "left" | "previous" | "backspace" => (1.0, 0.0, -2.2 * h, 0.0),
        "right" | "arrow" => (1.0, 0.0, 2.2 * h, 0.0),
        // Download nudges down; external link leans up-right.
        "download" => (1.0 + 0.05 * h, 0.0, 0.0, 1.8 * h),
        "external-link" => (1.0 + 0.05 * h, 0.0, 1.2 * h, -1.2 * h),
        // Expand breathes out; collapse tucks in; window chrome minus stays calm and stationary.
        "expand" => (1.0 + 0.11 * h, 0.0, 0.0, 0.0),
        "collapse" => (1.0 - 0.10 * h, 0.0, 0.0, 0.0),
        "minus" => (1.0, 0.0, 0.0, 0.0),
        // Sun turns warmly; moon rocks softly; lock/unlock give a latch lean.
        "sun" => (1.0 + 0.08 * h, 0.45 * h, 0.0, 0.0),
        "moon" => (1.0 + 0.08 * h, -0.26 * h, 0.0, 0.0),
        "lock" | "lock-filled" | "unlock" | "unlock-filled" => {
            (1.0 + 0.08 * h, -0.14 * h, 0.0, 0.0)
        }
        // AI assistant and search glass get a subtle tilt + pop.
        "mcp" | "mcp-filled" => (1.0 + 0.09 * h + 0.04 * s, -0.14 * h, 0.0, 0.0),
        "search" => (1.0 + 0.08 * s + 0.05 * h, -0.16 * s - 0.10 * h, 0.0, 0.0),
        // Formatting & utility icons get a crisp micro-pop.
        _ => (1.0 + 0.08 * h + 0.04 * s, 0.0, 0.0, 0.0),
    }
}

/// Canvas expansion factor matching `icons-padded/{name}.svg` (`viewBox="-720 -720 2400 2400"`
/// over the canonical `960×960` Material Symbols em square = `2.5×`).
pub(super) const PADDED_ICON_SCALE: f32 = 60.0 / 24.0;

/// Wraps a GPU-transformed `icons-padded/{name}.svg` inside a clipped `size_px + 4px` frame
/// while preserving an exact `size_px × size_px` layout footprint, eliminating GPUI's 0px-padded
/// texture-atlas bilinear corner bleed on rotated/scaled icons.
pub(super) fn render_padded_svg(
    name: &str,
    size_px: f32,
    color: Hsla,
    transform: Option<Transformation>,
    timed: Option<TimedTransformation>,
) -> AnyElement {
    const CLIP_PAD: f32 = 2.0;
    let clip_size = size_px + CLIP_PAD * 2.0;
    let svg_size = size_px * PADDED_ICON_SCALE;
    let inset = (clip_size - svg_size) * 0.5;

    let mut icon = svg()
        .path(SharedString::from(format!("icons-padded/{name}.svg")))
        .size_full()
        .text_color(color);
    if let Some(t) = timed {
        icon = icon.with_timed_transformation(t);
    } else if let Some(t) = transform {
        icon = icon.with_transformation(t);
    }

    div()
        .relative()
        .w(px(size_px))
        .h(px(size_px))
        .flex_none()
        .child(
            div()
                .absolute()
                .top(px(-CLIP_PAD))
                .left(px(-CLIP_PAD))
                .w(px(clip_size))
                .h(px(clip_size))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top(px(inset))
                        .left(px(inset))
                        .w(px(svg_size))
                        .h(px(svg_size))
                        .child(icon),
                ),
        )
        .into_any_element()
}

/// Builds a GPU-transformed SVG icon respecting hover, active, swap-in, and continuous spin.
#[allow(clippy::too_many_arguments)]
pub(super) fn orbit_icon_motion(
    name: &str,
    size_px: f32,
    color: Hsla,
    hover: f32,
    active: f32,
    swap_t: f32,
    spinning: bool,
    reduce_motion: bool,
) -> AnyElement {
    if reduce_motion {
        return super::orbit_icon(name, size_px, color);
    }
    if spinning {
        return render_padded_svg(
            name,
            size_px,
            color,
            None,
            Some(TimedTransformation::rotation(
                Duration::from_millis(1150),
                Transformation::default(),
            )),
        );
    }
    let (mut sc, mut rot, dx, mut dy) = icon_motion_parts(name, hover, active);
    let mut alpha = 1.0_f32;
    if swap_t < 1.0 {
        let inv = 1.0 - swap_t;
        let spin = match name {
            "sun" | "moon" => -0.85 * inv,
            "restore" => 0.55 * inv,
            "lock" | "lock-filled" | "unlock" | "unlock-filled" | "check" => -0.35 * inv,
            "settings" | "settings-filled" | "pin" | "pin-filled" | "grid" | "grid-filled" => 0.0,
            _ => -0.22 * inv,
        };
        sc *= 0.80 + 0.20 * swap_t;
        rot += spin;
        dy += 2.5 * inv;
        alpha = swap_t.clamp(0.0, 1.0);
    }
    render_padded_svg(
        name,
        size_px,
        color,
        Some(
            Transformation::default()
                .with_scaling(size(sc, sc))
                .with_rotation(radians(rot))
                .with_translation(point(px(dx), px(dy)))
                .with_alpha(alpha),
        ),
        None,
    )
}

/// Advances a keyed swap-in transition whenever `icon_name` changes after initial mount.
fn advance_icon_swap(
    key: ElementId,
    icon_name: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    if cx.reduce_motion() {
        return 1.0;
    }
    let state = window.use_keyed_state(key, cx, |_, _| IconSwapState {
        last_icon: icon_name,
        swapped_at: None,
    });
    let t = state.update(cx, |st, _| {
        if st.last_icon != icon_name {
            st.last_icon = icon_name;
            st.swapped_at = Some(Instant::now());
        }
        let Some(started) = st.swapped_at else {
            return 1.0;
        };
        let raw = (started.elapsed().as_secs_f32() / ICON_SWAP_SECS).clamp(0.0, 1.0);
        if raw >= 1.0 {
            st.swapped_at = None;
            1.0
        } else {
            1.0 - (1.0 - raw).powi(3)
        }
    });
    if t < 1.0 {
        window.request_animation_frame();
    }
    t
}

/// Standalone icon that automatically animates in whenever its `icon_name` swaps
/// (e.g. `lock` ↔ `unlock`, `sun` ↔ `moon`, `copy` ↔ `check`), with zero flicker on initial mount.
#[derive(IntoElement)]
pub(super) struct AliveSwapIcon {
    pub id: ElementId,
    pub icon_name: &'static str,
    pub size_px: f32,
    pub color: Hsla,
    pub spinning: bool,
}

impl RenderOnce for AliveSwapIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        let swap_t = advance_icon_swap(
            ElementId::from((self.id, "swap")),
            self.icon_name,
            window,
            cx,
        );
        orbit_icon_motion(
            self.icon_name,
            self.size_px,
            self.color,
            0.0,
            0.0,
            swap_t,
            self.spinning,
            reduce_motion,
        )
    }
}

/// Circular icon button that morphs its corners, background tint, and inner icon on hover and press.
#[derive(IntoElement)]
pub(super) struct ExpressiveIconButton {
    pub id: ElementId,
    pub icon_name: &'static str,
    pub tooltip: Option<SharedString>,
    pub tooltip_side: super::tooltip::TooltipSide,
    pub btn_size: f32,
    pub icon_size: f32,
    pub fg: Hsla,
    pub bg: Option<Hsla>,
    pub hover_bg: Hsla,
    pub spinning: bool,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressiveIconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use super::tooltip::OrbitTooltipExt as _;

        let reduce_motion = cx.reduce_motion();
        let hover_state =
            window.use_keyed_state(ElementId::from((self.id.clone(), "hover")), cx, |_, _| {
                false
            });
        let hovered = *hover_state.read(cx);
        let swap_t = advance_icon_swap(
            ElementId::from((self.id.clone(), "icon-swap")),
            self.icon_name,
            window,
            cx,
        );
        let spring_id = ("ib-hover", hover_state.entity_id());
        let fill_id = ElementId::from((self.id.clone(), "ib-fill"));
        let circle_r = self.btn_size * 0.5;
        let hover_r = (self.btn_size * 0.34).max(10.0);
        let press_r = (self.btn_size * 0.25).max(8.0);
        let idle_bg = self.bg.unwrap_or_else(|| self.hover_bg.opacity(0.0));
        let hover_bg = self.hover_bg;
        let icon_name = self.icon_name;
        let icon_size = self.icon_size;
        let fg = self.fg;
        let spinning = self.spinning;
        let on_click = self.on_click;
        let tip_side = self.tooltip_side;
        let id_debug = self.id.to_string();

        div()
            .id(self.id)
            .debug_selector(move || id_debug.clone())
            .w(px(self.btn_size))
            .h(px(self.btn_size))
            .flex_none()
            .cursor_pointer()
            .when_some(self.tooltip, |el, tip| el.orbit_tooltip_side(tip_side, tip))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |ev, window, cx| on_click(ev, window, cx))
            .child(
                div()
                    .id(fill_id)
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_hover(move |over, _, cx| {
                        hover_state.update(cx, |h, cx| {
                            *h = *over;
                            cx.notify();
                        });
                    })
                    .active(move |s| s.rounded(px(press_r)))
                    .with_spring(
                        spring_id,
                        SpringAnimation::new(SpringConfig::new(900.0, 52.0, 1.0)).to(hovered),
                        move |el, phase| {
                            let p = phase.0.clamp(0.0, 1.0);
                            el.rounded(px(circle_r - (circle_r - hover_r) * p))
                                .bg(mix_hsla(idle_bg, hover_bg, p))
                                .child(orbit_icon_motion(
                                    icon_name,
                                    icon_size,
                                    fg,
                                    p,
                                    0.0,
                                    swap_t,
                                    spinning,
                                    reduce_motion,
                                ))
                        },
                    ),
            )
    }
}

/// Icon toggle button for the Compact top bar and Expanded navigation rail.
/// Morphs between a circle and rounded square on selection while animating icon and colors.
#[derive(IntoElement)]
pub(super) struct ExpressiveIconToggle {
    pub id: ElementId,
    pub icon_name: &'static str,
    pub tooltip: Option<SharedString>,
    pub tooltip_side: super::tooltip::TooltipSide,
    pub btn_size: f32,
    pub icon_size: f32,
    pub active_radius: f32,
    pub selected: bool,
    pub spinning: bool,
    pub idle_bg: Option<Hsla>,
    pub hover_bg: Hsla,
    pub active_bg: Hsla,
    pub active_hover_bg: Hsla,
    pub idle_fg: Hsla,
    pub active_fg: Hsla,
    pub badge: Option<(Hsla, Hsla)>,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressiveIconToggle {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use super::tooltip::OrbitTooltipExt as _;

        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "tog-hover")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        let swap_t = advance_icon_swap(
            ElementId::from((self.id.clone(), "tog-swap")),
            self.icon_name,
            window,
            cx,
        );
        let sel_spring_id = ("tog-sel", hover_state.entity_id());
        let hov_spring_id = ("tog-hov", hover_state.entity_id());
        let fill_id = ElementId::from((self.id.clone(), "tog-fill"));

        let circle_r = self.btn_size * 0.5;
        let hover_r = (self.btn_size * 0.36).max(self.active_radius + 1.5);
        let press_r = (self.btn_size * 0.24).max(8.0);
        let idle_bg = self.idle_bg.unwrap_or_else(|| self.hover_bg.opacity(0.0));
        let hover_bg = self.hover_bg;
        let active_bg = self.active_bg;
        let active_hover_bg = self.active_hover_bg;
        let icon_idle_color = self.idle_fg;
        let icon_active_color = self.active_fg;
        let active_radius = self.active_radius;
        let icon_name = self.icon_name;
        let icon_size = self.icon_size;
        let spinning = self.spinning;
        let badge = self.badge;
        let on_click = self.on_click;
        let tip_side = self.tooltip_side;

        div()
            .id(self.id.clone())
            .debug_selector(move || self.id.to_string())
            .w(px(self.btn_size))
            .h(px(self.btn_size))
            .flex_none()
            .cursor_pointer()
            .when_some(self.tooltip, |el, tip| el.orbit_tooltip_side(tip_side, tip))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |ev, window, cx| on_click(ev, window, cx))
            .with_spring(
                sel_spring_id,
                SpringAnimation::new(SpringConfig::new(720.0, 44.0, 1.0)).to(self.selected),
                move |el, sel_phase| {
                    let s = sel_phase.0.clamp(0.0, 1.0);
                    let fg = mix_hsla(icon_idle_color, icon_active_color, s);
                    let hover_state = hover_state.clone();
                    el.child(
                        div()
                            .id(fill_id.clone())
                            .relative()
                            .size_full()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_hover(move |over, _, cx| {
                                hover_state.update(cx, |h, cx| {
                                    *h = *over;
                                    cx.notify();
                                });
                            })
                            .active(move |s| s.rounded(px(press_r)))
                            .with_spring(
                                hov_spring_id,
                                SpringAnimation::new(SpringConfig::new(900.0, 52.0, 1.0))
                                    .to(hovered),
                                move |inner, hov_phase| {
                                    let h = hov_phase.0.clamp(0.0, 1.0);
                                    let unselected_r = circle_r - (circle_r - hover_r) * h;
                                    let radius = unselected_r + (active_radius - unselected_r) * s;
                                    let unselected_bg = mix_hsla(idle_bg, hover_bg, h);
                                    let selected_bg = mix_hsla(active_bg, active_hover_bg, h);
                                    inner
                                        .rounded(px(radius))
                                        .bg(mix_hsla(unselected_bg, selected_bg, s))
                                        .child(orbit_icon_motion(
                                            icon_name,
                                            icon_size,
                                            fg,
                                            h,
                                            s,
                                            swap_t,
                                            spinning,
                                            reduce_motion,
                                        ))
                                        .when_some(badge, |btn, (dot_color, ring_color)| {
                                            btn.child(
                                                div()
                                                    .absolute()
                                                    .top(px(7.0))
                                                    .right(px(7.0))
                                                    .w(px(8.0))
                                                    .h(px(8.0))
                                                    .rounded_full()
                                                    .bg(dot_color)
                                                    .border_1()
                                                    .border_color(ring_color),
                                            )
                                        })
                                },
                            ),
                    )
                },
            )
    }
}

/// Material 3 Expressive pill button with spring hover corner/color/border morph and alive icon motion.
#[derive(IntoElement)]
pub(super) struct ExpressivePillButton {
    pub id: ElementId,
    pub label: SharedString,
    pub icon_name: Option<SharedString>,
    pub icon_size: f32,
    pub icon_fg: Option<Hsla>,
    pub height: f32,
    pub pad_x: f32,
    pub gap: f32,
    pub text_size: f32,
    pub font_weight: FontWeight,
    pub idle_radius: f32,
    pub hover_radius: f32,
    pub bg: Hsla,
    pub fg: Hsla,
    pub hover_fg: Option<Hsla>,
    pub border: Option<Hsla>,
    pub hover_border: Option<Hsla>,
    pub hover_bg: Hsla,
    pub tooltip: Option<SharedString>,
    pub enter_icon: bool,
    pub spinning: bool,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressivePillButton {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "pill-hover")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        let spring_id = ("pill-hov", hover_state.entity_id());
        let fill_id = ElementId::from((self.id.clone(), "pill-fill"));
        let enter_id = ElementId::from((self.id.clone(), "pill-icon-enter"));
        let bg = self.bg;
        let hover_bg = self.hover_bg;
        let fg = self.fg;
        let hover_ink = self.hover_fg.unwrap_or(fg);
        let icon_idle_fg = self.icon_fg.unwrap_or(fg);
        let icon_hover_fg = self.hover_fg.unwrap_or(icon_idle_fg);
        let idle_border = self.border;
        let hover_border = self.hover_border.or(idle_border);
        let idle_r = self.idle_radius;
        let hover_r = self.hover_radius;
        let pad_x = self.pad_x;
        let gap = self.gap;
        let text_size = self.text_size;
        let font_weight = self.font_weight;
        let icon_name = self.icon_name;
        let icon_size = self.icon_size;
        let enter_icon = self.enter_icon;
        let spinning = self.spinning;
        let label = self.label;
        let on_click = self.on_click;

        div()
            .id(self.id)
            .h(px(self.height))
            .flex_none()
            .cursor_pointer()
            .when_some(self.tooltip, super::tooltip::OrbitTooltipExt::orbit_tooltip)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |ev, window, cx| on_click(ev, window, cx))
            .child(
                div()
                    .id(fill_id)
                    .h_full()
                    .px(px(pad_x))
                    .text_size(px(text_size))
                    .font_weight(font_weight)
                    .font_family(FONT_DISPLAY)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(gap))
                    .when(idle_border.is_some(), Styled::border_1)
                    .on_hover(move |over, _, cx| {
                        hover_state.update(cx, |h, cx| {
                            *h = *over;
                            cx.notify();
                        });
                    })
                    .active(|s| s.rounded(px(9.0)))
                    .with_spring(
                        spring_id,
                        SpringAnimation::new(SpringConfig::new(900.0, 52.0, 1.0)).to(hovered),
                        move |el, phase| {
                            let h = phase.0.clamp(0.0, 1.0);
                            let r = idle_r + (hover_r - idle_r) * h;
                            let text_c = mix_hsla(fg, hover_ink, h);
                            let ic_c = mix_hsla(icon_idle_fg, icon_hover_fg, h);
                            el.rounded(px(r))
                                .bg(mix_hsla(bg, hover_bg, h))
                                .text_color(text_c)
                                .when_some(idle_border.zip(hover_border), |el, (b0, b1)| {
                                    el.border_color(mix_hsla(b0, b1, h))
                                })
                                .when_some(icon_name.as_ref(), |el, name| {
                                    let icon_el = orbit_icon_motion(
                                        name,
                                        icon_size,
                                        ic_c,
                                        h,
                                        0.0,
                                        1.0,
                                        spinning,
                                        reduce_motion,
                                    );
                                    if enter_icon && !reduce_motion {
                                        el.child(div().child(icon_el).with_animation(
                                            enter_id.clone(),
                                            entrance(250),
                                            |wrap, t| {
                                                wrap.relative().top(px(6.0 * (1.0 - t))).opacity(t)
                                            },
                                        ))
                                    } else {
                                        el.child(icon_el)
                                    }
                                })
                                .child(label.clone())
                        },
                    ),
            )
    }
}

/// Expressive Private Vault lock/unlock pill shared by Expanded's vertical rail and Compact's top bar.
/// Smoothly springs hover corners & colors, tilts/pops the padlock on hover, and latch-pops on lock↔unlock.
#[derive(IntoElement)]
pub(super) struct ExpressiveVaultButton {
    pub id: ElementId,
    pub vertical: bool,
    pub width: f32,
    pub height: f32,
    pub idle_radius: f32,
    pub hover_radius: f32,
    pub icon_name: &'static str,
    pub icon_size: f32,
    pub lock_t: f32,
    pub timer_text: SharedString,
    pub timer_size: f32,
    pub idle_bg: Option<Hsla>,
    pub hover_bg: Hsla,
    pub fg: Hsla,
    pub tooltip: Option<SharedString>,
    pub tooltip_side: super::tooltip::TooltipSide,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressiveVaultButton {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use super::tooltip::OrbitTooltipExt as _;

        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "vault-hover")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        let swap_t = advance_icon_swap(
            ElementId::from((self.id.clone(), "vault-swap")),
            self.icon_name,
            window,
            cx,
        );
        let spring_id = ("vault-hov", hover_state.entity_id());
        let fill_id = ElementId::from((self.id.clone(), "vault-fill"));
        let idle_bg = self.idle_bg.unwrap_or_else(|| self.hover_bg.opacity(0.0));
        let hover_bg = self.hover_bg;
        let idle_r = self.idle_radius;
        let hover_r = self.hover_radius;
        let fg = self.fg;
        let icon_name = self.icon_name;
        let icon_size = self.icon_size;
        let lock_t = self.lock_t;
        let timer_text = self.timer_text;
        let timer_size = self.timer_size;
        let vertical = self.vertical;
        let tip_side = self.tooltip_side;
        let on_click = self.on_click;

        div()
            .id(self.id)
            .w(px(self.width))
            .h(px(self.height))
            .flex_none()
            .cursor_pointer()
            .when_some(self.tooltip, |el, tip| el.orbit_tooltip_side(tip_side, tip))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |ev, window, cx| on_click(ev, window, cx))
            .child(
                div()
                    .id(fill_id)
                    .size_full()
                    .overflow_hidden()
                    .flex()
                    .when(vertical, Styled::flex_col)
                    .when(!vertical, Styled::flex_row)
                    .items_center()
                    .justify_center()
                    .gap(px(if vertical { 3.0 } else { 5.0 } * lock_t))
                    .on_hover(move |over, _, cx| {
                        hover_state.update(cx, |h, cx| {
                            *h = *over;
                            cx.notify();
                        });
                    })
                    .active(|s| s.rounded(px(10.0)))
                    .with_spring(
                        spring_id,
                        SpringAnimation::new(SpringConfig::new(900.0, 52.0, 1.0)).to(hovered),
                        move |el, phase| {
                            let h = phase.0.clamp(0.0, 1.0);
                            let r = idle_r + (hover_r - idle_r) * h;
                            el.rounded(px(r))
                                .bg(mix_hsla(idle_bg, hover_bg, h))
                                .text_color(fg)
                                .child(orbit_icon_motion(
                                    icon_name,
                                    icon_size,
                                    fg,
                                    h,
                                    lock_t,
                                    swap_t,
                                    false,
                                    reduce_motion,
                                ))
                                .when(lock_t > 0.05, |el| {
                                    el.child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .text_size(px(timer_size))
                                            .line_height(px(timer_size + 1.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(fg)
                                            .opacity(((lock_t - 0.25) / 0.75).clamp(0.0, 1.0))
                                            .whitespace_nowrap()
                                            .child(timer_text.clone()),
                                    )
                                })
                        },
                    ),
            )
    }
}

/// Damped horizontal shake offset (`px`) for a wrong-PIN error timestamp.
pub(super) fn error_shake_x(
    error_at: Option<Instant>,
    window: &Window,
    reduce_motion: bool,
) -> f32 {
    const SHAKE_SECS: f32 = 0.36;
    if reduce_motion {
        return 0.0;
    }
    let Some(started) = error_at else {
        return 0.0;
    };
    let raw = started.elapsed().as_secs_f32() / SHAKE_SECS;
    if raw >= 1.0 {
        return 0.0;
    }
    window.request_animation_frame();
    let decay = 1.0 - raw;
    (raw * 5.0 * std::f32::consts::PI).sin() * decay * decay * 10.0
}

/// Tactile PIN keypad button reactive to mouse hover/press AND physical keyboard typing.
#[derive(IntoElement)]
pub(super) struct ExpressivePinKey {
    pub id: ElementId,
    pub width: f32,
    pub height: f32,
    pub label: Option<SharedString>,
    pub icon_name: Option<&'static str>,
    pub idle_bg: Hsla,
    pub hover_bg: Hsla,
    pub press_bg: Hsla,
    pub idle_fg: Hsla,
    pub press_fg: Hsla,
    pub tapped_at: Option<Instant>,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressivePinKey {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const TAP_SECS: f32 = 0.16;

        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "pin-key-hover")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        let tap_flash = if reduce_motion {
            0.0
        } else if let Some(started) = self.tapped_at {
            let raw = (started.elapsed().as_secs_f32() / TAP_SECS).clamp(0.0, 1.0);
            if raw < 1.0 {
                window.request_animation_frame();
                (1.0 - raw).powi(2)
            } else {
                0.0
            }
        } else {
            0.0
        };

        let spring_id = ("pin-key-hov", hover_state.entity_id());
        let pill_r = self.height * 0.5;
        let hover_r = (self.height * 0.34).max(16.0);
        let tap_r = (self.height * 0.24).max(12.0);
        let idle_bg = self.idle_bg;
        let hover_bg = self.hover_bg;
        let press_bg = self.press_bg;
        let ink_idle = self.idle_fg;
        let ink_press = self.press_fg;
        let label = self.label;
        let icon_name = self.icon_name;
        let on_click = self.on_click;

        div()
            .id(self.id)
            .w(px(self.width))
            .h(px(self.height))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .font_family(FONT_DISPLAY)
            .text_size(px(23.0))
            .font_weight(FontWeight::MEDIUM)
            .on_hover(move |over, _, cx| {
                hover_state.update(cx, |h, cx| {
                    *h = *over;
                    cx.notify();
                });
            })
            .active(move |s| s.rounded(px(tap_r)).bg(press_bg))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |ev, window, cx| on_click(ev, window, cx))
            .with_spring(
                spring_id,
                SpringAnimation::new(SpringConfig::new(960.0, 52.0, 1.0)).to(hovered),
                move |el, phase| {
                    let h = phase.0.clamp(0.0, 1.0);
                    let rest_r = pill_r - (pill_r - hover_r) * h;
                    let radius = rest_r - (rest_r - tap_r) * tap_flash;
                    let rest_bg = mix_hsla(idle_bg, hover_bg, h);
                    let bg = mix_hsla(rest_bg, press_bg, tap_flash);
                    let fg = mix_hsla(ink_idle, ink_press, tap_flash);
                    let icon_energy = h.max(tap_flash);
                    el.rounded(px(radius))
                        .bg(bg)
                        .text_color(fg)
                        .when_some(icon_name, |btn, ic| {
                            btn.child(orbit_icon_motion(
                                ic,
                                20.0,
                                fg,
                                icon_energy,
                                tap_flash,
                                1.0,
                                false,
                                reduce_motion,
                            ))
                        })
                        .when_some(label.as_ref(), |btn, txt| {
                            btn.child(div().relative().top(px(1.5 * tap_flash)).child(txt.clone()))
                        })
                },
            )
    }
}

/// Spring-reactive primary CTA for the Vault PIN modal that wakes up smoothly at 4 digits.
#[derive(IntoElement)]
pub(super) struct ExpressivePinSubmit {
    pub width: f32,
    pub label: &'static str,
    pub icon_name: &'static str,
    pub ready: bool,
    pub idle_bg: Hsla,
    pub ready_bg: Hsla,
    pub hover_bg: Hsla,
    pub idle_fg: Hsla,
    pub ready_fg: Hsla,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressivePinSubmit {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state("vault-submit-hover", cx, |_, _| false);
        let hovered = self.ready && *hover_state.read(cx);
        let swap_t = advance_icon_swap("vault-submit-icon-swap".into(), self.icon_name, window, cx);
        let ready_spring_id = ("vault-submit-ready", hover_state.entity_id());
        let hov_spring_id = ("vault-submit-hov", hover_state.entity_id());

        let ready = self.ready;
        let idle_bg = self.idle_bg;
        let ready_bg = self.ready_bg;
        let hover_bg = self.hover_bg;
        let ink_idle = self.idle_fg;
        let ink_ready = self.ready_fg;
        let icon_name = self.icon_name;
        let label = self.label;
        let on_click = self.on_click;

        div()
            .id("vault-submit-btn")
            .w(px(self.width))
            .h(px(40.0))
            .flex_none()
            .when(ready, |el| {
                el.cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(move |ev, window, cx| on_click(ev, window, cx))
            })
            .with_spring(
                ready_spring_id,
                SpringAnimation::new(SpringConfig::new(720.0, 44.0, 1.0)).to(ready),
                move |el, ready_phase| {
                    let r = ready_phase.0.clamp(0.0, 1.0);
                    let hover_state = hover_state.clone();
                    el.child(
                        div()
                            .id("vault-submit-fill")
                            .size_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .font_family(FONT_DISPLAY)
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(ready, |btn| {
                                btn.on_hover(move |over, _, cx| {
                                    hover_state.update(cx, |h, cx| {
                                        *h = *over;
                                        cx.notify();
                                    });
                                })
                                .active(|st| st.rounded(px(10.0)))
                            })
                            .with_spring(
                                hov_spring_id,
                                SpringAnimation::new(SpringConfig::new(920.0, 52.0, 1.0))
                                    .to(hovered),
                                move |inner, hov_phase| {
                                    let h = hov_phase.0.clamp(0.0, 1.0);
                                    let bg = mix_hsla(idle_bg, mix_hsla(ready_bg, hover_bg, h), r);
                                    let fg = mix_hsla(ink_idle, ink_ready, r);
                                    let radius = 20.0 - 6.0 * h;
                                    inner
                                        .rounded(px(radius))
                                        .bg(bg)
                                        .text_color(fg)
                                        .opacity(0.55 + 0.45 * r)
                                        .child(orbit_icon_motion(
                                            icon_name,
                                            16.0,
                                            fg,
                                            h,
                                            r,
                                            swap_t,
                                            false,
                                            reduce_motion,
                                        ))
                                        .child(label)
                                },
                            ),
                    )
                },
            )
    }
}

/// Material 3 Expressive segmented settings row with a soft `36×36` tonal squircle icon badge,
/// optional full-row tactile hover/press response, alive icon choreography, and optional
/// trailing status pill / circular directional cue.
#[derive(IntoElement)]
pub(super) struct ExpressiveSettingsRow {
    pub id: ElementId,
    pub icon_name: Option<&'static str>,
    pub label: SharedString,
    pub description: SharedString,
    pub mono_description: bool,
    pub stacked: bool,
    pub top_r: f32,
    pub bottom_r: f32,
    pub panel_bg: Hsla,
    pub hover_bg: Hsla,
    pub press_bg: Hsla,
    pub badge_idle_bg: Hsla,
    pub badge_hover_bg: Hsla,
    pub icon_idle_fg: Hsla,
    pub icon_hover_fg: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub trailing_badge: Option<(SharedString, Hsla, Hsla)>,
    pub trailing_icon: Option<&'static str>,
    pub trailing_control: Option<AnyElement>,
    pub on_click: Option<ClickHandler>,
}

impl RenderOnce for ExpressiveSettingsRow {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        let interactive = self.on_click.is_some();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "set-row-hover")),
            cx,
            |_, _| false,
        );
        let hovered = interactive && *hover_state.read(cx);
        let swap_t = self.icon_name.map_or(1.0, |ic| {
            advance_icon_swap(
                ElementId::from((self.id.clone(), "set-row-swap")),
                ic,
                window,
                cx,
            )
        });
        let row_spring_id = ("set-row-hov", hover_state.entity_id());
        let badge_spring_id = ("set-row-badge", hover_state.entity_id());
        let cue_spring_id = ("set-row-cue", hover_state.entity_id());

        let panel_bg = self.panel_bg;
        let hover_bg = self.hover_bg;
        let press_bg = self.press_bg;
        let badge_idle_bg = self.badge_idle_bg;
        let badge_hover_bg = self.badge_hover_bg;
        let icon_idle_fg = self.icon_idle_fg;
        let icon_hover_fg = self.icon_hover_fg;
        let muted = self.muted;
        let mono_description = self.mono_description;
        let stacked = self.stacked;

        let lead = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .when(!stacked, |el| el.flex_1().min_w_0())
            .when(stacked, Styled::w_full)
            .when_some(self.icon_name, |el, ic| {
                el.child(
                    div()
                        .size(px(34.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .with_spring(
                            badge_spring_id,
                            SpringAnimation::new(SpringConfig::new(920.0, 54.0, 1.0)).to(hovered),
                            move |badge, phase| {
                                let h = phase.0.clamp(0.0, 1.0);
                                let bg = mix_hsla(badge_idle_bg, badge_hover_bg, h);
                                let fg = mix_hsla(icon_idle_fg, icon_hover_fg, h);
                                badge
                                    .rounded(px(11.0 - 2.0 * h))
                                    .bg(bg)
                                    .child(orbit_icon_motion(
                                        ic,
                                        17.0,
                                        fg,
                                        h,
                                        0.0,
                                        swap_t,
                                        false,
                                        reduce_motion,
                                    ))
                            },
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.ink)
                            .child(self.label),
                    )
                    .child(
                        div()
                            .text_size(px(if mono_description { 11.5 } else { 12.0 }))
                            .when(mono_description, |d| d.font_family(FONT_MONO).truncate())
                            .text_color(muted)
                            .child(self.description),
                    ),
            );

        let cue_cluster =
            (self.trailing_badge.is_some() || self.trailing_icon.is_some()).then(|| {
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .when_some(self.trailing_badge, |el, (txt, fg_c, bg_c)| {
                        el.child(
                            div()
                                .flex_none()
                                .px(px(9.5))
                                .py(px(4.0))
                                .rounded_full()
                                .bg(bg_c)
                                .font_family(FONT_DISPLAY)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg_c)
                                .child(txt),
                        )
                    })
                    .when_some(self.trailing_icon, |el, ic| {
                        el.child(
                            div()
                                .size(px(28.0))
                                .flex_none()
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .with_spring(
                                    cue_spring_id,
                                    SpringAnimation::new(SpringConfig::new(920.0, 54.0, 1.0))
                                        .to(hovered),
                                    move |circle, phase| {
                                        let h = phase.0.clamp(0.0, 1.0);
                                        let cue_bg = mix_hsla(badge_idle_bg, badge_hover_bg, h);
                                        let cue_ink = mix_hsla(muted, icon_hover_fg, h);
                                        circle.bg(cue_bg).child(orbit_icon_motion(
                                            ic,
                                            15.0,
                                            cue_ink,
                                            h,
                                            0.0,
                                            1.0,
                                            false,
                                            reduce_motion,
                                        ))
                                    },
                                ),
                        )
                    })
            });

        div()
            .id(self.id)
            .w_full()
            .overflow_hidden()
            .px(px(15.0))
            .py(px(10.5))
            .rounded_tl(px(self.top_r))
            .rounded_tr(px(self.top_r))
            .rounded_bl(px(self.bottom_r))
            .rounded_br(px(self.bottom_r))
            .flex()
            .when(stacked, |el| el.flex_col().gap(px(10.0)))
            .when(!stacked, |el| {
                el.flex_row().items_center().justify_between().gap(px(12.0))
            })
            .when(interactive, |el| {
                let hover_state = hover_state.clone();
                el.cursor_pointer()
                    .on_hover(move |over, _, cx| {
                        hover_state.update(cx, |h, cx| {
                            *h = *over;
                            cx.notify();
                        });
                    })
                    .active(move |st| st.bg(press_bg))
                    .when_some(self.on_click, |el, cb| {
                        el.on_click(move |ev, window, cx| cb(ev, window, cx))
                    })
            })
            .child(lead)
            .when_some(cue_cluster, ParentElement::child)
            .when_some(self.trailing_control, ParentElement::child)
            .with_spring(
                row_spring_id,
                SpringAnimation::new(SpringConfig::new(920.0, 54.0, 1.0)).to(hovered),
                move |row, phase| {
                    let h = phase.0.clamp(0.0, 1.0);
                    row.bg(mix_hsla(panel_bg, hover_bg, h))
                },
            )
    }
}

/// Spring-animated dropdown / context-menu row with alive hover icon choreography.
#[derive(IntoElement)]
pub(super) struct ExpressiveMenuItem {
    pub id: ElementId,
    pub label: SharedString,
    pub icon_name: SharedString,
    pub shortcut: Option<&'static str>,
    pub fg: Hsla,
    pub hover_bg: Hsla,
    pub shortcut_bg: Hsla,
    pub shortcut_fg: Hsla,
    pub enabled: bool,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressiveMenuItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "menu-hover")),
            cx,
            |_, _| false,
        );
        let hovered = self.enabled && *hover_state.read(cx);
        let spring_id = ("menu-hov", hover_state.entity_id());
        let idle_bg = self.hover_bg.opacity(0.0);
        let hover_bg = self.hover_bg;
        let fg = self.fg;
        let icon_name = self.icon_name;
        let label = self.label;
        let shortcut = self.shortcut;
        let shortcut_bg = self.shortcut_bg;
        let shortcut_ink = self.shortcut_fg;
        let enabled = self.enabled;
        let on_click = self.on_click;

        div()
            .id(self.id)
            .w_full()
            .h(px(38.0))
            .flex_none()
            .px(px(11.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .font_family(FONT_DISPLAY)
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .when(enabled, |el| {
                el.cursor_pointer()
                    .on_hover(move |over, _, cx| {
                        hover_state.update(cx, |h, cx| {
                            *h = *over;
                            cx.notify();
                        });
                    })
                    .active(|s| s.rounded(px(9.0)))
                    .on_click(move |ev, window, cx| on_click(ev, window, cx))
            })
            .when(!enabled, |el| el.opacity(0.38).cursor_default())
            .with_spring(
                spring_id,
                SpringAnimation::new(SpringConfig::new(960.0, 56.0, 1.0)).to(hovered),
                move |el, phase| {
                    let h = phase.0.clamp(0.0, 1.0);
                    el.rounded(px(16.0 - 4.0 * h))
                        .bg(mix_hsla(idle_bg, hover_bg, h))
                        .child(orbit_icon_motion(
                            &icon_name,
                            16.0,
                            fg,
                            h,
                            0.0,
                            1.0,
                            false,
                            reduce_motion,
                        ))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .when_some(shortcut, |el, keys| {
                            el.child(
                                div()
                                    .flex_none()
                                    .px(px(6.5))
                                    .py(px(2.0))
                                    .rounded(px(7.0))
                                    .bg(shortcut_bg)
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.5))
                                    .line_height(px(13.0))
                                    .text_color(shortcut_ink)
                                    .child(keys),
                            )
                        })
                },
            )
    }
}

/// Spring-animated dropdown trigger button (Settings pickers & Compact tag filter chip)
/// with smooth hover/open corner & color morph, alive leading icon, and rotating chevron.
#[derive(IntoElement)]
pub(super) struct ExpressiveDropdownTrigger {
    pub id: ElementId,
    pub debug_selector: Option<&'static str>,
    pub chevron_id: &'static str,
    pub label: SharedString,
    pub leading_icon: Option<&'static str>,
    pub height: f32,
    pub min_width: Option<f32>,
    pub max_width: Option<f32>,
    pub pad_l: f32,
    pub pad_r: f32,
    pub gap: f32,
    pub text_size: f32,
    pub font_weight: FontWeight,
    pub open: bool,
    pub active: bool,
    pub idle_bg: Hsla,
    pub open_bg: Hsla,
    pub hover_bg: Hsla,
    pub idle_fg: Hsla,
    pub open_fg: Hsla,
    pub chevron_fg: Hsla,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressiveDropdownTrigger {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "dd-hover")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        let open_spring_id = ("dd-open", hover_state.entity_id());
        let hov_spring_id = ("dd-hov", hover_state.entity_id());
        let engaged = self.open || self.active;
        let pill_r = self.height * 0.5;
        let open_r = (self.height * 0.31).max(10.0);
        let hover_r = (pill_r - 3.0).max(open_r + 1.5);
        let idle_bg = self.idle_bg;
        let open_bg = self.open_bg;
        let hover_bg = self.hover_bg;
        let ink_idle = self.idle_fg;
        let ink_open = self.open_fg;
        let chevron_fg = self.chevron_fg;
        let chevron_id = self.chevron_id;
        let leading_icon = self.leading_icon;
        let label = self.label;
        let open = self.open;
        let on_click = self.on_click;
        let debug_sel = self.debug_selector;
        let fill_id = ElementId::from((self.id.clone(), "dd-fill"));
        let pad_l = self.pad_l;
        let pad_r = self.pad_r;
        let gap = self.gap;
        let text_size = self.text_size;
        let font_weight = self.font_weight;

        div()
            .id(self.id)
            .when_some(debug_sel, |el, sel| el.debug_selector(move || sel.into()))
            .h(px(self.height))
            .when_some(self.min_width, |el, w| el.min_w(px(w)))
            .when_some(self.max_width, |el, w| el.max_w(px(w)))
            .flex_none()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |ev, window, cx| on_click(ev, window, cx))
            .with_spring(
                open_spring_id,
                SpringAnimation::new(SpringConfig::new(760.0, 46.0, 1.0)).to(engaged),
                move |el, open_phase| {
                    let s = open_phase.0.clamp(0.0, 1.0);
                    let label = label.clone();
                    let hover_state = hover_state.clone();
                    el.child(
                        div()
                            .id(fill_id.clone())
                            .size_full()
                            .pl(px(pad_l))
                            .pr(px(pad_r))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(gap))
                            .text_size(px(text_size))
                            .font_weight(font_weight)
                            .on_hover(move |over, _, cx| {
                                hover_state.update(cx, |h, cx| {
                                    *h = *over;
                                    cx.notify();
                                });
                            })
                            .active(|st| st.rounded(px(10.0)))
                            .with_spring(
                                hov_spring_id,
                                SpringAnimation::new(SpringConfig::new(920.0, 52.0, 1.0))
                                    .to(hovered),
                                move |inner, hov_phase| {
                                    let h = hov_phase.0.clamp(0.0, 1.0);
                                    let closed_r = pill_r - (pill_r - hover_r) * h;
                                    let r = closed_r + (open_r - closed_r) * s;
                                    let closed_bg = mix_hsla(idle_bg, hover_bg, h);
                                    let bg = mix_hsla(
                                        closed_bg,
                                        mix_hsla(open_bg, hover_bg, h * 0.45),
                                        s,
                                    );
                                    let fg = mix_hsla(ink_idle, ink_open, s);
                                    inner
                                        .rounded(px(r))
                                        .bg(bg)
                                        .text_color(fg)
                                        .when_some(leading_icon, |row, ic| {
                                            row.child(orbit_icon_motion(
                                                ic,
                                                15.0,
                                                fg,
                                                h,
                                                s,
                                                1.0,
                                                false,
                                                reduce_motion,
                                            ))
                                        })
                                        .child(div().min_w_0().truncate().child(label.clone()))
                                        .child(super::menu_chevron(chevron_id, open, chevron_fg))
                                },
                            ),
                    )
                },
            )
    }
}

/// Spring-animated formatting toolbar button shared by Expanded and Compact Edit toolbars.
#[derive(IntoElement)]
pub(super) struct ExpressiveFormatButton {
    pub id: ElementId,
    pub width: f32,
    pub height: f32,
    pub icon_name: Option<&'static str>,
    pub icon_size: f32,
    pub text_label: Option<&'static str>,
    pub text_size: f32,
    pub tooltip: &'static str,
    pub active: bool,
    pub idle_fg: Hsla,
    pub active_fg: Hsla,
    pub hover_fg: Hsla,
    pub hover_bg: Hsla,
    pub active_bg: Hsla,
    pub on_click: ClickHandler,
}

impl RenderOnce for ExpressiveFormatButton {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use super::tooltip::{OrbitTooltipExt as _, TooltipSide};

        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "fmt-hover")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        let swap_t = self.icon_name.map_or(1.0, |name| {
            advance_icon_swap(
                ElementId::from((self.id.clone(), "fmt-swap")),
                name,
                window,
                cx,
            )
        });
        let sel_spring_id = ("fmt-sel", hover_state.entity_id());
        let hov_spring_id = ("fmt-hov", hover_state.entity_id());
        let fill_id = ElementId::from((self.id.clone(), "fmt-fill"));

        let circle_r = self.height * 0.5;
        let active_r = (self.height * 0.32).max(9.5);
        let hover_r = (self.height * 0.38).max(11.0);
        let idle_bg = self.hover_bg.opacity(0.0);
        let hover_bg = self.hover_bg;
        let active_bg = self.active_bg;
        let active_hover_bg = mix_hsla(active_bg, self.active_fg, 0.12);
        let ink_idle = self.idle_fg;
        let ink_active = self.active_fg;
        let ink_hover = self.hover_fg;
        let icon_name = self.icon_name;
        let icon_size = self.icon_size;
        let text_label = self.text_label;
        let text_size = self.text_size;
        let is_on = self.active;
        let on_click = self.on_click;

        div()
            .id(self.id)
            .w(px(self.width))
            .h(px(self.height))
            .flex_none()
            .cursor_pointer()
            .orbit_tooltip_side(TooltipSide::Top, self.tooltip)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |ev, window, cx| on_click(ev, window, cx))
            .with_spring(
                sel_spring_id,
                SpringAnimation::new(SpringConfig::new(760.0, 46.0, 1.0)).to(is_on),
                move |el, sel_phase| {
                    let s = sel_phase.0.clamp(0.0, 1.0);
                    let hover_state = hover_state.clone();
                    el.child(
                        div()
                            .id(fill_id.clone())
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(text_size))
                            .font_weight(if is_on {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .on_hover(move |over, _, cx| {
                                hover_state.update(cx, |h, cx| {
                                    *h = *over;
                                    cx.notify();
                                });
                            })
                            .active(|st| st.rounded(px(8.5)))
                            .with_spring(
                                hov_spring_id,
                                SpringAnimation::new(SpringConfig::new(920.0, 52.0, 1.0))
                                    .to(hovered),
                                move |inner, hov_phase| {
                                    let h = hov_phase.0.clamp(0.0, 1.0);
                                    let unselected_r = circle_r - (circle_r - hover_r) * h;
                                    let radius = unselected_r + (active_r - unselected_r) * s;
                                    let bg = mix_hsla(
                                        mix_hsla(idle_bg, hover_bg, h),
                                        mix_hsla(active_bg, active_hover_bg, h),
                                        s,
                                    );
                                    let fg =
                                        mix_hsla(mix_hsla(ink_idle, ink_hover, h), ink_active, s);
                                    inner
                                        .rounded(px(radius))
                                        .bg(bg)
                                        .text_color(fg)
                                        .when_some(icon_name, |btn, ic| {
                                            btn.child(orbit_icon_motion(
                                                ic,
                                                icon_size,
                                                fg,
                                                h,
                                                s,
                                                swap_t,
                                                false,
                                                reduce_motion,
                                            ))
                                        })
                                        .when_some(text_label, ParentElement::child)
                                },
                            ),
                    )
                },
            )
    }
}

/// Flat solid Orbit palette tokens for [`ExpressiveSearchBar`].
#[derive(Clone, Copy)]
pub(super) struct SearchBarColors {
    pub idle_bg: Hsla,
    pub hover_bg: Hsla,
    pub focus_bg: Hsla,
    pub query_bg: Hsla,
    pub idle_border: Hsla,
    pub hover_border: Hsla,
    pub focus_border: Hsla,
    pub query_border: Hsla,
    pub muted_fg: Hsla,
    pub accent_fg: Hsla,
    pub hint_bg: Hsla,
    pub clear_hover_bg: Hsla,
}

/// Search bar shared by the Expanded window and Compact popover.
/// Morphs corners and accents on hover/focus, hides the shortcut hint while focused,
/// and fills the width assigned by its parent.
#[derive(IntoElement)]
pub(super) struct ExpressiveSearchBar {
    pub id: ElementId,
    pub debug_selector: Option<&'static str>,
    pub input: Entity<InputState>,
    pub store: Entity<crate::store::AppStore>,
    pub height: f32,
    pub pad_x: f32,
    pub icon_size: f32,
    pub focused: bool,
    pub has_query: bool,
    pub shortcut_hint: Option<&'static str>,
    pub clear_id: &'static str,
    pub on_clear: ClickHandler,
    pub colors: SearchBarColors,
}

impl RenderOnce for ExpressiveSearchBar {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        let hover_state = window.use_keyed_state(
            ElementId::from((self.id.clone(), "search-hover")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        let focus_spring_id = ("search-foc", hover_state.entity_id());
        let hover_spring_id = ("search-hov", hover_state.entity_id());
        let pill_id = ElementId::from((self.id.clone(), "search-pill"));

        let pill_r = self.height * 0.5;
        let hover_r = (pill_r - 3.5).max(12.0);
        let focus_r = (self.height * 0.31).round().clamp(11.0, 14.0);
        let focused = self.focused;
        let has_query = self.has_query;
        let height = self.height;
        let pad_x = self.pad_x;
        let icon_size = self.icon_size;
        let clear_size = if height >= 40.0 { 24.0 } else { 22.0 };
        let colors = self.colors;
        let input = self.input;
        let store = self.store;
        let shortcut_hint = self.shortcut_hint;
        let clear_id = self.clear_id;
        let on_clear = self.on_clear;
        let debug_selector = self.debug_selector;

        div().w_full().with_spring(
            focus_spring_id,
            SpringAnimation::new(SpringConfig::new(720.0, 44.0, 1.0)).to(focused),
            move |wrap, foc_phase| {
                let f = foc_phase.0.clamp(0.0, 1.0);
                let rest_icon = if has_query {
                    colors.accent_fg
                } else {
                    colors.muted_fg
                };
                let icon_fg = mix_hsla(rest_icon, colors.accent_fg, f);
                let base_bg = if has_query {
                    colors.query_bg
                } else {
                    colors.idle_bg
                };
                let base_border = if has_query {
                    colors.query_border
                } else {
                    colors.idle_border
                };
                let hover_state = hover_state.clone();
                let input_for_down = input.clone();
                let store_ctx = store.clone();
                let on_clear = on_clear.clone();

                wrap.child(
                    div()
                        .id(pill_id.clone())
                        .when_some(debug_selector, |el, sel| {
                            el.debug_selector(move || sel.to_owned())
                        })
                        .w_full()
                        .h(px(height))
                        .px(px(pad_x))
                        .border_1()
                        .cursor_text()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(if height >= 40.0 { 8.0 } else { 7.0 }))
                        .on_hover(move |over, _, cx| {
                            hover_state.update(cx, |h, cx| {
                                *h = *over;
                                cx.notify();
                            });
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cx.stop_propagation();
                            let handle = input_for_down.read(cx).focus_handle(cx);
                            if !handle.is_focused(window) {
                                handle.focus(window, cx);
                            }
                        })
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .child(orbit_icon_motion(
                                    "search",
                                    icon_size,
                                    icon_fg,
                                    if hovered { 0.6 } else { 0.0 },
                                    f,
                                    1.0,
                                    false,
                                    reduce_motion,
                                )),
                        )
                        .child(
                            div().flex_1().min_w_0().overflow_hidden().child(
                                super::bind_input_context_menu(
                                    Input::new(&input)
                                        .appearance(false)
                                        .bordered(false)
                                        .focus_bordered(false)
                                        .px_0(),
                                    &input,
                                    &store_ctx,
                                ),
                            ),
                        )
                        .when(has_query, |el| {
                            let clear_btn = super::icon_btn_tip(
                                clear_id,
                                "close",
                                "Clear search",
                                clear_size,
                                13.0,
                                colors.muted_fg,
                                None,
                                colors.clear_hover_bg,
                                move |ev, window, cx| on_clear(ev, window, cx),
                            );
                            el.child(div().flex_none().child(clear_btn).with_animation(
                                (ElementId::from(clear_id), "enter"),
                                entrance(170),
                                |wrap, t| wrap.relative().left(px(5.0 * (1.0 - t))).opacity(t),
                            ))
                        })
                        .when(!has_query && !focused, |el| {
                            el.when_some(shortcut_hint, |el, hint| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(6.0))
                                        .bg(colors.hint_bg)
                                        .font_family(FONT_MONO)
                                        .text_size(px(10.5))
                                        .line_height(px(13.0))
                                        .text_color(colors.muted_fg)
                                        .child(hint),
                                )
                            })
                        })
                        .with_spring(
                            hover_spring_id,
                            SpringAnimation::new(SpringConfig::new(900.0, 52.0, 1.0)).to(hovered),
                            move |pill, hov_phase| {
                                let h = hov_phase.0.clamp(0.0, 1.0);
                                let unfocused_r = pill_r - (pill_r - hover_r) * h;
                                let radius = unfocused_r + (focus_r - unfocused_r) * f;
                                let unfocused_bg = mix_hsla(base_bg, colors.hover_bg, h);
                                let unfocused_border =
                                    mix_hsla(base_border, colors.hover_border, h);
                                pill.rounded(px(radius))
                                    .bg(mix_hsla(unfocused_bg, colors.focus_bg, f))
                                    .border_color(mix_hsla(
                                        unfocused_border,
                                        colors.focus_border,
                                        f,
                                    ))
                            },
                        ),
                )
            },
        )
    }
}

// The thumb occupies the existing right gutter. GPUI omits it when the content fits.
pub(super) fn scrollbar(
    handle: &(impl ScrollbarHandle + Clone),
    id: impl Into<ElementId>,
    theme: &OrbitTheme,
) -> Scrollbar {
    Scrollbar::vertical(handle)
        .id(id)
        .mode(ScrollbarMode::Always)
        .styles(|s| {
            s.track(|t| {
                t.width(px(14.))
                    .bg(gpui::transparent_black())
                    .border_color(gpui::transparent_black())
            })
            .thumb(|t| {
                t.bg(theme.accent.opacity(0.65))
                    .width(px(4.))
                    .inset(px(5.))
                    .radius(px(4.))
                    .min_length(px(32.))
            })
            .thumb_hover(|t| t.bg(theme.accent).width(px(6.)))
            .thumb_active(|t| t.bg(theme.accent_hover).width(px(7.)))
        })
}

/// Smooth vertical wheel scrolling with a custom draggable scrollbar and middle-click
/// auto-scroll. Pixel-precise trackpad and touch input pass through directly.
#[derive(IntoElement)]
pub(super) struct SmoothScroll {
    pane: Stateful<Div>,
    retained: Option<ScrollHandle>,
    theme: OrbitTheme,
    fill: bool,
}

impl SmoothScroll {
    pub(super) fn new(pane: Stateful<Div>, theme: &OrbitTheme) -> Self {
        Self {
            pane,
            retained: None,
            theme: *theme,
            fill: true,
        }
    }

    pub(super) fn retained(pane: Stateful<Div>, handle: &ScrollHandle, theme: &OrbitTheme) -> Self {
        Self {
            pane,
            retained: Some(handle.clone()),
            theme: *theme,
            fill: true,
        }
    }

    /// For bounded (`max_h(...)`) scroll lists inside dropdowns or modals that should
    /// shrink to fit short content instead of expanding to fill their parent.
    pub(super) fn bounded(pane: Stateful<Div>, theme: &OrbitTheme) -> Self {
        Self {
            pane,
            retained: None,
            theme: *theme,
            fill: false,
        }
    }
}

#[derive(Clone)]
struct Wheel {
    handle: ScrollHandle,
    last_y: Rc<Cell<Pixels>>,
    target: Rc<Cell<Option<Pixels>>>,
}

impl ScrollbarHandle for Wheel {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.handle.bounds()
    }

    fn content_size(&self) -> gpui::Size<Pixels> {
        self.handle.content_size()
    }

    fn offset(&self) -> Point<Pixels> {
        self.handle.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        // A track click, thumb drag, or middle-click auto-scroll supersedes any in-flight wheel spring.
        self.target.set(None);
        self.handle.set_offset(offset);
    }
}

impl RenderOnce for SmoothScroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = Element::id(&self.pane).unwrap_or_else(|| ElementId::from("scroll"));
        let bar_id = (id.clone(), "scrollbar");
        let retained = self.retained;
        let wheel = window.use_keyed_state(id, cx, |_, _| Wheel {
            handle: retained.clone().unwrap_or_default(),
            last_y: Rc::default(),
            target: Rc::default(),
        });
        let direct = {
            let current = wheel.read(cx);
            if let Some(ref handle) = retained {
                Wheel {
                    handle: handle.clone(),
                    target: current.target.clone(),
                    last_y: current.last_y.clone(),
                }
            } else {
                current.clone()
            }
        };
        let handle = direct.handle.clone();
        let last_y = direct.last_y.clone();
        let current_y = handle.offset().y;
        // A programmatic reveal or a shorter layout can move the viewport after
        // prepaint. A stale wheel destination must not snap it back on the next frame.
        if (current_y - last_y.get()).abs() > px(0.5)
            || direct
                .target
                .get()
                .is_some_and(|y| (current_y - y).abs() <= px(0.25))
        {
            direct.target.set(None);
        }
        let target = direct.target.get();
        let playback = if target.is_some() {
            SpringPlayback::Running
        } else {
            SpringPlayback::Completed
        };
        let max_y = handle.max_offset().y;
        let raw_y = target.unwrap_or(handle.offset().y);
        let y = if max_y > px(0.0) {
            raw_y.clamp(-max_y, px(0.0))
        } else {
            raw_y.min(px(0.0))
        };
        let pane = self.pane.track_scroll(&handle).with_spring(
            ("wheel", wheel.entity_id()),
            SpringAnimation::new(WHEEL_SPRING)
                .to(y)
                .with_epsilon(0.25)
                .playback(playback),
            move |pane, position| {
                let mut visible = handle.offset();
                visible.y = position;
                handle.set_offset(visible);
                last_y.set(position);
                pane.on_scroll(move |event, _, cx| {
                    // GPUI applies the native scroll before bubbling to this handler.
                    // Queue that displacement against the destination, not the last frame.
                    let delta = handle.offset().y - visible.y;
                    wheel.update(cx, |wheel, cx| {
                        if event.delta.precise() || cx.reduce_motion() {
                            wheel.target.set(None);
                        } else {
                            let min = -handle.max_offset().y;
                            let from = wheel.target.get().unwrap_or(visible.y).clamp(min, px(0.0));
                            wheel.target.set(Some((from + delta).clamp(min, px(0.0))));
                            handle.set_offset(visible);
                        }
                        cx.notify();
                    });
                })
            },
        );
        let mut frame = div().relative().w_full().flex().flex_col();
        if self.fill {
            frame = frame.flex_1().min_h_0();
        }
        let frame = frame
            .child(pane)
            .child(scrollbar(&direct, bar_id, &self.theme));
        super::autoscroll::enable(frame, &direct)
    }
}

/// Bridges an `EditorState`'s live scrollbar presentation context into a `ScrollbarHandle`
/// so custom draggable scrollbars and middle-click auto-scroll work seamlessly in edit mode.
#[derive(Clone, Default)]
pub(super) struct EditorScrollBridge {
    context: Rc<RefCell<Option<Rc<dyn ScrollbarHandle>>>>,
    wheel_cancel: Rc<Cell<bool>>,
}

#[derive(Clone)]
struct EditorBarHandle<H> {
    ctx: H,
    wheel_cancel: Rc<Cell<bool>>,
}

impl<H: ScrollbarHandle + 'static> ScrollbarHandle for EditorBarHandle<H> {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.ctx.viewport_bounds()
    }

    fn content_size(&self) -> gpui::Size<Pixels> {
        self.ctx.content_size()
    }

    fn offset(&self) -> Point<Pixels> {
        self.ctx.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.wheel_cancel.set(true);
        self.ctx.set_offset(offset);
    }
}

impl ScrollbarHandle for EditorScrollBridge {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.context
            .borrow()
            .as_ref()
            .map_or_else(Bounds::default, |ctx| ctx.viewport_bounds())
    }

    fn content_size(&self) -> gpui::Size<Pixels> {
        self.context
            .borrow()
            .as_ref()
            .map_or_else(gpui::Size::default, |ctx| ctx.content_size())
    }

    fn offset(&self) -> Point<Pixels> {
        self.context
            .borrow()
            .as_ref()
            .map_or_else(Point::default, |ctx| ctx.offset())
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.wheel_cancel.set(true);
        if let Some(ctx) = self.context.borrow().as_ref() {
            ctx.set_offset(offset);
        }
    }
}

pub(super) fn install_editor_scrollbar(
    editor: &Entity<EditorState>,
    id: &'static str,
    store: &Entity<AppStore>,
    cx: &mut App,
) -> EditorScrollBridge {
    let bridge = EditorScrollBridge::default();
    let ctx_slot = bridge.context.clone();
    let cancel = bridge.wheel_cancel.clone();
    let store = store.clone();
    editor.update(cx, |state, _| {
        state.set_scrollbar_renderer(Some(Rc::new(move |ctx, _, cx| {
            *ctx_slot.borrow_mut() = Some(Rc::new(ctx.clone()));
            let handle = EditorBarHandle {
                ctx,
                wheel_cancel: cancel.clone(),
            };
            let theme = store.read(cx).theme();
            scrollbar(&handle, id, &theme).into_any_element()
        })));
    });
    bridge
}

/// Axis along which a [`FlipLayout`] animates reordered/shifted items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FlipAxis {
    Vertical,
    Horizontal,
}

/// Stable identity key for a FLIP-animated list item or section header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum FlipKey {
    Note(NoteId),
    Section(u8),
}

const FLIP_SPRING: SpringConfig = SpringConfig::new(560.0, 47.33, 1.0);
const FLIP_INSERT_SECS: f32 = 0.21;
const FLIP_MAX_JUMP_PX: f32 = 560.0;
const FLIP_STAGGER_STEP_MS: u64 = 18;
const FLIP_STAGGER_MAX_ITEMS: usize = 6;

/// Collection identity driving directional wave transitions on tab/vault/tag switches
/// while keeping search filtering smooth without flashing on each keystroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct FlipScope {
    pub in_vault: bool,
    pub tab: usize,
    pub tag_hash: u64,
}

impl FlipScope {
    pub(super) fn new(in_vault: bool, tab: usize, tag: Option<&str>) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        if let Some(t) = tag {
            for &b in t.as_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        Self {
            in_vault,
            tab,
            tag_hash: h,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct FlipEntry {
    last_pos: Option<f32>,
    spring: SpringState,
    last_step: Instant,
    inserted_at: Option<Instant>,
    enter_dx: f32,
    enter_dy: f32,
}

impl FlipEntry {
    fn existing(now: Instant) -> Self {
        Self {
            last_pos: None,
            spring: SpringState::default(),
            last_step: now,
            inserted_at: None,
            enter_dx: 0.0,
            enter_dy: 0.0,
        }
    }

    fn inserted(now: Instant) -> Self {
        Self {
            last_pos: None,
            spring: SpringState::default(),
            last_step: now,
            inserted_at: Some(now),
            enter_dx: 0.0,
            enter_dy: 12.0,
        }
    }

    fn wave(now: Instant, delay_ms: u64, horiz: f32, vert: f32) -> Self {
        Self {
            last_pos: None,
            spring: SpringState::default(),
            last_step: now,
            inserted_at: Some(now + Duration::from_millis(delay_ms)),
            enter_dx: horiz,
            enter_dy: vert,
        }
    }

    fn insert_progress(&mut self, now: Instant, reduce_motion: bool) -> f32 {
        let Some(started) = self.inserted_at else {
            return 1.0;
        };
        if reduce_motion {
            self.inserted_at = None;
            return 1.0;
        }
        if now < started {
            return 0.0;
        }
        let raw = (now.saturating_duration_since(started).as_secs_f32() / FLIP_INSERT_SECS)
            .clamp(0.0, 1.0);
        if raw >= 1.0 {
            self.inserted_at = None;
            return 1.0;
        }
        1.0 - (1.0 - raw).powi(3)
    }

    fn step_reorder(&mut self, new_pos: f32, snap: bool, now: Instant) -> (f32, bool) {
        if snap {
            self.last_pos = Some(new_pos);
            self.spring = SpringState::default();
            self.last_step = now;
            return (0.0, false);
        }
        if let Some(prev_pos) = self.last_pos {
            let jump = prev_pos - new_pos;
            if jump.abs() > 1.5 {
                self.last_pos = Some(new_pos);
                self.spring.position =
                    (self.spring.position + jump).clamp(-FLIP_MAX_JUMP_PX, FLIP_MAX_JUMP_PX);
                self.last_step = now;
            }
        } else {
            self.last_pos = Some(new_pos);
            self.last_step = now;
            return (0.0, false);
        }

        if self.spring.position.abs() <= 0.25 && self.spring.velocity.abs() <= 1.0 {
            self.spring = SpringState::default();
            self.last_step = now;
            return (0.0, false);
        }

        let dt = now
            .saturating_duration_since(self.last_step)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_step = now;
        let next = FLIP_SPRING.step(self.spring, 0.0, dt);
        if next.position.abs() <= 0.25 && next.velocity.abs() <= 1.0 {
            self.spring = SpringState::default();
            (0.0, false)
        } else {
            self.spring = next;
            (next.position, true)
        }
    }
}

#[derive(Default)]
struct FlipTracker {
    scope: FlipScope,
    layout_sig: i32,
    seeded: bool,
    snap_positions: bool,
    items: HashMap<FlipKey, FlipEntry>,
}

impl FlipTracker {
    fn prepare(
        &mut self,
        scope: FlipScope,
        layout_sig: i32,
        active_keys: &[FlipKey],
        reduce_motion: bool,
        now: Instant,
    ) {
        if !self.seeded || reduce_motion {
            self.scope = scope;
            self.layout_sig = layout_sig;
            self.seeded = true;
            self.snap_positions = true;
            self.items.clear();
            for &key in active_keys {
                self.items.insert(key, FlipEntry::existing(now));
            }
            return;
        }

        if self.scope != scope {
            let (horiz, vert) = if self.scope.in_vault == scope.in_vault
                && self.scope.tag_hash == scope.tag_hash
                && self.scope.tab != scope.tab
            {
                let dir = if scope.tab > self.scope.tab {
                    1.0
                } else {
                    -1.0
                };
                (22.0 * dir, 4.0)
            } else {
                (0.0, 14.0)
            };
            self.scope = scope;
            self.layout_sig = layout_sig;
            self.snap_positions = true;
            self.items.clear();
            for (idx, &key) in active_keys.iter().enumerate() {
                let delay_ms = (idx.min(FLIP_STAGGER_MAX_ITEMS) as u64) * FLIP_STAGGER_STEP_MS;
                self.items
                    .insert(key, FlipEntry::wave(now, delay_ms, horiz, vert));
            }
            return;
        }

        if self.layout_sig == layout_sig {
            self.snap_positions = false;
        } else {
            self.layout_sig = layout_sig;
            self.snap_positions = true;
        }

        let live: HashSet<FlipKey> = active_keys.iter().copied().collect();
        self.items.retain(|k, _| live.contains(k));
        for &key in active_keys {
            self.items.entry(key).or_insert_with(|| {
                if self.snap_positions {
                    FlipEntry::existing(now)
                } else {
                    FlipEntry::inserted(now)
                }
            });
        }
    }
}

/// Same-frame FLIP layout animator for note lists and shelves.
///
/// Measures each item's unscrolled flexbox origin during GPUI's `prepaint` phase (cancelling
/// scroll offsets automatically via `window.element_offset()`) and applies critically-damped
/// spring inversion before child prepaint/paint so pin/unpin, archive, trash, undo, and
/// Active↔Archived collection switches animate smoothly with zero 1-frame flash.
#[derive(Clone, Default)]
pub(super) struct FlipLayout(Rc<RefCell<FlipTracker>>);

impl FlipLayout {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Stable 64-bit GPUI element ID derived from a `NoteId`.
    pub(super) fn note_key(id: NoteId) -> u64 {
        let b = id.as_bytes();
        u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
            ^ u64::from_le_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]])
    }

    pub(super) fn prepare(
        &self,
        scope: FlipScope,
        layout_sig: i32,
        active_keys: &[FlipKey],
        reduce_motion: bool,
    ) {
        self.0.borrow_mut().prepare(
            scope,
            layout_sig,
            active_keys,
            reduce_motion,
            Instant::now(),
        );
    }

    pub(super) fn insert_opacity(&self, key: FlipKey, window: &Window, reduce_motion: bool) -> f32 {
        let now = Instant::now();
        let mut tracker = self.0.borrow_mut();
        let Some(entry) = tracker.items.get_mut(&key) else {
            return 1.0;
        };
        let progress = entry.insert_progress(now, reduce_motion);
        if progress < 1.0 {
            window.request_animation_frame();
        }
        progress
    }

    pub(super) fn wrap(&self, key: FlipKey, axis: FlipAxis, child: AnyElement) -> AnyElement {
        FlipItem {
            tracker: self.0.clone(),
            key,
            axis,
            child,
        }
        .into_any_element()
    }
}

struct FlipItem {
    tracker: Rc<RefCell<FlipTracker>>,
    key: FlipKey,
    axis: FlipAxis,
    child: AnyElement,
}

impl Element for FlipItem {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let unscrolled = bounds.origin - window.element_offset();
        let pos = match self.axis {
            FlipAxis::Vertical => f32::from(unscrolled.y),
            FlipAxis::Horizontal => f32::from(unscrolled.x),
        };
        let now = Instant::now();
        let reduce_motion = cx.reduce_motion();
        let (reorder_offset, horiz, vert, animating) = {
            let mut tracker = self.tracker.borrow_mut();
            let snap = tracker.snap_positions || reduce_motion;
            let entry = tracker
                .items
                .entry(self.key)
                .or_insert_with(|| FlipEntry::existing(now));
            let (offset, moving) = entry.step_reorder(pos, snap, now);
            let insert_t = entry.insert_progress(now, reduce_motion);
            let inv = if insert_t < 1.0 { 1.0 - insert_t } else { 0.0 };
            (
                offset,
                entry.enter_dx * inv,
                entry.enter_dy * inv,
                moving || insert_t < 1.0,
            )
        };
        if animating {
            window.request_animation_frame();
        }
        let shift = match self.axis {
            FlipAxis::Vertical => point(px(horiz), px(reorder_offset + vert)),
            FlipAxis::Horizontal => point(px(reorder_offset + horiz), px(vert)),
        };
        window.with_element_offset(shift, |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// Shared spring destination for horizontal shelf paging buttons (`<` / `>`) and wheel ticks.
#[derive(Clone, Default)]
pub(super) struct HorizontalPager(Rc<Cell<Option<Pixels>>>);

impl HorizontalPager {
    pub(super) fn page_by(&self, handle: &ScrollHandle, delta: Pixels, cx: &App) {
        let max_x = handle.max_offset().x.max(px(0.0));
        if max_x <= px(0.5) {
            self.0.set(None);
            return;
        }
        let min_x = -max_x;
        let current = handle.offset().x.clamp(min_x, px(0.0));
        let base = self.0.get().unwrap_or(current).clamp(min_x, px(0.0));
        let next = (base + delta).clamp(min_x, px(0.0));
        if cx.reduce_motion() {
            self.0.set(None);
            let mut off = handle.offset();
            off.x = next;
            handle.set_offset(off);
        } else {
            self.0.set(Some(next));
        }
    }
}

/// Keep horizontal shelf wheel momentum local to the viewport without re-rendering
/// the Expanded editor. Converts both horizontal and vertical wheel/trackpad input
/// into horizontal scrolling, while yielding immediately to direct scrollbar drags.
#[derive(IntoElement)]
pub(super) struct SmoothHorizontalScroll {
    pane: Stateful<Div>,
    handle: ScrollHandle,
    pager: Option<HorizontalPager>,
}

impl SmoothHorizontalScroll {
    pub(super) fn retained_with_pager(
        pane: Stateful<Div>,
        handle: &ScrollHandle,
        pager: &HorizontalPager,
    ) -> Self {
        Self {
            pane,
            handle: handle.clone(),
            pager: Some(pager.clone()),
        }
    }
}

#[derive(Default)]
struct HorizontalWheel {
    target: Rc<Cell<Option<Pixels>>>,
    last_applied_x: Rc<Cell<Pixels>>,
}

#[derive(Clone)]
struct HorizontalScrollHandle {
    handle: ScrollHandle,
    target: Rc<Cell<Option<Pixels>>>,
}

impl ScrollbarHandle for HorizontalScrollHandle {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.handle.bounds()
    }

    fn content_size(&self) -> gpui::Size<Pixels> {
        let vp = self.handle.bounds().size;
        let max = self.handle.max_offset();
        gpui::Size {
            width: vp.width + max.x.max(px(0.0)),
            height: vp.height + max.y.max(px(0.0)),
        }
    }

    fn offset(&self) -> Point<Pixels> {
        self.handle.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.target.set(None);
        self.handle.set_offset(offset);
    }
}

impl RenderOnce for SmoothHorizontalScroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = Element::id(&self.pane).unwrap_or_else(|| ElementId::from("hscroll"));
        let external_target = self.pager.map(|p| p.0);
        let wheel = window.use_keyed_state(id, cx, |_, _| HorizontalWheel {
            target: external_target.clone().unwrap_or_default(),
            last_applied_x: Rc::default(),
        });
        let handle = self.handle;
        let max_x = handle.max_offset().x.max(px(0.0));
        let current_x = handle.offset().x.clamp(-max_x, px(0.0));

        // If an external action (scrollbar drag, middle-click auto-scroll, or `scroll_to_item`)
        // moved the handle since our last frame, cancel any in-flight wheel/pager spring.
        let (target, last_applied_x, direct) = wheel.update(cx, |w, _| {
            if let Some(ref ext) = external_target
                && !Rc::ptr_eq(&w.target, ext)
            {
                w.target = ext.clone();
            }
            if (current_x - w.last_applied_x.get()).abs() > px(0.5) {
                w.target.set(None);
                w.last_applied_x.set(current_x);
            }
            let next_target = if let Some(t) = w.target.get() {
                let clamped = t.clamp(-max_x, px(0.0));
                if (clamped - current_x).abs() <= px(0.25) {
                    w.target.set(None);
                    None
                } else {
                    w.target.set(Some(clamped));
                    Some(clamped)
                }
            } else {
                None
            };
            let direct = HorizontalScrollHandle {
                handle: handle.clone(),
                target: w.target.clone(),
            };
            (next_target, w.last_applied_x.clone(), direct)
        });

        let playback = if target.is_some() {
            SpringPlayback::Running
        } else {
            SpringPlayback::Completed
        };
        let x = target.unwrap_or(current_x).clamp(-max_x, px(0.0));
        let last_for_scroll = last_applied_x.clone();

        super::autoscroll::enable_horizontal(self.pane, &direct)
            .track_scroll(&handle)
            .with_spring(
                ("hwheel", wheel.entity_id()),
                SpringAnimation::new(WHEEL_SPRING)
                    .to(x)
                    .with_epsilon(0.25)
                    .playback(playback),
                move |pane, position| {
                    let mut visible = handle.offset();
                    visible.x = position;
                    handle.set_offset(visible);
                    last_applied_x.set(position);
                    pane.on_scroll(move |event, _, cx| {
                        let max_x = handle.max_offset().x.max(px(0.0));
                        if max_x <= px(0.5) {
                            return;
                        }
                        // GPUI applies native horizontal delta (`delta.x`) before bubbling here,
                        // while vertical mouse-wheel ticks (`delta.y`) need to be mapped to `x`.
                        let native_dx = handle.offset().x - visible.x;
                        let pixel_delta = event.delta.pixel_delta(px(36.0));
                        let step_dx = if native_dx.abs() > px(0.01) {
                            native_dx
                        } else if pixel_delta.x.abs() > pixel_delta.y.abs() {
                            pixel_delta.x
                        } else {
                            pixel_delta.y
                        };
                        if step_dx.abs() <= px(0.01) {
                            return;
                        }
                        cx.stop_propagation();
                        wheel.update(cx, |w, cx| {
                            if event.delta.precise() || cx.reduce_motion() {
                                w.target.set(None);
                                let next_x = if native_dx.abs() > px(0.01) {
                                    handle.offset().x.clamp(-max_x, px(0.0))
                                } else {
                                    (visible.x + step_dx).clamp(-max_x, px(0.0))
                                };
                                let mut next = handle.offset();
                                next.x = next_x;
                                handle.set_offset(next);
                                last_for_scroll.set(next_x);
                            } else {
                                let min_x = -max_x;
                                let from =
                                    w.target.get().unwrap_or(visible.x).clamp(min_x, px(0.0));
                                w.target.set(Some((from + step_dx).clamp(min_x, px(0.0))));
                                handle.set_offset(visible);
                                last_for_scroll.set(visible.x);
                            }
                            cx.notify();
                        });
                    })
                },
            )
    }
}

/// Custom ultra-slim Material 3 Expressive horizontal scrollbar for the Expanded shelf.
///
/// - Idle: whisper-thin `3px` capsule thumb on a transparent track (hidden when no overflow).
/// - Hover / Drag: smoothly springs to `5.5px` with a soft translucent track and accent drag tint.
/// - Supports click-to-seek and 1:1 window-tracked thumb dragging without losing grab vertically.
#[derive(IntoElement)]
pub(super) struct OrbitHorizontalScrollbar {
    id: ElementId,
    handle: ScrollHandle,
    track_tint: Hsla,
    thumb_tint: Hsla,
    accent: Hsla,
}

impl OrbitHorizontalScrollbar {
    pub(super) fn new(id: impl Into<ElementId>, handle: &ScrollHandle, theme: &OrbitTheme) -> Self {
        Self {
            id: id.into(),
            handle: handle.clone(),
            track_tint: theme.line,
            thumb_tint: theme.muted,
            accent: theme.accent,
        }
    }
}

#[derive(Default)]
struct HScrollbarState {
    hovered: bool,
    dragging: bool,
    grab_offset_x: f32,
    track_bounds: Rc<Cell<Bounds<Pixels>>>,
}

fn horizontal_thumb_metrics(handle: &ScrollHandle, track_w: f32) -> Option<(f32, f32, f32)> {
    let max_x = f32::from(handle.max_offset().x.max(px(0.0)));
    if max_x <= 1.0 || track_w <= 1.0 {
        return None;
    }
    let viewport_w = f32::from(handle.bounds().size.width).max(track_w);
    let content_w = viewport_w + max_x;
    let thumb_w = ((viewport_w / content_w) * track_w).clamp(36.0, track_w);
    let current_x = f32::from(handle.offset().x).clamp(-max_x, 0.0);
    let progress = (-current_x / max_x).clamp(0.0, 1.0);
    let travel = (track_w - thumb_w).max(0.0);
    Some((progress * travel, thumb_w, max_x))
}

fn apply_horizontal_thumb_pos(handle: &ScrollHandle, track_w: f32, desired_thumb_x: f32) {
    let Some((_, thumb_w, max_x)) = horizontal_thumb_metrics(handle, track_w) else {
        return;
    };
    let travel = (track_w - thumb_w).max(1.0);
    let progress = (desired_thumb_x / travel).clamp(0.0, 1.0);
    let mut off = handle.offset();
    off.x = px(-progress * max_x);
    handle.set_offset(off);
}

impl RenderOnce for OrbitHorizontalScrollbar {
    #[allow(clippy::too_many_lines)]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let state = window.use_keyed_state(id.clone(), cx, |_, _| HScrollbarState::default());
        let (hovered, dragging, track_bounds) = {
            let s = state.read(cx);
            (s.hovered, s.dragging, s.track_bounds.clone())
        };
        let engaged = hovered || dragging;
        let has_overflow = self.handle.max_offset().x > px(1.0);

        let handle_down = self.handle.clone();
        let state_down = state.clone();
        let bounds_down = track_bounds.clone();

        let state_hover = state.clone();
        let handle_paint = self.handle.clone();
        let state_paint = state.clone();
        let bounds_prepaint = track_bounds;

        let track_tint = self.track_tint;
        let thumb_tint = self.thumb_tint;
        let accent = self.accent;

        div()
            .id(id.clone())
            .debug_selector(|| "orbit-h-scrollbar".to_owned())
            .w_full()
            .h(px(12.0))
            .relative()
            .when(has_overflow, Styled::cursor_pointer)
            .on_hover(move |over, _, cx| {
                state_hover.update(cx, |s, cx| {
                    if s.hovered != *over {
                        s.hovered = *over;
                        cx.notify();
                    }
                });
            })
            .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                let bounds = bounds_down.get();
                let track_w = f32::from(bounds.size.width);
                let Some((thumb_x, thumb_w, _)) = horizontal_thumb_metrics(&handle_down, track_w)
                else {
                    return;
                };
                cx.stop_propagation();
                let rel_x = f32::from(ev.position.x - bounds.origin.x);
                let grab = if rel_x >= thumb_x && rel_x <= thumb_x + thumb_w {
                    rel_x - thumb_x
                } else {
                    let centered = rel_x - thumb_w * 0.5;
                    apply_horizontal_thumb_pos(&handle_down, track_w, centered);
                    thumb_w * 0.5
                };
                state_down.update(cx, |s, cx| {
                    s.dragging = true;
                    s.grab_offset_x = grab;
                    cx.notify();
                });
                window.refresh();
            })
            .with_spring(
                ("h-sb-scale", state.entity_id()),
                SpringAnimation::new(SpringConfig::new(1024.0, 64.0, 1.0)).to(engaged),
                move |el, phase| {
                    let p = phase.0.clamp(0.0, 1.0);
                    el.child(
                        canvas(
                            move |bounds, _, _| {
                                bounds_prepaint.set(bounds);
                                bounds
                            },
                            move |bounds, _, window, cx| {
                                let track_w = f32::from(bounds.size.width);
                                let Some((thumb_x, thumb_w, _)) =
                                    horizontal_thumb_metrics(&handle_paint, track_w)
                                else {
                                    return;
                                };

                                let bar_h = 3.0 + 2.5 * p;
                                let radius = bar_h * 0.5;
                                let bar_y = f32::from(bounds.origin.y)
                                    + (f32::from(bounds.size.height) - bar_h) * 0.5;

                                // Subtle translucent capsule track fades in only on hover/drag.
                                if p > 0.02 {
                                    let mut track_col = track_tint;
                                    track_col.a = 0.24 * p;
                                    window.paint_quad(
                                        fill(
                                            Bounds::new(
                                                point(bounds.origin.x, px(bar_y)),
                                                size(bounds.size.width, px(bar_h)),
                                            ),
                                            track_col,
                                        )
                                        .corner_radii(Corners::all(px(radius))),
                                    );
                                }

                                let thumb_col = if dragging {
                                    let mut c = accent;
                                    c.a = 0.94;
                                    c
                                } else {
                                    let mut c = thumb_tint;
                                    c.a = 0.34 + 0.36 * p;
                                    c
                                };
                                window.paint_quad(
                                    fill(
                                        Bounds::new(
                                            point(bounds.origin.x + px(thumb_x), px(bar_y)),
                                            size(px(thumb_w), px(bar_h)),
                                        ),
                                        thumb_col,
                                    )
                                    .corner_radii(Corners::all(px(radius))),
                                );

                                // Window-level drag tracking so vertical pointer drift never drops the thumb.
                                if dragging {
                                    let handle_move = handle_paint.clone();
                                    let state_move = state_paint.clone();
                                    window.on_mouse_event(
                                        move |ev: &MouseMoveEvent, phase, window, cx| {
                                            if phase != DispatchPhase::Bubble {
                                                return;
                                            }
                                            let s = state_move.read(cx);
                                            if !s.dragging {
                                                return;
                                            }
                                            let b = s.track_bounds.get();
                                            let tw = f32::from(b.size.width);
                                            let rel_x = f32::from(ev.position.x - b.origin.x)
                                                - s.grab_offset_x;
                                            apply_horizontal_thumb_pos(&handle_move, tw, rel_x);
                                            window.refresh();
                                        },
                                    );
                                    let state_up = state_paint.clone();
                                    window.on_mouse_event(
                                        move |_: &MouseUpEvent, phase, window, cx| {
                                            if phase != DispatchPhase::Bubble {
                                                return;
                                            }
                                            state_up.update(cx, |s, cx| {
                                                if s.dragging {
                                                    s.dragging = false;
                                                    cx.notify();
                                                }
                                            });
                                            window.refresh();
                                        },
                                    );
                                }
                                let _ = cx;
                            },
                        )
                        .size_full(),
                    )
                },
            )
    }
}

/// The text editor consumes wheel events itself. Only intercept vertical wheel
/// ticks, leaving selection, scrollbar dragging and precise scrolling native.
#[derive(IntoElement)]
pub(super) struct EditorWheel(pub Entity<EditorState>, pub EditorScrollBridge);

impl RenderOnce for EditorWheel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pending = window.use_state(cx, |_, _| (SpringState::default(), Instant::now()));
        let editor = self.0;
        let bridge = self.1;
        pending.update(cx, |(spring, last), cx| {
            if bridge.wheel_cancel.replace(false) {
                *spring = SpringState::default();
                return;
            }
            if spring.position == 0.0 {
                return;
            }
            let now = Instant::now();
            let next = WHEEL_SPRING.step(*spring, 0.0, (now - *last).as_secs_f32());
            *last = now;
            let rest = next.position.abs() < 0.25 || cx.reduce_motion();
            let delta = if rest {
                spring.position
            } else {
                spring.position - next.position
            };
            *spring = if rest { SpringState::default() } else { next };
            editor.update(cx, |state, cx| state.scroll_by_y_f64(f64::from(delta), cx));
            if !rest {
                window.request_animation_frame();
            }
        });
        div()
            .absolute()
            .inset_0()
            .on_scroll(move |event, window, cx| {
                let line = editor
                    .read(cx)
                    .line_height()
                    .unwrap_or_else(|| window.line_height());
                let delta = event.delta.pixel_delta(line);
                pending.update(cx, |(spring, last), cx| {
                    if event.delta.precise() || cx.reduce_motion() || delta.x != px(0.0) {
                        *spring = SpringState::default();
                        return;
                    }
                    bridge.wheel_cancel.set(false);
                    if spring.position == 0.0 {
                        *last = Instant::now();
                    }
                    spring.position += f32::from(delta.y);
                    cx.stop_propagation();
                    cx.notify();
                });
            })
    }
}

/// Neovide-style 2D elastic caret rendered directly over the text editor while the native
/// snapping caret is suppressed. Leading corners race ahead to the new cursor position while
/// trailing corners follow smoothly with critically-damped springs across typing, Backspace,
/// Enter, line wraps, arrow keys, word jumps, and clicks.
#[derive(IntoElement)]
pub(super) struct TypingMotion {
    pub editor: Entity<EditorState>,
    pub note_id: aeronote_domain::NoteId,
    pub color: Hsla,
    pub enabled: bool,
}

const LEAD_SPRING: SpringConfig = SpringConfig::new(1500.0, 77.46, 1.0);
const TRAIL_SPRING: SpringConfig = SpringConfig::new(520.0, 45.61, 1.0);
const SNAP_DISTANCE_PX: f32 = 480.0;
const BLINK_IDLE_MS: u64 = 530;
const BLINK_PERIOD_MS: u64 = 530;
const CARET_WIDTH_PX: f32 = 2.0;

#[derive(Clone, Copy, Default)]
struct CornerSpring {
    x: SpringState,
    y: SpringState,
    leading: bool,
}

impl CornerSpring {
    const fn snapped(x: f32, y: f32) -> Self {
        Self {
            x: SpringState {
                position: x,
                velocity: 0.0,
            },
            y: SpringState {
                position: y,
                velocity: 0.0,
            },
            leading: false,
        }
    }

    fn shift(&mut self, dx: f32, dy: f32) {
        self.x.position += dx;
        self.y.position += dy;
    }

    fn step(&mut self, target_x: f32, target_y: f32, dt: f32) -> bool {
        let cfg = if self.leading {
            LEAD_SPRING
        } else {
            TRAIL_SPRING
        };
        self.x = cfg.step(self.x, target_x, dt);
        self.y = cfg.step(self.y, target_y, dt);
        let settled_x = (self.x.position - target_x).abs() <= 0.12 && self.x.velocity.abs() <= 0.8;
        let settled_y = (self.y.position - target_y).abs() <= 0.12 && self.y.velocity.abs() <= 0.8;
        if settled_x {
            self.x = SpringState {
                position: target_x,
                velocity: 0.0,
            };
        }
        if settled_y {
            self.y = SpringState {
                position: target_y,
                velocity: 0.0,
            };
        }
        !(settled_x && settled_y)
    }
}

#[derive(Clone, Copy)]
struct SmoothCaretState {
    // 4 corners in clockwise order: TL, TR, BR, BL
    corners: [CornerSpring; 4],
    last_target: Bounds<Pixels>,
    last_scroll: Point<Pixels>,
    last_step: Instant,
    last_moved: Instant,
}

impl SmoothCaretState {
    fn target_corners(bounds: Bounds<Pixels>) -> [(f32, f32); 4] {
        let x0 = f32::from(bounds.left());
        let y0 = f32::from(bounds.top());
        let w = f32::from(bounds.size.width).max(CARET_WIDTH_PX);
        let h = f32::from(bounds.size.height).max(12.0);
        [(x0, y0), (x0 + w, y0), (x0 + w, y0 + h), (x0, y0 + h)]
    }

    fn new_snapped(target: Bounds<Pixels>, scroll: Point<Pixels>, now: Instant) -> Self {
        let pts = Self::target_corners(target);
        Self {
            corners: [
                CornerSpring::snapped(pts[0].0, pts[0].1),
                CornerSpring::snapped(pts[1].0, pts[1].1),
                CornerSpring::snapped(pts[2].0, pts[2].1),
                CornerSpring::snapped(pts[3].0, pts[3].1),
            ],
            last_target: target,
            last_scroll: scroll,
            last_step: now,
            last_moved: now,
        }
    }

    /// Advances the 4 corner springs to `now`, compensating instantaneously for viewport scroll
    /// and snapping cleanly on massive multi-screen jumps. Returns `true` if still animating.
    fn advance(&mut self, target: Bounds<Pixels>, scroll: Point<Pixels>, now: Instant) -> bool {
        let scroll_shift_x = f32::from(scroll.x - self.last_scroll.x);
        let scroll_shift_y = f32::from(scroll.y - self.last_scroll.y);
        if scroll_shift_x.abs() > 0.01 || scroll_shift_y.abs() > 0.01 {
            for corner in &mut self.corners {
                corner.shift(scroll_shift_x, scroll_shift_y);
            }
            self.last_target.origin.x += px(scroll_shift_x);
            self.last_target.origin.y += px(scroll_shift_y);
            self.last_scroll = scroll;
        }

        let target_pts = Self::target_corners(target);
        let dx = f32::from(target.left() - self.last_target.left());
        let dy = f32::from(target.top() - self.last_target.top());
        let dh = f32::from(target.size.height - self.last_target.size.height);

        if dx.abs() > 0.25 || dy.abs() > 0.25 || dh.abs() > 0.25 {
            const REL_CORNERS: [(f32, f32); 4] =
                [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)];
            let dist = dx.hypot(dy);
            self.last_target = target;
            self.last_moved = now;
            if dist > SNAP_DISTANCE_PX {
                *self = Self::new_snapped(target, scroll, now);
                return false;
            }
            // Classify each corner as leading (fast) or trailing (elastic follow-through)
            // based on its signed projection along the movement vector, matching Neovide.
            let dir_x = if dist > 0.001 { dx / dist } else { 0.0 };
            let dir_y = if dist > 0.001 { dy / dist } else { 0.0 };
            for (corner, (rx, ry)) in self.corners.iter_mut().zip(REL_CORNERS) {
                let proj = rx * dir_x + ry * dir_y;
                corner.leading = proj > 0.0;
            }
        }

        let dt = (now - self.last_step).as_secs_f32().clamp(0.001, 0.05);
        self.last_step = now;
        let mut animating = false;
        for (corner, (tx, ty)) in self.corners.iter_mut().zip(target_pts) {
            if corner.step(tx, ty, dt) {
                animating = true;
            }
        }
        animating
    }

    fn points(&self) -> [Point<Pixels>; 4] {
        [
            point(
                px(self.corners[0].x.position),
                px(self.corners[0].y.position),
            ),
            point(
                px(self.corners[1].x.position),
                px(self.corners[1].y.position),
            ),
            point(
                px(self.corners[2].x.position),
                px(self.corners[2].y.position),
            ),
            point(
                px(self.corners[3].x.position),
                px(self.corners[3].y.position),
            ),
        ]
    }

    fn is_visible_for_blink(&self, animating: bool, now: Instant) -> bool {
        if animating {
            return true;
        }
        let idle = now.saturating_duration_since(self.last_moved);
        let Some(after_idle) = idle.checked_sub(Duration::from_millis(BLINK_IDLE_MS)) else {
            return true;
        };
        (after_idle.as_millis() / u128::from(BLINK_PERIOD_MS)) % 2 == 1
    }
}

struct SmoothCaretHost {
    caret: Cell<Option<SmoothCaretState>>,
    blink_scheduled: Cell<bool>,
}

impl Default for SmoothCaretHost {
    fn default() -> Self {
        Self {
            caret: Cell::new(None),
            blink_scheduled: Cell::new(false),
        }
    }
}

impl RenderOnce for TypingMotion {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let host = window.use_keyed_state(
            gpui::SharedString::from(format!("typing-{}", self.note_id)),
            cx,
            |_, _| SmoothCaretHost::default(),
        );
        let editor = self.editor;
        let color = self.color;
        let enabled = self.enabled;
        canvas(
            |_, _, _| (),
            move |_, (), window, cx| {
                let state = editor.read(cx);
                let active = enabled
                    && !cx.reduce_motion()
                    && gpui::Focusable::focus_handle(state, cx).is_focused(window)
                    && state.selected_range().is_empty();
                let Some(geometry) = state.prepaint_caret_geometry().filter(|_| active) else {
                    host.read(cx).caret.set(None);
                    return;
                };

                let now = Instant::now();
                let target = geometry.cursor_bounds();
                let scroll = geometry.scroll_offset();
                let host_ref = host.read(cx);
                let mut caret = host_ref
                    .caret
                    .get()
                    .unwrap_or_else(|| SmoothCaretState::new_snapped(target, scroll, now));
                let animating = caret.advance(target, scroll, now);
                host_ref.caret.set(Some(caret));

                if caret.is_visible_for_blink(animating, now) {
                    let pts = caret.points();
                    let clip = geometry.input_bounds();
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        let axis_aligned = (pts[0].x - pts[3].x).abs() < px(0.25)
                            && (pts[1].x - pts[2].x).abs() < px(0.25)
                            && (pts[0].y - pts[1].y).abs() < px(0.25)
                            && (pts[3].y - pts[2].y).abs() < px(0.25);
                        if axis_aligned {
                            let left = pts[0].x.min(pts[1].x);
                            let right = pts[0].x.max(pts[1].x);
                            let top = pts[0].y.min(pts[3].y);
                            let bottom = pts[0].y.max(pts[3].y);
                            let rect = Bounds::new(
                                point(left, top),
                                size((right - left).max(px(CARET_WIDTH_PX)), bottom - top),
                            );
                            window
                                .paint_quad(fill(rect, color).corner_radii(Corners::all(px(1.0))));
                        } else {
                            let mut builder = PathBuilder::fill();
                            builder.move_to(pts[0]);
                            builder.line_to(pts[1]);
                            builder.line_to(pts[2]);
                            builder.line_to(pts[3]);
                            builder.close();
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, color);
                            }
                        }
                    });
                }

                if animating {
                    window.request_animation_frame();
                } else if !host_ref.blink_scheduled.replace(true) {
                    let host_weak = host.downgrade();
                    let idle = now.saturating_duration_since(caret.last_moved);
                    let wait = if let Some(after_idle) =
                        idle.checked_sub(Duration::from_millis(BLINK_IDLE_MS))
                    {
                        let rem = after_idle.as_millis() % u128::from(BLINK_PERIOD_MS);
                        Duration::from_millis(
                            BLINK_PERIOD_MS
                                .saturating_sub(u64::try_from(rem).unwrap_or(0))
                                .max(16),
                        )
                    } else {
                        Duration::from_millis(BLINK_IDLE_MS).saturating_sub(idle)
                    };
                    window
                        .spawn(cx, async move |cx| {
                            cx.background_executor().timer(wait).await;
                            let _ = cx.update(|window, cx| {
                                if let Some(host_entity) = host_weak.upgrade() {
                                    host_entity.read(cx).blink_scheduled.set(false);
                                    window.refresh();
                                }
                            });
                        })
                        .detach();
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod typing_tests {
    use super::*;

    #[test]
    fn neovide_caret_stretches_on_typing_glides_2d_compensates_scroll_and_snaps_far_jumps() {
        let t0 = Instant::now();
        let cursor = |x, y| Bounds::new(point(px(x), px(y)), size(px(2.0), px(20.0)));
        let zero_scroll = point(px(0.0), px(0.0));

        // 1. Typing right: leading right edge races ahead of trailing left edge
        let mut caret = SmoothCaretState::new_snapped(cursor(10.0, 0.0), zero_scroll, t0);
        let moving = caret.advance(
            cursor(26.0, 0.0),
            zero_scroll,
            t0 + Duration::from_millis(16),
        );
        assert!(moving);
        let pts = caret.points();
        assert!(
            pts[1].x > pts[0].x + px(2.5),
            "leading edge should stretch ahead: {pts:?}"
        );
        assert!(pts[0].x > px(10.0) && pts[1].x <= px(28.5));

        // 2. Enter / wrap to next line: glides smoothly in 2D rather than snapping
        let moving_2d = caret.advance(
            cursor(4.0, 24.0),
            zero_scroll,
            t0 + Duration::from_millis(32),
        );
        assert!(moving_2d);
        let pts_2d = caret.points();
        assert!(
            pts_2d[3].y > pts_2d[0].y,
            "caret keeps full vertical height during 2D glide"
        );

        // 3. Scroll compensation shifts current corners immediately with viewport
        let before_scroll_y = caret.points()[0].y;
        let scrolled = point(px(0.0), px(-40.0));
        let _ = caret.advance(cursor(4.0, -16.0), scrolled, t0 + Duration::from_millis(48));
        assert!(caret.points()[0].y < before_scroll_y - px(20.0));

        // 4. Huge multi-screen jump snaps cleanly instead of streaking across viewport
        let moving_far =
            caret.advance(cursor(4.0, 900.0), scrolled, t0 + Duration::from_millis(64));
        assert!(!moving_far);
        assert_eq!(caret.points()[0].y, px(900.0));
    }

    #[test]
    fn flip_tracker_springs_on_reorder_fades_insertions_and_waves_on_tab_switch() {
        let t0 = Instant::now();
        let mut tracker = FlipTracker::default();
        let a = FlipKey::Note(NoteId::new_v7());
        let b = FlipKey::Note(NoteId::new_v7());
        let c = FlipKey::Note(NoteId::new_v7());
        let active_scope = FlipScope::new(false, 0, None);
        let archive_scope = FlipScope::new(false, 1, None);

        // Initial seed: no animation on first frame
        tracker.prepare(active_scope, 200, &[a, b], false, t0);
        let (off_a, moving_a) = tracker
            .items
            .get_mut(&a)
            .expect("a")
            .step_reorder(0.0, true, t0);
        let (off_b, moving_b) = tracker
            .items
            .get_mut(&b)
            .expect("b")
            .step_reorder(120.0, true, t0);
        assert_eq!((off_a, moving_a, off_b, moving_b), (0.0, false, 0.0, false));

        // Pin `b` to the top (swaps `a` and `b`) -> `b` starts inverted at +120px and springs to 0
        let t1 = t0 + Duration::from_millis(16);
        tracker.prepare(active_scope, 200, &[b, a], false, t1);
        let (off_b1, moving_b1) = tracker
            .items
            .get_mut(&b)
            .expect("b")
            .step_reorder(0.0, false, t1);
        assert!(
            moving_b1 && off_b1 > 80.0 && off_b1 <= 120.0,
            "got {off_b1}"
        );

        // Undo inserts `c` -> starts with insert progress < 1.0
        let t2 = t1 + Duration::from_millis(16);
        tracker.prepare(active_scope, 200, &[c, b, a], false, t2);
        let p_c = tracker
            .items
            .get_mut(&c)
            .expect("c")
            .insert_progress(t2 + Duration::from_millis(50), false);
        assert!(
            p_c > 0.0 && p_c < 1.0,
            "expected partial insert fade, got {p_c}"
        );

        // Layout width resize snaps without animating
        tracker.prepare(
            active_scope,
            224,
            &[c, b, a],
            false,
            t2 + Duration::from_millis(60),
        );
        assert!(tracker.snap_positions);

        // Switching Active -> Archived triggers a directional wave from the right (+dx)
        let t3 = t2 + Duration::from_millis(80);
        tracker.prepare(archive_scope, 224, &[a, b], false, t3);
        assert!(tracker.snap_positions);
        assert_eq!(tracker.items.len(), 2);
        let entry_a = tracker.items.get_mut(&a).expect("a");
        assert!(entry_a.enter_dx > 0.0);
        let p_a = entry_a.insert_progress(t3 + Duration::from_millis(50), false);
        assert!(p_a > 0.0 && p_a < 1.0, "expected wave progress, got {p_a}");
    }
}
