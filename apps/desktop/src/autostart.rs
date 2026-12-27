//! Cross-platform "Start on startup" (login autostart) management and desktop app entry helper.
//!
//! - **Linux:** Manages `$XDG_CONFIG_HOME/autostart/aeronote.desktop` (defaulting to
//!   `~/.config/autostart/aeronote.desktop`) with `Exec=<exe> --background` so `AeroNote`
//!   boots cleanly into the system tray.
//! - **Windows:** Manages `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\AeroNote`.
//! - **Other platforms:** No-op with clean `Ok(())` fallback.

use std::path::{Path, PathBuf};

/// Resolves the best persistent `aeronote` executable path for autostart entries.
///
/// Prefers an installed `~/.local/bin/aeronote` when running a temporary `target/` dev build,
/// otherwise uses `std::env::current_exe()`.
#[must_use]
pub fn resolve_installed_binary() -> Option<PathBuf> {
    let current = std::env::current_exe().ok();
    let is_dev_target = current.as_ref().is_some_and(|p| {
        let s = p.to_string_lossy();
        s.contains("/target/debug/")
            || s.contains("/target/release/")
            || s.contains("\\target\\debug\\")
            || s.contains("\\target\\release\\")
    });

    #[cfg(target_os = "linux")]
    if is_dev_target && let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let installed = home.join(".local/bin/aeronote");
        if installed.is_file() {
            return Some(installed);
        }
    }

    let _ = is_dev_target;
    current
}

/// Returns the Linux XDG autostart `.desktop` path (`~/.config/autostart/aeronote.desktop`).
#[cfg(target_os = "linux")]
#[must_use]
pub fn linux_autostart_path() -> Option<PathBuf> {
    if let Some(cfg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(cfg).join("autostart/aeronote.desktop"));
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".config/autostart/aeronote.desktop"))
}

/// Formats a standards-compliant XDG `.desktop` entry for `AeroNote` autostart.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn render_linux_autostart_desktop(exe: &Path) -> String {
    let quoted = quote_desktop_exec(exe);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=AeroNote\n\
         GenericName=Notes\n\
         Comment=Fast local notes with local network sync\n\
         Exec={quoted} --background\n\
         Icon=aeronote\n\
         Terminal=false\n\
         Categories=Utility;Office;TextEditor;\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// Returns the Linux XDG desktop launcher path (`~/.local/share/applications/aeronote.desktop`).
#[cfg(target_os = "linux")]
#[must_use]
pub fn linux_app_desktop_path() -> Option<PathBuf> {
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(data).join("applications/aeronote.desktop"));
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".local/share/applications/aeronote.desktop"))
}

/// Formats the launcher `.desktop` entry (`~/.local/share/applications/aeronote.desktop`).
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn render_linux_app_desktop(exe: &Path) -> String {
    let quoted = quote_desktop_exec(exe);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=AeroNote\n\
         GenericName=Notes\n\
         Comment=Fast local notes with local network sync\n\
         Exec={quoted}\n\
         Icon=aeronote\n\
         Terminal=false\n\
         Categories=Utility;Office;TextEditor;\n\
         Keywords=notes;sync;mcp;\n\
         StartupWMClass=aeronote-expanded\n"
    )
}

#[cfg(any(target_os = "linux", test))]
fn quote_desktop_exec(path: &Path) -> String {
    let raw = path.display().to_string();
    if raw.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '\\' | '$' | '`')) {
        let escaped = raw
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`");
        format!("\"{escaped}\"")
    } else {
        raw
    }
}

/// Applies the user's `start_on_startup` preference to the host OS.
///
/// Returns `Ok(())` on success or a human-readable error message.
pub fn sync_startup_registration(enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let Some(path) = linux_autostart_path() else {
            return Err("unable to resolve XDG autostart directory".to_owned());
        };
        if enabled {
            let Some(exe) = resolve_installed_binary() else {
                return Err("unable to resolve aeronote executable path".to_owned());
            };
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create autostart dir: {e}"))?;
            }
            let content = render_linux_autostart_desktop(&exe);
            std::fs::write(&path, content.as_bytes())
                .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
            if let Some(app_path) = linux_app_desktop_path() {
                if let Some(parent) = app_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&app_path, render_linux_app_desktop(&exe).as_bytes());
            }
            reload_linux_user_systemd();
        } else if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| format!("failed to remove {}: {e}", path.display()))?;
            reload_linux_user_systemd();
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        if enabled {
            let Some(exe) = resolve_installed_binary() else {
                return Err("unable to resolve aeronote executable path".to_owned());
            };
            let cmd = format!("\"{}\" --background", exe.display());
            let status = Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "add", RUN_KEY, "/v", "AeroNote", "/t", "REG_SZ", "/d", &cmd, "/f",
                ])
                .status()
                .map_err(|e| format!("failed to invoke reg.exe: {e}"))?;
            if !status.success() {
                return Err("reg.exe failed to register AeroNote startup entry".to_owned());
            }
        } else {
            let _ = Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["delete", RUN_KEY, "/v", "AeroNote", "/f"])
                .status();
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = enabled;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn reload_linux_user_systemd() {
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
}

/// Opens the given local directory in the user's native file manager.
pub fn open_folder_in_file_manager(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("failed to launch xdg-open: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .map_err(|e| format!("failed to launch explorer: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("failed to launch open: {e}"))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
        Err("opening folders is unsupported on this platform".to_owned())
    }
}

/// Opens a local file with the host OS's default external viewer.
pub fn open_file_in_system_viewer(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("failed to launch xdg-open: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/C", "start", ""])
            .arg(path)
            .spawn()
            .map_err(|e| format!("failed to open file: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("failed to launch open: {e}"))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
        Err("opening files is unsupported on this platform".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_xdg_autostart_desktop_entry() {
        let entry = render_linux_autostart_desktop(Path::new("/home/user/.local/bin/aeronote"));
        assert!(entry.contains("Exec=/home/user/.local/bin/aeronote --background"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true"));
        assert!(entry.contains("Icon=aeronote"));

        let spaced = render_linux_autostart_desktop(Path::new("/opt/My Apps/aeronote"));
        assert!(spaced.contains("Exec=\"/opt/My Apps/aeronote\" --background"));

        let launcher = render_linux_app_desktop(Path::new("/home/user/.local/bin/aeronote"));
        assert!(launcher.contains("Exec=/home/user/.local/bin/aeronote\n"));
        assert!(launcher.contains("StartupWMClass=aeronote-expanded"));
    }
}
