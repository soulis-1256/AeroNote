<p align="center">
  <img src="assets/aeronote-logo.svg" width="96" height="96" alt="AeroNote Logo" />
</p>

<h1 align="center">AeroNote</h1>

<p align="center">
  A fast, local-first Markdown notes app for Linux, Windows, and Android - with plain <code>.md</code> files, direct local network sync, an encrypted Private Vault, and built-in MCP support for AI assistants.
</p>

![AeroNote - Expanded Studio and Compact Tray Popover](assets/aeronote-preview.png)

---

## Features

- **Plain Markdown files & local images** - active notes live as `.md` files in your vault folder, archived notes live in `archive/`, and images live in `attachments/` (or encrypted in `private/attachments/` for private notes). Open and edit your notes in AeroNote, Neovim, Obsidian, or any text editor - no proprietary database or lock-in.
- **Native on Desktop & Android** - lightweight Rust GPUI desktop app that lives in your system tray as a quick popover and expands into a full studio workspace, paired with a native Jetpack Compose Android app sharing the same Rust engine.
- **Direct local sync (zero cloud)** - syncs encrypted peer-to-peer over your local network (Ethernet, Wi-Fi, or Tailscale) via QR code or 6-digit PIN pairing, with automatic 3-way Markdown merging and an inline conflict resolver if multiple devices edit the same lines.
- **Private Vault** - lock sensitive notes behind a quick 4-digit PIN (and fingerprint/biometric unlock on Android). Private notes stay encrypted on disk and in LAN sync traffic while staying hidden from plain-text search, widgets, and MCP. *(Designed for fast day-to-day privacy rather than resisting offline brute-forcing if `private/vault.key` is exfiltrated.)*
- **Desktop theme sync** - built-in Light and Dark themes plus live Dux / Matugen desktop color sync on Linux (including the system tray icon) while keeping your 5 distinct note card colors intact.
- **Built-in MCP server** - let AI assistants search, read, create, and update your notes directly (with an AI-edited badge on touched notes and your Private Vault locked off by default).

---

## Download & Install

Prebuilt packages are published on [GitHub Releases](https://github.com/soulis-1256/AeroNote/releases) for **Linux (x86_64)**, **Windows (x86_64)**, and **Android (ARM64)** *(macOS is not currently targeted)*:

- **Arch / CachyOS:** `sudo pacman -U ./aeronote-*.pkg.tar.zst`
- **Debian / Ubuntu:** `sudo apt install ./aeronote_*_amd64.deb`
- **Fedora / RHEL:** `sudo dnf install ./aeronote-*.x86_64.rpm`
- **Any Linux distro:** `bash scripts/install.sh --from-release` (installs binary, `.desktop` launcher, and icons into `~/.local`)
- **Windows:** extract `aeronote-*-windows-x86_64.zip` and run `aeronote.exe`
- **Android:** sideload `aeronote-*-android.apk`

### Build from Source

Linux desktop builds require Rust (`cargo`, `rustc`), `lld`, and standard desktop graphics headers:

- **Arch / CachyOS:** `base-devel lld pkgconf wayland libxcb libxkbcommon libxkbcommon-x11 fontconfig freetype2 vulkan-headers dbus openssl`
- **Debian / Ubuntu (22.04+):** `build-essential lld pkg-config libwayland-dev libxcb1-dev libxcb-xkb-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libxkbcommon-x11-dev libfontconfig1-dev libfreetype-dev libvulkan-dev libudev-dev libdbus-1-dev libssl-dev`
- **Fedora:** `gcc lld pkgconf wayland-devel libxcb-devel libxkbcommon-devel libxkbcommon-x11-devel fontconfig-devel freetype-devel vulkan-loader-devel dbus-devel openssl-devel`

Build locally with the root [`Makefile`](Makefile) or `./scripts/install.sh`:

```bash
make desktop-run       # Build release binary, install to ~/.local (with .desktop & icons), and launch
make android-apk-debug # Build an unsigned debug Android APK (no keystore required)
make android-apk       # Build signed Android release APK (requires keystore config)
make android-run       # Build and install signed APK over ADB
```

### Notes, Images, and Archive

Paste, drag-and-drop, or attach PNG, JPEG, WebP, or GIF images directly into any note. Public images are saved in `attachments/` with standard Markdown links; private note images are encrypted in `private/attachments/` and decrypted only in memory while unlocked.

Choose **Archive** to move a public note into `archive/` indefinitely. Open **Archive** and choose **Unarchive** to bring it back. Deleted notes go to **Trash**, where each entry shows the time remaining until automatic removal.

Use the lock button to open **Private**. Its notes, search, tags, images, and archive are separate. New notes and checklists created here are private. On desktop, click the lock icon or press **Ctrl+L** to lock and return to regular notes.

### Android home screen widget

The smallest widget starts a new note or checklist. Resize it to see recent public notes and previews. Pin a public checklist and give the widget enough height to check off its first two tasks directly. Android 12 and newer support scrolling through the most recent 12 notes. Archived and private notes stay off the home screen.

### Desktop windows and keyboard shortcuts

Choose **Settings → Window & Tray → Default window** to control which window opens from the launcher or tray. **Compact** opens the fixed-size tray window, **Full window** opens the resizable editor, and **Remember last used** reopens the last mode. **Ctrl+E** switches between the two. Launch at login starts AeroNote in the background.

Global keyboard shortcuts are optional and configured in your desktop environment. Bind `aeronote toggle` to show the default window or hide the current one. Use `aeronote toggle --expanded` to request the full window explicitly. For example, on Hyprland

```conf
bind = SUPER, N, exec, aeronote toggle
bind = SUPER SHIFT, N, exec, aeronote toggle --expanded
```

---

## AI Assistant Setup (MCP)

Point any MCP-compatible client at `aeronote mcp --stdio`:

```json
{
  "mcpServers": {
    "aeronote": {
      "command": "aeronote",
      "args": ["mcp", "--stdio"]
    }
  }
}
```

When the desktop app is running, edits stream straight through it so open notes update live and sync automatically to your phone. MCP starts in **read-only mode** by default; toggle **Allow writes** or the optional loopback HTTP endpoint (`127.0.0.1:3737/mcp`) from **Settings → AI Assistant (MCP)**.

---

## Documentation & Testing

Technical details live in [`docs/`](docs/):

- [**Changelog**](CHANGELOG.md) - release history and user-visible changes.
- [**Architecture Overview**](docs/ARCHITECTURE.md) - crate structure, storage model, Private Vault design, LAN sync, Desktop GPUI & Android Compose layout.
- [**Technical Specification**](docs/SPEC.md) - vault & `.md` schema, encryption envelope, QUIC/mDNS/SPAKE2 sync protocol, MCP tools & resources, IPC, and desktop runtime contracts.

Run the full Rust + Android check, clippy, and test suite:

```bash
make ci
```

---

## License

Licensed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for bundled font, icon, and library attributions.
