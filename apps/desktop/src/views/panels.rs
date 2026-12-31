use std::{cell::Cell, collections::HashMap, f32::consts::TAU, rc::Rc, time::Duration};

use aeronote_domain::{DeviceKind, PeerId, SyncState};
use gpui::{
    Anchor, Animation, AnimationExt, AnyElement, App, Bounds, Div, Entity, FontWeight,
    InteractiveElement, IntoElement, LineCap, LineJoin, MouseButton, ParentElement, PathBuilder,
    PathStyle, Pixels, SharedString, SpringAnimation, SpringConfig, StatefulInteractiveElement,
    StrokeOptions, Styled, Window, anchored, canvas, div, point, prelude::FluentBuilder as _, px,
};
use gpui_base::ElementExt as _;

use crate::store::{
    ActiveDialog, AppStore, EditorViewMode, SettingsPickerKind, VaultGateMode,
    format_relative_time, format_trash_remaining,
};
use crate::theme::{FONT_DISPLAY, FONT_MONO, OrbitTheme, mix_hsla};
use crate::views::morph_button::{
    MorphDirection, MorphMenuItem, MorphingSplitButtonSpec, render_anchored_morph_overlay,
    render_anchored_morph_rest,
};
use crate::views::motion::{SmoothScroll, Transition, entrance};
use crate::views::tooltip::OrbitTooltipExt as _;
use crate::views::{
    ModalInputs, icon_btn, icon_btn_tip, menu_chevron, orbit_icon, orbit_switch,
    orbit_switch_disabled, orbit_text_field, pill_btn, render_qr_matrix, select_all_preview_text,
};

/// Four-digit PIN dialpad reused for Unlock, Setup, and 3-step Change PIN.
#[allow(clippy::too_many_lines)]
fn render_vault_gate_body(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    compact: bool,
    cx: &App,
) -> AnyElement {
    let soft = theme.soft;
    let state = store.read(cx);
    let mode = state.vault_gate_mode;
    let initialized = state.vault_initialized;
    let confirming = mode == VaultGateMode::UnlockOrSetup && state.vault_setup_confirming;
    let entered_len = if confirming {
        state.vault_pin_confirm.len()
    } else {
        state.vault_pin_input.len()
    }
    .min(4);
    let error = state.vault_error.clone();
    let can_submit = entered_len == 4;

    let (heading, subtitle, submit_icon, submit_label) = match mode {
        VaultGateMode::ChangePinCurrent => (
            "Change PIN",
            "Enter your current 4-digit PIN.",
            "arrow",
            "Continue",
        ),
        VaultGateMode::ChangePinNew => {
            ("New PIN", "Choose a new 4-digit PIN.", "arrow", "Continue")
        }
        VaultGateMode::ChangePinConfirm => (
            "Confirm new PIN",
            "Re-enter your new 4-digit PIN.",
            "check",
            "Save PIN",
        ),
        VaultGateMode::UnlockOrSetup if initialized => (
            "Unlock private notes",
            "Enter your 4-digit PIN.",
            "unlock",
            "Unlock",
        ),
        VaultGateMode::UnlockOrSetup if confirming => (
            "Confirm PIN",
            "Re-enter the same 4 digits.",
            "lock",
            "Set PIN",
        ),
        VaultGateMode::UnlockOrSetup => (
            "Set a PIN",
            "Choose a 4-digit PIN for private notes.",
            "arrow",
            "Continue",
        ),
    };

    let mut dots_row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(10.0));
    for i in 0..4usize {
        let filled = i < entered_len;
        let is_active = i == entered_len;
        dots_row = dots_row.child(
            div()
                .w(px(if compact { 36.0 } else { 42.0 }))
                .h(px(if compact { 36.0 } else { 42.0 }))
                .rounded_full()
                .bg(if filled { theme.accent } else { theme.soft })
                .when(is_active, |el| el.border_2().border_color(theme.accent))
                .flex()
                .items_center()
                .justify_center()
                .when(filled, |el| {
                    let color = theme.on_accent;
                    el.child(div().rounded_full().bg(color).with_animation(
                        ("pin-dot", i),
                        entrance(160),
                        |dot, t| dot.size(px(8. + t * 4.)),
                    ))
                }),
        );
    }

    let pressed = theme.select;
    let key_w = if compact { 72.0 } else { 86.0 };
    let key_h = if compact { 46.0 } else { 57.0 };
    let key_gap = if compact { 5.0 } else { 8.0 };

    let mut keypad = div().flex().flex_col().gap(px(key_gap));
    for row_digits in [['1', '2', '3'], ['4', '5', '6'], ['7', '8', '9']] {
        let mut r_div = div().flex().flex_row().gap(px(key_gap)).justify_center();
        for ch in row_digits {
            let store_k = store.clone();
            r_div = r_div.child(
                div()
                    .id(("vault-key", ch as usize))
                    .w(px(key_w))
                    .h(px(key_h))
                    .rounded_full()
                    .bg(theme.panel)
                    .active(move |s| s.rounded(px(15.0)).bg(pressed))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .font_family(FONT_DISPLAY)
                    .text_size(px(23.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.ink)
                    .hover(move |s| s.bg(soft))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(move |_, _, cx| {
                        store_k.update(cx, |s, cx| s.vault_push_digit(ch, cx));
                    })
                    .child(ch.to_string()),
            );
        }
        keypad = keypad.child(r_div);
    }

    // The zero key spans the first two columns on PIN-only keypads.
    let store_zero = store.clone();
    let store_erase = store.clone();
    keypad = keypad.child(
        div()
            .flex()
            .flex_row()
            .gap(px(key_gap))
            .justify_center()
            .child(
                div()
                    .id("vault-key-0")
                    .w(px(2.0 * key_w + key_gap))
                    .h(px(key_h))
                    .rounded_full()
                    .bg(theme.panel)
                    .active(move |s| s.rounded(px(15.0)).bg(pressed))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .font_family(FONT_DISPLAY)
                    .text_size(px(23.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.ink)
                    .hover(move |s| s.bg(soft))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(move |_, _, cx| {
                        store_zero.update(cx, |s, cx| s.vault_push_digit('0', cx));
                    })
                    .child("0"),
            )
            .child(
                div()
                    .id("vault-key-backspace")
                    .w(px(key_w))
                    .h(px(key_h))
                    .rounded_full()
                    .bg(theme.panel)
                    .active(move |s| s.rounded(px(15.0)).bg(pressed))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(soft))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(move |_, _, cx| {
                        store_erase.update(cx, AppStore::vault_backspace);
                    })
                    .child(orbit_icon("backspace", 20.0, theme.accent)),
            ),
    );

    let store_submit = store.clone();
    let accent_hover = theme.accent_hover;
    let submit_btn = div()
        .id("vault-submit-btn")
        .w(px(3.0 * key_w + 2.0 * key_gap))
        .h(px(40.0))
        .rounded_full()
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .text_size(px(13.5))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .when(can_submit, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(accent_hover))
                .on_click(move |_, _, cx| {
                    store_submit.update(cx, AppStore::vault_submit_pin);
                })
        })
        .when(!can_submit, |el| el.opacity(0.42))
        .child(orbit_icon(submit_icon, 16.0, theme.on_accent))
        .child(submit_label);

    let badge_icon = if mode == VaultGateMode::UnlockOrSetup && initialized {
        "unlock"
    } else {
        "lock"
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(if compact { 10.0 } else { 14.0 }))
        .when(!compact, |el| {
            el.child(
                div()
                    .w(px(76.0))
                    .h(px(76.0))
                    .rounded_full()
                    .bg(theme.select)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(orbit_icon(badge_icon, 36.0, theme.accent)),
            )
            .child(
                div()
                    .font_family(FONT_DISPLAY)
                    .text_size(px(20.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.ink)
                    .child(heading),
            )
        })
        .child(
            div()
                .text_size(px(13.0))
                .text_color(theme.muted)
                .text_center()
                .child(subtitle),
        )
        .child(dots_row)
        .when_some(error, |el, msg| {
            el.child(
                div()
                    .px(px(12.0))
                    .py(px(5.0))
                    .rounded(px(8.0))
                    .bg(theme.danger_bg)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.danger)
                    .child(msg),
            )
        })
        .child(keypad)
        .child(submit_btn)
        .into_any_element()
}

/// Builds a `MorphingSplitButtonSpec` for a paired peer's `[ Sync | ▾ ]` control.
fn build_peer_sync_spec(
    store: &Entity<AppStore>,
    peer_id: &PeerId,
    online: bool,
    theme: &OrbitTheme,
    open: bool,
    time: f32,
) -> MorphingSplitButtonSpec {
    let store_primary = store.clone();
    let pid_primary = peer_id.clone();
    let store_toggle = store.clone();
    let pid_toggle = peer_id.clone();
    let store_dismiss = store.clone();
    let store_item_info = store.clone();
    let pid_item_info = peer_id.clone();
    let store_item_unpair = store.clone();
    let pid_item_unpair = peer_id.clone();
    let suffix = peer_id.short_fingerprint();

    MorphingSplitButtonSpec {
        primary_id: SharedString::from(format!("sync-peer-btn-{suffix}")),
        toggle_id: SharedString::from(format!("sync-peer-menu-{suffix}")),
        primary_icon: "sync",
        primary_label: Some(SharedString::from("Sync")),
        primary_tooltip: Some(if online {
            "Sync now"
        } else {
            "Check if device is online"
        }),
        height: 34.0,
        expanded_width: 162.0,
        direction: MorphDirection::Down,
        open,
        time,
        bg: if online { theme.accent } else { theme.soft },
        hover_bg: if online {
            theme.accent_hover
        } else {
            theme.hover
        },
        fg: if online { theme.on_accent } else { theme.ink },
        on_primary: Rc::new(move |_, cx| {
            let pid = pid_primary.clone();
            store_primary.update(cx, |s, cx| {
                s.close_dialog(cx);
                s.sync_with_peer(pid, cx);
            });
        }),
        on_toggle: Rc::new(move |_, cx| {
            let pid = pid_toggle.clone();
            store_toggle.update(cx, |s, cx| {
                if s.dialog == Some(ActiveDialog::PeerSyncMenu(pid.clone())) {
                    s.close_dialog(cx);
                } else {
                    s.open_dialog(ActiveDialog::PeerSyncMenu(pid), cx);
                }
            });
        }),
        on_dismiss: Rc::new(move |_, cx| {
            store_dismiss.update(cx, AppStore::close_dialog);
        }),
        items: vec![
            MorphMenuItem {
                id: SharedString::from(format!("peer-menu-info-{suffix}")),
                icon: "info",
                label: SharedString::from("Device info"),
                fg_override: None,
                hover_override: None,
                on_click: Rc::new(move |_, cx| {
                    let pid = pid_item_info.clone();
                    store_item_info.update(cx, |s, cx| {
                        s.open_dialog(ActiveDialog::PeerInfo(pid), cx);
                    });
                }),
            },
            MorphMenuItem {
                id: SharedString::from(format!("peer-menu-unpair-{suffix}")),
                icon: "trash",
                label: SharedString::from("Unpair"),
                fg_override: None,
                hover_override: Some(theme.danger),
                on_click: Rc::new(move |_, cx| {
                    let pid = pid_item_unpair.clone();
                    store_item_unpair.update(cx, |s, cx| {
                        s.close_dialog(cx);
                        s.unpair_peer(&pid, cx);
                    });
                }),
            },
        ],
    }
}

/// Renders the Wi-Fi Sync panel with a clear 3-tier Material 3 Expressive hierarchy:
/// 1. Calm local-device control header (`theme.panel`)
/// 2. Hero elevated Paired Devices cards (tonal accent when online, elevated panel when offline)
/// 3. Quiet outlined Nearby Wi-Fi discovery rows (`theme.surface` + hairline border)
#[allow(clippy::too_many_lines)]
pub fn render_sync_panel(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    compact: bool,
    inputs: &mut ModalInputs,
    cx: &App,
) -> AnyElement {
    let state = store.read(cx);
    let device_name = state.device_name.clone();
    let local_peer_id = state.engine.lan_peer_id();
    let full_peer_id = local_peer_id.as_str().to_owned();
    let short_fp = local_peer_id.short_fingerprint();
    let local_ip = state.engine.lan_local_ip();
    let sync_running = state.sync_running;
    let sync_state = state.sync_state.clone();
    let peers = state.peers.clone();
    let active_peer_menu = match &state.dialog {
        Some(ActiveDialog::PeerSyncMenu(pid)) => Some(pid.clone()),
        _ => None,
    };

    let is_error = matches!(sync_state, SyncState::Error { .. });
    let status_text = match &sync_state {
        SyncState::Syncing { peer_name } => {
            format!("Syncing with {}…", peer_name.as_deref().unwrap_or("device"))
        }
        SyncState::Error { message } => format!("Couldn't sync: {message}"),
        SyncState::Idle | SyncState::Completed { .. } => {
            if sync_running {
                local_ip.as_ref().map_or_else(
                    || "Ready on your network".to_owned(),
                    |ip| format!("Ready · {ip}"),
                )
            } else {
                "Sync is off".to_owned()
            }
        }
    };
    let status_dot_color = match &sync_state {
        SyncState::Error { .. } => theme.danger,
        SyncState::Syncing { .. } => theme.accent,
        SyncState::Idle | SyncState::Completed { .. } => {
            if sync_running {
                theme.good
            } else {
                theme.frame
            }
        }
    };
    let status_text_color = if is_error {
        theme.danger
    } else if matches!(sync_state, SyncState::Syncing { .. }) {
        theme.ink
    } else {
        theme.muted
    };

    let paired_peers: Vec<_> = peers.iter().filter(|p| p.paired).cloned().collect();
    let discovered_peers: Vec<_> = peers.iter().filter(|p| !p.paired).cloned().collect();

    let store_toggle = store.clone();
    let store_copy_id = store.clone();
    let store_clear_err = store.clone();
    let store_qr = store.clone();
    let store_sync_all = store.clone();

    let mut content = div()
        .max_w(px(660.0))
        .w_full()
        .mx_auto()
        .flex()
        .flex_col()
        .gap(px(if compact { 16.0 } else { 22.0 }));

    // 1. Calm local-device control surface (keeps visual attention on Paired Devices below!)
    let is_busy = matches!(sync_state, SyncState::Syncing { .. });
    let sync_toggle = orbit_switch("sync-run-switch", sync_running, theme, move |_, _, cx| {
        store_toggle.update(cx, AppStore::toggle_lan_sync);
    });
    content = content.child(
        div()
            .w_full()
            .p(px(16.0))
            .rounded(px(22.0))
            .bg(theme.panel)
            .border_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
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
                            .flex_row()
                            .items_center()
                            .gap(px(11.0))
                            .child(
                                div()
                                    .w(px(40.0))
                                    .h(px(40.0))
                                    .rounded(px(14.0))
                                    .bg(if sync_running {
                                        theme.select
                                    } else {
                                        theme.soft
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .child(orbit_icon(
                                        "monitor",
                                        19.0,
                                        if sync_running {
                                            theme.accent
                                        } else {
                                            theme.muted
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .font_family(FONT_DISPLAY)
                                                    .text_size(px(15.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.ink)
                                                    .child(device_name),
                                            )
                                            .child({
                                                let hover_bg = theme.hover;
                                                div()
                                                    .id("copy-local-peer-id")
                                                    .px(px(6.0))
                                                    .h(px(20.0))
                                                    .rounded_full()
                                                    .bg(theme.soft)
                                                    .hover(move |s| s.bg(hover_bg))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .flex_none()
                                                    .cursor_pointer()
                                                    .orbit_tooltip("Copy device ID")
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, window, cx| {
                                                            window.prevent_default();
                                                            cx.stop_propagation();
                                                        },
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        store_copy_id.update(cx, |s, cx| {
                                                            s.copy_text(
                                                                full_peer_id.clone(),
                                                                "device ID",
                                                                cx,
                                                            );
                                                        });
                                                    })
                                                    .child(
                                                        div()
                                                            .font_family(FONT_MONO)
                                                            .text_size(px(10.5))
                                                            .text_color(theme.muted)
                                                            .child(short_fp),
                                                    )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .w(px(7.0))
                                                    .h(px(7.0))
                                                    .rounded_full()
                                                    .flex_none()
                                                    .bg(status_dot_color),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(12.0))
                                                    .text_color(status_text_color)
                                                    .child(status_text),
                                            )
                                            .when(is_error, |row| {
                                                row.child(icon_btn_tip(
                                                    "sync-dismiss-error",
                                                    "close",
                                                    "Dismiss",
                                                    20.0,
                                                    12.0,
                                                    theme.danger,
                                                    None,
                                                    theme.danger_bg,
                                                    move |_, _, cx| {
                                                        store_clear_err
                                                            .update(cx, AppStore::clear_sync_error);
                                                    },
                                                ))
                                            }),
                                    ),
                            ),
                    )
                    .child(sync_toggle),
            )
            // Only show the Material 3 Expressive wavy indicator while actively syncing
            .when(is_busy, |el| el.child(render_sync_wave_bar(theme)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(pill_btn(
                        "pair-qr-btn",
                        "Pair device",
                        Some("qr"),
                        36.0,
                        theme.accent,
                        theme.on_accent,
                        None,
                        theme.accent_hover,
                        move |_, _, cx| {
                            store_qr.update(cx, AppStore::open_show_pairing);
                        },
                    ))
                    .when(!paired_peers.is_empty(), |el| {
                        el.child(pill_btn(
                            "sync-all-btn",
                            "Sync all",
                            Some("sync"),
                            36.0,
                            theme.leaf,
                            theme.forest,
                            None,
                            theme.leaf,
                            move |_, _, cx| {
                                store_sync_all.update(cx, AppStore::sync_all_paired_peers);
                            },
                        ))
                    }),
            ),
    );

    // 2. Hero Paired Devices section - distinct elevated cards so trusted devices stand out clearly!
    let mut paired_col = div().w_full().flex().flex_col().gap(px(8.0));
    if paired_peers.is_empty() {
        paired_col = paired_col.child(
            div()
                .w_full()
                .p(px(16.0))
                .rounded(px(20.0))
                .bg(theme.panel)
                .text_size(px(13.0))
                .text_color(theme.muted)
                .child("No paired devices yet. Click Pair device above to connect another device on the same network."),
        );
    } else {
        for peer in paired_peers {
            let sync_rel = peer.last_synced_at.map(|t| {
                let rel = format_relative_time(t);
                if rel == "Just now" {
                    "Last synced just now".to_owned()
                } else {
                    format!("Last synced {rel} ago")
                }
            });
            let meta_line = if peer.online {
                match (&peer.local_ip, sync_rel) {
                    (Some(ip), Some(rel)) => format!("{ip} · {rel}"),
                    (Some(ip), None) => format!("Online · {ip}"),
                    (None, Some(rel)) => format!("Online · {rel}"),
                    (None, None) => "Online · Ready to sync".to_owned(),
                }
            } else {
                match sync_rel {
                    Some(rel) => format!("Offline · {rel}"),
                    None => "Offline".to_owned(),
                }
            };

            let actions_el: AnyElement = if compact {
                let is_this_open = active_peer_menu.as_ref() == Some(&peer.id);
                let overlay_active = inputs.menus.peer_sync_visible.as_ref() == Some(&peer.id)
                    && (is_this_open || inputs.menus.peer_sync_time > 0.0);
                let spec = build_peer_sync_spec(
                    store,
                    &peer.id,
                    peer.online,
                    theme,
                    is_this_open,
                    if overlay_active {
                        inputs.menus.peer_sync_time
                    } else {
                        0.0
                    },
                );
                let peer_anchor = inputs.menus.peer_anchor(&peer.id);
                render_anchored_morph_rest(&spec, &peer_anchor, overlay_active)
            } else {
                let suffix = peer.id.short_fingerprint();
                let store_sync = store.clone();
                let pid_sync = peer.id.clone();
                let store_info = store.clone();
                let pid_info = peer.id.clone();
                let store_unpair = store.clone();
                let pid_unpair = peer.id.clone();
                let sync_tip = if peer.online {
                    format!("Sync with {}", peer.name)
                } else {
                    format!("Check if {} is online", peer.name)
                };

                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("expanded-sync-tip-{suffix}")))
                            .orbit_tooltip(sync_tip)
                            .child(pill_btn(
                                SharedString::from(format!("expanded-sync-peer-{suffix}")),
                                "Sync",
                                Some("sync"),
                                34.0,
                                if peer.online {
                                    theme.accent
                                } else {
                                    theme.soft
                                },
                                if peer.online {
                                    theme.on_accent
                                } else {
                                    theme.muted
                                },
                                None,
                                if peer.online {
                                    theme.accent_hover
                                } else {
                                    theme.hover
                                },
                                move |_, _, cx| {
                                    let pid = pid_sync.clone();
                                    store_sync.update(cx, |s, cx| s.sync_with_peer(pid, cx));
                                },
                            )),
                    )
                    .child(icon_btn_tip(
                        SharedString::from(format!("expanded-info-peer-{suffix}")),
                        "info",
                        "Device info",
                        34.0,
                        16.0,
                        theme.ink,
                        Some(theme.surface),
                        theme.soft,
                        move |_, _, cx| {
                            let pid = pid_info.clone();
                            store_info.update(cx, |s, cx| {
                                s.open_dialog(ActiveDialog::PeerInfo(pid), cx);
                            });
                        },
                    ))
                    .child(icon_btn_tip(
                        SharedString::from(format!("expanded-unpair-peer-{suffix}")),
                        "trash",
                        "Unpair device",
                        34.0,
                        16.0,
                        theme.danger,
                        Some(theme.surface),
                        theme.danger_bg,
                        move |_, _, cx| {
                            let pid = pid_unpair.clone();
                            store_unpair.update(cx, |s, cx| s.unpair_peer(&pid, cx));
                        },
                    ))
                    .into_any_element()
            };

            let card_bg = if peer.online {
                theme.select
            } else {
                theme.panel
            };
            let card_border = if peer.online {
                theme.accent.opacity(0.32)
            } else {
                theme.line
            };
            let avatar_bg = if peer.online { theme.leaf } else { theme.soft };
            let avatar_icon_color = if peer.online {
                theme.forest
            } else {
                theme.muted
            };

            paired_col = paired_col.child(
                div()
                    .w_full()
                    .px(px(13.0))
                    .py(px(12.0))
                    .rounded(px(20.0))
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_border)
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
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .relative()
                                    .w(px(38.0))
                                    .h(px(38.0))
                                    .rounded(px(13.0))
                                    .bg(avatar_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .child(orbit_icon(
                                        if peer.device_kind == DeviceKind::Mobile {
                                            "phone"
                                        } else {
                                            "monitor"
                                        },
                                        18.0,
                                        avatar_icon_color,
                                    ))
                                    .child(
                                        div()
                                            .absolute()
                                            .bottom(px(-1.0))
                                            .right(px(-1.0))
                                            .w(px(10.0))
                                            .h(px(10.0))
                                            .rounded_full()
                                            .bg(if peer.online { theme.good } else { theme.frame })
                                            .border_2()
                                            .border_color(card_bg),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(14.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.ink)
                                            .child(peer.name),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(theme.muted)
                                            .child(meta_line),
                                    ),
                            ),
                    )
                    .child(div().flex_none().child(actions_el)),
            );
        }
    }

    content = content.child(settings_section("Paired Devices", paired_col, theme));

    // 3. Quiet ambient Nearby on your network section - only shown when unpaired devices are found.
    if !discovered_peers.is_empty() {
        let mut nearby_group = div()
            .w_full()
            .rounded(px(18.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.line)
            .overflow_hidden()
            .flex()
            .flex_col();
        for (idx, peer) in discovered_peers.into_iter().enumerate() {
            let store_pair = store.clone();
            let target_id = peer.id.as_str().to_owned();
            let target_name = peer.name.clone();
            let target_short = peer.id.short_fingerprint();
            let sub_meta = peer.local_ip.as_ref().map_or_else(
                || target_short.clone(),
                |ip| format!("{ip} · {target_short}"),
            );
            nearby_group = nearby_group.child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(13.0))
                    .py(px(11.0))
                    .when(idx > 0, |el| el.border_t_1().border_color(theme.line))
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
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(orbit_icon(
                                if peer.device_kind == DeviceKind::Mobile {
                                    "phone"
                                } else {
                                    "monitor"
                                },
                                17.0,
                                theme.muted,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.ink)
                                            .child(peer.name),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.0))
                                            .text_color(theme.muted)
                                            .child(sub_meta),
                                    ),
                            ),
                    )
                    .child(pill_btn(
                        ("pair-nearby-btn", idx),
                        "Pair",
                        Some("lock"),
                        32.0,
                        theme.panel,
                        theme.accent,
                        None,
                        theme.select,
                        move |_, _, cx| {
                            store_pair.update(cx, |s, cx| {
                                s.open_pair_with_peer(
                                    target_id.clone(),
                                    target_name.clone(),
                                    target_short.clone(),
                                    cx,
                                );
                            });
                        },
                    )),
            );
        }

        content = content.child(settings_section(
            "Nearby on your network",
            nearby_group,
            theme,
        ));
    }

    div()
        .id("sync-panel-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(if compact { 14.0 } else { 28.0 }))
        .child(content)
        .map(|pane| SmoothScroll::new(pane, theme))
        .into_any_element()
}

/// Renders an authentic 60/120fps Material 3 Expressive wavy indeterminate progress indicator
/// (`LinearWavyProgressIndicator` parity with Android): traveling 24px sine wave with rounded
/// caps sweeping smoothly over a flat tonal track with Material 3 stop-gaps.
#[allow(clippy::too_many_lines)]
fn render_sync_wave_bar(theme: &OrbitTheme) -> AnyElement {
    let accent = theme.accent;
    let track = theme.accent.opacity(0.22);

    div()
        .w_full()
        .h(px(14.0))
        .with_animation(
            "m3e-wavy-sync-bar",
            Animation::new(Duration::from_millis(1800)).repeat(),
            move |el, progress| {
                el.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, (), window, _| {
                            paint_m3e_wavy_progress(bounds, progress, accent, track, window);
                        },
                    )
                    .size_full(),
                )
            },
        )
        .into_any_element()
}

fn m3_ease_standard(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    // Smooth Material 3 emphasized-decelerate/accelerate curve
    x * x * (3.0 - 2.0 * x)
}

fn paint_m3e_wavy_progress(
    bounds: Bounds<Pixels>,
    progress: f32,
    accent: gpui::Hsla,
    track: gpui::Hsla,
    window: &mut Window,
) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w < 12.0 || h < 6.0 {
        return;
    }

    let stroke_w = 3.6_f32;
    let inset = stroke_w * 0.5 + 1.0;
    let left = f32::from(bounds.origin.x) + inset;
    let usable_w = (w - inset * 2.0).max(1.0);
    let mid_y = f32::from(bounds.origin.y) + h * 0.5;
    let gap = 6.0_f32;
    let wavelength = 24.0_f32;
    let amplitude = (h * 0.5 - stroke_w * 0.5 - 1.2).clamp(2.0, 3.6);
    let phase = progress * TAU * 3.0;

    let make_pb = || {
        PathBuilder::stroke(px(stroke_w)).with_style(PathStyle::Stroke(StrokeOptions {
            line_width: stroke_w,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        }))
    };

    // Classic Material 3 two-wave indeterminate sweep (primary wave + trailing secondary wave)
    let first_head = m3_ease_standard(progress / 0.62);
    let first_tail = m3_ease_standard((progress - 0.18) / 0.58);
    let second_head = m3_ease_standard((progress - 0.54) / 0.44);
    let second_tail = m3_ease_standard((progress - 0.70) / 0.30);

    let mut active_ranges: Vec<(f32, f32)> = Vec::with_capacity(2);
    if first_head - first_tail > 0.02 {
        active_ranges.push((left + first_tail * usable_w, left + first_head * usable_w));
    }
    if second_head - second_tail > 0.02 {
        active_ranges.push((left + second_tail * usable_w, left + second_head * usable_w));
    }
    active_ranges.sort_by(|a, b| a.0.total_cmp(&b.0));

    // 1. Paint flat rounded track segments in the inactive regions (respecting Material 3 stop-gap)
    let right = left + usable_w;
    let mut cursor = left;
    for &(seg_start, seg_end) in &active_ranges {
        let track_end = (seg_start - gap).min(right);
        if track_end - cursor > 2.0 {
            let mut pb = make_pb();
            pb.move_to(point(px(cursor), px(mid_y)));
            pb.line_to(point(px(track_end), px(mid_y)));
            if let Ok(path) = pb.build() {
                window.paint_path(path, track);
            }
        }
        cursor = (seg_end + gap).max(cursor);
    }
    if right - cursor > 2.0 {
        let mut pb = make_pb();
        pb.move_to(point(px(cursor), px(mid_y)));
        pb.line_to(point(px(right), px(mid_y)));
        if let Ok(path) = pb.build() {
            window.paint_path(path, track);
        }
    }

    // 2. Paint smooth traveling sine wave(s) for each active indeterminate sweep
    for (seg_start, seg_end) in active_ranges {
        let seg_len = seg_end - seg_start;
        if seg_len < 2.0 {
            continue;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let steps = ((seg_len / 2.2).ceil() as usize).clamp(8, 220);
        let mut pb = make_pb();
        for i in 0..=steps {
            #[allow(clippy::cast_precision_loss)]
            let frac = i as f32 / steps as f32;
            let x = seg_start + frac * seg_len;
            // Subtle end-taper so wave caps ease cleanly into the rounded tips
            let edge_fade = (frac.min(1.0 - frac) * 6.0).clamp(0.0, 1.0);
            let y = mid_y + amplitude * edge_fade * (((x - left) / wavelength) * TAU - phase).sin();
            if i == 0 {
                pb.move_to(point(px(x), px(y)));
            } else {
                pb.line_to(point(px(x), px(y)));
            }
        }
        if let Ok(path) = pb.build() {
            window.paint_path(path, accent);
        }
    }
}

/// Renders the AI Assistant (MCP) control panel using `AeroNote`'s human-first guided paradigm:
/// plain-English steps + one-click Copy setup instead of raw truncated JSON dumps.
#[allow(clippy::too_many_lines)]
pub fn render_mcp_panel(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    compact: bool,
    cx: &App,
) -> AnyElement {
    let state = store.read(cx);
    let enabled = state.settings.mcp_enabled;
    let allow_writes = state.settings.mcp_allow_writes;
    let http_enabled = state.settings.mcp_http_enabled;
    let http_running = state.mcp_http_running;
    let http_port = state.settings.mcp_http_port;
    let http_token = state.settings.mcp_http_token.clone();
    let http_url = state
        .mcp_http_endpoint
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{http_port}/mcp"));
    let vault_unlocked = state.vault_unlocked;
    let mcp_vault = state.mcp_private_allowed;
    let audit = state.mcp_audit.clone();
    let agent_prompt = state.mcp_agent_setup_prompt();
    let cfg_json = state.mcp_client_config_json();

    let store_en = store.clone();
    let store_wr = store.clone();
    let store_http = store.clone();
    let store_vault = store.clone();
    let store_copy_prompt = store.clone();
    let store_copy_cfg = store.clone();
    let store_copy_url = store.clone();
    let store_copy_tok = store.clone();
    let prompt_copy = agent_prompt;
    let cfg_copy = cfg_json;
    let url_copy = http_url;
    let tok_copy = http_token;

    // Guided, plain-English 3-step setup card (zero raw JSON overflow at any window width).
    let steps = [
        ("1", "Click Copy prompt below."),
        (
            "2",
            "Paste it into Claude, Cursor, or any AI assistant chat and send.",
        ),
        (
            "3",
            "Restart your AI app if it asks. Your notes stay private and local on this computer.",
        ),
    ];
    let mut steps_col = div().w_full().flex().flex_col().gap(px(9.0));
    for (num, text) in steps {
        steps_col = steps_col.child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .child(
                    div()
                        .mt(px(1.0))
                        .w(px(21.0))
                        .h(px(21.0))
                        .rounded_full()
                        .bg(theme.select)
                        .text_color(theme.accent)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_none()
                        .child(num),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(theme.ink)
                        .child(text),
                ),
        );
    }

    let setup_actions = div()
        .w_full()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(pill_btn(
            "copy-mcp-prompt",
            "Copy prompt",
            Some("mcp"),
            36.0,
            theme.accent,
            theme.on_accent,
            None,
            theme.accent_hover,
            move |_, _, cx| {
                store_copy_prompt.update(cx, |s, cx| {
                    s.copy_text(prompt_copy.clone(), "AI setup prompt", cx);
                });
            },
        ))
        .child(pill_btn(
            "copy-mcp-cfg",
            "Copy JSON",
            Some("copy"),
            36.0,
            theme.surface,
            theme.ink,
            Some(theme.line),
            theme.hover,
            move |_, _, cx| {
                store_copy_cfg.update(cx, |s, cx| {
                    s.copy_text(cfg_copy.clone(), "MCP JSON", cx);
                });
            },
        ))
        .when(http_enabled || http_running, |el| {
            el.child(pill_btn(
                "copy-mcp-url",
                "Copy address",
                Some("terminal"),
                36.0,
                theme.surface,
                theme.ink,
                Some(theme.line),
                theme.hover,
                move |_, _, cx| {
                    store_copy_url.update(cx, |s, cx| {
                        s.copy_text(url_copy.clone(), "local address", cx);
                    });
                },
            ))
            .child(pill_btn(
                "copy-mcp-token",
                "Copy token",
                Some("lock"),
                36.0,
                theme.select,
                theme.accent,
                None,
                theme.soft,
                move |_, _, cx| {
                    store_copy_tok.update(cx, |s, cx| {
                        s.copy_text(format!("Bearer {tok_copy}"), "access token", cx);
                    });
                },
            ))
        });

    let setup_card = settings_segment(theme)
        .p(px(15.0))
        .gap(px(14.0))
        .child(steps_col)
        .child(setup_actions);

    let controls = expressive_group(
        vec![
            setting_row(
                Some("server"),
                "Allow AI assistants",
                "Let compatible AI apps work with your notes on this computer.",
                orbit_switch("mcp-enable-sw", enabled, theme, move |_, _, cx| {
                    store_en.update(cx, AppStore::toggle_mcp_enabled);
                }),
                theme,
            ),
            setting_row(
                Some("pencil"),
                "Allow editing notes",
                "Turn off if you only want AI apps to read your notes.",
                orbit_switch("mcp-writes-sw", allow_writes, theme, move |_, _, cx| {
                    store_wr.update(cx, AppStore::toggle_mcp_allow_writes);
                }),
                theme,
            ),
            setting_row(
                Some("lock"),
                "Include private notes",
                if !vault_unlocked {
                    "Unlock private notes with your PIN first to allow access for this session."
                } else if mcp_vault {
                    "Allowed until you lock private notes or quit AeroNote."
                } else {
                    "Off by default even while private notes are unlocked."
                },
                orbit_switch("mcp-vault-sw", mcp_vault, theme, move |_, _, cx| {
                    store_vault.update(cx, AppStore::toggle_mcp_private_vault);
                }),
                theme,
            ),
            setting_row(
                Some("terminal"),
                "Local web connection",
                if http_enabled && enabled {
                    "Running on this computer only. Use Copy address and Copy token above."
                } else {
                    "Only needed if an AI app asks for a local address and access token."
                },
                orbit_switch(
                    "mcp-http-sw",
                    http_enabled && enabled,
                    theme,
                    move |_, _, cx| {
                        store_http.update(cx, AppStore::toggle_mcp_http);
                    },
                ),
                theme,
            ),
        ],
        theme,
    );

    // Recent AI activity log
    let mut audit_group = settings_segment(theme);
    if audit.is_empty() {
        audit_group = audit_group.child(
            div()
                .p(px(16.0))
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(theme.muted)
                .child("No activity yet. Once you connect an AI app, actions it takes on your notes will appear here."),
        );
    } else {
        for (idx, entry) in audit.into_iter().take(15).enumerate() {
            audit_group = audit_group.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .when(idx > 0, |el| el.border_t_2().border_color(theme.surface))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().flex_none().bg(
                                if entry.success {
                                    theme.good
                                } else {
                                    theme.danger
                                },
                            ))
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.ink)
                                    .flex_none()
                                    .child(entry.tool),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(theme.muted)
                                    .child(entry.outcome),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(theme.muted)
                            .child(format_relative_time(entry.timestamp)),
                    ),
            );
        }
    }

    let content = div()
        .max_w(px(660.0))
        .w_full()
        .mx_auto()
        .flex()
        .flex_col()
        .gap(px(if compact { 14.0 } else { 20.0 }))
        .child(settings_section("Connect an AI app", setup_card, theme))
        .child(settings_section("Permissions", controls, theme))
        .child(settings_section("Recent Activity", audit_group, theme));

    div()
        .id("mcp-panel-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(if compact { 14.0 } else { 28.0 }))
        .child(content)
        .map(|pane| SmoothScroll::new(pane, theme))
        .into_any_element()
}

/// Renders the unified Settings panel (Appearance, Storage, Window & Tray, Private Notes,
/// Wi-Fi Sync), matching Android's section order and wording without duplicating core nav actions.
#[allow(clippy::too_many_lines)]
pub fn render_settings_panel(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    compact: bool,
    inputs: &ModalInputs,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let state = store.read(cx);
    let is_dark = state.is_dark();
    let vault_path = state.engine.vault_path().display().to_string();
    let hide_on_blur = state.settings.hide_on_blur;
    let start_on_startup = state.settings.start_on_startup;
    let auto_lock = state.settings.auto_lock_minutes;
    let auto_sync = state.settings.auto_sync_wifi;
    let vault_init = state.vault_initialized;

    let store_dark = store.clone();
    let store_open_dir = store.clone();
    let store_rebuild = store.clone();
    let store_blur = store.clone();
    let store_startup = store.clone();
    let store_pin = store.clone();
    let store_sync = store.clone();
    let store_rename = store.clone();
    let name_input_entity = inputs.device_name_input.clone();

    let dark_switch = if state.settings.matugen {
        orbit_switch_disabled(
            "set-dark-sw",
            is_dark,
            "Managed by Dux Matugen - turn it off to switch manually",
            theme,
        )
    } else {
        orbit_switch("set-dark-sw", is_dark, theme, move |_, _, cx| {
            store_dark.update(cx, AppStore::toggle_dark_mode);
        })
    };

    let st_preview_compact = store.clone();
    let st_preview_full = store.clone();
    let preview_compact = state.settings.preview_on_open_compact();
    let preview_full = state.settings.preview_on_open_full();
    let preview_controls = multi_select_chips(
        vec![
            ConnectedSegment {
                id: "open-preview-compact",
                label: "Compact",
                selected: preview_compact,
                on_click: Rc::new(move |cx| {
                    st_preview_compact.update(cx, |s, cx| {
                        s.set_preference(
                            |prefs| {
                                let next = !prefs.preview_on_open_compact();
                                prefs.preview_on_open_compact = Some(next);
                            },
                            cx,
                        );
                    });
                }),
            },
            ConnectedSegment {
                id: "open-preview-full",
                label: "Expanded",
                selected: preview_full,
                on_click: Rc::new(move |cx| {
                    st_preview_full.update(cx, |s, cx| {
                        s.set_preference(
                            |prefs| {
                                let next = !prefs.preview_on_open_full();
                                prefs.preview_on_open_full = Some(next);
                            },
                            cx,
                        );
                    });
                }),
            },
        ],
        compact,
        theme,
    );

    let st_smooth_typing = store.clone();
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut appearance_rows = vec![
        setting_row(
            Some(if is_dark { "moon" } else { "sun" }),
            "Dark mode",
            if state.settings.matugen {
                "Following Dux Matugen desktop theme."
            } else {
                "Use a dark color scheme."
            },
            dark_switch,
            theme,
        ),
        setting_row_responsive(
            Some("eye"),
            "Open in preview",
            "New notes always open in edit mode.",
            preview_controls,
            compact,
            theme,
        ),
        setting_row(
            Some("pencil"),
            "Smooth typing",
            "Animate the editor cursor smoothly as you move and type.",
            orbit_switch(
                "set-smooth-typing",
                state.settings.smooth_typing,
                theme,
                move |_, _, cx| {
                    st_smooth_typing.update(cx, |s, cx| {
                        s.set_preference(|prefs| prefs.smooth_typing = !prefs.smooth_typing, cx);
                    });
                },
            ),
            theme,
        ),
    ];
    #[cfg(target_os = "linux")]
    {
        let st = store.clone();
        appearance_rows.push(setting_row(
            Some("palette"),
            "Dux Matugen",
            "Follow your desktop colors.",
            orbit_switch("set-dux", state.settings.matugen, theme, move |_, _, cx| {
                st.update(cx, AppStore::toggle_matugen);
            }),
            theme,
        ));
    }
    let appearance = expressive_group(appearance_rows, theme);

    let st_trash = store.clone();
    let st_retention = store.clone();
    let st_attachments = store.clone();
    let days = state.settings.trash_days;
    let attachment_days = state.settings.attachment_cleanup_days;
    let format_days = |n: u32| -> String {
        match n {
            0 => "Never".to_owned(),
            1 => "1 day".to_owned(),
            d => format!("{d} days"),
        }
    };
    let storage = expressive_group(
        vec![
            setting_row_responsive(
                Some("folder"),
                "Notes folder",
                &vault_path,
                tonal_action_btn("set-open-vault", "Open", theme, move |_, _, cx| {
                    store_open_dir.update(cx, AppStore::open_vault_folder);
                }),
                compact,
                theme,
            ),
            setting_row(
                Some("restore"),
                "Search index",
                "Refresh if search results seem out of date.",
                tonal_action_btn("set-rebuild-fts", "Refresh", theme, move |_, _, cx| {
                    store_rebuild.update(cx, AppStore::rebuild_fts_index);
                }),
                theme,
            ),
            setting_row(
                Some("trash"),
                "Trash",
                "Recover deleted notes.",
                tonal_action_btn("open-trash", "Open", theme, move |_, _, cx| {
                    st_trash.update(cx, |s, cx| s.open_dialog(ActiveDialog::Trash, cx));
                }),
                theme,
            ),
            setting_row(
                Some("clock"),
                "Empty trash after",
                "Removes older trashed notes immediately.",
                inputs.menus.retention.wrap(dropdown_picker_btn(
                    "retention",
                    state.dialog
                        == Some(ActiveDialog::SettingsPicker(SettingsPickerKind::Retention)),
                    &format_days(days),
                    theme,
                    move |_, _, cx| {
                        st_retention.update(cx, |s, cx| {
                            s.open_dialog(
                                ActiveDialog::SettingsPicker(SettingsPickerKind::Retention),
                                cx,
                            );
                        });
                    },
                )),
                theme,
            ),
            setting_row(
                Some("image"),
                "Clean unused attachments after",
                "Removes images no longer used by any note or trash.",
                inputs.menus.attachments.wrap(dropdown_picker_btn(
                    "attachments-retention",
                    state.dialog
                        == Some(ActiveDialog::SettingsPicker(
                            SettingsPickerKind::Attachments,
                        )),
                    &format_days(attachment_days),
                    theme,
                    move |_, _, cx| {
                        st_attachments.update(cx, |s, cx| {
                            s.open_dialog(
                                ActiveDialog::SettingsPicker(SettingsPickerKind::Attachments),
                                cx,
                            );
                        });
                    },
                )),
                theme,
            ),
        ],
        theme,
    );

    let window_mode = state.settings.window_mode;
    let st_win_compact = store.clone();
    let st_win_full = store.clone();
    let st_win_last = store.clone();
    let window_mode_group = connected_button_group(
        vec![
            ConnectedSegment {
                id: "launch-compact",
                label: "Compact",
                selected: window_mode == aeronote_app::WindowPreference::Compact,
                on_click: Rc::new(move |cx| {
                    st_win_compact.update(cx, |s, cx| {
                        s.set_preference(
                            |prefs| prefs.window_mode = aeronote_app::WindowPreference::Compact,
                            cx,
                        );
                    });
                }),
            },
            ConnectedSegment {
                id: "launch-full",
                label: "Expanded",
                selected: window_mode == aeronote_app::WindowPreference::Full,
                on_click: Rc::new(move |cx| {
                    st_win_full.update(cx, |s, cx| {
                        s.set_preference(
                            |prefs| prefs.window_mode = aeronote_app::WindowPreference::Full,
                            cx,
                        );
                    });
                }),
            },
            ConnectedSegment {
                id: "launch-last",
                label: "Last used",
                selected: window_mode == aeronote_app::WindowPreference::Last,
                on_click: Rc::new(move |cx| {
                    st_win_last.update(cx, |s, cx| {
                        s.set_preference(
                            |prefs| prefs.window_mode = aeronote_app::WindowPreference::Last,
                            cx,
                        );
                    });
                }),
            },
        ],
        compact,
        theme,
    );

    let window_tray = expressive_group(
        vec![
            setting_row_responsive(
                Some("monitor"),
                "Default window",
                "Choose how AeroNote opens from the launcher or system tray.",
                window_mode_group,
                compact,
                theme,
            ),
            setting_row(
                Some("arrow"),
                "Launch at login",
                "Start AeroNote in the system tray when you log in.",
                orbit_switch(
                    "set-startup-sw",
                    start_on_startup,
                    theme,
                    move |_, _, cx| {
                        store_startup.update(cx, AppStore::toggle_start_on_startup);
                    },
                ),
                theme,
            ),
            setting_row(
                Some("eye"),
                "Hide when clicking outside",
                "Automatically close the compact window when it loses focus.",
                orbit_switch("set-blur-sw", hide_on_blur, theme, move |_, _, cx| {
                    store_blur.update(cx, AppStore::toggle_hide_on_blur);
                }),
                theme,
            ),
        ],
        theme,
    );

    let store_lock_picker = store.clone();
    let vault_sec = expressive_group(
        vec![
            setting_row(
                Some("lock"),
                if vault_init {
                    "Change PIN"
                } else {
                    "Set a PIN"
                },
                if vault_init {
                    "Update your 4-digit PIN."
                } else {
                    "Protect private notes with a 4-digit PIN."
                },
                tonal_action_btn(
                    "set-change-pin",
                    if vault_init { "Change" } else { "Set PIN" },
                    theme,
                    move |_, _, cx| {
                        store_pin.update(cx, |s, cx| {
                            if s.vault_initialized {
                                s.open_change_pin(cx);
                            } else {
                                s.open_vault_gate(false, cx);
                            }
                        });
                    },
                ),
                theme,
            ),
            setting_row(
                Some("clock"),
                "Auto-lock",
                "Lock private notes automatically after inactivity.",
                inputs.menus.lock.wrap(dropdown_picker_btn(
                    "set-autolock-btn",
                    state.dialog
                        == Some(ActiveDialog::SettingsPicker(SettingsPickerKind::AutoLock)),
                    &format!("{auto_lock} min"),
                    theme,
                    move |_, _, cx| {
                        store_lock_picker.update(cx, |s, cx| {
                            s.open_dialog(
                                ActiveDialog::SettingsPicker(SettingsPickerKind::AutoLock),
                                cx,
                            );
                        });
                    },
                )),
                theme,
            ),
        ],
        theme,
    );

    let current_name_draft = inputs.device_name_input.read(cx).value();
    let device_name_dirty = current_name_draft.trim() != state.device_name.trim()
        && !current_name_draft.trim().is_empty();
    let (soft, muted, accent, accent_hover, on_accent) = (
        theme.soft,
        theme.muted,
        theme.accent,
        theme.accent_hover,
        theme.on_accent,
    );
    let save_hover = if device_name_dirty {
        accent_hover
    } else {
        theme.select
    };
    let devname_save_btn = div()
        .id("set-save-devname")
        .h(px(36.0))
        .px(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .text_size(px(12.5))
        .font_weight(if device_name_dirty {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .cursor_pointer()
        .hover(move |s| s.bg(save_hover))
        .active(|s| s.rounded(px(10.0)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let val = name_input_entity.read(cx).value().to_string();
            store_rename.update(cx, |s, cx| s.update_device_name(&val, cx));
        })
        .child("Save")
        .with_spring(
            "set-save-devname",
            SpringAnimation::new(SpringConfig::new(720.0, 46.0, 1.0)).to(device_name_dirty),
            move |el, phase| {
                let p = phase.0.clamp(0.0, 1.0);
                el.rounded(px(18.0 - 4.0 * p))
                    .bg(mix_hsla(soft, accent, p))
                    .text_color(mix_hsla(muted, on_accent, p))
            },
        );

    let lan_sec = expressive_group(
        vec![
            setting_row_responsive(
                Some("monitor"),
                "Device name",
                "Shown to nearby devices when pairing.",
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .when(compact, Styled::w_full)
                    .child(
                        div()
                            .when(compact, |el| el.flex_1().min_w_0())
                            .when(!compact, |el| el.w(px(176.0)))
                            .child(orbit_text_field(
                                &inputs.device_name_input,
                                None,
                                36.0,
                                theme,
                                store,
                                window,
                                cx,
                            )),
                    )
                    .child(devname_save_btn)
                    .into_any_element(),
                compact,
                theme,
            ),
            setting_row(
                Some("sync"),
                "Auto-sync on local network",
                "Sync automatically with paired devices on the same network.",
                orbit_switch("set-autosync-sw", auto_sync, theme, move |_, _, cx| {
                    store_sync.update(cx, AppStore::toggle_auto_sync);
                }),
                theme,
            ),
        ],
        theme,
    );

    let (description, action) = state.update.presentation();
    let control = action.map_or_else(
        || div().into_any_element(),
        |label| {
            let install = matches!(state.update, crate::update::Status::Available(_));
            let managed = matches!(state.update, crate::update::Status::Managed(_));
            let store = store.clone();
            tonal_action_btn("set-update", label, theme, move |_, _, cx| {
                if managed {
                    cx.open_url(crate::update::RELEASES);
                } else if install {
                    store.update(cx, AppStore::install_update);
                } else {
                    store.update(cx, AppStore::check_for_updates);
                }
            })
        },
    );
    let store_updates = store.clone();
    let updates = expressive_group(
        vec![
            setting_row(
                Some("download"),
                concat!("AeroNote v", env!("CARGO_PKG_VERSION")),
                &description,
                control,
                theme,
            ),
            setting_row(
                Some("clock"),
                "Automatic checks",
                "Check at startup and once a day. Always asks before downloading.",
                orbit_switch(
                    "set-auto-update",
                    state.settings.check_for_updates,
                    theme,
                    move |_, _, cx| {
                        store_updates.update(cx, |s, cx| {
                            s.set_preference(
                                |prefs| prefs.check_for_updates = !prefs.check_for_updates,
                                cx,
                            );
                        });
                    },
                ),
                theme,
            ),
        ],
        theme,
    );

    let content = div()
        .max_w(px(660.0))
        .w_full()
        .mx_auto()
        .flex()
        .flex_col()
        .gap(px(if compact { 14.0 } else { 20.0 }))
        .child(settings_section("Appearance", appearance, theme))
        .child(settings_section("Storage", storage, theme))
        .child(settings_section("Window & Tray", window_tray, theme))
        .child(settings_section("Private Notes", vault_sec, theme))
        .child(settings_section("Sync", lan_sec, theme))
        .child(settings_section("Updates", updates, theme));

    div()
        .id("settings-panel-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(if compact { 14.0 } else { 28.0 }))
        .child(content)
        .map(|pane| SmoothScroll::new(pane, theme))
        .into_any_element()
}

/// Each button reports its actual position, including the scroll offset of its panel.
#[derive(Clone, Default)]
pub struct MenuAnchor(Rc<Cell<Bounds<Pixels>>>);

impl MenuAnchor {
    pub fn wrap(&self, button: impl IntoElement) -> AnyElement {
        let target = self.0.clone();
        div()
            .flex_none()
            .child(button)
            .on_children_prepainted(move |children, _, _| {
                if let Some(bounds) = children.first() {
                    target.set(*bounds);
                }
            })
            .into_any_element()
    }

    #[must_use]
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.get()
    }
}

#[derive(Default)]
pub(super) struct Dropdowns {
    pub(super) filter: MenuAnchor,
    pub(super) more: MenuAnchor,
    pub(super) tag: MenuAnchor,
    pub(super) new_note: MenuAnchor,
    lock: MenuAnchor,
    retention: MenuAnchor,
    attachments: MenuAnchor,
    peer_sync: HashMap<PeerId, MenuAnchor>,
    peer_sync_visible: Option<PeerId>,
    peer_sync_open: bool,
    peer_sync_motion: Transition,
    peer_sync_time: f32,
    visible: Option<ActiveDialog>,
    motion: Transition,
}

impl ModalInputs {
    /// Advances the per-peer `MorphingSplitButton` animation once per frame BEFORE rendering
    /// the sync list and dialog overlay, so both always read identical synchronized state.
    pub fn advance_peer_sync(&mut self, active: Option<&ActiveDialog>, window: &Window, cx: &App) {
        self.menus.update_peer_sync(active, window, cx);
    }
}

impl Dropdowns {
    pub(super) fn peer_anchor(&mut self, peer_id: &PeerId) -> MenuAnchor {
        self.peer_sync.entry(peer_id.clone()).or_default().clone()
    }

    fn update_peer_sync(&mut self, active: Option<&ActiveDialog>, window: &Window, cx: &App) {
        let active_peer = match active {
            Some(ActiveDialog::PeerSyncMenu(pid)) => Some(pid.clone()),
            _ => None,
        };
        if let Some(ref pid) = active_peer
            && self.peer_sync_visible.as_ref() != Some(pid)
        {
            self.peer_sync_visible = Some(pid.clone());
            self.peer_sync_motion = Transition::default();
        }
        if self.peer_sync_visible.is_none() {
            self.peer_sync_open = false;
            self.peer_sync_time = 0.0;
            return;
        }
        let open = active_peer.is_some();
        let time = self.peer_sync_motion.advance(open, 280, window, cx);
        self.peer_sync_open = open;
        self.peer_sync_time = time;
        if !open && time <= 0.0 {
            self.peer_sync_visible = None;
            self.peer_sync_open = false;
            self.peer_sync_time = 0.0;
        }
    }

    fn update(
        &mut self,
        active: Option<&ActiveDialog>,
        window: &Window,
        cx: &App,
    ) -> Option<(ActiveDialog, f32)> {
        if let Some(dialog) = active {
            if !matches!(
                dialog,
                ActiveDialog::TagFilterMenu
                    | ActiveDialog::NoteMoreMenu(_)
                    | ActiveDialog::CardContextMenu { .. }
                    | ActiveDialog::TextContextMenu { .. }
                    | ActiveDialog::PreviewContextMenu { .. }
                    | ActiveDialog::ImageContextMenu { .. }
                    | ActiveDialog::AddTag
                    | ActiveDialog::SettingsPicker(_)
            ) {
                self.visible = None;
                return Some((dialog.clone(), 1.0));
            }
            if self.visible.as_ref() != Some(dialog) {
                self.visible = Some(dialog.clone());
                self.motion = Transition::default();
            }
        }
        let dialog = self.visible.as_ref()?;
        let open = active.is_some();
        let time = self
            .motion
            .advance(open, if open { 200 } else { 130 }, window, cx);
        if !open && time <= 0.0 {
            self.visible = None;
            return None;
        }
        Some((dialog.clone(), gpui::ease_in_out(time)))
    }
}

/// Renders any active Orbit dropdown menu (anchored, no dark scrim), morphing Peer Sync menu,
/// or modal dialog on top of the current window.
#[allow(clippy::too_many_lines)]
pub fn render_active_dialog(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    inputs: &mut ModalInputs,
    compact: bool,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let active = store.read(cx).dialog.clone();

    // MorphingSplitButton overlay for per-peer `[ Sync | ▾ ]` menu (already advanced at top of render)
    if let Some(pid) = inputs.menus.peer_sync_visible.clone() {
        let open = inputs.menus.peer_sync_open;
        let time = inputs.menus.peer_sync_time;
        if open || time > 0.0 {
            let anchor = inputs.menus.peer_anchor(&pid);
            let peer_online = store.read(cx).peers.iter().any(|p| p.id == pid && p.online);
            let spec = build_peer_sync_spec(store, &pid, peer_online, theme, open, time);
            return render_anchored_morph_overlay(
                &spec,
                &anchor,
                true,
                if compact { 22.0 } else { 18.0 },
                theme,
            );
        }
    }

    let (dialog, progress) = inputs.menus.update(active.as_ref(), window, cx)?;
    let store_close = store.clone();
    let popup = |menu, anchor, right| {
        Some(dropdown_backdrop(
            store.clone(),
            menu,
            anchor,
            right,
            progress,
            active.is_some(),
        ))
    };
    match dialog {
        ActiveDialog::TagFilterMenu => {
            let (tags, active_tag, tab, in_vault) = {
                let s = store.read(cx);
                (s.tags.clone(), s.tag_filter.clone(), s.tab, s.in_vault)
            };
            let store_all = store.clone();

            let mut menu = dropdown_card(theme)
                .w(px(236.0))
                .child(
                    div()
                        .px(px(10.0))
                        .pt(px(4.0))
                        .pb(px(6.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted)
                        .child("Filter by tag"),
                )
                .child(dropdown_item(
                    "tag-filter-all",
                    super::all_notes_filter_label(tab, in_vault),
                    "grid",
                    if active_tag.is_none() {
                        theme.accent
                    } else {
                        theme.ink
                    },
                    active_tag.is_none(),
                    theme,
                    move |_, _, cx| {
                        store_all.update(cx, |s, cx| s.set_tag_filter(None, cx));
                    },
                ));

            if tags.is_empty() {
                menu = menu.child(
                    div()
                        .px(px(10.0))
                        .py(px(10.0))
                        .text_size(px(12.5))
                        .text_color(theme.muted)
                        .child("No tags yet"),
                );
            } else {
                let mut scroll_list = div()
                    .id("tag-filter-scroll")
                    .max_h(px(228.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.0));
                for (idx, (tag, count)) in tags.into_iter().enumerate() {
                    let store_t = store.clone();
                    let is_on = active_tag.as_deref() == Some(tag.as_str());
                    let tag_clone = tag.clone();
                    let dot_color = theme.tag_fg(&tag);
                    let hover_bg = if is_on { theme.select } else { theme.soft };
                    scroll_list = scroll_list.child(
                        div()
                            .id(("tag-filter-item", idx))
                            .w_full()
                            .h(px(36.0))
                            .flex_none()
                            .px(px(10.0))
                            .rounded(px(12.0))
                            .when(is_on, |el| el.bg(theme.select))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(9.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(move |_, _, cx| {
                                store_t.update(cx, |s, cx| {
                                    s.set_tag_filter(Some(tag_clone.clone()), cx);
                                });
                            })
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .rounded_full()
                                    .bg(dot_color)
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(if is_on {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if is_on { theme.accent } else { theme.ink })
                                    .child(format!("#{tag}")),
                            )
                            .child(
                                div()
                                    .px(px(7.0))
                                    .h(px(20.0))
                                    .rounded_full()
                                    .bg(if is_on { theme.surface } else { theme.soft })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.0))
                                    .text_color(if is_on { theme.accent } else { theme.muted })
                                    .child(count.to_string()),
                            ),
                    );
                }
                menu = menu
                    .child(div().w_full().h(px(1.0)).my(px(4.0)).bg(theme.line))
                    .child(SmoothScroll::bounded(scroll_list, theme));
            }

            return popup(menu, &inputs.menus.filter, !compact);
        }
        ActiveDialog::NoteMoreMenu(note_id) => {
            let store_resolve = store.clone();
            let store_pin = store.clone();
            let store_done = store.clone();
            let store_copy = store.clone();
            let store_export = store.clone();
            let store_del = store.clone();
            let (is_pinned, is_done, is_private, has_conflict) = {
                let s = store.read(cx);
                let (p, d, priv_note) = s.active_note.as_ref().map_or((false, false, false), |n| {
                    (n.frontmatter.pinned, n.frontmatter.done, n.is_private())
                });
                (p, d, priv_note, s.note_has_conflict(note_id))
            };

            let menu = dropdown_card(theme)
                .w(px(218.0))
                .when(has_conflict, |el| {
                    el.child(dropdown_item(
                        "more-resolve-conflict",
                        "Resolve conflict",
                        "warning",
                        theme.warn,
                        false,
                        theme,
                        move |_, _, cx| {
                            store_resolve.update(cx, |s, cx| {
                                s.enter_resolve_conflict(note_id, compact, cx);
                            });
                        },
                    ))
                    .child(div().w_full().h(px(1.0)).my(px(3.0)).bg(theme.line))
                })
                .when(!is_done, |el| {
                    el.child(dropdown_item(
                        "more-toggle-pin",
                        if is_pinned { "Unpin note" } else { "Pin note" },
                        "pin",
                        theme.ink,
                        false,
                        theme,
                        move |_, _, cx| {
                            store_pin.update(cx, |s, cx| {
                                s.toggle_pin(note_id, cx);
                            });
                        },
                    ))
                })
                .child(dropdown_item(
                    "more-toggle-done",
                    if is_done { "Unarchive" } else { "Archive" },
                    if is_done { "restore" } else { "archive" },
                    theme.ink,
                    false,
                    theme,
                    move |_, _, cx| {
                        store_done.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.toggle_done(note_id, cx);
                        });
                    },
                ))
                .child(div().w_full().h(px(1.0)).my(px(3.0)).bg(theme.line))
                .child(dropdown_item(
                    "more-copy-md",
                    "Copy note",
                    "copy",
                    theme.ink,
                    false,
                    theme,
                    move |_, _, cx| {
                        store_copy.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.copy_active_note(cx);
                        });
                    },
                ))
                .when(!is_private, |el| {
                    el.child(dropdown_item(
                        "more-export-md",
                        "Export note",
                        "download",
                        theme.ink,
                        false,
                        theme,
                        move |_, _, cx| {
                            store_export.update(cx, |s, cx| {
                                s.close_dialog(cx);
                                s.export_active_note(cx);
                            });
                        },
                    ))
                })
                .child(div().w_full().h(px(1.0)).my(px(4.0)).bg(theme.line))
                .child(dropdown_item(
                    "more-delete-note",
                    "Delete note",
                    "trash",
                    theme.danger,
                    false,
                    theme,
                    move |_, _, cx| {
                        store_del.update(cx, |s, cx| {
                            s.open_dialog(ActiveDialog::ConfirmDelete(note_id), cx);
                        });
                    },
                ));

            return popup(menu, &inputs.menus.more, compact);
        }
        ActiveDialog::CardContextMenu { note_id, pos } => {
            let store_resolve = store.clone();
            let store_pin = store.clone();
            let store_done = store.clone();
            let store_copy = store.clone();
            let store_export = store.clone();
            let store_del = store.clone();
            let (is_pinned, is_done, is_private, has_conflict) = {
                let state = store.read(cx);
                let (p, d, priv_note) = state
                    .notes
                    .iter()
                    .find(|n| n.id == note_id)
                    .map(|n| (n.pinned, n.done, n.kind.is_private()))
                    .or_else(|| {
                        state
                            .engine
                            .get_note(note_id)
                            .ok()
                            .map(|n| (n.frontmatter.pinned, n.frontmatter.done, n.is_private()))
                    })
                    .unwrap_or((false, false, false));
                (p, d, priv_note, state.note_has_conflict(note_id))
            };

            let mut groups: Vec<Vec<AnyElement>> = Vec::new();
            if has_conflict {
                groups.push(vec![expressive_menu_item(
                    "card-ctx-resolve-conflict",
                    "Resolve conflict",
                    "warning",
                    None,
                    theme.warn,
                    theme.warn_bg,
                    true,
                    theme,
                    move |_, _, cx| {
                        store_resolve.update(cx, |s, cx| {
                            s.enter_resolve_conflict(note_id, compact, cx);
                        });
                    },
                )]);
            }
            let mut primary_group = Vec::new();
            if !is_done {
                primary_group.push(expressive_menu_item(
                    "card-ctx-toggle-pin",
                    if is_pinned { "Unpin note" } else { "Pin note" },
                    "pin",
                    None,
                    if is_pinned {
                        theme.pin_accent
                    } else {
                        theme.ink
                    },
                    if is_pinned {
                        theme.pin_bg
                    } else {
                        theme.select
                    },
                    true,
                    theme,
                    move |_, _, cx| {
                        store_pin.update(cx, |s, cx| {
                            s.toggle_pin(note_id, cx);
                        });
                    },
                ));
            }
            primary_group.push(expressive_menu_item(
                "card-ctx-toggle-done",
                if is_done { "Unarchive" } else { "Archive" },
                if is_done { "restore" } else { "archive" },
                None,
                theme.ink,
                theme.select,
                true,
                theme,
                move |_, _, cx| {
                    store_done.update(cx, |s, cx| {
                        s.close_dialog(cx);
                        s.toggle_done(note_id, cx);
                    });
                },
            ));
            groups.push(primary_group);
            let mut transfer_group = vec![expressive_menu_item(
                "card-ctx-copy",
                "Copy note",
                "copy",
                None,
                theme.ink,
                theme.select,
                true,
                theme,
                move |_, _, cx| {
                    store_copy.update(cx, |s, cx| {
                        s.close_dialog(cx);
                        s.copy_note_by_id(note_id, cx);
                    });
                },
            )];
            if !is_private {
                transfer_group.push(expressive_menu_item(
                    "card-ctx-export",
                    "Export note",
                    "download",
                    None,
                    theme.ink,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        store_export.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.export_note_by_id(note_id, cx);
                        });
                    },
                ));
            }
            groups.push(transfer_group);
            groups.push(vec![expressive_menu_item(
                "card-ctx-delete",
                "Delete note",
                "trash",
                None,
                theme.danger,
                theme.danger_bg,
                true,
                theme,
                move |_, _, cx| {
                    store_del.update(cx, |s, cx| {
                        s.open_dialog(ActiveDialog::ConfirmDelete(note_id), cx);
                    });
                },
            )]);

            let menu = expressive_menu_stack(groups, 224.0, theme);
            return Some(cursor_context_menu_backdrop(
                store.clone(),
                menu,
                pos,
                progress,
                active.is_some(),
                false,
            ));
        }
        ActiveDialog::TextContextMenu {
            pos,
            has_selection,
            has_text,
            is_editor,
        } => {
            let store_cut = store.clone();
            let store_copy = store.clone();
            let store_paste = store.clone();
            let store_all = store.clone();
            let store_preview = store.clone();

            let mut groups = vec![
                vec![
                    expressive_menu_item(
                        "txt-ctx-cut",
                        "Cut",
                        "scissors",
                        Some("Ctrl+X"),
                        theme.ink,
                        theme.select,
                        has_selection,
                        theme,
                        move |_, window, cx| {
                            let focus = store_cut.read(cx).text_menu_focus.clone();
                            store_cut.update(cx, AppStore::close_dialog);
                            if let Some(handle) = focus {
                                if !handle.is_focused(window) {
                                    handle.focus(window, cx);
                                }
                                handle.dispatch_action(&gpui_component::input::Cut, window, cx);
                            }
                        },
                    ),
                    expressive_menu_item(
                        "txt-ctx-copy",
                        "Copy",
                        "copy",
                        Some("Ctrl+C"),
                        theme.ink,
                        theme.select,
                        has_selection,
                        theme,
                        move |_, window, cx| {
                            let focus = store_copy.read(cx).text_menu_focus.clone();
                            store_copy.update(cx, AppStore::close_dialog);
                            if let Some(handle) = focus {
                                if !handle.is_focused(window) {
                                    handle.focus(window, cx);
                                }
                                handle.dispatch_action(&gpui_component::input::Copy, window, cx);
                            }
                        },
                    ),
                    expressive_menu_item(
                        "txt-ctx-paste",
                        "Paste",
                        "clipboard",
                        Some("Ctrl+V"),
                        theme.ink,
                        theme.select,
                        true,
                        theme,
                        move |_, window, cx| {
                            let focus = store_paste.read(cx).text_menu_focus.clone();
                            store_paste.update(cx, AppStore::close_dialog);
                            if let Some(handle) = focus {
                                if !handle.is_focused(window) {
                                    handle.focus(window, cx);
                                }
                                handle.dispatch_action(&gpui_component::input::Paste, window, cx);
                            }
                        },
                    ),
                ],
                vec![expressive_menu_item(
                    "txt-ctx-select-all",
                    "Select all",
                    "select",
                    Some("Ctrl+A"),
                    theme.ink,
                    theme.select,
                    has_text,
                    theme,
                    move |_, window, cx| {
                        let focus = store_all.read(cx).text_menu_focus.clone();
                        store_all.update(cx, AppStore::close_dialog);
                        if let Some(handle) = focus {
                            if !handle.is_focused(window) {
                                handle.focus(window, cx);
                            }
                            handle.dispatch_action(&gpui_component::input::SelectAll, window, cx);
                        }
                    },
                )],
            ];
            if is_editor {
                groups.push(vec![expressive_menu_item(
                    "txt-ctx-preview",
                    "Preview note",
                    "eye",
                    None,
                    theme.accent,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        store_preview.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.set_editor_mode(EditorViewMode::Preview, cx);
                        });
                    },
                )]);
            }

            let menu = expressive_menu_stack(groups, 224.0, theme);
            return Some(cursor_context_menu_backdrop(
                store.clone(),
                menu,
                pos,
                progress,
                active.is_some(),
                false,
            ));
        }
        ActiveDialog::PreviewContextMenu {
            pos,
            selected_text,
            code_block,
        } => {
            let store_copy = store.clone();
            let store_code = store.clone();
            let store_sel_all = store.clone();
            let store_edit = store.clone();
            let has_selection = !selected_text.is_empty();
            let primary_copy = if has_selection {
                expressive_menu_item(
                    "prev-ctx-copy",
                    "Copy",
                    "copy",
                    Some("Ctrl+C"),
                    theme.ink,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        let text = selected_text.clone();
                        store_copy.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.copy_text(text, "selection", cx);
                        });
                    },
                )
            } else {
                expressive_menu_item(
                    "prev-ctx-copy-note",
                    "Copy note",
                    "copy",
                    None,
                    theme.ink,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        store_copy.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.copy_active_note(cx);
                        });
                    },
                )
            };

            let mut copy_group = vec![primary_copy];
            if let Some(code) = code_block {
                copy_group.push(expressive_menu_item(
                    "prev-ctx-copy-code",
                    "Copy code block",
                    "code",
                    None,
                    theme.ink,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        let snippet = code.clone();
                        store_code.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.copy_text(snippet, "code block", cx);
                        });
                    },
                ));
            }
            copy_group.push(expressive_menu_item(
                "prev-ctx-select-all",
                "Select all",
                "select",
                Some("Ctrl+A"),
                theme.ink,
                theme.select,
                true,
                theme,
                move |_, window, cx| {
                    store_sel_all.update(cx, AppStore::close_dialog);
                    select_all_preview_text(window, cx);
                },
            ));

            let groups = vec![
                copy_group,
                vec![expressive_menu_item(
                    "prev-ctx-edit",
                    "Edit note",
                    "pencil",
                    None,
                    theme.accent,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        store_edit.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.set_editor_mode(EditorViewMode::Edit, cx);
                        });
                    },
                )],
            ];

            let menu = expressive_menu_stack(groups, 224.0, theme);
            return Some(cursor_context_menu_backdrop(
                store.clone(),
                menu,
                pos,
                progress,
                active.is_some(),
                true,
            ));
        }
        ActiveDialog::ImageContextMenu { pos, path, alt } => {
            let is_private = aeronote_app::storage::normalize_attachment_ref(&path)
                .is_some_and(|k| k.starts_with("private/"));
            let store_copy = store.clone();
            let store_save = store.clone();
            let store_open = store.clone();
            let copy_path = path.clone();
            let save_path = path.clone();
            let save_alt = alt;
            let open_path = path;

            let mut groups: Vec<Vec<AnyElement>> = Vec::new();
            if !is_private {
                groups.push(vec![expressive_menu_item(
                    "img-ctx-open",
                    "Open in viewer",
                    "external-link",
                    None,
                    theme.accent,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        store_open.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.open_image_externally(&open_path, cx);
                        });
                    },
                )]);
            }
            groups.push(vec![
                expressive_menu_item(
                    "img-ctx-copy",
                    "Copy image",
                    "copy",
                    None,
                    theme.ink,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        store_copy.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.copy_image_to_clipboard(&copy_path, cx);
                        });
                    },
                ),
                expressive_menu_item(
                    "img-ctx-save",
                    "Save image as…",
                    "download",
                    None,
                    theme.ink,
                    theme.select,
                    true,
                    theme,
                    move |_, _, cx| {
                        store_save.update(cx, |s, cx| {
                            s.close_dialog(cx);
                            s.save_image_as(&save_path, &save_alt, cx);
                        });
                    },
                ),
            ]);

            let menu = expressive_menu_stack(groups, 218.0, theme);
            return Some(cursor_context_menu_backdrop(
                store.clone(),
                menu,
                pos,
                progress,
                active.is_some(),
                false,
            ));
        }
        ActiveDialog::AddTag => {
            let store_add = store.clone();
            let tag_inp = inputs.tag_input.clone();
            let (existing_tags, active_tags) = {
                let s = store.read(cx);
                let active_set: Vec<String> = s
                    .active_note
                    .as_ref()
                    .map_or_else(Vec::new, |n| n.frontmatter.tags.clone());
                (s.tags.clone(), active_set)
            };

            let mut popover = dropdown_card(theme)
                .w(px(278.0))
                .p(px(12.0))
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted)
                        .child("Add tag"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().flex_1().min_w_0().child(orbit_text_field(
                            &inputs.tag_input,
                            Some("#"),
                            38.0,
                            theme,
                            store,
                            window,
                            cx,
                        )))
                        .child(pill_btn(
                            "dlg-add-tag-ok",
                            "Add",
                            None,
                            38.0,
                            theme.accent,
                            theme.on_accent,
                            None,
                            theme.accent_hover,
                            move |_, window, cx| {
                                let val = tag_inp.read(cx).value().to_string();
                                tag_inp.update(cx, |i, cx| i.set_value("", window, cx));
                                store_add.update(cx, |s, cx| s.add_tag_to_active(&val, cx));
                            },
                        )),
                );

            if !existing_tags.is_empty() {
                let mut chips = div().w_full().flex().flex_row().flex_wrap().gap(px(6.0));
                for (idx, (tag, _)) in existing_tags.into_iter().take(12).enumerate() {
                    let already = active_tags.iter().any(|t| t == &tag);
                    let store_pick = store.clone();
                    let tag_pick = tag.clone();
                    let dot = theme.tag_fg(&tag);
                    let hover = theme.select;
                    chips = chips.child(
                        div()
                            .id(("dlg-quick-tag", idx))
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded_full()
                            .bg(if already { theme.select } else { theme.surface })
                            .border_1()
                            .border_color(if already { theme.accent } else { theme.line })
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if already { theme.accent } else { theme.ink })
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(move |_, _, cx| {
                                store_pick.update(cx, |s, cx| {
                                    if already {
                                        s.remove_tag_from_active(&tag_pick, cx);
                                    } else {
                                        s.add_tag_to_active(&tag_pick, cx);
                                    }
                                });
                            })
                            .child(if already {
                                orbit_icon("check", 12.0, theme.accent)
                            } else {
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded_full()
                                    .bg(dot)
                                    .into_any_element()
                            })
                            .child(format!("#{tag}")),
                    );
                }
                popover = popover
                    .child(div().w_full().h(px(1.0)).bg(theme.line))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted)
                            .child("Existing tags"),
                    )
                    .child(chips);
            }

            return popup(popover, &inputs.menus.tag, false);
        }
        ActiveDialog::SettingsPicker(kind) => {
            let cur_lock = store.read(cx).settings.auto_lock_minutes;
            let title = match kind {
                SettingsPickerKind::Retention => "Empty trash after",
                SettingsPickerKind::Attachments => "Clean unused attachments after",
                SettingsPickerKind::AutoLock => "Auto-lock",
            };
            let mut menu = dropdown_card(theme).w(px(236.0)).child(
                div()
                    .px(px(10.0))
                    .pt(px(4.0))
                    .pb(px(6.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted)
                    .child(title),
            );
            match kind {
                SettingsPickerKind::Retention => {
                    for (idx, days) in [7u32, 14, 30, 60, 90, 0].into_iter().enumerate() {
                        let st = store.clone();
                        let active = store.read(cx).settings.trash_days == days;
                        menu = menu.child(dropdown_item(
                            ("pick-days", idx),
                            if days == 0 {
                                "Never".to_owned()
                            } else {
                                format!("{days} days")
                            },
                            "clock",
                            if active { theme.accent } else { theme.ink },
                            active,
                            theme,
                            move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.set_preference(|prefs| prefs.trash_days = days, cx);
                                    if let Err(e) = s.engine.clean_trash() {
                                        s.show_toast(e.to_string(), cx);
                                    }
                                });
                            },
                        ));
                    }
                }
                SettingsPickerKind::Attachments => {
                    for (idx, days) in [1u32, 7, 14, 30, 60, 90, 0].into_iter().enumerate() {
                        let st = store.clone();
                        let active = store.read(cx).settings.attachment_cleanup_days == days;
                        let label = match days {
                            0 => "Never".to_owned(),
                            1 => "1 day".to_owned(),
                            d => format!("{d} days"),
                        };
                        menu = menu.child(dropdown_item(
                            ("pick-att-days", idx),
                            label,
                            "image",
                            if active { theme.accent } else { theme.ink },
                            active,
                            theme,
                            move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.set_preference(
                                        |prefs| prefs.attachment_cleanup_days = days,
                                        cx,
                                    );
                                    if let Err(e) = s.engine.clean_attachments() {
                                        s.show_toast(e.to_string(), cx);
                                    }
                                });
                            },
                        ));
                    }
                }
                SettingsPickerKind::AutoLock => {
                    for (idx, mins) in [1u32, 5, 10, 15, 30].into_iter().enumerate() {
                        let st = store.clone();
                        let active = cur_lock == mins;
                        menu = menu.child(dropdown_item(
                            ("pick-lock", idx),
                            format!("{mins} min"),
                            "clock",
                            if active { theme.accent } else { theme.ink },
                            active,
                            theme,
                            move |_, _, cx| {
                                st.update(cx, |s, cx| s.set_auto_lock_minutes(mins, cx));
                            },
                        ));
                    }
                }
            }
            let anchor = match kind {
                SettingsPickerKind::Retention => &inputs.menus.retention,
                SettingsPickerKind::Attachments => &inputs.menus.attachments,
                SettingsPickerKind::AutoLock => &inputs.menus.lock,
            };
            return popup(menu, anchor, true);
        }
        _ => {}
    }

    // 2. True modal dialogs (PIN dialpad, device pairing, conflict diff, destructive confirmation)
    let inner: AnyElement = match dialog {
        ActiveDialog::AddTag
        | ActiveDialog::NewNoteMenu
        | ActiveDialog::PeerSyncMenu(_)
        | ActiveDialog::TagFilterMenu
        | ActiveDialog::NoteMoreMenu(_)
        | ActiveDialog::CardContextMenu { .. }
        | ActiveDialog::TextContextMenu { .. }
        | ActiveDialog::PreviewContextMenu { .. }
        | ActiveDialog::ImageContextMenu { .. }
        | ActiveDialog::SettingsPicker(_) => return None,
        ActiveDialog::VaultGate { .. } => {
            let dlg_title = match store.read(cx).vault_gate_mode {
                VaultGateMode::ChangePinCurrent
                | VaultGateMode::ChangePinNew
                | VaultGateMode::ChangePinConfirm => "Change PIN",
                VaultGateMode::UnlockOrSetup => "Private notes",
            };
            dialog_shell(
                dlg_title,
                theme,
                store_close,
                render_vault_gate_body(store, theme, compact, cx),
            )
        }
        ActiveDialog::ShowPairing => {
            let state = store.read(cx);
            let qr_session = state.active_qr.clone();
            let pin_session = state.active_pin.clone();
            let pair_error = state.pair_error.clone();

            let store_regen = store.clone();
            let store_copy_uri = store.clone();
            let store_copy_pin = store.clone();

            let active = qr_session.is_some() || pin_session.is_some();
            let remaining = qr_session
                .as_ref()
                .map(aeronote_sync::QrPairingSession::remaining_secs)
                .or_else(|| {
                    pin_session
                        .as_ref()
                        .map(aeronote_sync::PinPairingSession::remaining_secs)
                })
                .unwrap_or(0);

            let qr_stage: AnyElement = if let Some(ref qr) = qr_session {
                render_qr_matrix(&qr.qr, 160.0)
            } else {
                div()
                    .w(px(188.0))
                    .h(px(188.0))
                    .rounded(px(22.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .child(orbit_icon("qr", 28.0, theme.muted))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted)
                            .child("Pairing code expired"),
                    )
                    .into_any_element()
            };

            let pin_stage: AnyElement = if let Some(ref ps) = pin_session {
                let raw_pin = ps.pin.clone();
                let formatted = format!("{}  {}", &ps.pin[..3], &ps.pin[3..]);
                let hover_bg = theme.accent.opacity(0.22);
                div()
                    .id("copy-pair-pin-pill")
                    .w_full()
                    .h(px(56.0))
                    .px(px(16.0))
                    .rounded(px(18.0))
                    .bg(theme.select)
                    .border_1()
                    .border_color(theme.accent.opacity(0.25))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .orbit_tooltip("Copy 6-digit code")
                    .on_click(move |_, _, cx| {
                        store_copy_pin.update(cx, |s, cx| {
                            s.copy_text(raw_pin.clone(), "pairing code", cx);
                        });
                    })
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(24.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.accent)
                            .child(formatted),
                    )
                    .child(orbit_icon("copy", 15.0, theme.accent))
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .h(px(56.0))
                    .rounded(px(18.0))
                    .bg(theme.panel)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(FONT_MONO)
                    .text_size(px(18.0))
                    .text_color(theme.muted)
                    .child("— — —  — — —")
                    .into_any_element()
            };

            let footer_row = div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded_full()
                        .bg(theme.panel)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(orbit_icon("clock", 13.0, theme.muted))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.5))
                                .text_color(theme.muted)
                                .child(if active {
                                    format!("{remaining}s left")
                                } else {
                                    "Expired".to_owned()
                                }),
                        ),
                )
                .child(if let Some(qr) = qr_session {
                    let uri_copy = qr.uri;
                    pill_btn(
                        "copy-qr-uri-btn",
                        "Copy link",
                        Some("copy"),
                        32.0,
                        theme.panel,
                        theme.ink,
                        Some(theme.line),
                        theme.soft,
                        move |_, _, cx| {
                            store_copy_uri.update(cx, |s, cx| {
                                s.copy_text(uri_copy.clone(), "pairing link", cx);
                            });
                        },
                    )
                } else {
                    pill_btn(
                        "regen-pair-btn",
                        "Refresh",
                        Some("sync"),
                        32.0,
                        theme.accent,
                        theme.on_accent,
                        None,
                        theme.accent_hover,
                        move |_, _, cx| {
                            store_regen.update(cx, AppStore::regenerate_pairing_session);
                        },
                    )
                });

            let body = div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .child(qr_stage)
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.muted)
                        .text_center()
                        .child("Scan with AeroNote, or enter this code"),
                )
                .child(pin_stage)
                .when_some(pair_error, |el, err| {
                    el.child(
                        div()
                            .w_full()
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(12.0))
                            .bg(theme.danger_bg)
                            .text_size(px(12.0))
                            .text_color(theme.danger)
                            .child(err),
                    )
                })
                .child(footer_row)
                .into_any_element();

            dialog_shell("Pair a device", theme, store_close, body)
        }
        ActiveDialog::PeerInfo(peer_id) => {
            let state = store.read(cx);
            let peer = state.peers.iter().find(|p| p.id == peer_id).cloned();
            let store_copy = store.clone();
            let store_unpair = store.clone();
            let store_done = store.clone();

            let body = if let Some(peer) = peer {
                let short_id = peer.id.short_fingerprint();
                let full_id = peer.id.as_str().to_owned();
                let kind_label = if peer.device_kind == DeviceKind::Mobile {
                    "Phone"
                } else {
                    "Computer"
                };
                let ip_label = match (&peer.local_ip, peer.online) {
                    (Some(ip), true) => ip.clone(),
                    (Some(ip), false) => format!("{ip} (last seen)"),
                    (None, true) => "Local network".to_owned(),
                    (None, false) => "Unavailable offline".to_owned(),
                };
                let synced_label = peer
                    .last_synced_at
                    .map_or_else(|| "Not synced yet".to_owned(), format_relative_time);
                let paired_label = peer.paired_at.map_or_else(
                    || "Paired".to_owned(),
                    |dt| dt.format("%b %d, %Y").to_string(),
                );
                let remote_id = peer.id.clone();
                let remote_input = inputs.remote_input.clone();
                let remote_store = store.clone();
                let unpair_id = peer.id.clone();

                let info_row = |label: &str, value: AnyElement, divider: bool| {
                    div()
                        .w_full()
                        .px(px(14.0))
                        .py(px(10.0))
                        .when(divider, |el| el.border_t_1().border_color(theme.surface))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(theme.muted)
                                .flex_none()
                                .child(label.to_owned()),
                        )
                        .child(value)
                };

                let text_val = |txt: String, mono: bool| {
                    let mut el = div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.ink);
                    if mono {
                        el = el.font_family(FONT_MONO);
                    }
                    el.child(txt).into_any_element()
                };

                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .w(px(44.0))
                                    .h(px(44.0))
                                    .rounded(px(16.0))
                                    .bg(if peer.online { theme.leaf } else { theme.soft })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .child(orbit_icon(
                                        if peer.device_kind == DeviceKind::Mobile {
                                            "phone"
                                        } else {
                                            "monitor"
                                        },
                                        21.0,
                                        if peer.online {
                                            theme.forest
                                        } else {
                                            theme.muted
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(FONT_DISPLAY)
                                            .text_size(px(15.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.ink)
                                            .child(peer.name),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(
                                                if peer.online { theme.good } else { theme.frame },
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if peer.online {
                                                        theme.good
                                                    } else {
                                                        theme.muted
                                                    })
                                                    .child(if peer.online {
                                                        "Online"
                                                    } else {
                                                        "Offline"
                                                    }),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        settings_segment(theme)
                            .child(info_row(
                                "Type",
                                text_val(kind_label.to_owned(), false),
                                false,
                            ))
                            .child(info_row("Local IP", text_val(ip_label, true), true))
                            .child(
                                div()
                                    .p(px(10.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .child("Remote address · clear for LAN only"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(div().flex_1().min_w_0().child(
                                                orbit_text_field(
                                                    &inputs.remote_input,
                                                    None,
                                                    34.,
                                                    theme,
                                                    store,
                                                    window,
                                                    cx,
                                                ),
                                            ))
                                            .child(pill_btn(
                                                "save-remote",
                                                "Save",
                                                None,
                                                34.,
                                                theme.accent,
                                                theme.on_accent,
                                                None,
                                                theme.accent_hover,
                                                move |_, _, cx| {
                                                    let address =
                                                        remote_input.read(cx).value().to_string();
                                                    remote_store.update(cx, |s, cx| {
                                                        match s.engine.set_remote_address(
                                                            &remote_id, &address,
                                                        ) {
                                                            Ok(()) => {
                                                                s.reload_all_sync();
                                                                s.close_dialog(cx);
                                                                s.show_toast(
                                                                    "Remote address saved",
                                                                    cx,
                                                                );
                                                            }
                                                            Err(e) => {
                                                                s.show_toast(e.to_string(), cx);
                                                            }
                                                        }
                                                    });
                                                },
                                            )),
                                    ),
                            )
                            .child(info_row("Last synced", text_val(synced_label, false), true))
                            .child(info_row("Paired", text_val(paired_label, false), true))
                            .child(info_row(
                                "Device ID",
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(text_val(short_id, true))
                                    .child(icon_btn_tip(
                                        "peer-info-copy-id",
                                        "copy",
                                        "Copy full device ID",
                                        24.0,
                                        12.0,
                                        theme.accent,
                                        None,
                                        theme.hover,
                                        move |_, _, cx| {
                                            store_copy.update(cx, |s, cx| {
                                                s.copy_text(full_id.clone(), "device ID", cx);
                                            });
                                        },
                                    ))
                                    .into_any_element(),
                                true,
                            )),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(pill_btn(
                                "peer-info-unpair",
                                "Unpair",
                                Some("trash"),
                                34.0,
                                theme.danger_bg,
                                theme.danger,
                                None,
                                theme.danger_bg,
                                move |_, _, cx| {
                                    store_unpair.update(cx, |s, cx| {
                                        s.close_dialog(cx);
                                        s.unpair_peer(&unpair_id, cx);
                                    });
                                },
                            ))
                            .child(pill_btn(
                                "peer-info-close",
                                "Done",
                                None,
                                34.0,
                                theme.accent,
                                theme.on_accent,
                                None,
                                theme.accent_hover,
                                move |_, _, cx| {
                                    store_done.update(cx, AppStore::close_dialog);
                                },
                            )),
                    )
                    .into_any_element()
            } else {
                div()
                    .text_size(px(13.0))
                    .text_color(theme.muted)
                    .child("This device is no longer paired.")
                    .into_any_element()
            };

            dialog_shell("Device info", theme, store_close, body)
        }
        ActiveDialog::PairWithPeer {
            peer_id,
            peer_name,
            short_id,
        } => {
            let state = store.read(cx);
            let pair_error = state.pair_error.clone();
            let pair_busy = state.pair_busy;

            let store_cancel = store.clone();
            let store_pair = store.clone();
            let pin_inp = inputs.pair_pin_input.clone();

            let title = format!("Pair with {peer_name}");
            dialog_shell(
                &title,
                theme,
                store_close,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .text_color(theme.accent)
                            .child(short_id),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.muted)
                            .child(format!(
                                "Open Pair device on {peer_name} and enter the 6-digit code shown below the QR."
                            )),
                    )
                    .child(orbit_text_field(
                        &inputs.pair_pin_input,
                        None,
                        40.0,
                        theme,
                        store,
                        window,
                        cx,
                    ))
                    .when_some(pair_error, |el, err| {
                        el.child(
                            div()
                                .w_full()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .bg(theme.panel)
                                .border_1()
                                .border_color(theme.danger)
                                .text_size(px(12.0))
                                .text_color(theme.danger)
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap(px(8.0))
                            .child(pill_btn(
                                "cancel-pair-peer-btn",
                                "Cancel",
                                None,
                                32.0,
                                theme.panel,
                                theme.muted,
                                Some(theme.line),
                                theme.soft,
                                move |_, _, cx| {
                                    store_cancel.update(cx, AppStore::close_dialog);
                                },
                            ))
                            .child(pill_btn(
                                "submit-pin-pair-btn",
                                if pair_busy { "Pairing…" } else { "Pair" },
                                Some("check"),
                                32.0,
                                theme.accent,
                                theme.on_accent,
                                None,
                                theme.accent_hover,
                                move |_, _, cx| {
                                    if pair_busy {
                                        return;
                                    }
                                    let pin_val = pin_inp.read(cx).value().to_string();
                                    store_pair.update(cx, |s, cx| {
                                        s.pair_with_pin(&peer_id, &pin_val, cx);
                                    });
                                },
                            )),
                    )
                    .into_any_element(),
            )
        }
        ActiveDialog::ConfirmMcpVault => {
            let store_confirm = store.clone();
            dialog_shell(
                "Share private notes with AI?",
                theme,
                store_close,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme.muted)
                            .child("Connected AI tools will be able to read your unlocked private notes until you lock them or close AeroNote."),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .child(pill_btn(
                                "dlg-confirm-mcp-vault",
                                "Allow for now",
                                Some("shield"),
                                36.0,
                                theme.accent,
                                theme.on_accent,
                                None,
                                theme.accent_hover,
                                move |_, _, cx| {
                                    store_confirm.update(cx, AppStore::confirm_mcp_private_vault);
                                },
                            )),
                    )
                    .into_any_element(),
            )
        }
        ActiveDialog::ConfirmDelete(note_id) => {
            let heading = format_delete_note_heading(&store.read(cx).note_display_title(note_id));
            let store_del = store.clone();
            dialog_shell(
                &heading,
                theme,
                store_close,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div().text_size(px(13.0)).text_color(theme.muted).child(
                            "This note will be moved to trash and removed from synced devices.",
                        ),
                    )
                    .child(div().flex().flex_row().justify_end().child(pill_btn(
                        "dlg-confirm-delete",
                        "Delete",
                        Some("trash"),
                        36.0,
                        theme.danger,
                        theme.on_accent,
                        None,
                        theme.danger,
                        move |_, _, cx| {
                            store_del.update(cx, |s, cx| s.delete_note(note_id, cx));
                        },
                    )))
                    .into_any_element(),
            )
        }
        ActiveDialog::Trash => {
            let state = store.read(cx);
            let trash_days = state.settings.trash_days;
            let mut list = div().flex().flex_col().gap(px(8.0));
            let mut keys = Vec::new();
            for (i, item) in state
                .trash
                .iter()
                .filter(|t| !t.private || state.vault_unlocked)
                .enumerate()
            {
                let restore = store.clone();
                let purge = store.clone();
                let key = item.key.clone();
                let purge_key = key.clone();
                keys.push(key.clone());
                let raw_title = item.title.clone();
                let title = if item.title.is_empty() {
                    "Untitled"
                } else {
                    &item.title
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .p(px(10.))
                        .rounded(px(16.))
                        .bg(theme.panel)
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().child(title.to_owned()))
                                .when_some(
                                    format_trash_remaining(item.deleted_at, trash_days),
                                    |el, remaining| {
                                        el.child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(theme.muted)
                                                .child(remaining),
                                        )
                                    },
                                ),
                        )
                        .child(icon_btn_tip(
                            ("restore", i),
                            "restore",
                            "Restore",
                            34.,
                            18.,
                            theme.accent,
                            None,
                            theme.hover,
                            move |_, _, cx| {
                                restore.update(cx, |s, cx| match s.engine.restore_trash(&key) {
                                    Ok(_) => {
                                        s.reload_all_sync();
                                        s.open_dialog(ActiveDialog::Trash, cx);
                                        let msg = s.note_toast(&raw_title, "restored");
                                        s.show_toast(msg, cx);
                                    }
                                    Err(e) => s.show_toast(e.to_string(), cx),
                                });
                            },
                        ))
                        .child(icon_btn_tip(
                            ("purge", i),
                            "trash",
                            "Delete forever",
                            34.,
                            18.,
                            theme.danger,
                            None,
                            theme.hover,
                            move |_, _, cx| {
                                purge.update(cx, |s, cx| {
                                    s.open_dialog(ActiveDialog::Purge(vec![purge_key.clone()]), cx);
                                });
                            },
                        )),
                );
            }
            let footer = if keys.is_empty() {
                list = list.child(
                    div()
                        .text_color(theme.muted)
                        .child("No deleted notes. Unlock to see private notes."),
                );
                None
            } else {
                let st = store.clone();
                Some(
                    div()
                        .w_full()
                        .pt(px(2.0))
                        .flex()
                        .flex_row()
                        .justify_end()
                        .child(pill_btn(
                            "empty",
                            "Empty visible trash",
                            None,
                            36.,
                            theme.danger_bg,
                            theme.danger,
                            None,
                            theme.hover,
                            move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.open_dialog(ActiveDialog::Purge(keys.clone()), cx);
                                });
                            },
                        ))
                        .into_any_element(),
                )
            };
            dialog_shell_with_footer("Trash", theme, store_close, list.into_any_element(), footer)
        }
        ActiveDialog::Purge(keys) => {
            let st = store.clone();
            dialog_shell(
                "Delete permanently?",
                theme,
                store_close,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child("This cannot be undone.")
                    .child(pill_btn(
                        "confirm-purge",
                        "Delete",
                        None,
                        36.,
                        theme.danger,
                        theme.on_accent,
                        None,
                        theme.danger,
                        move |_, _, cx| {
                            st.update(cx, |s, cx| {
                                if let Err(e) =
                                    keys.iter().try_for_each(|key| s.engine.purge_trash(key))
                                {
                                    s.show_toast(e.to_string(), cx);
                                }
                                s.open_dialog(ActiveDialog::Trash, cx);
                            });
                        },
                    ))
                    .into_any_element(),
            )
        }
        ActiveDialog::ConfirmBulkDelete => {
            let (count, single_title) = {
                let state = store.read(cx);
                let count = state.bulk_selected.len();
                let single_title = if count == 1 {
                    state
                        .bulk_selected
                        .iter()
                        .next()
                        .copied()
                        .map(|id| state.note_display_title(id))
                } else {
                    None
                };
                (count, single_title)
            };
            let store_del = store.clone();
            let heading = match single_title {
                Some(title) => format_delete_note_heading(&title),
                None if count == 1 => "Delete note?".to_owned(),
                None => format!("Delete {count} notes?"),
            };
            let description = if count == 1 {
                "This note will be moved to trash and removed from synced devices.".to_owned()
            } else {
                format!(
                    "These {count} notes will be moved to trash and removed from synced devices."
                )
            };
            dialog_shell(
                &heading,
                theme,
                store_close,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme.muted)
                            .child(description),
                    )
                    .child(div().flex().flex_row().justify_end().child(pill_btn(
                        "dlg-confirm-bulk-delete",
                        "Delete",
                        Some("trash"),
                        36.0,
                        theme.danger,
                        theme.on_accent,
                        None,
                        theme.danger,
                        move |_, _, cx| {
                            store_del.update(cx, AppStore::bulk_delete);
                        },
                    )))
                    .into_any_element(),
            )
        }
    };

    let store_scrim = store.clone();
    Some(
        div()
            .id("dialog-scrim")
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .absolute()
            .inset_0()
            .bg(theme.scrim)
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .on_click(move |_, _, cx| {
                store_scrim.update(cx, AppStore::close_dialog);
            })
            .child(inner)
            .with_animation("modal-veil", entrance(175), Styled::opacity)
            .into_any_element(),
    )
}

fn cursor_context_menu_backdrop(
    store: Entity<AppStore>,
    menu: Div,
    pos: (i16, i16),
    progress: f32,
    open: bool,
    keep_selection: bool,
) -> AnyElement {
    let pt = point(px(f32::from(pos.0)), px(f32::from(pos.1)));
    let store_dismiss_l = store.clone();
    let store_dismiss_r = store;
    let card = menu
        .on_mouse_down(MouseButton::Right, |_, _, cx| {
            cx.stop_propagation();
        })
        .opacity(progress)
        .when(keep_selection, |el| el.keep_text_selection("ctx-menu-keep"));
    div()
        .id("cursor-ctx-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            store_dismiss_l.update(cx, AppStore::close_dialog);
        })
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            cx.stop_propagation();
            store_dismiss_r.update(cx, AppStore::close_dialog);
        })
        .child(
            anchored()
                .attach(Bounds::from_corners(pt, pt), Anchor::TopLeft)
                .anchor(Anchor::TopLeft)
                .offset(point(px(0.0), px(6.0 * (1.0 - progress))))
                .snap_to_window_with_margin(px(10.0))
                .child(card),
        )
        .when(!open, |layer| {
            layer.child(div().absolute().inset_0().occlude())
        })
        .into_any_element()
}

/// Official Material 3 Expressive segmented menu stack: borderless elevated tonal group cards
/// (`20px` outer corners, `7px` inner seams, `4px` gap between groups, zero 1px divider lines).
fn expressive_menu_stack(groups: Vec<Vec<AnyElement>>, width: f32, theme: &OrbitTheme) -> Div {
    let non_empty: Vec<Vec<AnyElement>> = groups.into_iter().filter(|g| !g.is_empty()).collect();
    let count = non_empty.len();
    let mut stack = div()
        .w(px(width))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    for (idx, items) in non_empty.into_iter().enumerate() {
        let top_r = if idx == 0 { 20.0 } else { 7.0 };
        let bottom_r = if idx + 1 == count { 20.0 } else { 7.0 };
        let mut group_card = div()
            .w_full()
            .p(px(6.0))
            .occlude()
            .bg(theme.panel)
            .shadow_lg()
            .rounded_tl(px(top_r))
            .rounded_tr(px(top_r))
            .rounded_bl(px(bottom_r))
            .rounded_br(px(bottom_r))
            .flex()
            .flex_col()
            .gap(px(2.0));
        for item in items {
            group_card = group_card.child(item);
        }
        stack = stack.child(group_card);
    }
    stack
}

/// Tactile Material 3 Expressive menu item with full-pill hover fill, press corner morphing
/// (`16px → 9px`), and borderless tonal shortcut keycap pills.
#[allow(clippy::too_many_arguments)]
fn expressive_menu_item(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    icon_name: &str,
    shortcut: Option<&'static str>,
    fg: gpui::Hsla,
    hover_bg: gpui::Hsla,
    enabled: bool,
    theme: &OrbitTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .w_full()
        .h(px(38.0))
        .flex_none()
        .px(px(11.0))
        .rounded(px(16.0))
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
                .hover(move |s| s.bg(hover_bg))
                .active(|s| s.rounded(px(9.0)))
                .on_click(on_click)
        })
        .when(!enabled, |el| el.opacity(0.38).cursor_default())
        .child(orbit_icon(icon_name, 16.0, fg))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .when_some(shortcut, |el, keys| {
            el.child(
                div()
                    .flex_none()
                    .px(px(6.5))
                    .py(px(2.0))
                    .rounded(px(7.0))
                    .bg(theme.soft)
                    .font_family(FONT_MONO)
                    .text_size(px(10.5))
                    .line_height(px(13.0))
                    .text_color(theme.muted)
                    .child(keys),
            )
        })
        .into_any_element()
}

fn dropdown_backdrop(
    store: Entity<AppStore>,
    menu: Div,
    anchor: &MenuAnchor,
    right: bool,
    progress: f32,
    open: bool,
) -> AnyElement {
    let (button_corner, menu_corner) = if right {
        (Anchor::BottomRight, Anchor::TopRight)
    } else {
        (Anchor::BottomLeft, Anchor::TopLeft)
    };
    div()
        .id("dropdown-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            store.update(cx, AppStore::close_dialog);
        })
        .child(
            anchored()
                .attach(anchor.0.get(), button_corner)
                .anchor(menu_corner)
                .offset(point(px(0.0), px(7.0 * progress)))
                .snap_to_window_with_margin(px(10.0))
                .child(menu.opacity(progress).rounded(px(12.0 + 8.0 * progress))),
        )
        .when(!open, |layer| {
            layer.child(div().absolute().inset_0().occlude())
        })
        .into_any_element()
}

fn dropdown_card(theme: &OrbitTheme) -> Div {
    div()
        .p(px(6.0))
        .occlude()
        .bg(theme.panel)
        .border_1()
        .border_color(theme.frame)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

#[allow(clippy::too_many_arguments)]
fn dropdown_item(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    icon_name: &str,
    fg: gpui::Hsla,
    selected: bool,
    theme: &OrbitTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = if selected { theme.select } else { theme.soft };
    div()
        .id(id)
        .w_full()
        .h(px(37.0))
        .flex_none()
        .px(px(10.0))
        .rounded(px(13.0))
        .when(selected, |el| el.bg(theme.select))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .text_size(px(13.0))
        .font_weight(if selected {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(on_click)
        .child(orbit_icon(icon_name, 16.0, fg))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .when(selected, |el| {
            el.child(orbit_icon("check", 14.0, theme.accent))
        })
        .into_any_element()
}

/// Borderless Material 3 Expressive Filled Tonal button for inline Settings actions.
fn tonal_action_btn(
    id: &'static str,
    label: &str,
    theme: &OrbitTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = theme.accent.opacity(0.22);
    div()
        .id(id)
        .h(px(34.0))
        .px(px(16.0))
        .rounded_full()
        .bg(theme.select)
        .text_color(theme.accent)
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.rounded(px(10.0)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click)
        .child(label.to_owned())
        .into_any_element()
}

/// Borderless Material 3 Expressive tonal value picker pill (zero wireframe outline).
fn dropdown_picker_btn(
    id: &'static str,
    open: bool,
    label: &str,
    theme: &OrbitTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static,
) -> AnyElement {
    let hover_bg = theme.select;
    let base_bg = if open { theme.select } else { theme.soft };
    let text_fg = if open { theme.accent } else { theme.ink };
    div()
        .id(id)
        .h(px(34.0))
        .min_w(px(92.0))
        .pl(px(14.0))
        .pr(px(10.0))
        .rounded(if open { px(12.0) } else { px(17.0) })
        .bg(base_bg)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text_fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.rounded(px(10.0)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click)
        .child(label.to_owned())
        .child(menu_chevron(id, open, theme.accent))
        .into_any_element()
}

struct ConnectedSegment {
    id: &'static str,
    label: &'static str,
    selected: bool,
    on_click: Rc<dyn Fn(&mut App)>,
}

/// Official Material 3 Expressive Connected Button Group (single-select):
/// borderless tonal segments with rounded outer ends (`17px`), connected inner seams (`6px`),
/// and spring-animated shape, padding, and color morphing to a full pill (`17px`) when selected.
fn connected_button_group(
    segments: Vec<ConnectedSegment>,
    full_width: bool,
    theme: &OrbitTheme,
) -> AnyElement {
    let count = segments.len();
    let (soft, select, accent, accent_hover, ink, on_accent) = (
        theme.soft,
        theme.select,
        theme.accent,
        theme.accent_hover,
        theme.ink,
        theme.on_accent,
    );
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.5))
        .when(full_width, Styled::w_full)
        .when(!full_width, Styled::flex_none);

    for (idx, seg) in segments.into_iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == count;
        let base_pad = if count >= 3 { 11.0 } else { 14.0 };
        let on_click = seg.on_click;
        let selected = seg.selected;
        let hover_bg = if selected { accent_hover } else { select };

        row = row.child(
            div()
                .id(seg.id)
                .h(px(34.0))
                .when(full_width, |el| el.flex_1().min_w_0())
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
                .on_click(move |_, _, cx| on_click(cx))
                .child(seg.label)
                .with_spring(
                    seg.id,
                    SpringAnimation::new(SpringConfig::new(720.0, 46.0, 1.0)).to(selected),
                    move |el, phase| {
                        let p = phase.0.clamp(0.0, 1.0);
                        let left_r = if is_first { 17.0 } else { 6.0 + 11.0 * p };
                        let right_r = if is_last { 17.0 } else { 6.0 + 11.0 * p };
                        el.px(px(base_pad + 3.0 * p))
                            .rounded_tl(px(left_r))
                            .rounded_bl(px(left_r))
                            .rounded_tr(px(right_r))
                            .rounded_br(px(right_r))
                            .bg(mix_hsla(soft, accent, p))
                            .text_color(mix_hsla(ink, on_accent, p))
                    },
                ),
        );
    }

    row.into_any_element()
}

/// Material 3 Expressive separated multi-select Filter Chips (`[ ✓ Compact ]  [ Full ]`):
/// clearly distinguished from single-select Connected Button Groups by spacing, leading animated
/// checkmark, tonal highlight, and pill-to-chip (`17px ↔ 10px`) spring shape morphing.
fn multi_select_chips(
    segments: Vec<ConnectedSegment>,
    full_width: bool,
    theme: &OrbitTheme,
) -> AnyElement {
    let (soft, select, accent, ink) = (theme.soft, theme.select, theme.accent, theme.ink);
    let hover_selected = theme.accent.opacity(0.22);
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .when(full_width, Styled::w_full)
        .when(!full_width, Styled::flex_none);

    for seg in segments {
        let on_click = seg.on_click;
        let selected = seg.selected;
        let hover_bg = if selected { hover_selected } else { select };

        row = row.child(
            div()
                .id(seg.id)
                .h(px(34.0))
                .px(px(14.0))
                .when(full_width, |el| el.flex_1().min_w_0())
                .flex()
                .flex_row()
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
                .active(|s| s.rounded(px(8.0)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| on_click(cx))
                .with_spring(
                    seg.id,
                    SpringAnimation::new(SpringConfig::new(760.0, 48.0, 1.0)).to(selected),
                    move |el, phase| {
                        let p = phase.0.clamp(0.0, 1.0);
                        let radius = 17.0 - 7.0 * p;
                        el.rounded(px(radius))
                            .bg(mix_hsla(soft, select, p))
                            .text_color(mix_hsla(ink, accent, p))
                            .when(p > 0.02, |chip| {
                                chip.child(
                                    div()
                                        .w(px(18.0 * p))
                                        .overflow_hidden()
                                        .flex()
                                        .items_center()
                                        .opacity(p)
                                        .child(orbit_icon("check", 13.5, accent)),
                                )
                            })
                            .child(seg.label)
                    },
                ),
        );
    }

    row.into_any_element()
}

fn format_delete_note_heading(title: &str) -> String {
    const MAX_CHARS: usize = 22;
    let trimmed = title.trim();
    let display = if trimmed.is_empty() {
        "Untitled".to_owned()
    } else if trimmed.chars().count() > MAX_CHARS {
        let clipped: String = trimmed.chars().take(MAX_CHARS).collect();
        format!("{}…", clipped.trim_end())
    } else {
        trimmed.to_owned()
    };
    format!("Delete \"{display}\"?")
}

fn dialog_shell(
    title: &str,
    theme: &OrbitTheme,
    store_close: Entity<AppStore>,
    body: AnyElement,
) -> AnyElement {
    dialog_shell_with_footer(title, theme, store_close, body, None)
}

fn dialog_shell_with_footer(
    title: &str,
    theme: &OrbitTheme,
    store_close: Entity<AppStore>,
    body: AnyElement,
    footer: Option<AnyElement>,
) -> AnyElement {
    div()
        .w_full()
        .max_w(px(380.0))
        .max_h_full()
        .overflow_hidden()
        .p(px(20.0))
        .rounded(px(26.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.frame)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.ink)
                        .child(title.to_owned()),
                )
                .child(icon_btn(
                    "dlg-close-btn",
                    "close",
                    28.0,
                    15.0,
                    theme.muted,
                    None,
                    theme.hover,
                    move |_, _, cx| {
                        store_close.update(cx, AppStore::close_dialog);
                    },
                )),
        )
        .child(
            div()
                .id("dialog-body-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pr(px(16.0))
                .child(body)
                .map(|pane| SmoothScroll::new(pane, theme)),
        )
        .when_some(footer, |el, f| el.child(div().flex_none().child(f)))
        .with_animation("modal-enter", entrance(220), |el, t| {
            el.relative().top(px(10.0 * (1.0 - t)))
        })
        .into_any_element()
}

fn settings_section(title: &str, card: Div, theme: &OrbitTheme) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .font_family(FONT_DISPLAY)
                .pl(px(10.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.accent)
                .child(title.to_owned()),
        )
        .child(card)
}

/// Material 3 Expressive segmented card stack (`20px` outer corners, `6px` inner corners,
/// `3px` gap between cards, zero horizontal divider lines, matching Android Settings 1:1).
fn expressive_group(rows: Vec<Div>, theme: &OrbitTheme) -> Div {
    let count = rows.len();
    let mut stack = div().w_full().flex().flex_col().gap(px(3.0));
    for (idx, row) in rows.into_iter().enumerate() {
        let top_r = if idx == 0 { 20.0 } else { 6.0 };
        let bottom_r = if idx + 1 == count { 20.0 } else { 6.0 };
        stack = stack.child(
            row.bg(theme.panel)
                .rounded_tl(px(top_r))
                .rounded_tr(px(top_r))
                .rounded_bl(px(bottom_r))
                .rounded_br(px(bottom_r))
                .overflow_hidden(),
        );
    }
    stack
}

fn settings_segment(theme: &OrbitTheme) -> Div {
    div()
        .w_full()
        .rounded(px(20.0))
        .bg(theme.panel)
        .overflow_hidden()
        .flex()
        .flex_col()
}

fn setting_row(
    icon_name: Option<&str>,
    label: &str,
    description: &str,
    trailing: AnyElement,
    theme: &OrbitTheme,
) -> Div {
    div()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .when_some(icon_name, |el, ic| {
                    el.child(
                        div()
                            .pt(px(2.0))
                            .flex_none()
                            .child(orbit_icon(ic, 18.0, theme.muted)),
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
                                .text_color(theme.ink)
                                .child(label.to_owned()),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.muted)
                                .child(description.to_owned()),
                        ),
                ),
        )
        .child(trailing)
}

fn setting_row_responsive(
    icon_name: Option<&str>,
    label: &str,
    description: &str,
    trailing: AnyElement,
    compact: bool,
    theme: &OrbitTheme,
) -> Div {
    if !compact {
        return setting_row(icon_name, label, description, trailing, theme);
    }
    div()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .when_some(icon_name, |el, ic| {
                    el.child(
                        div()
                            .pt(px(2.0))
                            .flex_none()
                            .child(orbit_icon(ic, 18.0, theme.muted)),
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
                                .text_color(theme.ink)
                                .child(label.to_owned()),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.muted)
                                .child(description.to_owned()),
                        ),
                ),
        )
        .child(trailing)
}
