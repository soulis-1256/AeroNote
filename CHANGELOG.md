# Changelog

All notable user-visible changes to AeroNote are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Maintainers & AI agents:** Record every user-visible feature, improvement, or bug fix under `## [Unreleased]` as part of the change. When cutting a release `vX.Y.Z`, move the entries from `## [Unreleased]` into a new `## [X.Y.Z] - YYYY-MM-DD` section (leaving `## [Unreleased]` empty for the next cycle) and update the compare links at the bottom. GitHub Actions automatically publishes the matching section as the GitHub Release notes.

## [Unreleased]

### Fixed
- **Wayland Compact window sizing** — account for Linux client-side shadow insets in `CompactView` bounds checks so the Compact popover preserves its full `396×550` content dimensions without shrinking.

## [0.3.0] - 2026-12-27

3-color Folio theme, Material 3 Expressive menus, cross-block selectable Markdown preview, and background sync hardening across Desktop and Android.

### Added
- **3-color Folio palette & adaptive identity** — Cobalt primary, Coral Private Vault, and Marigold Pinned/warnings with vanilla 3-color app and system tray marks that dynamically adapt to Dux Matugen on Desktop and Material You on Android.
- **Cross-block selectable Preview** — select text continuously across Markdown blocks in Preview mode on both Desktop and Android, with checkbox-only toggling and no edge clipping.
- **Unified inline image bar & clipboard copy** — aspect-locked inline images with a single unified bottom bar (metadata + Open/Copy/Save/Share actions) and Wayland/X11 external image copy support.
- **Material 3 Expressive menus & multi-select** — segmented borderless right-click menus across Editor, Title, Search, Modal, Preview, Code Block, Image, and Note Cards; file-manager `Ctrl+Click` / `Shift+Click` / `Ctrl+A` note selection; and a `Ctrl+S` autosave toast.
- **Independent attachment cleanup timer** — configurable attachment auto-cleanup window from 1 day to Never.

### Changed
- **Delete dialogs** — confirmation titles now display the note name cleanly.
- **Android background sync guidance** — live battery optimization and reliability settings guidance directly in Sync settings.

### Fixed
- **Mid-round sync disconnects** — handle peer disconnects mid-sync cleanly without leaving sticky sync error badges.

## [0.2.0] - 2026-12-26

Folio brand identity, reactive search, faster reverse auto-sync, and expressive UI polish across Desktop and Android.

### Added
- **Folio identity & wordmark** — replaced the app mark with the Folio icon across Desktop, system tray, and Android, and bundled Space Grotesk Bold for anchored AeroNote headers.
- **Reactive search & contextual UX** — fluid centered Material 3 Expressive search bar in Studio and Compact views, contextual placeholders/empty states/labels across Active, Archive, Private, and tag views, and explanatory Sync/MCP tooltips.

### Changed
- **Sync UX** — renamed Local Sync to **Sync**, hid the Nearby section when empty, and made real sync errors dismissable.
- **Studio transitions** — stabilized Studio header height with smooth empty-state and collection transitions, and refreshed the README preview screenshot.

### Fixed
- **Desktop-to-mobile auto-sync latency** — eliminated reverse auto-sync delay and removed sticky error badges for offline peers.

## [0.1.0] - 2026-12-26

Initial public release of **AeroNote** — a fast, local-first Markdown notes app for Linux, Windows, and Android with plain `.md` files, direct LAN sync, an encrypted Private Vault, and a built-in MCP server.

### Added
- **Plain Markdown files & local images** — notes stored as standard `.md` files with YAML frontmatter, archived notes in `archive/`, and inline PNG/JPEG/WebP/GIF images in `attachments/` (or encrypted in `private/attachments/`).
- **Native Desktop (GPUI) & Android (Jetpack Compose)** — dual-surface Rust desktop app (system tray compact popover + resizable full Studio workspace with `Active | Archived` switching) paired with a Material 3 Expressive Android app and home-screen widget sharing the same Rust engine.
- **Direct local network sync (zero cloud)** — encrypted peer-to-peer QUIC sync over Ethernet, Wi-Fi, or Tailscale with QR code or 6-digit SPAKE2 PIN pairing, automatic 3-way Markdown merging, and an inline conflict resolver.
- **Private Vault** — XChaCha20-Poly1305 encrypted notes and images protected by a 4-digit PIN (plus biometric unlock on Android), hidden from search, widgets, and MCP while locked.
- **Desktop theme sync** — built-in Light and Dark modes plus live Dux / Matugen theme sync on Linux (including the system tray icon) while preserving the 5 distinct note card colors.
- **Built-in MCP server** — connect AI assistants via `aeronote mcp --stdio` or loopback HTTP (`127.0.0.1:3737/mcp`), read-only by default with Private Vault locked off unless explicitly unlocked and granted.

[Unreleased]: https://github.com/soulis-1256/AeroNote/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/soulis-1256/AeroNote/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/soulis-1256/AeroNote/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/soulis-1256/AeroNote/releases/tag/v0.1.0
