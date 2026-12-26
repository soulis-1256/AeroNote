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

/// Rasterizes the canonical `AeroNote` "Free flight" tray mark into a crisp 64×64 RGBA icon
/// using the default dark accent color.
#[cfg(test)]
pub(crate) fn rasterize_aeronote_tray_icon() -> gpui_tray::Result<Icon> {
    rasterize_aeronote_tray_icon_rgb(hsla_to_rgb(OrbitTheme::dark().accent))
}

fn eval_cubic(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let uu = u * u;
    let tt = t * t;
    let x = uu * u * p0.0 + 3.0 * uu * t * p1.0 + 3.0 * u * tt * p2.0 + tt * t * p3.0;
    let y = uu * u * p0.1 + 3.0 * uu * t * p1.1 + 3.0 * u * tt * p2.1 + tt * t * p3.1;
    (x, y)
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

/// Rasterizes the canonical `AeroNote` "Free flight" tray mark (`viewBox="0 0 128 128"`)
/// tinted with the given RGB accent using 4×4 supersampled anti-aliasing.
pub(crate) fn rasterize_aeronote_tray_icon_rgb((r, g, b): (u8, u8, u8)) -> gpui_tray::Result<Icon> {
    const SIZE: u16 = 64;
    const SUB: u8 = 4;
    const SAMPLES: u16 = (SUB as u16) * (SUB as u16);
    const SEGMENTS: usize = 32;
    // Tray-tuned high-contrast ink line cutouts from AeroNote 26A tray SVG
    const CUTOUT_TOP: [(f32, f32); 4] = [(43.0, 42.0), (92.0, 34.0), (90.0, 47.0), (41.0, 55.0)];
    const CUTOUT_BOT: [(f32, f32); 4] = [(39.0, 64.0), (75.0, 58.0), (73.0, 71.0), (37.0, 77.0)];

    // Outer flowing sheet: M8 111 C39 88 17 42 47 23 L119 11 C89 30 111 76 80 99 Z
    let mut outer = [(0.0_f32, 0.0_f32); SEGMENTS * 2 + 2];
    outer[0] = (8.0, 111.0);
    for (idx, slot) in outer.iter_mut().skip(1).take(SEGMENTS).enumerate() {
        let t = f32::from(u16::try_from(idx + 1).unwrap_or(0))
            / f32::from(u16::try_from(SEGMENTS).unwrap_or(1));
        *slot = eval_cubic((8.0, 111.0), (39.0, 88.0), (17.0, 42.0), (47.0, 23.0), t);
    }
    outer[SEGMENTS + 1] = (119.0, 11.0);
    for (idx, slot) in outer
        .iter_mut()
        .skip(SEGMENTS + 2)
        .take(SEGMENTS)
        .enumerate()
    {
        let t = f32::from(u16::try_from(idx + 1).unwrap_or(0))
            / f32::from(u16::try_from(SEGMENTS).unwrap_or(1));
        *slot = eval_cubic((119.0, 11.0), (89.0, 30.0), (111.0, 76.0), (80.0, 99.0), t);
    }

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
                    if point_in_polygon(ux, uy, &outer)
                        && !point_in_polygon(ux, uy, &CUTOUT_TOP)
                        && !point_in_polygon(ux, uy, &CUTOUT_BOT)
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
