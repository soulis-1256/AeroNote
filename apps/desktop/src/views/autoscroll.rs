use std::mem::{Discriminant, discriminant};

use aeronote_domain::{Note, NoteId};
use gpui::{
    App, Context, CursorStyle, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Root,
    scroll::{AutoScroll, ScrollbarHandle},
};

use super::{compact::CompactView, expanded::ExpandedView, orbit_icon};
use crate::{
    store::{ActiveDialog, AppStore, EditorViewMode, NavDestination, NoteTab},
    theme::OrbitTheme,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
}

/// Captures the active surface state when middle-click auto-scroll begins so any
/// navigation, tab switch, note change, or dialog transition stops scrolling cleanly.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ScrollContext {
    nav: NavDestination,
    in_vault: bool,
    tab: NoteTab,
    compact_editing: bool,
    active_note: Option<NoteId>,
    editor_mode: EditorViewMode,
    dialog: Option<Discriminant<ActiveDialog>>,
}

impl ScrollContext {
    pub(super) fn from_store(store: &AppStore) -> Self {
        Self {
            nav: store.nav,
            in_vault: store.in_vault,
            tab: store.tab,
            compact_editing: store.compact_editing,
            active_note: store.active_note.as_ref().map(Note::id),
            editor_mode: store.editor_mode,
            dialog: store.dialog.as_ref().map(discriminant),
        }
    }
}

pub(super) trait MiddleScrollHost: Sized + 'static {
    fn middle_scroll_mut(&mut self) -> &mut Option<MiddleScroll>;
    fn scroll_context(&self, cx: &App) -> ScrollContext;
    fn focus_for_middle_scroll(&self, window: &mut Window, cx: &mut Context<Self>);
    fn stop_middle_scroll(&mut self, cx: &mut Context<Self>) {
        if self.middle_scroll_mut().take().is_some() {
            cx.notify();
        }
    }
}

pub(super) struct MiddleScroll {
    handle: Box<dyn ScrollbarHandle>,
    axis: Axis,
    origin: Point<Pixels>,
    context: ScrollContext,
    dragged: bool,
    timer: AutoScroll,
}

pub(super) fn enable<E: InteractiveElement>(
    frame: E,
    handle: &(impl ScrollbarHandle + Clone),
) -> E {
    enable_axis(frame, handle, Axis::Vertical)
}

pub(super) fn enable_horizontal<E: InteractiveElement>(
    frame: E,
    handle: &(impl ScrollbarHandle + Clone),
) -> E {
    enable_axis(frame, handle, Axis::Horizontal)
}

fn enable_axis<E: InteractiveElement>(
    frame: E,
    handle: &(impl ScrollbarHandle + Clone),
    axis: Axis,
) -> E {
    let handle = handle.clone();
    frame.on_mouse_down(MouseButton::Middle, move |event, window, cx| {
        let overflows = match axis {
            Axis::Vertical => handle.content_size().height > handle.viewport_bounds().size.height,
            Axis::Horizontal => handle.content_size().width > handle.viewport_bounds().size.width,
        };
        if !overflows {
            return;
        }
        let Some(Some(root)) = window.root::<Root>() else {
            return;
        };
        let view = root.read(cx).view().clone();
        if let Ok(compact) = view.clone().downcast::<CompactView>() {
            start(&compact, &handle, axis, event.position, window, cx);
        } else if let Ok(expanded) = view.downcast::<ExpandedView>() {
            start(&expanded, &handle, axis, event.position, window, cx);
        }
    })
}

fn start<V: MiddleScrollHost>(
    view: &Entity<V>,
    handle: &(impl ScrollbarHandle + Clone),
    axis: Axis,
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    window.prevent_default();
    cx.stop_propagation();
    view.update(cx, |view, cx| {
        // Stop the wheel spring at its current position before taking over.
        handle.set_offset(handle.offset());
        view.focus_for_middle_scroll(window, cx);
        let context = view.scroll_context(cx);
        *view.middle_scroll_mut() = Some(MiddleScroll {
            handle: Box::new(handle.clone()),
            axis,
            origin,
            context,
            dragged: false,
            timer: AutoScroll::default(),
        });
        cx.notify();
    });
}

impl MiddleScroll {
    pub(super) fn valid(&self, context: &ScrollContext) -> bool {
        &self.context == context && self.max_offset() > px(0.)
    }

    fn max_offset(&self) -> Pixels {
        match self.axis {
            Axis::Vertical => (self.handle.content_size().height
                - self.handle.viewport_bounds().size.height)
                .max(px(0.)),
            Axis::Horizontal => (self.handle.content_size().width
                - self.handle.viewport_bounds().size.width)
                .max(px(0.)),
        }
    }

    fn step<V: MiddleScrollHost>(delta: Pixels, view: &mut V, cx: &mut Context<V>) {
        let Some(scroll) = view.middle_scroll_mut() else {
            return;
        };
        let max = scroll.max_offset();
        let mut offset = scroll.handle.offset();
        match scroll.axis {
            Axis::Vertical => {
                let y = (offset.y - delta).clamp(-max, px(0.));
                if y == offset.y {
                    scroll.timer.stop();
                    return;
                }
                offset.y = y;
            }
            Axis::Horizontal => {
                let x = (offset.x - delta).clamp(-max, px(0.));
                if x == offset.x {
                    scroll.timer.stop();
                    return;
                }
                offset.x = x;
            }
        }
        scroll.handle.set_offset(offset);
        cx.notify();
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn overlay<V: MiddleScrollHost>(
        &self,
        theme: &OrbitTheme,
        cx: &Context<V>,
    ) -> impl IntoElement + use<V> {
        let axis = self.axis;
        let position = match axis {
            Axis::Vertical => -self.handle.offset().y,
            Axis::Horizontal => -self.handle.offset().x,
        };
        let max = self.max_offset();
        // Track clicks can leave a fractional pixel at either end.
        let tolerance = px(0.5).min(max / 2.);
        let at_start = position <= tolerance;
        let at_end = max - position <= tolerance;
        let cursor = match (axis, self.timer.delta()) {
            (Axis::Vertical, _) if at_start => CursorStyle::ResizeDown,
            (Axis::Vertical, _) if at_end => CursorStyle::ResizeUp,
            (Axis::Vertical, Some(d)) if d > px(0.) => CursorStyle::ResizeDown,
            (Axis::Vertical, Some(_)) => CursorStyle::ResizeUp,
            (Axis::Vertical, None) => CursorStyle::ResizeUpDown,
            (Axis::Horizontal, _) if at_start => CursorStyle::ResizeRight,
            (Axis::Horizontal, _) if at_end => CursorStyle::ResizeLeft,
            (Axis::Horizontal, Some(d)) if d > px(0.) => CursorStyle::ResizeRight,
            (Axis::Horizontal, Some(_)) => CursorStyle::ResizeLeft,
            (Axis::Horizontal, None) => CursorStyle::ResizeLeftRight,
        };
        let arrow = |name, blocked| {
            let color = theme.on_accent;
            orbit_icon(name, 12., if blocked { color.opacity(0.35) } else { color })
        };
        let anchor = match axis {
            Axis::Vertical => {
                let limit = || {
                    div()
                        .absolute()
                        .left(px(10.))
                        .w(px(8.))
                        .h(px(1.5))
                        .rounded(px(1.))
                        .bg(theme.on_accent)
                };
                div()
                    .debug_selector(|| "middle-scroll-anchor".into())
                    .absolute()
                    .left(self.origin.x - px(14.))
                    .top(self.origin.y - px(14.))
                    .size(px(28.))
                    .rounded(px(14.))
                    .bg(theme.accent)
                    .shadow_md()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(arrow("up", at_start))
                    .child(div().size(px(3.)).rounded_full().bg(theme.on_accent))
                    .child(arrow("down", at_end))
                    .when(at_start, |el| {
                        el.child(
                            limit()
                                .top(px(2.))
                                .debug_selector(|| "middle-scroll-top".into()),
                        )
                    })
                    .when(at_end, |el| {
                        el.child(
                            limit()
                                .bottom(px(2.))
                                .debug_selector(|| "middle-scroll-bottom".into()),
                        )
                    })
            }
            Axis::Horizontal => {
                let limit = || {
                    div()
                        .absolute()
                        .top(px(10.))
                        .w(px(1.5))
                        .h(px(8.))
                        .rounded(px(1.))
                        .bg(theme.on_accent)
                };
                div()
                    .debug_selector(|| "middle-scroll-anchor".into())
                    .absolute()
                    .left(self.origin.x - px(14.))
                    .top(self.origin.y - px(14.))
                    .size(px(28.))
                    .rounded(px(14.))
                    .bg(theme.accent)
                    .shadow_md()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(arrow("left", at_start))
                    .child(div().size(px(3.)).rounded_full().bg(theme.on_accent))
                    .child(arrow("right", at_end))
                    .when(at_start, |el| {
                        el.child(
                            limit()
                                .left(px(2.))
                                .debug_selector(|| "middle-scroll-left".into()),
                        )
                    })
                    .when(at_end, |el| {
                        el.child(
                            limit()
                                .right(px(2.))
                                .debug_selector(|| "middle-scroll-right".into()),
                        )
                    })
            }
        };
        // Cover the whole window so the stopping click never activates a note or control.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .cursor(cursor)
            .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                let Some(scroll) = view.middle_scroll_mut() else {
                    return;
                };
                let distance = match scroll.axis {
                    Axis::Vertical => f32::from(event.position.y - scroll.origin.y),
                    Axis::Horizontal => f32::from(event.position.x - scroll.origin.x),
                };
                // Logical pixels per 16 ms tick. Allow a small neutral zone around the anchor.
                let speed = ((distance.abs() - 7.).max(0.) / 30.).powf(1.6).min(26.);
                scroll.dragged |= speed > 0. && event.pressed_button == Some(MouseButton::Middle);
                let delta = (speed > 0.).then(|| px(distance.signum() * speed));
                scroll.timer.set(delta, cx, Self::step);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|view, _, _, cx| {
                    if view.middle_scroll_mut().as_ref().is_some_and(|s| s.dragged) {
                        view.stop_middle_scroll(cx);
                    }
                    cx.stop_propagation();
                }),
            )
            // A Wayland pointer grab can deliver release outside before mouse exit.
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|view, _, _, cx| view.stop_middle_scroll(cx)),
            )
            .capture_any_mouse_down(cx.listener(|view, _, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                view.stop_middle_scroll(cx);
            }))
            .on_mouse_exit(cx.listener(|view, _, _, cx| view.stop_middle_scroll(cx)))
            .on_scroll(cx.listener(|view, _, _, cx| view.stop_middle_scroll(cx)))
            .child(anchor)
    }
}
