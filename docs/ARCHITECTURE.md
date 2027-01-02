# AeroNote Architecture

AeroNote is a local-first Markdown note workspace built around a single Rust core (`crates/`) shared across a native GPUI desktop app (`apps/desktop`), a native Kotlin/Compose Android app (`apps/android` via UniFFI), a CLI, and an MCP server.

For concrete file schemas, cryptographic parameters, sync wire framing, MCP tool schemas, and runtime constants, see [SPEC.md](SPEC.md).

---

## 1. Core Principles

1. **Markdown files are the source of truth.** Regular notes are plain UTF-8 `.md` files with YAML frontmatter. SQLite (`index.db`) is a disposable derived cache that can be deleted and rebuilt from disk without data loss.
2. **Hexagonal crate boundaries.** Dependencies flow inward toward `aeronote-domain`. Core crates never import UI toolkits, FFI bindings, or platform tray/Android APIs.
3. **One engine everywhere.** Storage, FTS5 search, Private Vault encryption, and LAN sync live exclusively in Rust (`AeroNoteEngine`). Desktop, Android, CLI, and MCP are thin adapters - zero sync or crypto logic is duplicated in Kotlin.
4. **No opaque CRDT blobs.** Notes sync as discrete files using BLAKE3 hashes, Hybrid Logical Clocks (HLC), and deterministic 3-way line merging (`diffy`) with explicit conflict copies rather than silent overwrites.

---

## 2. Workspace Crate Graph

```text
                    ┌──────────────────┐
                    │ aeronote-domain │  (pure types, NoteId, Hlc, traits, errors)
                    └────────▲─────────┘
             ┌───────────────┼───────────────┐
             │               │               │
   ┌─────────┴────────┐ ┌────┴───────────┐ ┌─┴──────────────┐
   │aeronote-storage │ │aeronote-crypto│ │ aeronote-sync │
   │ .md, notify,FTS5 │ │Argon2id,AEAD   │ │iroh LAN,diffy  │
   └─────────▲────────┘ └────▲───────────┘ └─▲──────────────┘
             └───────────────┼───────────────┘
                    ┌────────┴─────────┐
                    │  aeronote-app   │  (AeroNoteEngine, EventBus, AutoSync, IPC)
                    └────────▲─────────┘
         ┌───────────────────┼───────────────────┐
         │                   │                   │
┌────────┴────────┐ ┌────────┴────────┐ ┌────────┴────────┐
│  apps/desktop   │ │  aeronote-mcp  │ │  aeronote-ffi  │
│ GPUI+tray+CLI   │ │  rmcp server    │ │  UniFFI 0.33    │
└─────────────────┘ └─────────────────┘ └────────▲────────┘
                                                 │
                                        ┌────────┴────────┐
                                        │  apps/android   │
                                        │ Jetpack Compose │
                                        └─────────────────┘
```

| Crate / App | Role |
| --- | --- |
| `aeronote-domain` | Pure entities (`Note`, `Frontmatter`, `NoteId`, `Hlc`, `PeerId`, `ConflictRecord`), domain errors, and port traits (zero I/O or async). |
| `aeronote-storage` | `.md` + YAML frontmatter codec, atomic write-fsync-rename, `notify` file watcher with self-write suppression, disposable SQLite FTS5 index & sync snapshots. |
| `aeronote-crypto` | Argon2id KDF, KEK/DEK wrapping, per-file XChaCha20-Poly1305 `.md.enc` envelope, zeroizing key handles. |
| `aeronote-sync` | LAN-only `iroh` QUIC + TLS 1.3 transport, mDNS discovery, Ed25519 peer pinning, QR/SPAKE2 pairing, manifest diffing, 3-way merge, tombstone GC. |
| `aeronote-app` | Unified `AeroNoteEngine` facade, broadcast `EngineEvent` stream, auto-sync scheduler, trash/recovery, auto-lock watchdog, single-instance local IPC. |
| `aeronote-mcp` | Official Rust MCP server (`rmcp`) over `stdio` (with live IPC forwarding) and optional loopback Streamable HTTP. |
| `aeronote-update` | GitHub release checks and SHA-256-verified downloads shared by Desktop and Android (via UniFFI), isolated from the note engine and sync stack. |
| `aeronote-ffi` | Async UniFFI bindings bridging `AeroNoteEngine` to Android Kotlin (`suspend` functions + event callbacks). |
| `apps/desktop` | GPUI desktop app (Compact Tray Popover + Expanded window), `gpui-tray`, Hyprland window rules, Dux Matugen theme sync, CLI (`toggle`, `mcp`). |
| `apps/android` | Kotlin + Jetpack Compose (Material 3 `1.5.0`), home-screen widget, `BiometricPrompt` + `AndroidKeyStore`, CameraX QR pairing, `MulticastLock`. |

---

## 3. Storage & Private Vault

- **Public notes** live as `<slug>.md` in the vault root (and `archive/<slug>.md` when archived) with a stable UUIDv7 `id` in YAML frontmatter (renaming externally never breaks identity or sync). Public images live in `attachments/`. External `.md` files dropped into the vault are automatically discovered and indexed while preserving unknown frontmatter keys.
- **Atomic writes & self-write suppression:** Saves write to a temporary file on the same filesystem, `sync_all()`, and atomically `rename()`. Sensitive files (`device.toml`, `settings.toml`, `private/vault.key`) are created with owner-only (`0600`) permissions on Unix. A short-lived `(path, blake3)` ring buffer suppresses watcher loops on AeroNote's own writes while immediately reloading edits from Neovim, git, or MCP.
- **Private Vault (KEK/DEK hierarchy):** A 4-digit PIN derives a 256-bit KEK via Argon2id, which unwraps a single 256-bit DEK stored in `private/vault.key`. Each private note is stored as `private/<uuid>.md.enc` (UUID filename hides the title) and each private image as `private/attachments/<uuid>.enc`, both encrypted with XChaCha20-Poly1305. Changing the PIN re-wraps only the DEK; locking immediately zeroizes the DEK in memory. This isolates private notes from plain-text disk storage, search, widgets, and MCP, while prioritizing fast unlock over resistance to offline brute-forcing of an exfiltrated `vault.key`.

---

## 4. LAN-Only Sync & Conflict Resolution

- Uses `iroh` with `presets::Minimal` (zero global relays, zero cloud coordination) and `iroh-mdns-address-lookup` on the local subnet, plus optional manual remote IP/Tailscale peer hints.
- Every device has a persistent Ed25519 `EndpointId` (`device.toml`). Incoming sync connections from unpaired peers are rejected before reading application frames.
- Paired devices exchange compact `postcard` manifests (`NoteId`, BLAKE3 hash, HLC, tombstone flag) over QUIC:
  - One-sided changes fast-forward atomically.
  - Concurrent public edits merge frontmatter per-field (set union for tags) and run 3-way line merge (`diffy`). Overlapping line conflicts preserve local text, create an explicit conflict sibling, and show the differing sections inline on Desktop and Android.
  - Private `.md.enc` files sync as opaque ciphertext without requiring either device to unlock its vault.

---

## 5. Desktop (`apps/desktop`) & Android (`apps/android`)

### Dual-Mode Desktop Surfaces (GPUI)

Both windows share a single `Entity<AppStore>`. `NotesActivity` tracks whether the user is browsing the list, editing an open document, or multi-selecting cards, so an automatically highlighted card in Expanded doesn't force Compact into the editor. Switching between Compact and Expanded hands off the live search, title, and body inputs directly to the new window, preserving cursor position and undo history. Active, Archived, and filtered views each keep their own Compact list and Expanded shelf scroll handles, and switching between regular and private notes resets them.

- **Compact Tray Popover (`396 × 550 px`):** Anchored beside the system tray (`gpui-tray` via StatusNotifierItem on Linux, `Shell_NotifyIconW` on Windows). The system tray icon dynamically tints from `theme.accent` on Dark/Light and Dux Matugen updates.
- **Expanded Window (`1080 × 700 px`, resizable):** Pinned left navigation rail (`74 px`), pinned top horizontal Notes Shelf (`.overflow_x_scroll()` viewport with smooth wheel/trackpad momentum and a slim horizontal scrollbar on overflow), pinned left Inspector column, and body-only vertical Markdown scrolling.
- **Unified Card Anatomy:** Compact, Expanded, and Android cards all align titles flush left, place the Material Symbols `smart_toy` AI-edited icon + pin/lock + relative time in the top-right meta cluster, and render `#tag` chips (left) + checklist `done/total` counter (right) along the bottom row.
- **Dux Matugen Sync (Linux):** Polls `$XDG_CACHE_HOME/dms/dms-colors.json` at 1 Hz to tint chrome, buttons, and the tray icon while preserving dynamic OKLCH note card colors. While active, the manual Dark/Light toggle is disabled with an explanatory hover tooltip.

### Android App

Native Kotlin + Jetpack Compose (`material3 1.5.0`) backed by `aeronote-ffi` (UniFFI). Shares the same dynamic OKLCH note card colors (preserved even with Android Material You dynamic color), includes a responsive RemoteViews home-screen widget for active public notes, `BiometricPrompt` + `AndroidKeyStore` vault unlock, CameraX QR pairing, and lifecycle-scoped `WifiManager.MulticastLock` management.

### App Updates

Desktop runs the blocking update client on a Tokio worker, while Android calls it over UniFFI on `Dispatchers.IO`. Both apps keep automatic checks opt-in with independent local preferences. Manual and scheduled checks query GitHub's latest release endpoint and only accept newer stable `vX.Y.Z` tags, pinning the expected filename, byte length, and SHA-256 digest from that response. Downloads always target the official repository, restrict redirects to GitHub's asset hosts, and only hand a temporary file to the installer after size and digest verification pass.

On Desktop, the updater extracts the single x86-64 binary into the install directory and validates its ELF or PE header before swapping it in. Linux hard-links the current binary to `aeronote.previous` and atomically replaces the executable; Windows renames the running executable to `aeronote.exe.previous` and restores it if replacement fails. Neither platform requests elevation or forces an immediate restart. On Android, the verified APK is staged in private app cache, checked for a matching package ID, version name, and strictly higher `versionCode`, and handed to the system package installer via `FileProvider`.

---

## 6. Verification & Quality Gates

- Workspace lints enforce Edition 2024, `clippy::pedantic`, `#![deny(unsafe_code)]` across core crates, and `#![deny(clippy::unwrap_used)]` in non-test library code.
- Integration tests in `aeronote-app` are split between single-vault disk behavior (`vault_integration`) and paired engines over local QUIC (`sync_integration`); either target can be run directly with `cargo test -p aeronote-app --test <name>`. Randomized `proptest` sync runs also verify that every unoverwritten edit survives convergence, and updater tests rely solely on local fixtures so CI stays offline.
- Mid-sync typing regressions use `aeronote-sync`'s `test-hooks` dev feature to inject deterministic desktop saves right before a phone push is sent, verifying immediate merge behavior before checking two-device convergence.
- `make ci` runs `cargo fmt --check`, `cargo check --workspace --all-targets` (`-Dwarnings`), `cargo clippy --workspace --all-targets -- -D warnings`, headless Rust workspace tests (domain codecs, atomic storage/FTS5, crypto tamper/rotation, `proptest` LAN sync convergence, MCP JSON-RPC & vault security boundaries, GPUI layout/scroll/Matugen invariants), plus Android Kotlin compilation and JVM unit tests.
