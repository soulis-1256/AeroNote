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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayAppearance {
    VanillaFolio,
    Tinted((u8, u8, u8)),
}

impl TrayAppearance {
    fn from_theme(theme: &OrbitTheme) -> Self {
        if theme.is_matugen {
            Self::Tinted(hsla_to_rgb(theme.accent))
        } else {
            Self::VanillaFolio
        }
    }

    fn rasterize(self) -> gpui_tray::Result<Icon> {
        match self {
            Self::VanillaFolio => rasterize_aeronote_tray_icon(),
            Self::Tinted(rgb) => rasterize_aeronote_tray_icon_rgb(rgb),
        }
    }
}

/// Global owner keeping the native system tray icon alive for the process lifetime
/// and caching the last rendered appearance so live Dux Matugen updates are cheap.
pub struct TrayHandle {
    tray: Tray,
    last_appearance: Cell<TrayAppearance>,
}

impl std::fmt::Debug for TrayHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrayHandle")
            .field("last_appearance", &self.last_appearance.get())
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

/// Updates the native OS tray icon: vanilla 3-color Folio logo on the default theme,
/// or accent-tinted monochrome Folio mark whenever Dux Matugen is active.
pub fn sync_tray_theme(theme: &OrbitTheme, cx: &mut App) {
    if !cx.has_global::<TrayHandle>() {
        return;
    }
    let next = TrayAppearance::from_theme(theme);
    let (tray, changed) = {
        let handle = cx.global::<TrayHandle>();
        if handle.last_appearance.get() == next {
            return;
        }
        handle.last_appearance.set(next);
        (handle.tray.clone(), true)
    };
    if changed {
        match next.rasterize() {
            Ok(icon) => {
                if let Err(err) = tray.set_icon(icon, cx) {
                    tracing::warn!("failed to update tray icon color: {err}");
                }
            }
            Err(err) => {
                tracing::warn!("failed to rasterize tray icon: {err}");
            }
        }
    }
}

/// Builds and registers the native `gpui-tray` icon (`StatusNotifierItem` / `DBusMenu` on Linux,
/// `Shell_NotifyIconW` on Windows): vanilla 3-color Folio mark by default, or Dux Matugen tinted
/// when Matugen is enabled.
///
/// Failures on headless/minimal desktop environments without a `StatusNotifierWatcher` are logged
/// cleanly so the desktop window remains completely usable.
pub fn install_tray(
    theme: &OrbitTheme,
    cx: &mut App,
    menu_builder: impl Fn(&mut App) -> Vec<MenuItem> + 'static,
) -> bool {
    let init = TrayAppearance::from_theme(theme);
    let icon = match init.rasterize() {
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
                last_appearance: Cell::new(init),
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

/// Tests whether `(px, py)` lies inside a rounded rectangle `[left, left+width] × [top, top+height]`
/// with corner radius `radius`.
fn point_in_rounded_rect(
    px: f32,
    py: f32,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    radius: f32,
) -> bool {
    if px < left || px > left + width || py < top || py > top + height {
        return false;
    }
    let min_x = left + radius;
    let max_x = left + width - radius;
    let min_y = top + radius;
    let max_y = top + height - radius;
    let dx = if px < min_x {
        min_x - px
    } else if px > max_x {
        px - max_x
    } else {
        0.0
    };
    let dy = if py < min_y {
        min_y - py
    } else if py > max_y {
        py - max_y
    } else {
        0.0
    };
    dx * dx + dy * dy <= radius * radius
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

/// Inverse-rotates `(x, y)` around `(cx, cy)` by `-angle_deg` to test shapes in card-local space.
fn inv_rotate(x: f32, y: f32, cx: f32, cy: f32, cos_a: f32, sin_a: f32) -> (f32, f32) {
    let dx = x - cx;
    let dy = y - cy;
    (cx + dx * cos_a + dy * sin_a, cy - dx * sin_a + dy * cos_a)
}

/// Rasterizes the canonical 3-color `AeroNote` "Folio" logo (`assets/aeronote-logo.svg`,
/// `#FF7754` coral, `#FFC243` marigold, `#3D4DE5` cobalt, `#FFFFFF` bookmark notch)
/// into a crisp 64×64 RGBA icon using 4×4 supersampled anti-aliasing.
pub(crate) fn rasterize_aeronote_tray_icon() -> gpui_tray::Result<Icon> {
    const SIZE: u16 = 64;
    const SUB: u8 = 4;
    const SAMPLES: u16 = (SUB as u16) * (SUB as u16);

    const CORAL: (u16, u16, u16) = (0xff, 0x77, 0x54);
    const AMBER: (u16, u16, u16) = (0xff, 0xc2, 0x43);
    const COBALT: (u16, u16, u16) = (0x3d, 0x4d, 0xe5);
    const WHITE: (u16, u16, u16) = (0xff, 0xff, 0xff);

    const NOTCH: &[(f32, f32)] = &[
        (75.0, 12.0),
        (91.0, 12.0),
        (91.0, 44.0),
        (83.0, 38.0),
        (75.0, 44.0),
    ];

    let (c_coral, s_coral) = (
        (-40.0_f32).to_radians().cos(),
        (-40.0_f32).to_radians().sin(),
    );
    let (c_amber, s_amber) = (
        (-12.0_f32).to_radians().cos(),
        (-12.0_f32).to_radians().sin(),
    );
    let (c_cobalt, s_cobalt) = (16.0_f32.to_radians().cos(), 16.0_f32.to_radians().sin());

    let size_usize = usize::from(SIZE);
    let mut rgba = vec![0u8; size_usize * size_usize * 4];
    let scale = 128.0_f32 / f32::from(SIZE);

    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut sum_r = 0u32;
            let mut sum_g = 0u32;
            let mut sum_b = 0u32;
            let mut hits = 0u16;

            for sy in 0..SUB {
                let vy = (f32::from(y) + (f32::from(sy) + 0.5) / f32::from(SUB)) * scale;
                // Invert SVG outer group: translate(64 64) scale(0.92) translate(-61.5 -67.4) translate(3 5)
                let gy = (vy - 64.0) / 0.92 + 67.4 - 5.0;
                for sx in 0..SUB {
                    let vx = (f32::from(x) + (f32::from(sx) + 0.5) / f32::from(SUB)) * scale;
                    let gx = (vx - 64.0) / 0.92 + 61.5 - 3.0;

                    // Front-to-back painter's order matches `assets/aeronote-logo.svg`.
                    let (fx, fy) = inv_rotate(gx, gy, 64.0, 84.0, c_cobalt, s_cobalt);
                    let color = if point_in_rounded_rect(fx, fy, 34.0, 12.0, 70.0, 96.0, 13.0) {
                        if point_in_polygon(fx, fy, NOTCH) {
                            Some(WHITE)
                        } else {
                            Some(COBALT)
                        }
                    } else {
                        let (mx, my) = inv_rotate(gx, gy, 64.0, 84.0, c_amber, s_amber);
                        if point_in_rounded_rect(mx, my, 34.0, 12.0, 70.0, 96.0, 13.0) {
                            Some(AMBER)
                        } else {
                            let (bx, by) = inv_rotate(gx, gy, 64.0, 84.0, c_coral, s_coral);
                            point_in_rounded_rect(bx, by, 34.0, 12.0, 70.0, 96.0, 13.0)
                                .then_some(CORAL)
                        }
                    };

                    if let Some((cr, cg, cb)) = color {
                        sum_r += u32::from(cr);
                        sum_g += u32::from(cg);
                        sum_b += u32::from(cb);
                        hits += 1;
                    }
                }
            }

            if hits > 0 {
                let h = u32::from(hits);
                let alpha = u8::try_from((hits * 255 + SAMPLES / 2) / SAMPLES).unwrap_or(255);
                let idx = (usize::from(y) * size_usize + usize::from(x)) * 4;
                rgba[idx] = u8::try_from((sum_r + h / 2) / h).unwrap_or(255);
                rgba[idx + 1] = u8::try_from((sum_g + h / 2) / h).unwrap_or(255);
                rgba[idx + 2] = u8::try_from((sum_b + h / 2) / h).unwrap_or(255);
                rgba[idx + 3] = alpha;
            }
        }
    }

    Icon::from_rgba(rgba, u32::from(SIZE), u32::from(SIZE)).build()
}

/// Rasterizes the monochrome `AeroNote` "Folio" tray silhouette tinted with `rgb`
/// for Dux Matugen themes using 4×4 supersampled anti-aliasing.
pub(crate) fn rasterize_aeronote_tray_icon_rgb((r, g, b): (u8, u8, u8)) -> gpui_tray::Result<Icon> {
    const SIZE: u16 = 64;
    const SUB: u8 = 4;
    const SAMPLES: u16 = (SUB as u16) * (SUB as u16);

    let mut left_card = vec![(6.0, 48.0)];
    push_quad(&mut left_card, (6.0, 48.0), (4.0, 40.0), (12.0, 38.0));
    left_card.extend_from_slice(&[(17.0, 36.0), (27.0, 93.0)]);

    let mut mid_card = vec![(24.0, 29.0)];
    push_quad(&mut mid_card, (24.0, 29.0), (22.0, 20.0), (31.0, 18.0));
    mid_card.extend_from_slice(&[(42.0, 16.0), (32.0, 81.0)]);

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
