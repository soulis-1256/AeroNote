use gpui::{App, Hsla, Rgba, SharedString, rgb, rgba};
use gpui_component::theme::{Theme, ThemeMode};

/// Bundled SIL OFL 1.1 font family names (`Space Grotesk` for the brand wordmark,
/// `Inter` for crisp UI/headings/prose, `DM Mono` for code).
pub const FONT_BRAND: &str = "Space Grotesk";
pub const FONT_DISPLAY: &str = "Inter";
pub const FONT_UI: &str = "Inter";
pub const FONT_MONO: &str = "DM Mono";

/// Exact Orbit Light & Dark palette tokens.
///
/// Hard invariant: ZERO gradients anywhere - every surface, tile, pill, and button is
/// rendered with flat solid Orbit colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbitTheme {
    pub surface: Hsla,
    pub panel: Hsla,
    pub soft: Hsla,
    pub select: Hsla,
    pub vault_strip: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub line: Hsla,
    pub frame: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub on_accent: Hsla,
    pub good: Hsla,
    pub leaf: Hsla,
    pub forest: Hsla,
    pub code_bg: Hsla,
    pub warn: Hsla,
    pub warn_bg: Hsla,
    pub warn_border: Hsla,
    pub danger: Hsla,
    pub danger_bg: Hsla,
    pub hover: Hsla,
    pub scrim: Hsla,
    pub tag_blue: Hsla,
    pub tag_pink: Hsla,
    pub tag_violet: Hsla,
    pub tag_yellow: Hsla,
    pub code_key: Hsla,
    pub code_value: Hsla,
    pub code_command: Hsla,
    pub code_identifier: Hsla,
    pub tiles: [Hsla; 5],
}

/// Color-matched surface/border/text tokens for one side of the A/B conflict picker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChoiceColors {
    pub bg: Hsla,
    pub bg_selected: Hsla,
    pub border: Hsla,
    pub fg: Hsla,
}

impl OrbitTheme {
    /// Theme-independent Cool Blue tokens for Side A (`Current`) in conflict comparison,
    /// staying visually distinct from Side B and never turning into git-diff red under Matugen.
    #[must_use]
    pub fn conflict_current_colors(dark: bool) -> ChoiceColors {
        if dark {
            ChoiceColors {
                bg: rgba(0x3b6e_e824).into(),
                bg_selected: rgba(0x3b6e_e847).into(),
                border: rgba(0x9bb8_ff8c).into(),
                fg: rgb(0x009b_b8ff).into(),
            }
        } else {
            ChoiceColors {
                bg: rgb(0x00ea_f0ff).into(),
                bg_selected: rgb(0x00d7_e2ff).into(),
                border: rgb(0x005d_7ce0).into(),
                fg: rgb(0x0025_45b7).into(),
            }
        }
    }

    /// Theme-independent Warm Amber tokens for Side B (`Other`) in conflict comparison,
    /// pairing colorblind-safely with Side A's Blue without looking like git-diff green.
    #[must_use]
    pub fn conflict_other_colors(dark: bool) -> ChoiceColors {
        if dark {
            ChoiceColors {
                bg: rgba(0xf3be_801f).into(),
                bg_selected: rgba(0xf3be_8040).into(),
                border: rgba(0xf3be_808c).into(),
                fg: rgb(0x00f3_be80).into(),
            }
        } else {
            ChoiceColors {
                bg: rgb(0x00ff_f3e4).into(),
                bg_selected: rgb(0x00ff_e4c2).into(),
                border: rgb(0x00d0_8834).into(),
                fg: rgb(0x0088_4506).into(),
            }
        }
    }

    /// Flat Orbit tonal colors for device slot `device_index` (`0`, `1`, `2`, `3+`) in N-way inline conflict resolution.
    #[must_use]
    pub fn conflict_device_colors(device_index: u32, dark: bool) -> ChoiceColors {
        match device_index % 4 {
            0 => Self::conflict_current_colors(dark),
            1 => Self::conflict_other_colors(dark),
            2 => {
                if dark {
                    ChoiceColors {
                        bg: rgba(0x86dc_be1f).into(),
                        bg_selected: rgba(0x86dc_be3d).into(),
                        border: rgba(0x86dc_be88).into(),
                        fg: rgb(0x0086_dcbe).into(),
                    }
                } else {
                    ChoiceColors {
                        bg: rgb(0x00e7_f6ef).into(),
                        bg_selected: rgb(0x00d2_eee1).into(),
                        border: rgb(0x0033_876d).into(),
                        fg: rgb(0x0014_6951).into(),
                    }
                }
            }
            _ => {
                if dark {
                    ChoiceColors {
                        bg: rgba(0xd9c4_ff1f).into(),
                        bg_selected: rgba(0xd9c4_ff3d).into(),
                        border: rgba(0xd9c4_ff88).into(),
                        fg: rgb(0x00d9_c4ff).into(),
                    }
                } else {
                    ChoiceColors {
                        bg: rgb(0x00f2_ecfc).into(),
                        bg_selected: rgb(0x00e4_d9f9).into(),
                        border: rgb(0x0080_5ec2).into(),
                        fg: rgb(0x0063_40a1).into(),
                    }
                }
            }
        }
    }

    /// Returns the exact Orbit Light or Dark palette.
    #[must_use]
    pub fn resolve(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    /// Exact `:root` light palette.
    #[must_use]
    pub fn light() -> Self {
        Self {
            surface: rgb(0x00fd_fdff).into(),
            panel: rgb(0x00ed_f0fb).into(),
            soft: rgb(0x00e6_e9f8).into(),
            select: rgb(0x00db_e0ff).into(),
            vault_strip: rgb(0x00d3_d9ff).into(),
            ink: rgb(0x0017_1b36).into(),
            muted: rgb(0x0068_6e8a).into(),
            line: rgb(0x00dc_e0ef).into(),
            frame: rgb(0x00d4_d7e3).into(),
            accent: rgb(0x0035_45d8).into(),
            accent_hover: rgb(0x002d_3bc2).into(),
            on_accent: rgb(0x00ff_ffff).into(),
            good: rgb(0x0014_6951).into(),
            leaf: rgb(0x00da_f2e7).into(),
            forest: rgb(0x0020_554a).into(),
            code_bg: rgb(0x00ec_edf6).into(),
            warn: rgb(0x0088_4506).into(),
            warn_bg: rgba(0x8845_0616).into(),
            warn_border: rgba(0x8845_0640).into(),
            danger: rgb(0x00b3_213a).into(),
            danger_bg: rgba(0xb321_3a1c).into(),
            hover: rgba(0x171b_3612).into(),
            scrim: rgba(0x1112_2266).into(),
            tag_blue: rgb(0x0025_45b7).into(),
            tag_pink: rgb(0x0087_2259).into(),
            tag_violet: rgb(0x0063_40a1).into(),
            tag_yellow: rgb(0x0077_5000).into(),
            code_key: rgb(0x006e_35ac).into(),
            code_value: rgb(0x0097_4105).into(),
            code_command: rgb(0x0007_655b).into(),
            code_identifier: rgb(0x0018_539a).into(),
            tiles: [
                rgb(0x00d9_defe).into(), // --tile0
                rgb(0x00ff_df8a).into(), // --tile1
                rgb(0x00c1_edd3).into(), // --tile2
                rgb(0x00ff_c3b5).into(), // --tile3
                rgb(0x00e6_d2fb).into(), // --tile4
            ],
        }
    }

    /// Exact `:root[data-mode=dark]` palette.
    #[must_use]
    pub fn dark() -> Self {
        Self {
            surface: rgb(0x0018_1a2b).into(),
            panel: rgb(0x0020_2338).into(),
            soft: rgb(0x002b_304b).into(),
            select: rgb(0x0036_3d76).into(),
            vault_strip: rgb(0x002c_3366).into(),
            ink: rgb(0x00ef_f1ff).into(),
            muted: rgb(0x00b1_b8d5).into(),
            line: rgb(0x0035_3956).into(),
            frame: rgb(0x0041_4664).into(),
            accent: rgb(0x00a9_b3ff).into(),
            accent_hover: rgb(0x00be_c6ff).into(),
            on_accent: rgb(0x0014_193e).into(),
            good: rgb(0x0086_dcbe).into(),
            leaf: rgb(0x0022_493f).into(),
            forest: rgb(0x00af_f5dc).into(),
            code_bg: rgb(0x0022_263a).into(),
            warn: rgb(0x00f3_be80).into(),
            warn_bg: rgba(0xf3be_8018).into(),
            warn_border: rgba(0xf3be_8044).into(),
            danger: rgb(0x00ff_949f).into(),
            danger_bg: rgba(0xff94_9f22).into(),
            hover: rgba(0xeff1_ff14).into(),
            scrim: rgba(0x0607_10a1).into(),
            tag_blue: rgb(0x00b4_d4ff).into(),
            tag_pink: rgb(0x00ff_b6d6).into(),
            tag_violet: rgb(0x00d9_c4ff).into(),
            tag_yellow: rgb(0x00ff_df91).into(),
            code_key: rgb(0x00c8_a9ff).into(),
            code_value: rgb(0x00f8_bc83).into(),
            code_command: rgb(0x008d_dccc).into(),
            code_identifier: rgb(0x0093_c5fc).into(),
            tiles: [
                rgb(0x0037_3b65).into(), // --tile0
                rgb(0x0063_5130).into(), // --tile1
                rgb(0x0024_4c42).into(), // --tile2
                rgb(0x0068_3e42).into(), // --tile3
                rgb(0x0051_3960).into(), // --tile4
            ],
        }
    }

    /// Returns the solid Orbit tile color (`--tile0..4`) for a deterministic tile index.
    #[must_use]
    pub const fn tile(&self, index: u8) -> Hsla {
        self.tiles[(index as usize) % 5]
    }

    /// Returns the subtle card pill background (`color-mix(surface 52%, transparent)`).
    #[must_use]
    pub fn card_tag_bg(&self) -> Hsla {
        let mut c = self.surface;
        c.a = 0.54;
        c
    }

    /// Returns the subtle tag color.
    #[must_use]
    pub fn tag_fg(&self, tag: &str) -> Hsla {
        match tag {
            "linux" | "dev" => self.tag_violet,
            "config" | "work" | "travel" => self.tag_blue,
            "personal" | "journal" | "finance" => self.good,
            "books" => self.tag_yellow,
            "ideas" | "design" => self.tag_pink,
            _ => self.accent,
        }
    }
}

/// Synchronizes `gpui-component`'s global `Theme` tokens to the exact Orbit palette and fonts
/// so `Input`, `Textarea`, and `Editor` controls blend seamlessly with Orbit.
pub fn sync_gpui_component_theme(dark: bool, cx: &mut App) {
    apply_palette(dark, &OrbitTheme::resolve(dark), cx);
}

pub fn apply_palette(dark: bool, orbit: &OrbitTheme, cx: &mut App) {
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);

    let theme = Theme::global_mut(cx);
    theme.font_family = SharedString::from(FONT_UI);
    theme.mono_font_family = SharedString::from(FONT_MONO);
    theme.colors.background = orbit.surface;
    theme.colors.foreground = orbit.ink;
    theme.colors.muted = orbit.panel;
    theme.colors.muted_foreground = orbit.muted;
    theme.colors.border = orbit.line;
    theme.colors.input = orbit.line;
    theme.colors.ring = orbit.accent;
    theme.colors.caret = orbit.accent;
    theme.colors.primary = orbit.accent;
    theme.colors.primary_foreground = orbit.on_accent;
    theme.colors.secondary = orbit.panel;
    theme.colors.secondary_foreground = orbit.ink;
    theme.colors.accent = orbit.select;
    theme.colors.accent_foreground = orbit.ink;
    theme.colors.selection = {
        let mut s = orbit.accent;
        s.a = 0.28;
        s
    };
    theme.colors.popover = orbit.surface;
    theme.colors.popover_foreground = orbit.ink;

    crate::tray::sync_tray_theme(orbit, cx);
}

/// Linearly blends two `Hsla` colors in premultiplied RGBA space (`t` clamped to `0.0..=1.0`).
///
/// Unlike GPUI's default `Hsla::interpolate` (which interpolates hue around the HSL wheel and
/// can flash unrelated rainbow hues between low-alpha or opposite-hue colors such as Matugen
/// `primary_container` and neutral `hover`), premultiplied RGBA mixing transitions monotonically
/// along a straight line with zero hue-sweep artifacts.
#[must_use]
pub fn mix_hsla(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return from;
    }
    if t >= 1.0 {
        return to;
    }
    let a = from.to_rgb();
    let b = to.to_rgb();
    let alpha = a.a + (b.a - a.a) * t;
    if alpha <= 1e-5 {
        return gpui::transparent_black();
    }
    let pr = a.r * a.a + (b.r * b.a - a.r * a.a) * t;
    let pg = a.g * a.a + (b.g * b.a - a.g * a.a) * t;
    let pb = a.b * a.a + (b.b * b.a - a.b * a.a) * t;
    Rgba {
        r: (pr / alpha).clamp(0.0, 1.0),
        g: (pg / alpha).clamp(0.0, 1.0),
        b: (pb / alpha).clamp(0.0, 1.0),
        a: alpha.clamp(0.0, 1.0),
    }
    .into()
}

/// Dux regenerates this Matugen palette on wallpaper, accent and mode changes.
pub fn dux_palette() -> Option<(bool, OrbitTheme)> {
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
        })?;
    let raw = std::fs::read(dir.join("dms/dms-colors.json")).ok()?;
    let data: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let mode = data["mode"].as_str()?;
    let colors = &data["colors"][mode];
    let color = |name: &str| -> Option<Hsla> {
        let hex = colors[name].as_str()?.strip_prefix('#')?;
        if hex.len() != 6 {
            return None;
        }
        Some(rgb(u32::from_str_radix(hex, 16).ok()?).into())
    };
    let dark = mode == "dark";
    let mut theme = OrbitTheme::resolve(dark);
    theme.surface = color("surface")?;
    theme.panel = color("surface_container")?;
    theme.soft = color("surface_container_high")?;
    theme.select = color("primary_container")?;
    theme.vault_strip = theme.select;
    theme.ink = color("on_surface")?;
    theme.muted = color("on_surface_variant")?;
    theme.line = color("outline_variant")?;
    theme.frame = theme.line;
    theme.accent = color("primary")?;
    theme.on_accent = color("on_primary")?;
    theme.accent_hover = theme.accent;
    theme.accent_hover.l = (theme.accent.l * 0.9).min(1.0);
    theme.hover = theme.ink.opacity(if dark { 0.08 } else { 0.07 });
    theme.code_bg = theme.panel;
    // Intentionally preserve `OrbitTheme::resolve(dark).tiles` so notes keep their
    // 5 distinct categorical colors even when Dux Matugen tints the app chrome.
    Some((dark, theme))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_hsla_avoids_blue_hue_flash_between_warm_select_and_hover() {
        let warm_select: Hsla = rgb(0x005c_3b1e).into();
        let blue_hover: Hsla = rgba(0xeff1_ff14).into();
        let mid = mix_hsla(warm_select, blue_hover, 0.5).to_rgb();
        // Warm amber-brown fading toward subtle light overlay must keep r > b at midpoint
        // (whereas HSL interpolation swings through high-saturation blue/cyan).
        assert!(
            mid.r > mid.b,
            "expected monotonic warm blend without blue flash, got {mid:?}"
        );
    }

    #[test]
    fn mix_hsla_preserves_target_color_when_fading_in_from_transparent() {
        let target: Hsla = rgb(0x00d9_7706).into();
        let clear = gpui::transparent_black();
        let mid = mix_hsla(clear, target, 0.5).to_rgb();
        let dst = target.to_rgb();
        assert!((mid.r - dst.r).abs() < 0.01);
        assert!((mid.g - dst.g).abs() < 0.01);
        assert!((mid.b - dst.b).abs() < 0.01);
        assert!((mid.a - 0.5).abs() < 0.01);
    }
}
