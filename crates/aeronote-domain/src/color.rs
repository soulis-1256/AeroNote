//! Dynamic OKLCH note card colors and golden-angle neighbor separation.

use std::f64::consts::TAU;

use crate::note::NoteSummary;

// Light mode keeps crisp dark text (min WCAG contrast > 12:1 across all hues).
const LIGHT_L: f64 = 0.905;
const LIGHT_C: f64 = 0.058;

// Dark mode keeps crisp light text (min WCAG contrast > 10:1 across all hues).
const DARK_L: f64 = 0.335;
const DARK_C: f64 = 0.055;

// 98 / 256 of a full turn (~137.8 deg) closely approximates the golden angle.
const GOLDEN_STEP: u8 = 98;
const MIN_GAP_PREV1: u8 = 32; // 45 deg from immediate neighbor
const MIN_GAP_PREV2: u8 = 24; // ~34 deg from second-nearest neighbor

/// Circular distance (`0..=128`) between two 8-bit hue slots.
#[must_use]
pub const fn hue_distance(a: u8, b: u8) -> u8 {
    let d = a.abs_diff(b);
    if d <= 128 { d } else { d.wrapping_neg() }
}

/// Adjusts a slice of 8-bit note hue slots in place so adjacent cards (and cards
/// two slots apart, such as vertical neighbors in a 2-column grid) stay visually
/// distinct. Notes keep their default hashed hue whenever it already clears both
/// neighbors; otherwise they pick the best golden-angle offset.
pub fn separate_note_colors(hues: &mut [u8]) {
    let mut prev1: Option<u8> = None;
    let mut prev2: Option<u8> = None;
    let mut prev3: Option<u8> = None;

    for slot in hues.iter_mut() {
        let base = *slot;
        let chosen = match prev1 {
            None => base,
            Some(p1) => {
                let clear_p1 = hue_distance(base, p1) >= MIN_GAP_PREV1;
                let clear_p2 = prev2.is_none_or(|p2| hue_distance(base, p2) >= MIN_GAP_PREV2);
                if clear_p1 && clear_p2 {
                    base
                } else {
                    let mut best = base;
                    let mut best_score = (0u8, 0u8, 0u8);
                    for k in 0u8..5 {
                        let cand = base.wrapping_add(k.wrapping_mul(GOLDEN_STEP));
                        let d1 = hue_distance(cand, p1);
                        let d2 = prev2.map_or(128, |p2| hue_distance(cand, p2));
                        let d3 = prev3.map_or(128, |p3| hue_distance(cand, p3));
                        let pair_min = d1.min(d2);
                        let score = (pair_min, pair_min.min(d3), d1);
                        if score > best_score {
                            best_score = score;
                            best = cand;
                        }
                    }
                    best
                }
            }
        };
        *slot = chosen;
        prev3 = prev2;
        prev2 = prev1;
        prev1 = Some(chosen);
    }
}

/// Applies [`separate_note_colors`] across a list of note summaries in display order.
pub fn separate_summary_colors(notes: &mut [NoteSummary]) {
    let mut hues: Vec<u8> = notes.iter().map(|n| n.color_index).collect();
    separate_note_colors(&mut hues);
    for (note, hue) in notes.iter_mut().zip(hues) {
        note.color_index = hue;
    }
}

fn oklch_to_linear_srgb(l: f64, c: f64, hue_rad: f64) -> (f64, f64, f64) {
    let a = c * hue_rad.cos();
    let b = c * hue_rad.sin();
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let lc = l_ * l_ * l_;
    let mc = m_ * m_ * m_;
    let sc = s_ * s_ * s_;
    (
        4.076_741_662_1 * lc - 3.307_711_591_3 * mc + 0.230_969_929_2 * sc,
        -1.268_438_004_6 * lc + 2.609_757_401_1 * mc - 0.341_319_396_5 * sc,
        -0.004_196_086_3 * lc - 0.703_418_614_7 * mc + 1.707_614_701_0 * sc,
    )
}

fn in_srgb_gamut(r: f64, g: f64, b: f64) -> bool {
    (0.0..=1.0).contains(&r) && (0.0..=1.0).contains(&g) && (0.0..=1.0).contains(&b)
}

fn linear_to_srgb_u8(channel: f64) -> u8 {
    let c = channel.clamp(0.0, 1.0);
    let encoded = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = (encoded.clamp(0.0, 1.0) * 255.0).round() as u8;
    byte
}

/// Converts an 8-bit hue slot (`0..=255`) into a gamut-fitted sRGB note card color
/// for light or dark mode using perceptually uniform OKLCH lightness and chroma.
#[must_use]
pub fn note_tile_rgb(hue_index: u8, dark: bool) -> (u8, u8, u8) {
    let (lightness, chroma) = if dark {
        (DARK_L, DARK_C)
    } else {
        (LIGHT_L, LIGHT_C)
    };
    let hue_rad = (f64::from(hue_index) / 256.0) * TAU;
    let (mut r, mut g, mut b) = oklch_to_linear_srgb(lightness, chroma, hue_rad);
    if !in_srgb_gamut(r, g, b) {
        // Fit chroma into sRGB while preserving exact lightness and hue.
        let mut lo = 0.0;
        let mut hi = chroma;
        for _ in 0..10 {
            let mid = f64::midpoint(lo, hi);
            let (mr, mg, mb) = oklch_to_linear_srgb(lightness, mid, hue_rad);
            if in_srgb_gamut(mr, mg, mb) {
                lo = mid;
                r = mr;
                g = mg;
                b = mb;
            } else {
                hi = mid;
            }
        }
    }
    (
        linear_to_srgb_u8(r),
        linear_to_srgb_u8(g),
        linear_to_srgb_u8(b),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbor_repulsion_keeps_adjacent_and_two_apart_cards_distinct() {
        // Worst case: every note starts with the exact same hashed hue.
        let mut hues = vec![42u8; 32];
        separate_note_colors(&mut hues);
        for window in hues.windows(2) {
            assert!(
                hue_distance(window[0], window[1]) >= MIN_GAP_PREV1,
                "adjacent cards too close: {window:?}"
            );
        }
        for window in hues.windows(3) {
            assert!(
                hue_distance(window[0], window[2]) >= MIN_GAP_PREV2,
                "cards two slots apart too close: {window:?}"
            );
        }
    }

    #[test]
    fn already_well_spaced_hues_keep_their_default_identity() {
        let original = vec![0u8, 96, 192, 48, 144];
        let mut hues = original.clone();
        separate_note_colors(&mut hues);
        assert_eq!(hues, original);
    }

    #[test]
    fn oklch_rgb_spans_distinct_light_and_dark_colors() {
        assert_eq!(note_tile_rgb(0, false), (0xFF, 0xD2, 0xDE));
        assert_eq!(note_tile_rgb(192, false), (0xD4, 0xDF, 0xFF));
        assert_eq!(note_tile_rgb(0, true), (0x4E, 0x2A, 0x35));
        assert_eq!(note_tile_rgb(192, true), (0x2C, 0x35, 0x53));

        for idx in 0..=u8::MAX {
            let light = note_tile_rgb(idx, false);
            let dark = note_tile_rgb(idx, true);
            assert_ne!(light, dark);
            assert!(light.0 > 150 && light.1 > 150 && light.2 > 150);
            assert!(dark.0 < 120 && dark.1 < 120 && dark.2 < 120);
        }
    }
}
