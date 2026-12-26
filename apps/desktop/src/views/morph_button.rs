use std::rc::Rc;

use crate::theme::{FONT_DISPLAY, OrbitTheme};
use crate::views::orbit_icon;
use crate::views::panels::MenuAnchor;
use gpui::{
    Anchor, AnyElement, App, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Transformation, Window,
    anchored, div, ease_in_out, point, prelude::FluentBuilder as _, px, radians, svg,
};

/// Direction in which a `MorphingSplitButton` expands its secondary action rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MorphDirection {
    /// Expands upward from a bottom-anchored floating button (Compact New Note FAB).
    Up,
    /// Expands downward from a top-bar or inline row button (Studio New Note, Sync peer button).
    Down,
}

/// Click callback invoked by a `MorphingSplitButton` or one of its secondary menu items.
pub type MorphAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// One secondary action inside a `MorphingSplitButton`'s morphed menu.
pub struct MorphMenuItem {
    pub id: SharedString,
    pub icon: &'static str,
    pub label: SharedString,
    pub fg_override: Option<Hsla>,
    pub hover_override: Option<Hsla>,
    pub on_click: MorphAction,
}

/// Shared configuration for the Orbit `MorphingSplitButton` super-component used by:
/// - Compact Popover floating New Note FAB (`Up`)
/// - Expanded Studio top-right New Note split button (`Down`)
/// - LAN Sync paired-device Sync / Unpair split button (`Down`)
pub struct MorphingSplitButtonSpec {
    pub primary_id: SharedString,
    pub toggle_id: SharedString,
    pub primary_icon: &'static str,
    pub primary_label: Option<SharedString>,
    pub primary_tooltip: Option<&'static str>,
    pub height: f32,
    /// Target expanded card width (morphs smoothly from exact resting pill width to `expanded_width`).
    pub expanded_width: f32,
    pub direction: MorphDirection,
    pub open: bool,
    /// Normalized transition timeline in `0.0..=1.0` driven by `motion::Transition::advance`.
    pub time: f32,
    pub bg: Hsla,
    pub hover_bg: Hsla,
    pub fg: Hsla,
    pub on_primary: MorphAction,
    pub on_toggle: MorphAction,
    pub on_dismiss: MorphAction,
    pub items: Vec<MorphMenuItem>,
}

/// Renders the resting inline split button wrapped in `anchor` (zero layout shift when open).
/// Pass `overlay_active = true` ONLY when `render_anchored_morph_overlay` is rendering for
/// this exact button in the same frame, so it can never disappear.
pub fn render_anchored_morph_rest(
    spec: &MorphingSplitButtonSpec,
    anchor: &MenuAnchor,
    overlay_active: bool,
) -> AnyElement {
    let radius = px(spec.height * 0.5);
    let hover = spec.hover_bg;
    let fg = spec.fg;
    let on_primary = Rc::clone(&spec.on_primary);
    let on_toggle = Rc::clone(&spec.on_toggle);
    let has_measured = f32::from(anchor.bounds().size.width) > 1.0;

    let mut primary = div()
        .id(spec.primary_id.clone())
        .h_full()
        .rounded_l(radius)
        .pl(px(if spec.primary_label.is_some() {
            14.0
        } else {
            11.0
        }))
        .pr(px(if spec.primary_label.is_some() {
            11.0
        } else {
            9.0
        }))
        .flex()
        .items_center()
        .gap(px(6.0))
        .font_family(FONT_DISPLAY)
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .when_some(
            spec.primary_tooltip,
            super::tooltip::OrbitTooltipExt::orbit_tooltip,
        )
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| on_primary(window, cx))
        .child(orbit_icon(spec.primary_icon, 15.0, fg));

    if let Some(ref label) = spec.primary_label {
        primary = primary.child(label.clone());
    }

    let toggle = div()
        .id(spec.toggle_id.clone())
        .w(px(32.0))
        .h_full()
        .rounded_r(radius)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| on_toggle(window, cx))
        .child(svg().path("icons/down.svg").size(px(14.0)).text_color(fg));

    let button = div()
        .h(px(spec.height))
        .rounded(radius)
        .bg(spec.bg)
        .text_color(fg)
        .whitespace_nowrap()
        .flex()
        .flex_row()
        .items_center()
        .when(overlay_active && has_measured, |el| el.opacity(0.0))
        .child(primary)
        .child(
            div()
                .w(px(1.0))
                .h(px(spec.height * 0.45))
                .bg(fg.opacity(0.30)),
        )
        .child(toggle);

    anchor.wrap(button)
}

/// Renders the floating bottom-right `MorphingSplitButton` (Compact New Note FAB expanding Up).
pub fn render_floating_morph_button(
    spec: &MorphingSplitButtonSpec,
    rest_width_px: f32,
    bottom_px: f32,
    right_px: f32,
    scrim_radius_px: f32,
    theme: &OrbitTheme,
) -> Div {
    let progress = ease_in_out((spec.time / 0.88).min(1.0));
    let dismiss = Rc::clone(&spec.on_dismiss);
    let target_w = spec.expanded_width.max(rest_width_px);
    let cur_w = rest_width_px + (target_w - rest_width_px) * progress;

    div()
        .absolute()
        .inset_0()
        .when(spec.open || spec.time > 0.0, |layer| {
            layer.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(scrim_radius_px))
                    .occlude()
                    .bg(theme.scrim.opacity(0.2 * progress))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        dismiss(window, cx);
                    }),
            )
        })
        .child(
            div()
                .absolute()
                .bottom(px(bottom_px))
                .right(px(right_px))
                .child(render_morphed_surface(spec, progress, cur_w)),
        )
}

/// Renders the root-level overlay for an anchored inline `MorphingSplitButton` while opening,
/// open, or closing (`spec.open || spec.time > 0.0`), smoothly interpolating width from the
/// exact measured resting pill width to `spec.expanded_width` with zero jump or snap.
pub fn render_anchored_morph_overlay(
    spec: &MorphingSplitButtonSpec,
    anchor: &MenuAnchor,
    align_right: bool,
    scrim_radius_px: f32,
    theme: &OrbitTheme,
) -> Option<AnyElement> {
    if !spec.open && spec.time <= 0.0 {
        return None;
    }
    let bounds = anchor.bounds();
    let measured_w = f32::from(bounds.size.width);
    if measured_w <= 1.0 {
        return None;
    }
    let progress = ease_in_out((spec.time / 0.88).min(1.0));
    let dismiss = Rc::clone(&spec.on_dismiss);
    let corner = if align_right {
        Anchor::TopRight
    } else {
        Anchor::TopLeft
    };
    let target_w = spec.expanded_width.max(measured_w);
    let cur_w = measured_w + (target_w - measured_w) * progress;

    Some(
        div()
            .id((spec.toggle_id.clone(), 9001usize))
            .absolute()
            .inset_0()
            .rounded(px(scrim_radius_px))
            .occlude()
            .bg(theme.scrim.opacity(0.16 * progress))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                dismiss(window, cx);
            })
            .child(
                anchored()
                    .attach(bounds, corner)
                    .anchor(corner)
                    .offset(point(px(0.0), px(0.0)))
                    .snap_to_window_with_margin(px(8.0))
                    .child(render_morphed_surface(spec, progress, cur_w)),
            )
            .into_any_element(),
    )
}

#[allow(clippy::too_many_lines)]
fn render_morphed_surface(spec: &MorphingSplitButtonSpec, progress: f32, width_px: f32) -> Div {
    let rest_radius = spec.height * 0.5;
    let target_radius = 15.0_f32.min(rest_radius);
    let radius = px(rest_radius - (rest_radius - target_radius) * progress);
    let inner = px(10.0 * progress);
    let start_pad = if spec.primary_label.is_some() {
        14.0 + 4.0 * progress
    } else {
        11.0 + 4.0 * progress
    };
    let hover = spec.hover_bg;
    let fg = spec.fg;
    let on_primary = Rc::clone(&spec.on_primary);
    let on_toggle = Rc::clone(&spec.on_toggle);
    let angle = radians(std::f32::consts::PI * progress);

    let row_h = if spec.height >= 42.0 { 40.0 } else { 36.0 };
    let item_count_f32 = f32::from(u16::try_from(spec.items.len()).unwrap_or(0));
    let menu_h = (row_h * item_count_f32 + 5.0) * progress;
    let menu = render_morph_menu_rows(spec, start_pad, row_h).h(px(menu_h));

    let mut primary = div()
        .id((spec.primary_id.clone(), 1usize))
        .flex_1()
        .min_w_0()
        .h_full()
        .rounded_l(radius)
        .rounded_r(inner)
        .pl(px(start_pad))
        .pr(px(11.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .font_family(FONT_DISPLAY)
        .text_size(px(if spec.height >= 42.0 { 14.0 } else { 13.0 }))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| on_primary(window, cx))
        .child(orbit_icon(
            spec.primary_icon,
            if spec.height >= 42.0 { 17.0 } else { 15.0 },
            fg,
        ));

    if let Some(ref label) = spec.primary_label {
        primary = primary.child(label.clone());
    }

    let toggle = div()
        .id((spec.toggle_id.clone(), 1usize))
        .w(px(if spec.height >= 42.0 { 40.0 } else { 32.0 }))
        .h_full()
        .flex_none()
        .rounded_r(radius)
        .rounded_l(inner)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| on_toggle(window, cx))
        .child(
            svg()
                .path("icons/down.svg")
                .size(px(if spec.height >= 42.0 { 16.0 } else { 14.0 }))
                .text_color(fg)
                .with_transformation(Transformation::rotate(angle)),
        );

    let button_row = div()
        .w_full()
        .h(px(spec.height))
        .flex()
        .flex_row()
        .items_center()
        .child(primary)
        .child(
            div()
                .w(px(1.0))
                .h(px(spec.height * 0.45))
                .flex_none()
                .bg(fg.opacity(0.32)),
        )
        .child(toggle);

    let card = div()
        .occlude()
        .w(px(width_px))
        .overflow_hidden()
        .rounded(radius)
        .bg(spec.bg)
        .shadow_md()
        .text_color(fg)
        .whitespace_nowrap()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    match spec.direction {
        MorphDirection::Up => card.child(menu).child(button_row),
        MorphDirection::Down => card.child(button_row).child(menu),
    }
}

fn render_morph_menu_rows(spec: &MorphingSplitButtonSpec, start_pad: f32, row_h: f32) -> Div {
    let total = spec.items.len();
    let mut container = div()
        .w_full()
        .flex()
        .flex_col()
        .when(spec.direction == MorphDirection::Up, Styled::justify_end)
        .when(
            spec.direction == MorphDirection::Down,
            Styled::justify_start,
        )
        .overflow_hidden();

    if spec.direction == MorphDirection::Down && spec.time > 0.05 {
        container = container.child(
            div()
                .mx(px(10.0))
                .h(px(1.0))
                .flex_none()
                .bg(spec.fg.opacity(0.18 * spec.time)),
        );
    }

    for (idx, item) in spec.items.iter().enumerate() {
        let order = match spec.direction {
            MorphDirection::Up => total.saturating_sub(1).saturating_sub(idx),
            MorphDirection::Down => idx,
        };
        let order_f32 = f32::from(u16::try_from(order).unwrap_or(0));
        let delay = 0.28 + 0.18 * order_f32;
        let span = (1.0 - delay).max(0.25);
        let reveal = ((spec.time - delay) / span).clamp(0.0, 1.0);
        let slide = match spec.direction {
            MorphDirection::Up => 5.0 * (1.0 - reveal),
            MorphDirection::Down => -5.0 * (1.0 - reveal),
        };
        let row_fg = item.fg_override.unwrap_or(spec.fg);
        let row_hover = item.hover_override.unwrap_or(spec.hover_bg);
        let on_click = Rc::clone(&item.on_click);

        container = container.child(
            div().w_full().flex_none().h(px(row_h)).px(px(4.0)).child(
                div()
                    .id(item.id.clone())
                    .w_full()
                    .h_full()
                    .pl(px((start_pad - 4.0).max(8.0)))
                    .pr(px(12.0))
                    .rounded(px(11.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .font_family(FONT_DISPLAY)
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(row_fg)
                    .opacity(reveal)
                    .relative()
                    .top(px(slide))
                    .when(spec.open && reveal > 0.0, |row| {
                        row.cursor_pointer()
                            .hover(move |s| s.bg(row_hover))
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(move |_, window, cx| on_click(window, cx))
                    })
                    .child(orbit_icon(item.icon, 16.0, row_fg))
                    .child(item.label.clone()),
            ),
        );
    }

    if spec.direction == MorphDirection::Up && spec.time > 0.05 {
        container = container.child(
            div()
                .mx(px(10.0))
                .h(px(1.0))
                .flex_none()
                .bg(spec.fg.opacity(0.18 * spec.time)),
        );
    }

    container
}
