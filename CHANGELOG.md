# Changelog

All notable user-visible changes to AeroNote are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Maintainers & AI agents:** Record every user-visible feature, improvement, or bug fix under `## [Unreleased]` as part of the change. When cutting a release `vX.Y.Z`, move the entries from `## [Unreleased]` into a new `## [X.Y.Z] - YYYY-MM-DD` section (leaving `## [Unreleased]` empty for the next cycle) and update the compare links at the bottom. GitHub Actions automatically publishes the matching section as the GitHub Release notes.

## [Unreleased]

## [0.4.0] - 2026-12-28

Baseline public release of **AeroNote**, a fast, local-first Markdown notes app for Linux, Windows, and Android with plain `.md` files, direct LAN sync, an encrypted Private Vault, a built-in MCP server, and verified in-app updates.

### Highlights
- **Plain Markdown files & local images:** notes live as standard `.md` files with YAML frontmatter, archived notes move to `archive/`, and pasted or attached PNG/JPEG/WebP/GIF images are stored in `attachments/` (or encrypted in `private/attachments/`) with an inline image bar and clipboard copy support.
- **Native Desktop (GPUI) & Android (Jetpack Compose):** lightweight Rust desktop app with a compact system-tray popover and a resizable expanded window, paired with a native Material 3 Expressive Android app and home-screen widget sharing the same Rust core.
- **Cross-block selectable Preview & quick organization:** continuous text selection across Markdown blocks in Preview mode on Desktop and Android, file-manager multi-select (`Ctrl+Click`, `Shift+Click`, `Ctrl+A`), reactive search, soft-delete Trash, and independent attachment cleanup timers.
- **Direct local network sync (zero cloud):** encrypted peer-to-peer QUIC sync over Ethernet, Wi-Fi, or Tailscale via QR code or 6-digit SPAKE2 PIN pairing, automatic 3-way Markdown merging, an inline conflict resolver, and recoverable copies when a deletion is relayed past an unseen edit.
- **Private Vault:** XChaCha20-Poly1305 encrypted notes and images protected by a 4-digit PIN (plus biometric unlock on Android), hidden from plain-text search, widgets, and MCP while locked.
- **Adaptive themes:** Light and Dark themes with live Dux / Matugen desktop color sync on Linux (including the tray icon), Material You on Android, and dynamic OKLCH note card colors with neighbor separation.
- **Built-in MCP server:** connect AI assistants via `aeronote mcp --stdio` or loopback HTTP (`127.0.0.1:3737/mcp`), read-only by default with an AI-edited indicator and Private Vault locked off unless explicitly unlocked and granted.
- **In-app updates:** check GitHub for new stable releases from **Settings → Updates** on Desktop and Android (with optional automatic checks). User-installed Linux builds, Windows ZIP installs, and signed Android builds download, verify (size + SHA-256 over HTTPS), and install updates directly; Linux system packages link straight to GitHub Releases.

[Unreleased]: https://github.com/soulis-1256/AeroNote/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/soulis-1256/AeroNote/releases/tag/v0.4.0
