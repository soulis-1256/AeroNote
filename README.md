<p align="center">
  <img src="assets/aeronote-logo.svg" width="96" height="96" alt="AeroNote Logo" />
</p>

<h1 align="center">AeroNote</h1>

<p align="center">
  A fast, local-first Markdown notes app for Linux, Windows, and Android: plain <code>.md</code> files, direct local network sync, an encrypted Private Vault, and built-in MCP support for AI assistants.
</p>

![AeroNote: Expanded window and Compact tray popover](assets/aeronote-preview.png)

---

## Features

- **Plain Markdown files & local images:** notes live as standard `.md` files in your vault folder, archived notes live in `archive/`, and pasted or attached images live in `attachments/` (or encrypted in `private/attachments/`). Edit them in AeroNote, Neovim, Obsidian, or any text editor, with no proprietary database or lock-in.
- **Native on Desktop & Android:** a lightweight Rust GPUI desktop app that opens as a compact tray popover or an expanded desktop window, paired with a native Jetpack Compose Android app and home-screen widget sharing the same Rust core.
- **Direct local sync (zero cloud):** encrypted peer-to-peer sync over your local network (Ethernet, Wi-Fi, or Tailscale) using QR code or 6-digit PIN pairing, automatic 3-way Markdown merging, and an inline conflict resolver.
- **Private Vault:** lock sensitive notes and images behind a 4-digit PIN (plus biometric unlock on Android). Private items stay encrypted on disk and in sync traffic while remaining hidden from search, widgets, and MCP. *(Built for quick everyday privacy; see [docs/SPEC.md](docs/SPEC.md) for the threat model.)*
- **Adaptive themes:** built-in Light and Dark themes, live Dux / Matugen desktop color sync on Linux (including the tray icon), and Material You on Android, without washing out dynamic note card colors.
- **Built-in MCP server:** let AI assistants search, read, create, and edit notes directly, with an AI-edited badge on touched notes and your Private Vault locked off by default.

---

## Download & Install

Prebuilt packages are available on [GitHub Releases](https://github.com/soulis-1256/AeroNote/releases) for **Linux (x86_64)**, **Windows (x86_64)**, and **Android (ARM64)** *(macOS is not currently targeted)*:

- **Arch / CachyOS:** `sudo pacman -U ./aeronote-*.pkg.tar.zst`
- **Debian / Ubuntu:** `sudo apt install ./aeronote_*_amd64.deb`
- **Fedora / RHEL:** `sudo dnf install ./aeronote-*.x86_64.rpm`
- **Any Linux distro:** download `install.sh` from Releases and run `bash install.sh --from-release` (installs the binary, `.desktop` launcher, and icons into `~/.local`), or extract `aeronote-*-linux-x86_64.tar.gz`
- **Windows:** extract `aeronote-*-windows-x86_64.zip` and run `aeronote.exe`
- **Android:** sideload `aeronote-*-android.apk`

### Updating

Open **Settings → Updates** to check GitHub for new releases, or enable **Automatic checks** (off by default) to check in the background. Updates never download without your confirmation, and checks only fetch release metadata. No notes, vault paths, or device IDs are ever sent.

- **Linux (user install) & Windows (ZIP):** click **Install**, then quit AeroNote from the tray and reopen it. The previous binary is kept alongside it as `aeronote.previous` (or `aeronote.exe.previous`) if you ever want to roll back.
- **Linux system packages:** click **Releases** to grab the new package and install it with your package manager.
- **Android:** tap **Download**, then **Install** to update through Android's installer (grant install permission for AeroNote if prompted).

Downloads are verified by file size and SHA-256 against GitHub's release metadata over HTTPS, in addition to Android's app signing checks.

---

## Everyday Usage

- **Notes, checklists & images:** click **New note** to start a draft in the current view. Use the editor toolbar to insert checklists or attach PNG, JPEG, WebP, or GIF images (you can also paste or drag-and-drop images directly into a note).
- **Archive, Empty archive & Undo:** archiving moves a public note into `archive/` and unpins it; **Empty archive** moves all confirmed archived notes in the current view to Trash while leaving conflicted notes untouched. Single and bulk archive, unarchive, and Trash actions can be undone from the toast notification (undoing an archive restores previous pins; manually unarchiving keeps them unpinned).
- **Conflict resolution:** click **Resolve conflict** to compare each differing section, pick the version(s) to keep, and click **Save** (or press **Back**, **Cancel**, or **Esc** to leave without saving). If another device resolves the conflict first, AeroNote automatically shows the updated note.
- **Private Vault:** click the lock icon to switch into **Private** (with separate notes, tags, images, and archive). Press **Ctrl+L** on desktop to lock and return to regular notes.
- **Desktop windows & hotkeys:** configure **Compact**, **Expanded**, or **Last used** under **Settings → Window & Tray → Default window**, and press **Ctrl+E** to switch modes. You can also bind global hotkeys in your desktop environment. For example, on Hyprland:

```conf
bind = SUPER, N, exec, aeronote toggle
bind = SUPER SHIFT, N, exec, aeronote toggle --expanded
```

- **Android widget:** starts as a quick-capture shortcut and expands to show recent public notes (scrollable on Android 12+). Pin a public checklist and resize the widget to check off tasks right from your home screen; archived and private notes never appear there.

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

When the desktop app is running, edits stream straight through it so open notes refresh live and sync to your phone automatically. MCP starts **read-only** by default; in **AI Assistant (MCP)** you can enable **Allow editing notes** or turn on the optional local HTTP endpoint (`127.0.0.1:3737/mcp`).

Once an AI app makes a request, **Recent AI activity** appears as a collapsible timeline of the last 40 requests from this session, highlighting edits and blocked actions while collapsing repeated reads into one row. Hover over any row's icon to see the connection type and exact timestamp; quitting AeroNote clears the session history.

---

## Build from Source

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

---

## Documentation & Testing

- [**Changelog**](CHANGELOG.md): release history and user-visible changes.
- [**Architecture Overview**](docs/ARCHITECTURE.md): crate graph, storage model, Private Vault design, LAN sync, updater, and Desktop/Android layout.
- [**Technical Specification**](docs/SPEC.md): vault & `.md` schema, encryption envelopes, QUIC/mDNS/SPAKE2 sync protocol, MCP contract, IPC, and desktop runtime details.

Run the full Rust and Android check, clippy, and test suite:

```bash
make ci
```

---

## License

Licensed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for bundled font, icon, and library attributions.
