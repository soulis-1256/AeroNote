use std::cell::Cell;

use gpui::{App, Global, Hsla, MenuItem, actions};
use gpui_tray::{Icon, Tray};

use crate::theme::OrbitTheme;

actions!(
    aeronote_tray,
    [
        TrayToggle,
        TrayOpenExpanded,
        TrayNewNote,
        TraySyncNow,
        TrayLockVault,
        TrayQuit,
    ]
);

/// Global owner keeping the native system tray icon alive for the process lifetime
/// and caching the last rendered RGB tint so live Dux / Matugen theme updates are cheap.
pub struct TrayHandle {
    tray: Tray,
    last_rgb: Cell<(u8, u8, u8)>,
}

impl std::fmt::Debug for TrayHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrayHandle")
            .field("last_rgb", &self.last_rgb.get())
            .finish_non_exhaustive()
    }
}

impl Global for TrayHandle {}

/// Refreshes the native OS tray context menu (e.g. when Private Vault unlocks or locks).
pub fn refresh_tray_menu(cx: &mut App) {
    if cx.has_global::<TrayHandle>() {
        let tray = cx.global::<TrayHandle>().tray.clone();
        // The menu builder reads AppStore. Wait until the lock/unlock update releases it.
        cx.defer(move |cx| {
            let _ = tray.refresh_menu(cx);
        });
    }
}

/// Re-tints the live native OS tray icon whenever Dark/Light mode or Dux Matugen colors change.
pub fn sync_tray_theme(theme: &OrbitTheme, cx: &mut App) {
    if !cx.has_global::<TrayHandle>() {
        return;
    }
    let next_rgb = hsla_to_rgb(theme.accent);
    let (tray, changed) = {
        let handle = cx.global::<TrayHandle>();
        if handle.last_rgb.get() == next_rgb {
            return;
        }
        handle.last_rgb.set(next_rgb);
        (handle.tray.clone(), true)
    };
    if changed {
        match rasterize_aeronote_tray_icon_rgb(next_rgb) {
            Ok(icon) => {
                if let Err(err) = tray.set_icon(icon, cx) {
                    tracing::warn!("failed to update tray icon color: {err}");
                }
            }
            Err(err) => {
                tracing::warn!("failed to rasterize tinted tray icon: {err}");
            }
        }
    }
}

/// Builds and registers the native `gpui-tray` icon (`StatusNotifierItem` / `DBusMenu` on Linux,
/// `Shell_NotifyIconW` on Windows) tinted to the active Orbit / Dux Matugen accent.
///
/// Failures on headless/minimal desktop environments without a `StatusNotifierWatcher` are logged
/// cleanly so the desktop window remains completely usable.
pub fn install_tray(
    theme: &OrbitTheme,
    cx: &mut App,
    menu_builder: impl Fn(&mut App) -> Vec<MenuItem> + 'static,
) -> bool {
    let init_rgb = hsla_to_rgb(theme.accent);
    let icon = match rasterize_aeronote_tray_icon_rgb(init_rgb) {
        Ok(icon) => icon,
        Err(err) => {
            tracing::warn!("failed to rasterize tray icon: {err}");
            return false;
        }
    };

    match Tray::builder()
        .icon(icon)
        .title("AeroNote")
        .tooltip("AeroNote - Local-first notes")
        .on_activate(TrayToggle)
        .menu(menu_builder)
        .build(cx)
    {
        Ok(tray) => {
            cx.set_global(TrayHandle {
                tray,
                last_rgb: Cell::new(init_rgb),
            });
            true
        }
        Err(err) => {
            tracing::warn!("native system tray unavailable in this session: {err}");
            false
        }
    }
}

#[must_use]
pub(crate) fn hsla_to_rgb(color: Hsla) -> (u8, u8, u8) {
    let rgba = color.to_rgb();
    let to_u8 = |v: f32| -> u8 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        }
    };
    (to_u8(rgba.r), to_u8(rgba.g), to_u8(rgba.b))
}

/// Rasterizes the canonical `AeroNote` "Folio" tray mark into a crisp 64×64 RGBA icon
/// using the default dark accent color.
#[cfg(test)]
pub(crate) fn rasterize_aeronote_tray_icon() -> gpui_tray::Result<Icon> {
    rasterize_aeronote_tray_icon_rgb(hsla_to_rgb(OrbitTheme::dark().accent))
}

fn eval_quad(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let x = u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0;
    let y = u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1;
    (x, y)
}

fn push_quad(poly: &mut Vec<(f32, f32)>, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32)) {
    const STEPS: usize = 8;
    for step in 1..=STEPS {
        let t = f32::from(u8::try_from(step).unwrap_or(0))
            / f32::from(u8::try_from(STEPS).unwrap_or(1));
        poly.push(eval_quad(p0, p1, p2, t));
    }
}

fn point_in_polygon(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for (i, &(xi, yi)) in poly.iter().enumerate() {
        let (xj, yj) = poly[j];
        let crosses = (yi > py) != (yj > py);
        if crosses && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Rasterizes the canonical `AeroNote` "Folio" tray mark (`viewBox="0 0 128 128"`)
/// tinted with the given RGB accent using 4×4 supersampled anti-aliasing.
pub(crate) fn rasterize_aeronote_tray_icon_rgb((r, g, b): (u8, u8, u8)) -> gpui_tray::Result<Icon> {
    const SIZE: u16 = 64;
    const SUB: u8 = 4;
    const SAMPLES: u16 = (SUB as u16) * (SUB as u16);

    // 1. Left fanned card: M6 48 Q4 40 12 38 L17 36 L27 93 Z
    let mut left_card = vec![(6.0, 48.0)];
    push_quad(&mut left_card, (6.0, 48.0), (4.0, 40.0), (12.0, 38.0));
    left_card.extend_from_slice(&[(17.0, 36.0), (27.0, 93.0)]);

    // 2. Middle fanned card: M24 29 Q22 20 31 18 L42 16 L32 81 Z
    let mut mid_card = vec![(24.0, 29.0)];
    push_quad(&mut mid_card, (24.0, 29.0), (22.0, 20.0), (31.0, 18.0));
    mid_card.extend_from_slice(&[(42.0, 16.0), (32.0, 81.0)]);

    // 3. Front bookmarked card:
    // M52 18 Q54 7 65 9 L91 14 L85 45 L96 39 L103 48 L109 17 L113 18
    // Q124 20 122 31 L108 110 Q106 121 95 119 L49 111 Q38 109 40 98 Z
    let mut front_card = vec![(52.0, 18.0)];
    push_quad(&mut front_card, (52.0, 18.0), (54.0, 7.0), (65.0, 9.0));
    front_card.extend_from_slice(&[
        (91.0, 14.0),
        (85.0, 45.0),
        (96.0, 39.0),
        (103.0, 48.0),
        (109.0, 17.0),
        (113.0, 18.0),
    ]);
    push_quad(&mut front_card, (113.0, 18.0), (124.0, 20.0), (122.0, 31.0));
    front_card.push((108.0, 110.0));
    push_quad(
        &mut front_card,
        (108.0, 110.0),
        (106.0, 121.0),
        (95.0, 119.0),
    );
    front_card.push((49.0, 111.0));
    push_quad(&mut front_card, (49.0, 111.0), (38.0, 109.0), (40.0, 98.0));

    let size_usize = usize::from(SIZE);
    let mut rgba = vec![0u8; size_usize * size_usize * 4];
    let scale = 128.0_f32 / f32::from(SIZE);

    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut hits = 0u16;
            for sy in 0..SUB {
                let uy = (f32::from(y) + (f32::from(sy) + 0.5) / f32::from(SUB)) * scale;
                for sx in 0..SUB {
                    let ux = (f32::from(x) + (f32::from(sx) + 0.5) / f32::from(SUB)) * scale;
                    if point_in_polygon(ux, uy, &front_card)
                        || point_in_polygon(ux, uy, &mid_card)
                        || point_in_polygon(ux, uy, &left_card)
                    {
                        hits += 1;
                    }
                }
            }

            if hits > 0 {
                let alpha = u8::try_from((hits * 255 + SAMPLES / 2) / SAMPLES).unwrap_or(255);
                let idx = (usize::from(y) * size_usize + usize::from(x)) * 4;
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = alpha;
            }
        }
    }

    Icon::from_rgba(rgba, u32::from(SIZE), u32::from(SIZE)).build()
}
