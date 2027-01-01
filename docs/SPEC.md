# AeroNote Technical Specification

Authoritative reference for AeroNote's vault schema, cryptographic envelope, LAN sync wire protocol, MCP server contract, and desktop/Android runtime details.

---

## 1. Vault & Storage Layout

Default desktop vault: `~/Documents/AeroNote` (configurable; override via `--vault`).
Default Android vault: `context.filesDir/vault`.

```text
<vault>/
├── <slug>.md                           # Active plain UTF-8 Markdown note with YAML frontmatter
├── archive/
│   └── <slug>.md                       # Archived public Markdown notes (`done: true`)
├── attachments/
│   └── <blake3_32hex>.<ext>            # Public local image attachments (PNG, JPEG, WebP, GIF)
├── private/
│   ├── vault.key                       # Versioned Argon2id params + salt + wrapped 256-bit DEK (`0600`)
│   ├── <uuidv7>.md.enc                 # Per-file authenticated ciphertext (UUID hides title)
│   └── attachments/
│       └── <uuidv7>.enc                # Encrypted private image attachments (`ANATT` envelope)
└── .aeronote/
    ├── index.db                        # Disposable SQLite WAL + FTS5 index & sync snapshots
    ├── settings.toml                   # App preferences & MCP bearer token (`0600`)
    ├── device.toml                     # Persistent Ed25519 identity & device name (`0600`)
    ├── peers.toml                      # Paired peers (pinned Ed25519 EndpointIds)
    ├── trash/                          # Soft-deleted notes for recovery
    └── .tmp/                           # Same-filesystem staging dir for atomic writes
```

### Canonical `.md` Frontmatter Schema

```yaml
---
id: 019b18a4-7c20-7f00-a312-9f4e2a1b0c3d
title: Hyprland workspace rules
done: false
pinned: true
tags:
  - linux
  - config
created_at: 2026-12-13T12:00:00Z
updated_at: 2026-12-13T14:22:10Z
---
```

- **Archive & Undo:** Archiving sets `done: true`, clears `pinned`, and moves public notes into `archive/<slug>.md`; unarchiving clears `done` and moves the file back to the vault root while keeping the original note ID and sync history. An in-memory Undo receipt records the prior `done`/`pinned` state and post-action content hash so Undo skips any note modified afterward.
- **Empty archive:** Rechecks each confirmed note ID's scope, archive state, and conflict status under the write lock before moving it to Trash. Each deletion records its unique Trash key, and Undo restores entries with fresh `NoteId`s so earlier deletion tombstones cannot re-delete them.
- **`id`:** UUIDv7 (time-ordered, stable across external file renames).
- **Unknown YAML keys:** Preserved verbatim on round-trip writes.
- **External plain `.md` files:** Assigned a UUIDv7 `id` on discovery; title inferred from the first `# H1` or filename.
- **Atomic writes:** Stage to `.aeronote/.tmp/<uuid>.tmp` → `sync_all()` → atomic `rename()`. Self-write suppression ring buffer tracks `(path, blake3_hash, expires_at)` to avoid reload feedback loops.
- **SQLite FTS5:** WAL mode, `unicode61` tokenizer + prefix index over `(title, body, tags, filename)`, plus `sync_meta` (`note_id`, `blake3`, `hlc`, `base_snapshot`, `tombstone_hlc`).

---

## 2. Private Vault Cryptography (`aeronote-crypto`)

| Layer | Primitive & Parameters |
| --- | --- |
| **KDF** | Argon2id (`version = 0x13`, `m = 65536 KiB`, `t = 3`, `p = 1`, 16-byte CSPRNG salt) stored explicitly in `private/vault.key` (`0600` on Unix) |
| **KEK** | 256-bit key derived from the user's 4-digit PIN; zeroized immediately after wrapping/unwrapping DEK |
| **DEK** | 256-bit random vault key held in `Zeroizing<[u8; 32]>` only while unlocked; PIN rotation re-wraps DEK only |
| **Per-file AEAD** | XChaCha20-Poly1305 with fresh 24-byte CSPRNG nonce per write |
| **Note envelope (`*.md.enc`)** | `ANENC` (5 B) + `version: 0x01` (1 B) + `nonce` (24 B) + ciphertext + 16-byte Poly1305 tag |
| **Note AAD** | `note_id_bytes || version` (prevents ciphertext swapping across files) |
| **Attachment envelope (`private/attachments/*.enc`)** | `ANATT` (5 B) + `version: 0x01` (1 B) + `nonce` (24 B) + ciphertext (`ext_len || ext || raw_image`) + 16-byte Poly1305 tag |
| **Attachment AAD** | `"attachment" || attachment_id_bytes || version` (domain-separated from notes) |
| **Android Biometrics** | `AndroidKeyStore` AES-GCM (`setUserAuthenticationRequired(true)`, `setInvalidatedByBiometricEnrollment(true)`) via `BiometricPrompt.CryptoObject` |
| **Auto-Lock** | Configurable idle timer (`1 / 5 / 10 / 15 / 30 min`) or manual lock; drops plaintext caches and zeroizes DEK |

> **Threat Model Note:** The Private Vault intentionally uses a quick 4-digit PIN (plus Android biometrics) for fast day-to-day capture. This keeps private notes encrypted on disk and in sync traffic and isolated from external editors, FTS5 search, home-screen widgets, MCP, and casual access. Because `private/vault.key` is a synced file without hardware rate-limiting, a 4-digit PIN (10,000 combinations) is **not** designed to resist an offline brute-force attack if an adversary obtains a copy of `private/vault.key`.

---

## 3. LAN Sync Protocol (`aeronote-sync`)

### Transport, Discovery & Identity

| Parameter | Value |
| --- | --- |
| **Transport** | `iroh` (`presets::Minimal` - zero relays, zero PKARR, zero global DNS) |
| **Default UDP port** | `42771` (`DEFAULT_LAN_PORT`, falls back to ephemeral port if busy) |
| **mDNS discovery** | `iroh-mdns-address-lookup` (`_aeronote._udp` on local subnet; Android acquires `WifiManager.MulticastLock` only while foregrounded/syncing) |
| **Peer auth** | Persistent Ed25519 `EndpointId` with TLS 1.3 mutual auth; unknown `EndpointId`s dropped immediately on `SYNC_ALPN` |
| **Sync ALPN** | `aeronote/sync/1` |
| **Pairing ALPN** | `aeronote/pair/1` |
| **TLS exporter label** | `aeronote-pair-v1` |
| **Wire encoding** | Length-prefixed `postcard` binary frames |

### Pairing Flows (`aeronote/pair/1`, 60 s TTL)

1. **QR Code:** Encodes `aeronote://pair?v=1&id=<EndpointId>&secret=<base32_128bit>&name=<device_name>`. Scanner proves possession via HMAC bound to the TLS session exporter (`aeronote-pair-v1`).
2. **6-Digit PIN:** CSPRNG 6-digit PIN (max 3 attempts, rate-limited) authenticated via **SPAKE2** PAKE binding both `EndpointId`s into the transcript.

### Manifest Exchange, Merging & Tombstones

- **Per-note `SyncEntry`:** `(id: NoteId, kind: PublicMd | PrivateEnc, filename, content_hash: [u8; 32], hlc: Hlc, is_deleted: bool, base_snapshot: Option<Vec<u8>>)`.
- **Delta rules:**
  - Equal live file hashes → no content transfer; newer tombstones supersede older ones.
  - One side changed since `base_snapshot` → atomic fast-forward overwrite + snapshot update.
  - Concurrent public edit → HLC per-field frontmatter merge (tag set union) + `diffy::merge(base, local, remote)`. Overlapping body conflicts keep local intact and write `<slug> (conflict <peer>-<YYYY-MM-DD>).md` (`conflict_of: <id>`).
  - Concurrent locked private edit → both ciphertexts preserved (`private/<uuid>.conflict.<peer>.md.enc`) until unlocked.
  - Edit vs. delete → a newer edit wins; a newer deletion only removes the note if it matches the exact revision the deleting device saw, otherwise the live content is preserved as a recoverable copy.
- **Inline conflict resolution:** Each conflict view carries a BLAKE3 revision digest of the primary note and its ordered conflict copies (ID + content hash). Saving validates that revision under the same write lock used by local edits and incoming sync, rejecting stale saves if any version was added, removed, changed, or failed to read. When a conflict copy's body matches the primary after normalizing line endings, the engine keeps the primary's formatting, merges tags, and retires only the matching copy.
- **Forwarded deletions:** A device that never held the note stores the deleted revision's digest in the local tombstone's `content_hash` (or zeros if unknown). Over the wire, tombstones always send a zero `content_hash` and carry the deleted revision digest in `base_hash`, so deleted file bytes never need to be relayed.
- **Synced path validation:** Incoming sync writes and deletes are validated against strict per-kind allowlists (`<slug>.md` or `archive/<slug>.md` for public notes, `private/vault.key` or `private/<name>.md.enc` for private entries, `attachments/*` and `private/attachments/*` for images) and reject path traversal, backslashes, drive prefixes, and `.aeronote/` paths.
- **Tombstone GC:** Tombstones replicate deletions across peers and are pruned after `90` days (`TOMBSTONE_RETENTION_DAYS = 90`).

---

## 4. MCP Server Specification (`aeronote-mcp`)

### Transports

- **Stdio (default):** `aeronote mcp --stdio`. Forwards requests over the local IPC socket when `aeronote` desktop is running (instant `<16 ms` UI refresh + auto-sync), or opens `AeroNoteEngine` directly with SQLite WAL locking when closed.
- **Streamable HTTP (optional, loopback only):** `http://127.0.0.1:3737/mcp` (configurable port, never binds `0.0.0.0`), authenticated via generated `Authorization: Bearer <token>`.

### Security Boundary

- Write tools are **disabled by default** (`mcp_allow_writes = false`) and require explicitly enabling **Allow editing notes** in **AI Assistant (MCP)**.
- Private Vault notes are **excluded by default**; access requires both explicit opt-in (**Include private notes**) *and* an actively unlocked vault session. Locking immediately revokes MCP access, including private conflict listing and resolution.
- The desktop MCP panel shows up to 40 recent requests from the current in-memory session, grouping consecutive identical reads and omitting search terms, private titles, and raw errors.
- Notes created or modified through MCP are stamped as AI-edited (`agent_written = true`).

### Exposed Tools (JSON Schema 2020-12 via `rmcp` + `schemars`)

| Tool | Access | Purpose |
| --- | --- | --- |
| `list_notes` | Read | Filterable list (`done`, `pinned`, `tag`, `limit`, `sort`) with metadata and snippet |
| `search_notes` | Read | Ranked SQLite FTS5 search across titles, bodies, tags, and filenames |
| `read_note` | Read | Full note metadata, frontmatter, filename, and Markdown body by `id` or key |
| `create_note` | Write | Create a new `.md` note (`title`, `content`, optional `tags`, `pinned`, `done`) |
| `update_note` | Write | Update `title` and/or `content` (optional `expected_updated_at` optimistic check) |
| `append_to_note` | Write | Append Markdown or checklist items to the end of an existing note |
| `patch_note` | Write | Targeted search-and-replace or checklist toggle without resending full content |
| `toggle_done` | Write | Archive or unarchive a note |
| `toggle_pin` | Write | Pin or unpin a note |
| `set_tags` | Write | Add, remove, or replace frontmatter tags |
| `delete_note` | Write | Soft-delete into `.aeronote/trash/` and record a sync tombstone |
| `list_conflicts` | Read | List unresolved LAN conflict pairs |
| `resolve_conflict` | Write | Keep local, keep remote, keep both, or commit merged Markdown |
| `vault_stats` | Read | Vault path, active/done/pinned/conflict counts, tag frequencies, sync status |

### Exposed Resources

| URI | MIME Type | Purpose |
| --- | --- | --- |
| `aeronote://notes` | `application/json` | Index of accessible notes |
| `aeronote://notes/{id}` | `text/markdown` | Raw `.md` document (with YAML frontmatter) |
| `aeronote://tags` | `application/json` | Tag catalog with note counts |
| `aeronote://status` | `application/json` | Vault health, peer status, last sync time, MCP lock state |

---

## 5. Desktop Runtime Contracts (`apps/desktop`)

- **Single-Instance IPC (`interprocess`):** `$XDG_RUNTIME_DIR/aeronote.sock` on Linux (override: `AERONOTE_IPC_SOCKET`), `\\.\pipe\aeronote` on Windows. Handles `Ping`, `Toggle { expanded }`, `Show { expanded }`, `Hide`, and `McpForward`.
- **CLI Entrypoints:** `aeronote [--expanded] [--background] [--vault <dir>]`, `aeronote toggle [--expanded]`, `aeronote mcp [--stdio] [--http] [--port <u16>]`.
- **Autostart (`autostart.rs`):** Disabled by default (`start_on_startup = false`, opt-in via Settings).
  - Linux writes `$XDG_CONFIG_HOME/autostart/aeronote.desktop` (`Exec=<bin> --background`) and runs a best-effort `systemctl --user daemon-reload` whenever the autostart file is created, modified, or removed so `systemd-xdg-autostart-generator` picks up the change even across fast logout/login cycles.
  - Windows manages `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\AeroNote`.
- **Window Surfaces:**
  - Compact Popover: `396 × 550 px` (`app_id = "aeronote-popover"` on Hyprland with dynamic tray anchoring; `LayerShell` fallback elsewhere on Wayland; `PopUp` on Windows).
  - Expanded Window: `1080 × 700 px`, min `850 × 550 px` (`aeronote-expanded`).
- **Local display IP detection:** On Linux, `local_display_ip()` parses `/proc/net/route` (filtering virtual, VPN, and container interfaces such as `hadal-*`, `wg*`, `tun*`, `docker*`, `tailscale*`, `br-*`, `veth*`) and uses a non-sending UDP route lookup against the physical LAN gateway so the host's real Ethernet/Wi-Fi IP is displayed even when a VPN or Docker bridge is active. Cross-platform `pick_display_ip()` prefers `192.168.0.0/16` ahead of non-Docker `172.16.0.0/12`, `10.0.0.0/8`, and `100.64.0.0/10`.
- **Dux Matugen Sync (Linux):** Reads `$XDG_CACHE_HOME/dms/dms-colors.json` at 1 Hz. Maps `surface`, `surface_container`, `surface_container_high`, `primary_container`, `on_surface`, `on_surface_variant`, `outline_variant`, `primary`, and `on_primary` onto chrome/accent tokens while keeping dynamic OKLCH note card colors untouched. Dynamically re-tints the 64×64 system tray icon from `theme.accent` via `gpui-tray`.
