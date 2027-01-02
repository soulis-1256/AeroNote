# Changelog

All notable user-visible changes to AeroNote are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Maintainers & AI agents:** Record every user-visible feature, improvement, or bug fix under `## [Unreleased]` as part of the change. When cutting a release `vX.Y.Z`, move the entries from `## [Unreleased]` into a new `## [X.Y.Z] - YYYY-MM-DD` section (leaving `## [Unreleased]` empty for the next cycle) and update the compare links at the bottom. GitHub Actions automatically publishes the matching section as the GitHub Release notes.

## [Unreleased]

## [0.6.0] - 2027-01-02

Material 3 Expressive visual & motion release introducing Material Symbols Rounded desktop iconography, fluid list and control micro-animations, upgraded segmented Settings tiles, Hyprland expanded-window pinning, and hardened offline delete/archive sync reconciliation.

### Added
- **Expressive list, icon, and control animations:** Desktop Compact note lists, Expanded shelf tiles, and Android Pinned/Recent headers now animate smoothly when notes are pinned, unpinned, archived, trashed, restored via Undo, or reordered, and Expanded shelf chevrons scroll smoothly. Across Desktop (with matching Android FAB & vault icon transitions), icons and controls now respond with tactile micro-motion — turning gears, tilting pins, spinning active Sync icons, spin-morphing Light/Dark and Lock/Unlock icons, spring-animated pill buttons and Edit formatting toolbars, animated code-block Copy/checklist transitions, reactive Private Vault PIN feedback, and smooth contextual entrances.
- **Hyprland expanded-window pinning setting:** Added **Settings → Window & Tray → Pin expanded window across workspaces** on Hyprland (default off; Compact stays pinned across workspaces), updating both the live window and the managed Hyprland rule immediately.

### Changed
- **Material Symbols Rounded desktop iconography:** Replaced Desktop's Lucide icon set with official Google Material Symbols Rounded SVGs (exported via `gpui-material-symbols`), adding filled (`FILL=1`) active variants for navigation tabs, pinned indicators, and Private Vault lock states to unify Desktop and Android under Material 3 Expressive.
- **Desktop hide-to-tray icon:** Replaced the window-bar `X` icon with a `-` (hide) icon across Desktop Compact and Expanded headers to reflect hiding to the system tray instead of quitting, and clarified **Hide compact window when clicking outside** in Settings.
- **Private Vault action labels:** Primary collection actions and empty-archive confirmations now read **New private note** and **Empty private archive** while inside Private Notes across Desktop and Android.
- **Material 3 Expressive Desktop Settings:** Upgraded Settings and AI Assistant permission rows with tonal squircle icon badges, full-row hover/click interaction across toggles and pickers, and whole-row action tiles for Notes folder, Search index, Trash (with live item count), and PIN management.

### Fixed
- **Offline delete & archive sync respawn:** Fixed offline note deletion, archiving, and Trash Undo so each note preserves its original identity and sync ancestor instead of respawning as a duplicate live note after reconnecting; genuine concurrent edit-vs-delete conflicts now follow latest-change-wins (with any overwritten offline edit still backed up in local Trash).
- **Desktop toast hover pass-through & Edit toolbar overlap:** Desktop toast pills now block hover and click pass-through to controls underneath them and lift above the formatting toolbar in Expanded Edit mode.
- **Phantom hover on tray reopen & edge tooltip alignment:** Reopening a Desktop window from the system tray on Wayland no longer inherits a stale hover highlight over the previously clicked button, and tooltips on edge-hugging buttons now align flush with their trigger instead of shifting inward.

## [0.5.0] - 2027-01-01

Feature and polish release adding Undo for archive and Trash, Empty archive, unified Active/Archived tabs and grouped menus across Desktop and Android, a dedicated conflict resolver hardened against sync races, seamless desktop layout switching, and a collapsible session timeline for Recent AI activity.

### Added
- **Undo for archive and Trash:** Undo archiving, unarchiving, or moving notes to Trash directly from the toast notification, for both single notes and bulk actions. Undoing an archive restores any previous pins, while manually unarchiving still leaves notes unpinned.
- **Empty archive:** Move all archived notes in the current view (regular or private) to Trash in one step after confirmation, with Undo support. Notes with unresolved sync conflicts stay in the archive.

### Changed
- **Unified Active & Archived tabs:** Compact desktop and Android now share the same **Active** / **Archived** tabs as Expanded. Navigation stays visible even when a list is empty, and section headers only appear when pinned notes need their own group.
- **Simpler New note and Sync controls:** **New note** directly starts a note in the current view instead of opening a split menu (checklist formatting stays in the editor toolbar and Android widget). Paired device actions (**Device info** and **Unpair**) now sit in a menu beside **Sync**.
- **Consistent grouped menus and toasts:** Dropdown menus, tag pickers, and toast notifications now use the same grouped style across Desktop and Android.
- **Focused conflict resolver:** Resolving a sync conflict opens a dedicated screen focused on the note text and version choices; **Back** or **Cancel** returns directly to where you came from.
- **Recent AI activity timeline:** The AI Assistant page now shows a collapsible session timeline with edit and blocked-request counts, grouping repeated reads into one row while hiding private note titles, search queries, and raw errors.

### Fixed
- **No menu flash after conflict resolution:** Leaving the conflict resolver on Desktop restores the note immediately without replaying the closing animation of the previous menu.
- **Stationary Expanded search bar:** The Expanded search field stays fixed in place when focused, while typing, and when clearing a query.
- **No idle scroll on AI Assistant page:** The AI Assistant page now fits inside the default Expanded window without scrolling while **Recent AI activity** is collapsed.
- **No Android tab-switch flicker:** Switching between Active and Archived on Android updates the heading and cards together instead of fading incoming cards under the previous heading.
- **Preserved state across desktop layouts:** Switching between Compact and Expanded keeps the open note, cursor position, multi-selection, and conflict choices intact, and Active and Archived remember separate scroll positions.
- **Conflict resolver shortcuts:** **Esc** and **Ctrl+E** now work inside conflict resolution even when opened straight from Edit mode.
- **MCP private conflict access:** Listing and resolving private conflicts over MCP now follows the session private-access toggle when the vault is unlocked.
- **Conflict resolution races:** Outdated conflict screens can no longer overwrite a newer resolution from another device, unrelated sync events keep your current choices intact, and identical conflict copies clear automatically.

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

[Unreleased]: https://github.com/soulis-1256/AeroNote/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/soulis-1256/AeroNote/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/soulis-1256/AeroNote/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/soulis-1256/AeroNote/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/soulis-1256/AeroNote/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/soulis-1256/AeroNote/releases/tag/v0.4.0
