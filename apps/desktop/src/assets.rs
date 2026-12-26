use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};

// Bundled static SIL OFL 1.1 fonts (Space Grotesk for the brand wordmark,
// Inter for UI/headings/prose, DM Mono for code).
const FONT_BRAND_BOLD: &[u8] = include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf");
const FONT_INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const FONT_INTER_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
const FONT_INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const FONT_INTER_BOLD: &[u8] = include_bytes!("../assets/fonts/Inter-Bold.ttf");
const FONT_MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/DMMono-Regular.ttf");
const FONT_MONO_MEDIUM: &[u8] = include_bytes!("../assets/fonts/DMMono-Medium.ttf");

/// Registers all bundled OFL fonts with GPUI's text system at startup.
pub fn register_bundled_fonts(cx: &App) {
    let fonts = vec![
        Cow::Borrowed(FONT_BRAND_BOLD),
        Cow::Borrowed(FONT_INTER_REGULAR),
        Cow::Borrowed(FONT_INTER_MEDIUM),
        Cow::Borrowed(FONT_INTER_SEMIBOLD),
        Cow::Borrowed(FONT_INTER_BOLD),
        Cow::Borrowed(FONT_MONO_REGULAR),
        Cow::Borrowed(FONT_MONO_MEDIUM),
    ];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        tracing::warn!("failed to register bundled OFL fonts: {err}");
    }
}

/// Asset source supplying official Lucide 24×24 stroke SVG icons (ISC license,
/// `apps/desktop/assets/icons/LICENSE-LUCIDE`) and the canonical `AeroNote` brand mark.
#[derive(Debug, Clone, Copy, Default)]
pub struct OrbitAssets;

impl AssetSource for OrbitAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == "icons/aeronote-mark.svg" {
            return Ok(Some(Cow::Borrowed(AERONOTE_MARK_SVG.as_bytes())));
        }
        if let Some(name) = path
            .strip_prefix("icons/")
            .and_then(|rest| rest.strip_suffix(".svg"))
            && let Some(bytes) = lucide_icon_bytes(name)
        {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        Ok(None)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path == "icons" {
            let mut items: Vec<SharedString> = ICON_NAMES
                .iter()
                .map(|n| SharedString::from(format!("icons/{n}.svg")))
                .collect();
            items.push(SharedString::from("icons/aeronote-mark.svg"));
            return Ok(items);
        }
        Ok(Vec::new())
    }
}

/// Canonical `AeroNote` "Folio" brand mark (`currentColor`, `viewBox="0 0 128 128"`).
const AERONOTE_MARK_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 128 128" fill="currentColor"><path d="M6 48Q4 40 12 38L17 36 27 93ZM24 29Q22 20 31 18L42 16 32 81ZM52 18Q54 7 65 9L91 14 85 45 96 39 103 48 109 17 113 18Q124 20 122 31L108 110Q106 121 95 119L49 111Q38 109 40 98Z"/></svg>"#;

const ICON_NAMES: &[&str] = &[
    "archive",
    "arrow",
    "backspace",
    "bold",
    "check",
    "clock",
    "close",
    "code",
    "collapse",
    "copy",
    "done",
    "down",
    "download",
    "expand",
    "eye",
    "file",
    "filter",
    "finger",
    "folder",
    "grid",
    "heading",
    "image",
    "info",
    "italic",
    "left",
    "list",
    "list-ordered",
    "lock",
    "mcp",
    "md",
    "monitor",
    "moon",
    "more",
    "palette",
    "pencil",
    "phone",
    "pin",
    "plus",
    "previous",
    "qr",
    "quote",
    "restore",
    "right",
    "search",
    "select",
    "server",
    "settings",
    "shield",
    "strike",
    "studio",
    "sun",
    "sync",
    "tag",
    "tasks",
    "terminal",
    "trash",
    "tray",
    "unlock",
    "up",
    "warning",
    "wifi",
];

/// Returns embedded official Lucide 24×24 SVG bytes for every canonical `AeroNote` icon.
#[must_use]
pub const fn lucide_icon_bytes(name: &str) -> Option<&'static [u8]> {
    Some(match name.as_bytes() {
        b"archive" => include_bytes!("../assets/icons/archive.svg"),
        b"arrow" => include_bytes!("../assets/icons/arrow.svg"),
        b"backspace" => include_bytes!("../assets/icons/backspace.svg"),
        b"bold" => include_bytes!("../assets/icons/bold.svg"),
        b"check" => include_bytes!("../assets/icons/check.svg"),
        b"clock" => include_bytes!("../assets/icons/clock.svg"),
        b"close" => include_bytes!("../assets/icons/close.svg"),
        b"code" => include_bytes!("../assets/icons/code.svg"),
        b"collapse" => include_bytes!("../assets/icons/collapse.svg"),
        b"copy" => include_bytes!("../assets/icons/copy.svg"),
        b"done" => include_bytes!("../assets/icons/done.svg"),
        b"down" => include_bytes!("../assets/icons/down.svg"),
        b"download" => include_bytes!("../assets/icons/download.svg"),
        b"expand" => include_bytes!("../assets/icons/expand.svg"),
        b"eye" => include_bytes!("../assets/icons/eye.svg"),
        b"file" => include_bytes!("../assets/icons/file.svg"),
        b"filter" => include_bytes!("../assets/icons/filter.svg"),
        b"finger" => include_bytes!("../assets/icons/finger.svg"),
        b"folder" => include_bytes!("../assets/icons/folder.svg"),
        b"grid" => include_bytes!("../assets/icons/grid.svg"),
        b"heading" => include_bytes!("../assets/icons/heading.svg"),
        b"image" => include_bytes!("../assets/icons/image.svg"),
        b"info" => include_bytes!("../assets/icons/info.svg"),
        b"italic" => include_bytes!("../assets/icons/italic.svg"),
        b"left" => include_bytes!("../assets/icons/left.svg"),
        b"list" => include_bytes!("../assets/icons/list.svg"),
        b"list-ordered" => include_bytes!("../assets/icons/list-ordered.svg"),
        b"lock" => include_bytes!("../assets/icons/lock.svg"),
        b"mcp" => include_bytes!("../assets/icons/mcp.svg"),
        b"md" => include_bytes!("../assets/icons/md.svg"),
        b"monitor" => include_bytes!("../assets/icons/monitor.svg"),
        b"moon" => include_bytes!("../assets/icons/moon.svg"),
        b"more" => include_bytes!("../assets/icons/more.svg"),
        b"palette" => include_bytes!("../assets/icons/palette.svg"),
        b"pencil" => include_bytes!("../assets/icons/pencil.svg"),
        b"phone" => include_bytes!("../assets/icons/phone.svg"),
        b"pin" => include_bytes!("../assets/icons/pin.svg"),
        b"plus" => include_bytes!("../assets/icons/plus.svg"),
        b"previous" => include_bytes!("../assets/icons/previous.svg"),
        b"qr" => include_bytes!("../assets/icons/qr.svg"),
        b"quote" => include_bytes!("../assets/icons/quote.svg"),
        b"restore" => include_bytes!("../assets/icons/restore.svg"),
        b"right" => include_bytes!("../assets/icons/right.svg"),
        b"search" => include_bytes!("../assets/icons/search.svg"),
        b"select" => include_bytes!("../assets/icons/select.svg"),
        b"server" => include_bytes!("../assets/icons/server.svg"),
        b"settings" => include_bytes!("../assets/icons/settings.svg"),
        b"shield" => include_bytes!("../assets/icons/shield.svg"),
        b"strike" => include_bytes!("../assets/icons/strike.svg"),
        b"studio" => include_bytes!("../assets/icons/studio.svg"),
        b"sun" => include_bytes!("../assets/icons/sun.svg"),
        b"sync" => include_bytes!("../assets/icons/sync.svg"),
        b"tag" => include_bytes!("../assets/icons/tag.svg"),
        b"tasks" => include_bytes!("../assets/icons/tasks.svg"),
        b"terminal" => include_bytes!("../assets/icons/terminal.svg"),
        b"trash" => include_bytes!("../assets/icons/trash.svg"),
        b"tray" => include_bytes!("../assets/icons/tray.svg"),
        b"unlock" => include_bytes!("../assets/icons/unlock.svg"),
        b"up" => include_bytes!("../assets/icons/up.svg"),
        b"warning" => include_bytes!("../assets/icons/warning.svg"),
        b"wifi" => include_bytes!("../assets/icons/wifi.svg"),
        _ => return None,
    })
}
