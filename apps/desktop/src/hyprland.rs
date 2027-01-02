//! Dynamic Hyprland window rule and deterministic tray-anchored popover placement controller.
//!
//! Mirrors the proven Hyprland 0.55+/0.57+ Lua (`hyprctl eval`) strategy:
//! - Queries `hyprctl monitors -j` and `hyprctl cursorpos -j` to detect bar edge
//!   (`reserved: [left, top, right, bottom]`) and active monitor geometry.
//! - Deterministically anchors `aeronote-popover` directly beside the system tray icon
//!   (top, bottom, left, right, or floating/auto-hide bars) using the live tray click
//!   coordinate, reusing that remembered coordinate when opened via hotkey or collapsed from Expanded.
//! - Keeps `aeronote-expanded` floating, centered, movable, and resizable with zero extra
//!   Hyprland borders or hyprbars titlebars.
//! - Watches Hyprland `.socket2.sock` to automatically reinstall rules across `hyprctl reload`.

#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::Command;
#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(any(target_os = "linux", test))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(any(target_os = "linux", test))]
use serde::Deserialize;

#[cfg(any(target_os = "linux", test))]
use crate::windows::{COMPACT_HEIGHT, COMPACT_WIDTH, EXPANDED_HEIGHT, EXPANDED_WIDTH};

/// Wayland `app_id` / Hyprland `class` for the Compact Tray Popover window.
pub const POPOVER_APP_ID: &str = "aeronote-popover";
/// Wayland `app_id` / Hyprland `class` for the Expanded window.
pub const EXPANDED_APP_ID: &str = "aeronote-expanded";

#[cfg(any(target_os = "linux", test))]
const EDGE_GAP: i32 = 10;
#[cfg(any(target_os = "linux", test))]
const BAR_BAND: i32 = 56;

#[cfg(any(target_os = "linux", test))]
static EXPANDED_PINNED: AtomicBool = AtomicBool::new(false);

/// Records whether the Expanded window should be pinned across Hyprland workspaces.
pub fn set_expanded_pinned_preference(pinned: bool) {
    #[cfg(any(target_os = "linux", test))]
    EXPANDED_PINNED.store(pinned, Ordering::Relaxed);
    #[cfg(not(any(target_os = "linux", test)))]
    let _ = pinned;
}

#[cfg(any(target_os = "linux", test))]
fn is_expanded_pinned() -> bool {
    EXPANDED_PINNED.load(Ordering::Relaxed)
}

/// Returns `true` when running inside a Hyprland Wayland session.
#[must_use]
pub fn is_hyprland() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Deserialize)]
struct HyprMonitor {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    scale: f64,
    #[serde(default)]
    transform: i32,
    #[serde(default)]
    reserved: [i32; 4], // [left, top, right, bottom]
    #[serde(default)]
    focused: bool,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Deserialize)]
struct HyprCursor {
    x: i32,
    y: i32,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Deserialize)]
struct HyprClient {
    address: String,
    pid: u32,
    #[serde(default)]
    class: String,
    #[serde(default)]
    mapped: bool,
    #[serde(default)]
    tags: Vec<String>,
}

/// Computed tray popover placement result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopoverPlacement {
    /// Target top-left `(x, y)` in Hyprland logical monitor coordinates.
    pub pos: (i32, i32),
    /// Exact tray click coordinate when clicked from the tray icon or bar edge, remembered
    /// so subsequent hotkey opens and collapses from Expanded return to the exact same tray icon.
    pub tray_click_pos: Option<(i32, i32)>,
}

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::cast_possible_truncation)]
fn compact_w_i32() -> i32 {
    COMPACT_WIDTH as i32
}

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::cast_possible_truncation)]
fn compact_h_i32() -> i32 {
    COMPACT_HEIGHT as i32
}

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::cast_possible_truncation)]
fn expanded_w_i32() -> i32 {
    EXPANDED_WIDTH as i32
}

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::cast_possible_truncation)]
fn expanded_h_i32() -> i32 {
    EXPANDED_HEIGHT as i32
}

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::cast_possible_truncation)]
fn logical_size(m: &HyprMonitor) -> (i32, i32) {
    let scale = if m.scale > 0.05 { m.scale } else { 1.0 };
    let (w, h) = if m.transform % 2 == 1 {
        (m.height, m.width)
    } else {
        (m.width, m.height)
    };
    (
        (f64::from(w) / scale).round() as i32,
        (f64::from(h) / scale).round() as i32,
    )
}

#[cfg(any(target_os = "linux", test))]
fn point_in_monitor(pt: (i32, i32), m: &HyprMonitor) -> bool {
    let (lw, lh) = logical_size(m);
    pt.0 >= m.x && pt.0 < m.x + lw && pt.1 >= m.y && pt.1 < m.y + lh
}

#[cfg(any(target_os = "linux", test))]
fn point_near_reserved_bar(pt: (i32, i32), m: &HyprMonitor) -> bool {
    let (lw, lh) = logical_size(m);
    let [r_left, r_top, r_right, r_bottom] = m.reserved;
    let (px, py) = pt;
    (r_top > 0 && py <= m.y + r_top + BAR_BAND)
        || (r_bottom > 0 && py >= m.y + lh - r_bottom - BAR_BAND)
        || (r_left > 0 && px <= m.x + r_left + BAR_BAND)
        || (r_right > 0 && px >= m.x + lw - r_right - BAR_BAND)
}

/// Anchors the popover cleanly beside an exact tray coordinate `(ax, ay)` on `mon`,
/// handling top, bottom, left, right, and floating/auto-hide bars without overlapping the icon.
#[cfg(any(target_os = "linux", test))]
fn place_beside_tray_point(
    pt: (i32, i32),
    mon: &HyprMonitor,
    pop_w: i32,
    pop_h: i32,
) -> (i32, i32) {
    let (lw, lh) = logical_size(mon);
    let [r_left, r_top, r_right, r_bottom] = mon.reserved;
    let min_x = mon.x + r_left + EDGE_GAP;
    let max_x = (mon.x + lw - r_right - pop_w - EDGE_GAP).max(min_x);
    let min_y = mon.y + r_top + EDGE_GAP;
    let max_y = (mon.y + lh - r_bottom - pop_h - EDGE_GAP).max(min_y);
    let (ax, ay) = pt;

    // 1. Prefer the monitor's reserved panel edge when the tray click lies on/near it.
    if r_top > 0 && ay <= mon.y + r_top + BAR_BAND {
        return ((ax - pop_w / 2).clamp(min_x, max_x), min_y);
    }
    if r_bottom > 0 && ay >= mon.y + lh - r_bottom - BAR_BAND {
        return ((ax - pop_w / 2).clamp(min_x, max_x), max_y);
    }
    if r_left > 0 && ax <= mon.x + r_left + BAR_BAND {
        return (min_x, (ay - pop_h / 2).clamp(min_y, max_y));
    }
    if r_right > 0 && ax >= mon.x + lw - r_right - BAR_BAND {
        return (max_x, (ay - pop_h / 2).clamp(min_y, max_y));
    }

    // 2. Floating / auto-hide / overlay bar (no reserved strut): open beside the nearest screen edge.
    let d_top = (ay - mon.y).max(0);
    let d_bottom = (mon.y + lh - ay).max(0);
    let d_left = (ax - mon.x).max(0);
    let d_right = (mon.x + lw - ax).max(0);
    let min_edge = d_top.min(d_bottom).min(d_left).min(d_right);

    if min_edge == d_top {
        (
            (ax - pop_w / 2).clamp(min_x, max_x),
            (ay + EDGE_GAP).clamp(min_y, max_y),
        )
    } else if min_edge == d_bottom {
        (
            (ax - pop_w / 2).clamp(min_x, max_x),
            (ay - pop_h - EDGE_GAP).clamp(min_y, max_y),
        )
    } else if min_edge == d_left {
        (
            (ax + EDGE_GAP).clamp(min_x, max_x),
            (ay - pop_h / 2).clamp(min_y, max_y),
        )
    } else {
        (
            (ax - pop_w - EDGE_GAP).clamp(min_x, max_x),
            (ay - pop_h / 2).clamp(min_y, max_y),
        )
    }
}

/// Pure deterministic placement calculator shared by live Hyprland queries and unit tests.
#[cfg(any(target_os = "linux", test))]
fn compute_placement_from_data(
    monitors: &[HyprMonitor],
    cursor: Option<(i32, i32)>,
    remembered_tray: Option<(i32, i32)>,
    from_tray: bool,
) -> Option<PopoverPlacement> {
    if monitors.is_empty() {
        return None;
    }

    let pop_w = compact_w_i32();
    let pop_h = compact_h_i32();

    // When opened directly from a tray icon click, the live cursor IS the tray icon!
    if from_tray
        && let Some(pt) = cursor
        && let Some(mon) = monitors.iter().find(|m| point_in_monitor(pt, m))
    {
        return Some(PopoverPlacement {
            pos: place_beside_tray_point(pt, mon, pop_w, pop_h),
            tray_click_pos: Some(pt),
        });
    }

    // If the cursor is currently on a reserved bar edge, track that bar position too.
    if let Some(pt) = cursor
        && let Some(mon) = monitors.iter().find(|m| point_in_monitor(pt, m))
        && point_near_reserved_bar(pt, mon)
    {
        return Some(PopoverPlacement {
            pos: place_beside_tray_point(pt, mon, pop_w, pop_h),
            tray_click_pos: Some(pt),
        });
    }

    // Otherwise reuse the last remembered tray icon position if still inside an active monitor.
    if let Some(pt) = remembered_tray
        && let Some(mon) = monitors.iter().find(|m| point_in_monitor(pt, m))
    {
        return Some(PopoverPlacement {
            pos: place_beside_tray_point(pt, mon, pop_w, pop_h),
            tray_click_pos: None,
        });
    }

    // Cold-start fallback (e.g. hotkey before first tray click): deterministically align
    // to the system bar's standard tray corner on the active/focused monitor.
    let mon = cursor
        .and_then(|pt| monitors.iter().find(|m| point_in_monitor(pt, m)))
        .or_else(|| monitors.iter().find(|m| m.focused))
        .unwrap_or(&monitors[0]);

    let (lw, lh) = logical_size(mon);
    let [r_left, r_top, r_right, r_bottom] = mon.reserved;
    let min_x = mon.x + r_left + EDGE_GAP;
    let max_x = (mon.x + lw - r_right - pop_w - EDGE_GAP).max(min_x);
    let min_y = mon.y + r_top + EDGE_GAP;
    let max_y = (mon.y + lh - r_bottom - pop_h - EDGE_GAP).max(min_y);

    let pos = if r_top > 0 && r_bottom == 0 {
        (max_x, min_y)
    } else if r_bottom > 0 && r_top == 0 {
        (max_x, max_y)
    } else if r_left > 0 && r_right == 0 {
        (min_x, max_y)
    } else {
        (max_x, max_y)
    };

    Some(PopoverPlacement {
        pos,
        tray_click_pos: None,
    })
}

/// Builds the Hyprland 0.55+/0.57+ Lua rule string for both `aeronote-popover` and `aeronote-expanded`.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn build_window_rules_lua(popover_pos: Option<(i32, i32)>) -> String {
    build_window_rules_lua_with_expanded_pin(popover_pos, is_expanded_pinned())
}

#[cfg(any(target_os = "linux", test))]
fn build_window_rules_lua_with_expanded_pin(
    popover_pos: Option<(i32, i32)>,
    pin_expanded: bool,
) -> String {
    let pop_w = compact_w_i32();
    let pop_h = compact_h_i32();
    let exp_w = expanded_w_i32();
    let exp_h = expanded_h_i32();
    let move_field = match popover_pos {
        Some((x, y)) => format!(", move = \"{x} {y}\""),
        None => String::new(),
    };
    let exp_pin_field = if pin_expanded { "pin = true, " } else { "" };

    format!(
        "local pop = {{ \
            name = \"aeronote-popover-rule\", \
            match = {{ class = \"^({POPOVER_APP_ID})$\" }}, \
            float = true, \
            pin = true, \
            border_size = 0, \
            rounding = 23, \
            opaque = true, \
            no_blur = true, \
            tag = \"+nobar\", \
            min_size = {{ {pop_w}, {pop_h} }}, \
            max_size = {{ {pop_w}, {pop_h} }}, \
            size = {{ {pop_w}, {pop_h} }}{move_field} \
        }} \
        local exp = {{ \
            name = \"aeronote-expanded-rule\", \
            match = {{ class = \"^({EXPANDED_APP_ID})$\" }}, \
            float = true, \
            {exp_pin_field}\
            center = true, \
            border_size = 0, \
            rounding = 23, \
            opaque = true, \
            no_blur = true, \
            tag = \"+nobar\", \
            size = {{ {exp_w}, {exp_h} }} \
        }} \
        if hl.plugin and hl.plugin.hyprbars then \
            pop[\"hyprbars:no_bar\"] = true \
            exp[\"hyprbars:no_bar\"] = true \
        end \
        hl.window_rule(pop) \
        hl.window_rule(exp)"
    )
}

#[cfg(target_os = "linux")]
fn query_hyprctl_json<T: for<'de> Deserialize<'de>>(subcmd: &str) -> Option<T> {
    let out = Command::new("hyprctl").args([subcmd, "-j"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8(out.stdout).ok()?;
    serde_json::from_str(&raw).ok()
}

#[cfg(target_os = "linux")]
fn eval_hyprctl_lua(lua: &str) {
    let _ = Command::new("hyprctl").args(["eval", lua]).output();
}

/// Queries live Hyprland monitors & cursor to compute the deterministic tray popover position.
#[must_use]
pub fn compute_tray_popover_pos(
    remembered_tray: Option<(i32, i32)>,
    from_tray: bool,
) -> Option<PopoverPlacement> {
    #[cfg(target_os = "linux")]
    {
        if !is_hyprland() {
            return None;
        }
        let monitors: Vec<HyprMonitor> = query_hyprctl_json("monitors")?;
        let cursor = query_hyprctl_json::<HyprCursor>("cursorpos").map(|c| (c.x, c.y));
        compute_placement_from_data(&monitors, cursor, remembered_tray, from_tray)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (remembered_tray, from_tray);
        None
    }
}

/// Installs/updates dynamic Hyprland Lua window rules for Compact Popover and Expanded window.
pub fn install_window_rules(popover_pos: Option<(i32, i32)>) {
    #[cfg(target_os = "linux")]
    {
        if !is_hyprland() {
            return;
        }
        eval_hyprctl_lua(&build_window_rules_lua(popover_pos));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = popover_pos;
    }
}

/// A forced resize can change Hyprland's layout box independently of the GPUI viewport.
/// Correct only our own floating tray without affecting its position or focus.
pub fn restore_popover_size() {
    #[cfg(target_os = "linux")]
    eval_hyprctl_lua(&popover_size_correction(std::process::id()));
}

#[cfg(any(target_os = "linux", test))]
fn popover_size_correction(pid: u32) -> String {
    let width = compact_w_i32();
    let height = compact_h_i32();
    format!(
        "local w = hl.get_window('pid:{pid}') \
         if w and w.mapped and w.floating and w.class == '{POPOVER_APP_ID}' \
            and (w.size.x ~= {width} or w.size.y ~= {height}) then \
           hl.dispatch(hl.dsp.window.resize({{ x = {width}, y = {height}, relative = false, window = w }})) \
         end"
    )
}

/// Polls briefly after mapping `aeronote-popover` and snaps its exact size, tray coordinates,
/// `+nobar` tag, and focus via Hyprland Lua dispatch.
pub fn snap_popover_window_async(pos: (i32, i32), tokio: &tokio::runtime::Handle) {
    #[cfg(target_os = "linux")]
    {
        if !is_hyprland() {
            return;
        }
        tokio.spawn_blocking(move || {
            let my_pid = std::process::id();
            let (nx, ny) = pos;
            let pop_w = compact_w_i32();
            let pop_h = compact_h_i32();
            for _ in 0..35 {
                if let Some(clients) = query_hyprctl_json::<Vec<HyprClient>>("clients")
                    && let Some(win) = clients
                        .into_iter()
                        .find(|c| c.pid == my_pid && c.mapped && c.class == POPOVER_APP_ID)
                {
                    let needs_tag = !win.tags.iter().any(|t| t.trim_end_matches('*') == "nobar");
                    if needs_tag {
                        install_window_rules(Some(pos));
                    }
                    let tag_prefix = if needs_tag {
                        "pcall(function() hl.dispatch(hl.dsp.window.tag({ tag = \"+nobar\", window = w })) end) \
                         pcall(function() hl.dispatch(hl.dsp.window.tag({ tag = \"+aeronotereapply\", window = w })) end) \
                         pcall(function() hl.dispatch(hl.dsp.window.tag({ tag = \"-aeronotereapply\", window = w })) end) "
                    } else {
                        ""
                    };
                    let lua = format!(
                        "local w = hl.get_window(\"address:{}\") \
                         if w then \
                           {tag_prefix}\
                           pcall(function() hl.dispatch(hl.dsp.window.resize({{ x = {pop_w}, y = {pop_h}, window = w }})) end) \
                           pcall(function() hl.dispatch(hl.dsp.window.move({{ x = {nx}, y = {ny}, window = w }})) end) \
                           pcall(function() hl.dispatch(hl.dsp.focus({{ window = w }})) end) \
                         end",
                        win.address
                    );
                    eval_hyprctl_lua(&lua);
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pos, tokio);
    }
}

/// Updates the Hyprland expanded-window pin rule and immediately applies the pin state
/// to any currently open `aeronote-expanded` window belonging to this process.
pub fn apply_expanded_pinned_async(pinned: bool, tokio: &tokio::runtime::Handle) {
    set_expanded_pinned_preference(pinned);
    #[cfg(target_os = "linux")]
    {
        if !is_hyprland() {
            return;
        }
        tokio.spawn_blocking(move || {
            install_window_rules(None);
            let my_pid = std::process::id();
            let desired = if pinned { "true" } else { "false" };
            if let Some(clients) = query_hyprctl_json::<Vec<HyprClient>>("clients") {
                for win in clients
                    .into_iter()
                    .filter(|c| c.pid == my_pid && c.mapped && c.class == EXPANDED_APP_ID)
                {
                    let lua = format!(
                        "local w = hl.get_window(\"address:{}\") \
                         if w and w.floating and (not not w.pinned) ~= {desired} then \
                           pcall(function() hl.dispatch(hl.dsp.window.pin({{ window = w }})) end) \
                         end",
                        win.address
                    );
                    eval_hyprctl_lua(&lua);
                }
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = tokio;
    }
}

/// Ensures a freshly mapped `aeronote-expanded` window receives `+nobar`, configured pin state,
/// and focus on Hyprland.
pub fn ensure_expanded_window_async(tokio: &tokio::runtime::Handle) {
    #[cfg(target_os = "linux")]
    {
        if !is_hyprland() {
            return;
        }
        let desired = if is_expanded_pinned() {
            "true"
        } else {
            "false"
        };
        tokio.spawn_blocking(move || {
            let my_pid = std::process::id();
            for _ in 0..35 {
                if let Some(clients) = query_hyprctl_json::<Vec<HyprClient>>("clients")
                    && let Some(win) = clients
                        .into_iter()
                        .find(|c| c.pid == my_pid && c.mapped && c.class == EXPANDED_APP_ID)
                {
                    let needs_tag = !win.tags.iter().any(|t| t.trim_end_matches('*') == "nobar");
                    if needs_tag {
                        install_window_rules(None);
                    }
                    let tag_prefix = if needs_tag {
                        "pcall(function() hl.dispatch(hl.dsp.window.tag({ tag = \"+nobar\", window = w })) end) \
                         pcall(function() hl.dispatch(hl.dsp.window.tag({ tag = \"+aeronotereapply\", window = w })) end) \
                         pcall(function() hl.dispatch(hl.dsp.window.tag({ tag = \"-aeronotereapply\", window = w })) end) "
                    } else {
                        ""
                    };
                    let lua = format!(
                        "local w = hl.get_window(\"address:{}\") \
                         if w then \
                           {tag_prefix}\
                           if w.floating and (not not w.pinned) ~= {desired} then \
                             pcall(function() hl.dispatch(hl.dsp.window.pin({{ window = w }})) end) \
                           end \
                           pcall(function() hl.dispatch(hl.dsp.focus({{ window = w }})) end) \
                         end",
                        win.address
                    );
                    eval_hyprctl_lua(&lua);
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = tokio;
    }
}

#[cfg(target_os = "linux")]
fn hyprland_socket2_path() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(runtime.join("hypr").join(sig).join(".socket2.sock"))
}

/// Spawns a background watcher on Hyprland `.socket2.sock` so dynamic `AeroNote` floating/nobar
/// rules are automatically reinstalled whenever the user runs `hyprctl reload`.
pub fn spawn_rule_watcher(tokio: &tokio::runtime::Handle) {
    #[cfg(target_os = "linux")]
    {
        if !is_hyprland() {
            return;
        }
        let handle = Arc::new(tokio.clone());
        tokio.spawn(async move {
            let _ = tokio::task::spawn_blocking(|| install_window_rules(None)).await;

            let Some(sock_path) = hyprland_socket2_path() else {
                return;
            };
            loop {
                match tokio::net::UnixStream::connect(&sock_path).await {
                    Ok(stream) => {
                        use tokio::io::{AsyncBufReadExt, BufReader};
                        let mut lines = BufReader::new(stream).lines();
                        while let Ok(Some(line)) = lines.next_line().await {
                            let trimmed = line.trim();
                            if trimmed == "configreloaded"
                                || trimmed.starts_with("configreloaded>>")
                            {
                                let _ = handle.spawn_blocking(|| install_window_rules(None)).await;
                            } else if let Some(rest) = trimmed.strip_prefix("openwindow>>") {
                                let mut parts = rest.splitn(4, ',');
                                let addr = parts.next();
                                let _ws = parts.next();
                                let class = parts.next();
                                if matches!(class, Some(POPOVER_APP_ID | EXPANDED_APP_ID))
                                    && let Some(addr) = addr.map(ToOwned::to_owned)
                                {
                                    let _ = handle
                                        .spawn_blocking(move || {
                                            let lua = format!(
                                                "local w = hl.get_window(\"address:0x{addr}\") \
                                                 if w then \
                                                   pcall(function() hl.dispatch(hl.dsp.window.tag({{ tag = \"+nobar\", window = w }})) end) \
                                                 end"
                                            );
                                            eval_hyprctl_lua(&lua);
                                        })
                                        .await;
                                }
                            }
                        }
                    }
                    Err(_) => {
                        if !is_hyprland() {
                            return;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = tokio;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_compact_popover_above_bottom_bar_and_tracks_tray_cursor() {
        let monitors = vec![HyprMonitor {
            x: 1080,
            y: 429,
            width: 2560,
            height: 1440,
            scale: 1.0,
            transform: 0,
            reserved: [0, 0, 0, 50],
            focused: true,
        }];

        // Clicking tray icon on bottom bar near x=3400, y=1850
        let res = compute_placement_from_data(&monitors, Some((3400, 1850)), None, true)
            .expect("placement");
        // Monitor right edge = 1080 + 2560 = 3640 -> max_x = 3640 - 396 - 10 = 3234
        // Monitor bottom = 429 + 1440 = 1869 -> max_y = 1869 - 50 - 550 - 10 = 1259
        assert_eq!(res.pos, (3202, 1259));
        assert_eq!(res.tray_click_pos, Some((3400, 1850)));

        // Collapsing from Expanded when cursor is in center of screen reuses remembered tray X!
        let collapsed =
            compute_placement_from_data(&monitors, Some((2000, 1000)), res.tray_click_pos, false)
                .expect("collapsed placement");
        assert_eq!(collapsed.pos, (3202, 1259));
        assert_eq!(collapsed.tray_click_pos, None);
    }

    #[test]
    fn places_compact_popover_below_top_bar_when_top_reserved() {
        let monitors = vec![HyprMonitor {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale: 1.0,
            transform: 0,
            reserved: [0, 38, 0, 0],
            focused: true,
        }];

        let res = compute_placement_from_data(&monitors, Some((900, 500)), None, false)
            .expect("placement");
        // max_x = 1920 - 396 - 10 = 1514, min_y = 38 + 10 = 48
        assert_eq!(res.pos, (1514, 48));
    }

    #[test]
    fn places_compact_popover_beside_vertical_and_floating_bars() {
        // Left vertical bar
        let left_bar = vec![HyprMonitor {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale: 1.0,
            transform: 0,
            reserved: [48, 0, 0, 0],
            focused: true,
        }];
        let left_click = compute_placement_from_data(&left_bar, Some((24, 900)), None, true)
            .expect("left bar placement");
        // min_x = 48 + 10 = 58, max_y = 1080 - 550 - 10 = 520 -> (900 - 275) clamped to 520
        assert_eq!(left_click.pos, (58, 520));
        assert_eq!(left_click.tray_click_pos, Some((24, 900)));

        // Floating/overlay top-left tray icon with zero reserved zone
        let floating = vec![HyprMonitor {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale: 1.0,
            transform: 0,
            reserved: [0, 0, 0, 0],
            focused: true,
        }];
        let float_click = compute_placement_from_data(&floating, Some((160, 24)), None, true)
            .expect("floating bar placement");
        assert_eq!(float_click.pos, (10, 34));
        assert_eq!(float_click.tray_click_pos, Some((160, 24)));
    }

    #[test]
    fn only_compact_is_constrained_before_mapping() {
        for pos in [None, Some((3202, 1259))] {
            let lua = build_window_rules_lua(pos);
            let (tray, expanded) = lua
                .split_once("local exp =")
                .expect("lua rules should contain expanded block");
            for key in ["min_size", "max_size"] {
                assert!(tray.contains(&format!("{key} = {{ 396, 550 }}")));
                assert!(!expanded.contains(key));
            }
        }
        let correction = popover_size_correction(42);
        assert!(correction.contains("pid:42"));
        assert!(correction.contains("w.mapped and w.floating and w.class == 'aeronote-popover'"));
        assert!(correction.contains("relative = false"));
        assert!(!correction.contains("focus") && !correction.contains("move"));
    }

    #[test]
    fn lua_window_rules_cover_popover_and_expanded() {
        let lua_unpinned = build_window_rules_lua_with_expanded_pin(Some((3202, 1259)), false);
        assert!(lua_unpinned.contains("aeronote-popover"));
        assert!(lua_unpinned.contains("aeronote-expanded"));
        assert!(lua_unpinned.contains("move = \"3202 1259\""));
        assert!(lua_unpinned.contains("hyprbars:no_bar"));
        assert!(lua_unpinned.contains("float = true"));
        assert!(lua_unpinned.contains("center = true"));
        let (tray_u, exp_u) = lua_unpinned.split_once("local exp =").expect("exp block");
        assert!(tray_u.contains("pin = true"));
        assert!(!exp_u.contains("pin = true"));

        let lua_pinned = build_window_rules_lua_with_expanded_pin(None, true);
        let (tray_p, exp_p) = lua_pinned.split_once("local exp =").expect("exp block");
        assert!(tray_p.contains("pin = true"));
        assert!(exp_p.contains("pin = true"));
    }
}
