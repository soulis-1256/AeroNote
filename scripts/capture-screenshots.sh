#!/usr/bin/env bash
# Deterministic README screenshot generator for AeroNote.
#
# Captures Expanded window + Compact Tray Popover from an isolated temporary vault
# (never touching ~/Documents/AeroNote, ~/.config/autostart, or any running AeroNote
# instance) and composites them cleanly into assets/aeronote-preview.png with crisp
# 23px rounded corners.
#
# Supports two Wayland capture backends:
#   - headless: isolated headless Sway + grim (+ Mesa Lavapipe software Vulkan when
#               no hardware GPU is present, e.g. GitHub Actions ubuntu-latest)
#   - hyprland: active local Hyprland session via hyprctl + dms/grim
#
# Usage:
#   scripts/capture-screenshots.sh                       # Auto-detect UI changes since last tag
#   scripts/capture-screenshots.sh --screenshots         # Force capture regardless of git diff
#   scripts/capture-screenshots.sh --no-screenshots      # Skip capture cleanly (exit 0)
#   scripts/capture-screenshots.sh --check               # Exit 0 if UI changed since base ref, 1 if not
#   scripts/capture-screenshots.sh --since <git-ref>     # Explicit git ref for UI change detection
#   scripts/capture-screenshots.sh --backend <auto|headless|hyprland>
#   scripts/capture-screenshots.sh --scale <N>           # Headless Wayland scale factor (default: 1)
#   scripts/capture-screenshots.sh --bin <path>          # Explicit aeronote binary path
#   scripts/capture-screenshots.sh --output <path>       # Output PNG path (default: assets/aeronote-preview.png)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT_DIR"

MODE="auto"       # auto | force | skip | check
BACKEND="auto"    # auto | headless | hyprland
SINCE_REF=""
BIN_PATH=""
OUTPUT_PATH="assets/aeronote-preview.png"
SAMPLE_IMAGE="${AERONOTE_SCREENSHOT_IMAGE:-$ROOT_DIR/scripts/fixtures/tux_realistic.png}"
HEADLESS_SCALE="${AERONOTE_SCREENSHOT_SCALE:-1}"
HEADLESS_OUT_W=1600
HEADLESS_OUT_H=900

while [[ $# -gt 0 ]]; do
  case "$1" in
    --screenshots|--force|--ui)
      MODE="force"
      shift
      ;;
    --no-screenshots|--skip)
      MODE="skip"
      shift
      ;;
    --check)
      MODE="check"
      shift
      ;;
    --since)
      SINCE_REF="${2:?--since requires a git ref}"
      shift 2
      ;;
    --backend)
      BACKEND="${2:?--backend requires auto, headless, or hyprland}"
      shift 2
      ;;
    --scale)
      HEADLESS_SCALE="${2:?--scale requires a numeric scale}"
      shift 2
      ;;
    --bin)
      BIN_PATH="${2:?--bin requires a path}"
      shift 2
      ;;
    --output|-o)
      OUTPUT_PATH="${2:?--output requires a path}"
      shift 2
      ;;
    --image)
      SAMPLE_IMAGE="${2:?--image requires a path}"
      shift 2
      ;;
    -h|--help)
      sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

case "$BACKEND" in
  auto|headless|hyprland) ;;
  *)
    echo "Error: invalid --backend '$BACKEND' (expected auto, headless, or hyprland)." >&2
    exit 2
    ;;
esac

UI_PATHS=(
  "apps/desktop/src/views"
  "apps/desktop/src/theme.rs"
  "apps/desktop/src/markdown.rs"
  "apps/desktop/assets"
  "apps/desktop/icons"
  "apps/android/app/src/main/java/app/aeronote/ui"
  "apps/android/app/src/main/res"
)

resolve_base_ref() {
  if [[ -n "$SINCE_REF" ]]; then
    printf '%s\n' "$SINCE_REF"
    return 0
  fi
  # If HEAD is already tagged with v*, compare against the previous v* tag so
  # release CI checking out a tag still detects UI changes in that release.
  local head_tag
  head_tag="$(git tag --points-at HEAD --list 'v*' | sort -V | tail -n 1 || true)"
  if [[ -n "$head_tag" ]]; then
    git describe --tags --abbrev=0 --match 'v*' HEAD^ 2>/dev/null || true
  else
    git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true
  fi
}

ui_changed_since_base() {
  local base_ref
  base_ref="$(resolve_base_ref)"
  if [[ -z "$base_ref" ]]; then
    return 0
  fi
  if ! git diff --quiet "$base_ref" -- "${UI_PATHS[@]}"; then
    return 0
  fi
  if [[ -n "$(git ls-files --others --exclude-standard -- "${UI_PATHS[@]}")" ]]; then
    return 0
  fi
  return 1
}

if [[ "$MODE" == "skip" ]]; then
  echo "Skipping screenshot refresh (--no-screenshots)."
  exit 0
fi

if [[ "$MODE" == "check" ]]; then
  if ui_changed_since_base; then
    echo "UI changed since $(resolve_base_ref || echo initial commit) - screenshot refresh recommended."
    exit 0
  else
    echo "No UI changes detected since $(resolve_base_ref || echo initial commit)."
    exit 1
  fi
fi

if [[ "$MODE" == "auto" ]]; then
  if ! ui_changed_since_base; then
    echo "No UI changes since $(resolve_base_ref || echo initial commit) - skipping screenshots (pass --screenshots to force)."
    exit 0
  fi
  echo "UI changes detected since $(resolve_base_ref || echo initial commit) - refreshing $OUTPUT_PATH..."
fi

if [[ "$BACKEND" == "auto" ]]; then
  if [[ -z "${CI:-}" && -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null 2>&1 \
     && (command -v dms >/dev/null 2>&1 || command -v grim >/dev/null 2>&1); then
    BACKEND="hyprland"
  elif command -v sway >/dev/null 2>&1 && command -v swaymsg >/dev/null 2>&1 && command -v grim >/dev/null 2>&1; then
    BACKEND="headless"
  elif command -v hyprctl >/dev/null 2>&1 && (command -v dms >/dev/null 2>&1 || command -v grim >/dev/null 2>&1); then
    BACKEND="hyprland"
  else
    echo "Error: no supported Wayland capture backend found (need sway+swaymsg+grim for headless, or hyprctl+dms/grim for Hyprland)." >&2
    exit 1
  fi
fi

if [[ -z "$BIN_PATH" ]]; then
  if [[ -x "$ROOT_DIR/target/release/aeronote" ]]; then
    BIN_PATH="$ROOT_DIR/target/release/aeronote"
  elif [[ -x "$ROOT_DIR/target/debug/aeronote" ]]; then
    BIN_PATH="$ROOT_DIR/target/debug/aeronote"
  else
    echo "Building aeronote release binary..."
    cargo build --release -p aeronote-desktop
    BIN_PATH="$ROOT_DIR/target/release/aeronote"
  fi
fi

if [[ ! -x "$BIN_PATH" ]]; then
  echo "Error: aeronote binary is not executable: $BIN_PATH" >&2
  exit 1
fi
if [[ ! -f "$SAMPLE_IMAGE" ]]; then
  echo "Error: sample screenshot image not found: $SAMPLE_IMAGE" >&2
  exit 1
fi
if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
  echo "Error: ffmpeg and ffprobe are required to composite the preview image." >&2
  exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "Error: python3 is required to composite rounded window corners cleanly." >&2
  exit 1
fi

CAPTURE_TOOL=""
if [[ "$BACKEND" == "hyprland" ]]; then
  if ! command -v hyprctl >/dev/null 2>&1; then
    echo "Error: hyprctl is required for --backend hyprland." >&2
    exit 1
  fi
  if command -v dms >/dev/null 2>&1; then
    CAPTURE_TOOL="dms"
  elif command -v grim >/dev/null 2>&1; then
    CAPTURE_TOOL="grim"
  else
    echo "Error: either 'dms' or 'grim' is required for Hyprland capture." >&2
    exit 1
  fi
else
  for cmd in sway swaymsg grim; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
      echo "Error: '$cmd' is required for --backend headless." >&2
      exit 1
    fi
  done
fi

# Resolve dark palette colors directly from apps/desktop/src/theme.rs so the
# rounded-corner compositor and headless backdrop stay locked to the current theme.
read -r SURFACE_HEX FRAME_HEX BG_HEX < <(python3 - "$ROOT_DIR/apps/desktop/src/theme.rs" <<'PY'
import pathlib, re, sys

surface = (0x14, 0x15, 0x18)
frame = (0x3B, 0x3E, 0x4A)

p = pathlib.Path(sys.argv[1])
if p.is_file():
    text = p.read_text(encoding="utf-8")
    m_dark = re.search(r"pub fn dark\(\)\s*->\s*Self\s*\{(.*?)\n    \}", text, re.DOTALL)
    if m_dark:
        block = m_dark.group(1)
        def parse_rgb(field, default):
            m = re.search(rf"\b{field}:\s*rgb\(0x([0-9a-fA-F_]+)\)", block)
            if not m:
                return default
            val = int(m.group(1).replace("_", ""), 16)
            return ((val >> 16) & 0xFF, (val >> 8) & 0xFF, val & 0xFF)
        surface = parse_rgb("surface", surface)
        frame = parse_rgb("frame", frame)

bg = tuple(max(0, c - 6) for c in surface)
fmt = lambda rgb: f"#{rgb[0]:02x}{rgb[1]:02x}{rgb[2]:02x}"
print(fmt(surface), fmt(frame), fmt(bg))
PY
)

TMP_DIR="$(mktemp -d /tmp/aeronote-shots.XXXXXX)"
CHILD_PID=""
SWAY_PID=""
cleanup() {
  if [[ -n "$CHILD_PID" ]] && kill -0 "$CHILD_PID" 2>/dev/null; then
    kill "$CHILD_PID" 2>/dev/null || true
    wait "$CHILD_PID" 2>/dev/null || true
  fi
  if [[ -n "$SWAY_PID" ]] && kill -0 "$SWAY_PID" 2>/dev/null; then
    kill "$SWAY_PID" 2>/dev/null || true
    wait "$SWAY_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

VAULT_DIR="$TMP_DIR/vault"
ISO_CONFIG="$TMP_DIR/config"
ISO_DATA="$TMP_DIR/data"
mkdir -p "$VAULT_DIR/.aeronote" "$VAULT_DIR/archive" "$VAULT_DIR/attachments" "$ISO_CONFIG" "$ISO_DATA"

VERSION="$(grep -m1 '^version = ' Cargo.toml | sed 's/version = "\(.*\)"/\1/')"
NOW_ISO="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"

IMG_EXT="${SAMPLE_IMAGE##*.}"
IMG_EXT="$(printf '%s' "$IMG_EXT" | tr '[:upper:]' '[:lower:]')"
IMG_ALT="$(basename "${SAMPLE_IMAGE%.*}")"
IMG_HASH="$(b3sum "$SAMPLE_IMAGE" 2>/dev/null | cut -c1-32 || sha256sum "$SAMPLE_IMAGE" | cut -c1-32)"
IMG_REL="attachments/${IMG_HASH}.${IMG_EXT}"
cp "$SAMPLE_IMAGE" "$VAULT_DIR/$IMG_REL"

cat > "$VAULT_DIR/aeronote-release.md" <<EOF
---
id: 01950000-0000-7000-8000-000000000101
title: AeroNote v${VERSION} release
done: false
pinned: true
tags:
  - dev
  - release
created_at: ${NOW_ISO}
updated_at: ${NOW_ISO}
aeronote_agent: true
---
- [x] Plain Markdown files & inline images
- [x] Zero-cloud LAN sync & encrypted Private Vault

![${IMG_ALT}](${IMG_REL})
EOF

cat > "$VAULT_DIR/hyprland-workspace-rules.md" <<EOF
---
id: 01950000-0000-7000-8000-000000000102
title: Hyprland workspace rules
done: false
pinned: false
tags:
  - linux
  - config
created_at: ${NOW_ISO}
updated_at: ${NOW_ISO}
---
Bind \`aeronote toggle\` to Super + N for instant capture.

- [x] Float compact popover above tray
- [ ] Verify multi-monitor snap
EOF

cat > "$VAULT_DIR/local-sync-notes.md" <<EOF
---
id: 01950000-0000-7000-8000-000000000103
title: Local sync notes
done: false
pinned: false
tags:
  - dev
created_at: ${NOW_ISO}
updated_at: ${NOW_ISO}
aeronote_agent: true
---
- [x] Zero-cloud LAN QUIC pairing
- [x] Sync encrypted private vault & attachments
- [x] 3-way Markdown merge without data loss
EOF

cat > "$VAULT_DIR/weekend-trip-packing.md" <<EOF
---
id: 01950000-0000-7000-8000-000000000104
title: Weekend trip packing
done: false
pinned: false
tags:
  - travel
  - personal
created_at: ${NOW_ISO}
updated_at: ${NOW_ISO}
---
- [x] Charger and USB-C cable
- [x] Passport
- [ ] Rain jacket
- [ ] Camera battery
EOF

cat > "$VAULT_DIR/archive/old-scratchpad.md" <<EOF
---
id: 01950000-0000-7000-8000-000000000105
title: Old scratchpad
done: true
pinned: false
tags:
  - personal
created_at: ${NOW_ISO}
updated_at: ${NOW_ISO}
---
Archived cleanly inside \`archive/\`.
EOF

write_settings() {
  local win_pref="$1"
  local last_exp="false"
  if [[ "$win_pref" == "Full" ]]; then
    last_exp="true"
  fi
  cat > "$VAULT_DIR/.aeronote/settings.toml" <<EOF
theme_mode = "dark"
matugen = false
preview_on_open = true
window_mode = "${win_pref}"
last_expanded = ${last_exp}
hide_on_blur = false
start_on_startup = false
auto_sync_wifi = false
mcp_enabled = false
mcp_http_enabled = false
trash_days = 30
EOF
}

# ── Hyprland capture backend ──────────────────────────────────────────────────

capture_surface_hyprland() {
  local win_pref="$1"
  local extra_flag="$2"
  local out_name="$3"

  # Park the pointer at the focused monitor's top-left corner before opening the window
  # so a stationary cursor never hovers a checklist row or triggers a hover tooltip.
  local park_lua
  park_lua="$(hyprctl monitors -j | python3 -c "
import json, sys
mons = json.load(sys.stdin)
m = next((x for x in mons if x.get('focused')), mons[0]) if mons else None
if m:
    print(f'hl.dispatch(hl.dsp.cursor.move({{ x = {m[\"x\"] + 2}, y = {m[\"y\"] + 2} }}))')
" 2>/dev/null || true)"
  if [[ -n "$park_lua" ]]; then
    hyprctl eval "$park_lua" >/dev/null 2>&1 || true
  fi

  write_settings "$win_pref"
  local sock="$TMP_DIR/${out_name}.sock"
  XDG_CONFIG_HOME="$ISO_CONFIG" XDG_DATA_HOME="$ISO_DATA" \
    AERONOTE_IPC_SOCKET="$sock" \
    "$BIN_PATH" --vault "$VAULT_DIR" ${extra_flag:+"$extra_flag"} >"$TMP_DIR/${out_name}.log" 2>&1 &
  CHILD_PID=$!

  local win_addr=""
  local win_geom=""
  for _ in $(seq 1 50); do
    win_info="$(hyprctl clients -j | python3 -c "
import json, sys
pid = int(sys.argv[1])
for c in json.load(sys.stdin):
    if c.get('pid') == pid and c.get('size', [0, 0])[0] > 100:
        x, y = c['at']
        w, h = c['size']
        print(f\"{c['address']} {x},{y} {w}x{h}\")
        break
" "$CHILD_PID")"
    if [[ -n "$win_info" ]]; then
      win_addr="${win_info%% *}"
      win_geom="${win_info#* }"
      break
    fi
    sleep 0.1
  done

  if [[ -z "$win_addr" ]]; then
    echo "Error: AeroNote window did not appear for $out_name" >&2
    cat "$TMP_DIR/${out_name}.log" >&2 || true
    exit 1
  fi

  hyprctl dispatch focuswindow "address:${win_addr}" >/dev/null 2>&1 || true
  if [[ -n "$park_lua" ]]; then
    hyprctl eval "$park_lua" >/dev/null 2>&1 || true
  fi
  sleep 0.35

  if [[ "$CAPTURE_TOOL" == "dms" ]]; then
    dms screenshot window --no-clipboard --no-notify --cursor=off -d "$TMP_DIR" --filename "${out_name}.png" >/dev/null
  else
    grim -g "$win_geom" "$TMP_DIR/${out_name}.png"
  fi

  kill "$CHILD_PID" 2>/dev/null || true
  wait "$CHILD_PID" 2>/dev/null || true
  CHILD_PID=""
  sleep 0.2
}

# ── Headless Wayland (Sway + grim + Lavapipe) capture backend ─────────────────

HEADLESS_XDG=""
HEADLESS_WAYLAND=""
HEADLESS_SWAYSOCK=""

start_headless_sway() {
  HEADLESS_XDG="$TMP_DIR/xdg-runtime"
  mkdir -p "$HEADLESS_XDG"
  chmod 700 "$HEADLESS_XDG"

  cat > "$TMP_DIR/sway.conf" <<EOF
xwayland disable
output * resolution ${HEADLESS_OUT_W}x${HEADLESS_OUT_H} scale ${HEADLESS_SCALE} bg ${BG_HEX} solid_color
default_border none
default_floating_border none
seat * hide_cursor 1
for_window [app_id="aeronote-expanded"] floating enable, border none, move position 120 80
for_window [app_id="aeronote-popover"] floating enable, border none, move position 120 80
EOF

  env -u HYPRLAND_INSTANCE_SIGNATURE -u DISPLAY -u WAYLAND_DISPLAY -u SWAYSOCK -u DBUS_SESSION_BUS_ADDRESS \
    XDG_RUNTIME_DIR="$HEADLESS_XDG" \
    WLR_BACKENDS=headless \
    WLR_LIBINPUT_NO_DEVICES=1 \
    WLR_RENDERER=pixman \
    sway --unsupported-gpu -c "$TMP_DIR/sway.conf" >"$TMP_DIR/sway.log" 2>&1 &
  SWAY_PID=$!

  for _ in $(seq 1 100); do
    if ! kill -0 "$SWAY_PID" 2>/dev/null; then
      echo "Error: headless sway exited prematurely:" >&2
      cat "$TMP_DIR/sway.log" >&2 || true
      exit 1
    fi
    local wl_sock sw_sock
    wl_sock="$(find "$HEADLESS_XDG" -maxdepth 1 -type s -name 'wayland-*' ! -name '*.lock' 2>/dev/null | head -n 1 || true)"
    sw_sock="$(find "$HEADLESS_XDG" -maxdepth 1 -type s -name 'sway-ipc.*.sock' 2>/dev/null | head -n 1 || true)"
    if [[ -n "$wl_sock" && -n "$sw_sock" ]]; then
      HEADLESS_WAYLAND="$(basename "$wl_sock")"
      HEADLESS_SWAYSOCK="$sw_sock"
      break
    fi
    sleep 0.1
  done

  if [[ -z "$HEADLESS_WAYLAND" || -z "$HEADLESS_SWAYSOCK" ]]; then
    echo "Error: timed out waiting for headless sway Wayland/IPC sockets." >&2
    cat "$TMP_DIR/sway.log" >&2 || true
    exit 1
  fi

  # Ensure headless output dimensions and solid backdrop are applied before client launch.
  XDG_RUNTIME_DIR="$HEADLESS_XDG" WAYLAND_DISPLAY="$HEADLESS_WAYLAND" SWAYSOCK="$HEADLESS_SWAYSOCK" \
    swaymsg "output HEADLESS-1 resolution ${HEADLESS_OUT_W}x${HEADLESS_OUT_H} scale ${HEADLESS_SCALE} bg ${BG_HEX} solid_color" >/dev/null 2>&1 || true
  XDG_RUNTIME_DIR="$HEADLESS_XDG" WAYLAND_DISPLAY="$HEADLESS_WAYLAND" SWAYSOCK="$HEADLESS_SWAYSOCK" \
    swaymsg "seat - cursor set 2 2" >/dev/null 2>&1 || true
}

capture_surface_headless() {
  local win_pref="$1"
  local extra_flag="$2"
  local out_name="$3"
  local exp_w="$4"
  local exp_h="$5"

  write_settings "$win_pref"
  local sock="$TMP_DIR/${out_name}.sock"

  # Pick Mesa Lavapipe software Vulkan when running in CI, when forced, or when no
  # hardware DRM render node is available.
  local vk_env=()
  local lvp_icd=""
  for cand in /usr/share/vulkan/icd.d/lvp_icd*.json; do
    if [[ -f "$cand" ]]; then
      lvp_icd="$cand"
      break
    fi
  done
  if [[ -n "$lvp_icd" ]] && { [[ -n "${CI:-}" || "${AERONOTE_SCREENSHOT_SW_VULKAN:-0}" == "1" ]] || ! compgen -G "/dev/dri/renderD*" >/dev/null; }; then
    vk_env+=(
      "VK_DRIVER_FILES=${lvp_icd}"
      "VK_ICD_FILENAMES=${lvp_icd}"
      "LIBGL_ALWAYS_SOFTWARE=1"
    )
  fi

  env -u HYPRLAND_INSTANCE_SIGNATURE -u DISPLAY -u DBUS_SESSION_BUS_ADDRESS \
    XDG_RUNTIME_DIR="$HEADLESS_XDG" \
    WAYLAND_DISPLAY="$HEADLESS_WAYLAND" \
    XDG_CONFIG_HOME="$ISO_CONFIG" \
    XDG_DATA_HOME="$ISO_DATA" \
    AERONOTE_IPC_SOCKET="$sock" \
    AERONOTE_COMPACT_NORMAL_WINDOW=1 \
    RUST_LOG="${RUST_LOG:-aeronote=debug,gpui_linux=debug,gpui_wgpu=info}" \
    "${vk_env[@]}" \
    "$BIN_PATH" --vault "$VAULT_DIR" ${extra_flag:+"$extra_flag"} >"$TMP_DIR/${out_name}.log" 2>&1 &
  CHILD_PID=$!

  local full_png="$TMP_DIR/${out_name}-full.png"
  local prev_crop="$TMP_DIR/${out_name}-prev.png"
  local cur_crop="$TMP_DIR/${out_name}.png"
  local captured="0"
  local settled_count=0
  local ok_count=0
  local last_bbox="NONE"

  # Poll up to ~25s for Lavapipe first-frame render + entrance animation settle.
  for attempt in $(seq 1 45); do
    if ! kill -0 "$CHILD_PID" 2>/dev/null; then
      echo "Error: AeroNote exited prematurely while capturing $out_name:" >&2
      cat "$TMP_DIR/${out_name}.log" >&2 || true
      exit 1
    fi

    # Keep cursor parked out of the way.
    XDG_RUNTIME_DIR="$HEADLESS_XDG" WAYLAND_DISPLAY="$HEADLESS_WAYLAND" SWAYSOCK="$HEADLESS_SWAYSOCK" \
      swaymsg "seat - cursor set 2 2" >/dev/null 2>&1 || true

    # Capture full headless output; works identically for xdg_toplevel (Expanded) AND
    # wlr-layer-shell (Compact), and automatically waits until pixels actually render.
    if ! XDG_RUNTIME_DIR="$HEADLESS_XDG" WAYLAND_DISPLAY="$HEADLESS_WAYLAND" \
         grim "$full_png" 2>/dev/null; then
      sleep 0.25
      continue
    fi

    local bbox
    bbox="$(python3 - "$full_png" "$exp_w" "$exp_h" "$HEADLESS_SCALE" "$cur_crop" <<'PY'
import subprocess, sys

in_path, exp_w, exp_h, scale, out_path = (
    sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), float(sys.argv[4]), sys.argv[5]
)

dims = subprocess.check_output(
    ["ffprobe", "-v", "error", "-select_streams", "v:0",
     "-show_entries", "stream=width,height", "-of", "csv=p=0", in_path],
    text=True,
).strip()
w, h = map(int, dims.split(","))
raw = subprocess.check_output(
    ["ffmpeg", "-loglevel", "error", "-i", in_path, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]
)

# Sample the actual top-left corner pixel (0, 0) as the backdrop color so detection works
# identically whether swaybg painted BG_HEX or Sway left its default solid black canvas.
bg_r, bg_g, bg_b = raw[0], raw[1], raw[2]

# Find bounding box of pixels differing from solid backdrop (coarse scan then exact edge).
min_x, min_y = w, h
max_x, max_y = -1, -1
stride = w * 3
tol = 4
for y in range(0, h, 2):
    row_off = y * stride
    for x in range(0, w, 2):
        idx = row_off + x * 3
        if (abs(raw[idx] - bg_r) > tol or
            abs(raw[idx + 1] - bg_g) > tol or
            abs(raw[idx + 2] - bg_b) > tol):
            if x < min_x: min_x = x
            if x > max_x: max_x = x
            if y < min_y: min_y = y
            if y > max_y: max_y = y

if max_x < 0:
    print("EMPTY")
    sys.exit(0)

# Refine exact 1px edges around the coarse bounding box.
rx0, rx1 = max(0, min_x - 3), min(w - 1, max_x + 3)
ry0, ry1 = max(0, min_y - 3), min(h - 1, max_y + 3)
ex0, ey0, ex1, ey1 = w, h, -1, -1
for y in range(ry0, ry1 + 1):
    row_off = y * stride
    for x in range(rx0, rx1 + 1):
        idx = row_off + x * 3
        if (abs(raw[idx] - bg_r) > tol or
            abs(raw[idx + 1] - bg_g) > tol or
            abs(raw[idx + 2] - bg_b) > tol):
            if x < ex0: ex0 = x
            if x > ex1: ex1 = x
            if y < ey0: ey0 = y
            if y > ey1: ey1 = y

bw = ex1 - ex0 + 1
bh = ey1 - ey0 + 1
target_w = round(exp_w * scale)
target_h = round(exp_h * scale)

# Center the exact target crop over the rendered bounding box when close to expected size.
if bw >= round((exp_w - 24) * scale) and bh >= round((exp_h - 24) * scale):
    cx = ex0 + (bw - target_w) // 2
    cy = ey0 + (bh - target_h) // 2
    cx = max(0, min(w - target_w, cx))
    cy = max(0, min(h - target_h, cy))
    subprocess.run(
        ["ffmpeg", "-loglevel", "error", "-y", "-i", in_path,
         "-vf", f"crop={target_w}:{target_h}:{cx}:{cy}", "-frames:v", "1", out_path],
        check=True,
    )
    print(f"OK {bw} {bh} {cx} {cy}")
else:
    print(f"SMALL {bw} {bh}")
PY
)"

    last_bbox="$bbox"
    if [[ "$bbox" == OK* ]]; then
      ok_count=$((ok_count + 1))
      if [[ -f "$prev_crop" ]] && cmp -s "$prev_crop" "$cur_crop"; then
        settled_count=$((settled_count + 1))
        if [[ "$settled_count" -ge 2 ]]; then
          captured="1"
          break
        fi
      else
        settled_count=0
      fi
      if [[ "$ok_count" -ge 10 ]]; then
        captured="1"
        break
      fi
      cp -f "$cur_crop" "$prev_crop"
      sleep 0.35
    else
      sleep 0.3
    fi
  done

  if [[ "$captured" == "1" ]]; then
    echo "Captured headless ${out_name}: ${last_bbox} (ok_count=${ok_count}, settled=${settled_count})"
  fi

  kill "$CHILD_PID" 2>/dev/null || true
  wait "$CHILD_PID" 2>/dev/null || true
  CHILD_PID=""
  sleep 0.2

  if [[ "$captured" != "1" ]]; then
    if [[ -f "$cur_crop" ]]; then
      echo "Warning: $out_name pixels were still animating after timeout (${last_bbox}); using latest frame." >&2
    else
      echo "Error: timed out waiting for headless $out_name frame to render (last_bbox=${last_bbox})." >&2
      echo "--- sway outputs ---" >&2
      XDG_RUNTIME_DIR="$HEADLESS_XDG" WAYLAND_DISPLAY="$HEADLESS_WAYLAND" SWAYSOCK="$HEADLESS_SWAYSOCK" \
        swaymsg -t get_outputs >&2 || true
      echo "--- sway tree ---" >&2
      XDG_RUNTIME_DIR="$HEADLESS_XDG" WAYLAND_DISPLAY="$HEADLESS_WAYLAND" SWAYSOCK="$HEADLESS_SWAYSOCK" \
        swaymsg -t get_tree >&2 || true
      echo "--- aeronote ${out_name}.log ---" >&2
      cat "$TMP_DIR/${out_name}.log" >&2 || true
      echo "--- sway.log ---" >&2
      cat "$TMP_DIR/sway.log" >&2 || true
      exit 1
    fi
  fi
}

echo "Capturing AeroNote preview screenshots (backend=$BACKEND, surface=$SURFACE_HEX, frame=$FRAME_HEX, bg=$BG_HEX)..."

if [[ "$BACKEND" == "hyprland" ]]; then
  capture_surface_hyprland "Full" "--expanded" "expanded"
  capture_surface_hyprland "Compact" "" "compact"
else
  start_headless_sway
  capture_surface_headless "Full" "--expanded" "expanded" 1080 700
  capture_surface_headless "Compact" "" "compact" 396 550
fi

mkdir -p "$(dirname "$OUTPUT_PATH")"

# Composite Expanded window (left) + Compact Popover (right) onto the Folio dark canvas,
# masking each window to its exact 23px rounded frame with 4x4 supersampled anti-aliasing
# so desktop wallpaper never bleeds into the rounded window corners.
python3 - "$TMP_DIR/expanded.png" "$TMP_DIR/compact.png" "$OUTPUT_PATH" "$BG_HEX" "$FRAME_HEX" "$SURFACE_HEX" <<'PY'
import math
import subprocess
import sys

expanded_path, compact_path, out_path, bg_hex, frame_hex, surface_hex = sys.argv[1:7]

def parse_hex(h: str) -> tuple[int, int, int]:
    h = h.lstrip("#")
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16))

BG = parse_hex(bg_hex)
FRAME = parse_hex(frame_hex)
SURFACE = parse_hex(surface_hex)


def probe_size(path: str) -> tuple[int, int]:
    out = subprocess.check_output(
        [
            "ffprobe", "-v", "error", "-select_streams", "v:0",
            "-show_entries", "stream=width,height", "-of", "csv=p=0", path,
        ],
        text=True,
    ).strip()
    w, h = out.split(",")
    return int(w), int(h)


def decode_rgba(path: str) -> tuple[int, int, bytearray]:
    w, h = probe_size(path)
    raw = subprocess.check_output(
        ["ffmpeg", "-loglevel", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", "rgba", "-"]
    )
    return w, h, bytearray(raw)


def rrect_sdf(px: float, py: float, w: float, h: float, r: float) -> float:
    hx = w * 0.5 - r
    hy = h * 0.5 - r
    qx = abs(px - w * 0.5) - hx
    qy = abs(py - h * 0.5) - hy
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r


def clean_rounded_window(w: int, h: int, buf: bytearray, logical_w: float) -> bytearray:
    scale = w / logical_w
    radius = 23.0 * scale
    border_w = max(1.0, 1.0 * scale)
    corner_box = int(math.ceil(radius + border_w + 4.0))
    edge_band = int(math.ceil(border_w + 2.0))

    out = bytearray(buf)
    sub_offsets = (0.125, 0.375, 0.625, 0.875)

    for y in range(h):
        in_y_edge = y < edge_band or y >= h - edge_band
        in_y_corner = y < corner_box or y >= h - corner_box
        row = y * w * 4
        if in_y_edge:
            x_ranges = ((0, w),)
        elif in_y_corner:
            x_ranges = ((0, min(corner_box, w)), (max(corner_box, w - corner_box), w))
        else:
            x_ranges = ((0, min(edge_band, w)), (max(edge_band, w - edge_band), w))

        for x0, x1 in x_ranges:
            for x in range(x0, x1):
                in_corner = in_y_corner and (x < corner_box or x >= w - corner_box)
                d_center = rrect_sdf(x + 0.5, y + 0.5, float(w), float(h), radius)
                idx = row + x * 4

                if d_center > 1.5:
                    out[idx : idx + 4] = bytes((BG[0], BG[1], BG[2], 255))
                    continue
                if d_center < -(border_w + 2.0):
                    continue

                # 4x4 supersampled blend of canvas BG, crisp theme.frame border, and clean interior.
                # Right inside the curved corner border, use theme.surface to erase any compositor
                # wallpaper halo baked into the window's anti-aliased edge.
                use_surface = in_corner and d_center > -(border_w + 1.75)
                ir, ig, ib = SURFACE if use_surface else (buf[idx], buf[idx + 1], buf[idx + 2])

                acc_r = acc_g = acc_b = 0.0
                for sy in sub_offsets:
                    py = y + sy
                    for sx in sub_offsets:
                        px = x + sx
                        sd = rrect_sdf(px, py, float(w), float(h), radius)
                        if sd > 0.0:
                            cr, cg, cb = BG
                        elif sd > -border_w:
                            cr, cg, cb = FRAME
                        else:
                            cr, cg, cb = ir, ig, ib
                        acc_r += cr
                        acc_g += cg
                        acc_b += cb

                out[idx] = round(acc_r / 16.0)
                out[idx + 1] = round(acc_g / 16.0)
                out[idx + 2] = round(acc_b / 16.0)
                out[idx + 3] = 255

    return out


sw, sh, sbuf = decode_rgba(expanded_path)
cw, ch, cbuf = decode_rgba(compact_path)

s_clean = clean_rounded_window(sw, sh, sbuf, 1080.0)
c_clean = clean_rounded_window(cw, ch, cbuf, 396.0)

scale = sw / 1080.0
pad = round(38 * scale)
gap = round(36 * scale)
canvas_w = pad + sw + gap + cw + pad
canvas_h = pad + max(sh, ch) + pad

canvas = bytearray(bytes((BG[0], BG[1], BG[2], 255)) * (canvas_w * canvas_h))


def blit(src: bytearray, w: int, h: int, ox: int, oy: int) -> None:
    src_stride = w * 4
    dst_stride = canvas_w * 4
    for y in range(h):
        s0 = y * src_stride
        d0 = (oy + y) * dst_stride + ox * 4
        canvas[d0 : d0 + src_stride] = src[s0 : s0 + src_stride]


blit(s_clean, sw, sh, pad, (canvas_h - sh) // 2)
blit(c_clean, cw, ch, pad + sw + gap, (canvas_h - ch) // 2)

proc = subprocess.run(
    [
        "ffmpeg", "-loglevel", "error", "-y",
        "-f", "rawvideo", "-pix_fmt", "rgba", "-s", f"{canvas_w}x{canvas_h}",
        "-i", "-", "-frames:v", "1", out_path,
    ],
    input=bytes(canvas),
    check=True,
)
PY

echo "Saved updated preview screenshot to $OUTPUT_PATH"
