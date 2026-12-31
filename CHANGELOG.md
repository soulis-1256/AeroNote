# Changelog

All notable user-visible changes to AeroNote are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Maintainers & AI agents:** Record every user-visible feature, improvement, or bug fix under `## [Unreleased]` as part of the change. When cutting a release `vX.Y.Z`, move the entries from `## [Unreleased]` into a new `## [X.Y.Z] - YYYY-MM-DD` section (leaving `## [Unreleased]` empty for the next cycle) and update the compare links at the bottom. GitHub Actions automatically publishes the matching section as the GitHub Release notes.

## [Unreleased]

## [0.4.2] - 2026-12-31

UI polish and bug-fix release adding titled note toasts, Expanded desktop card previews, muted chronological Archive views, Material 3 Expressive code block previews, fenced code-block toolbar behavior, fixed Private Vault padlock polarity, and a stationary Expanded header layout.

### Changed
- **Note action & sync toasts:** Single-note pin, archive, unarchive, trash, restore, and remote sync notifications now name the affected note in quotes (truncating long titles cleanly inside quotes with wrapping fallback so the action verb is never clipped), while multi-select actions with 2+ notes keep concise plural counts.
- **Expanded desktop note cards:** Added body content previews directly inside Expanded desktop shelf cards (1-line truncated preview on cards with tags/tasks; 2–3 lines on untagged cards) while preserving the compact 112px shelf height, and added fenced code-line fallback previews for code-only notes across Desktop and Android.
- **Flat chronological Archive & muted cards:** Archiving a pinned note now automatically unpins it, Archive views sort chronologically without a separate Pinned group, Pin controls are hidden on archived notes, and archived cards render with muted desaturated colors and a subtle hairline border across Desktop and Android.
- **Material 3 Expressive code block previews:** Redesigned Markdown Preview code blocks on Desktop and Android with nested tonal containers, adaptive dynamic color support, tonal language badges, and morphing `Copy → Copied` confirmation pills.

### Fixed
- **Code block toolbar action:** Clicking **Code block** on Desktop or Android now always inserts or toggles fenced triple-backtick (` ``` `) blocks instead of falling back to single inline backticks on single-line text.
- **Private Vault lock icon polarity:** Fixed the inverted padlock icon across Desktop Expanded, Desktop Compact, and Android so the vault button shows a closed padlock when locked and an open padlock alongside the auto-lock countdown while unlocked.
- **Expanded desktop header stability:** Gave `Active` / `Archived` tabs fixed widths (eliminating spring padding/font-weight jitter) and anchored the search bar, multi-select, tag-filter, and pagination chevrons directly after the tabs so none of them shift or resize when switching between Active and Archived.

## [0.4.1] - 2026-12-29

Bug-fix release addressing Android widget blank-draft list resets, Android text selection scrolling, and open-note reconciliation after remote archive or delete sync.

### Fixed
- **Android blank new-note list reset:** Opening a blank new note from the home-screen widget (or while switching tabs, filters, or Private Vault scope) and backing out without typing no longer leaves the Notes list temporarily empty until switching tabs.
- **Android text selection scrolling:** Migrated the Android note editor to `TextFieldState` with continuous edge auto-scrolling while dragging selection handles, and moved Preview mode's `SelectionContainer` outside the scroll viewport with lookahead margins so dragging selection handles through long notes scrolls smoothly instead of stopping after one line.
- **Open note reconciliation after sync:** When the currently viewed note is archived, unarchived, or deleted on another device and synced, Desktop Expanded switches to the top note of the updated list (or empty state), Desktop Compact and Android exit the editor back to the list, stale note dialogs close, and a brief toast explains the change.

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

[Unreleased]: https://github.com/soulis-1256/AeroNote/compare/v0.4.2...HEAD
[0.4.2]: https://github.com/soulis-1256/AeroNote/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/soulis-1256/AeroNote/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/soulis-1256/AeroNote/releases/tag/v0.4.0
