#!/usr/bin/env bash
# Deterministic README screenshot generator for AeroNote.
#
# Captures Expanded Studio + Compact Tray Popover from an isolated temporary vault
# (never touching ~/Documents/AeroNote or any running AeroNote tray instance)
# and composites them cleanly into assets/aeronote-preview.png with clean rounded
# corners (zero compositor wallpaper bleed).
#
# Usage:
#   scripts/capture-screenshots.sh                     # Auto-detect UI changes since last tag
#   scripts/capture-screenshots.sh --screenshots       # Force capture regardless of git diff
#   scripts/capture-screenshots.sh --no-screenshots    # Skip capture cleanly (exit 0)
#   scripts/capture-screenshots.sh --check             # Exit 0 if UI changed since last tag, 1 if not
#   scripts/capture-screenshots.sh --bin <path>        # Explicit aeronote binary path
#   scripts/capture-screenshots.sh --output <path>     # Output PNG path (default: assets/aeronote-preview.png)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT_DIR"

MODE="auto" # auto | force | skip | check
BIN_PATH=""
OUTPUT_PATH="assets/aeronote-preview.png"
SAMPLE_IMAGE="${AERONOTE_SCREENSHOT_IMAGE:-$ROOT_DIR/scripts/fixtures/tux_realistic.png}"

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
      sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

UI_PATHS=(
  "apps/desktop/src/views"
  "apps/desktop/src/theme.rs"
  "apps/desktop/src/markdown.rs"
  "apps/desktop/assets"
  "apps/android/app/src/main/java/app/aeronote/ui"
  "apps/android/app/src/main/res"
)

ui_changed_since_last_tag() {
  local last_tag
  last_tag="$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true)"
  if [[ -z "$last_tag" ]]; then
    return 0
  fi
  if ! git diff --quiet "$last_tag" -- "${UI_PATHS[@]}"; then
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
  if ui_changed_since_last_tag; then
    echo "UI changed since last tag - screenshot refresh recommended."
    exit 0
  else
    echo "No UI changes detected since last tag."
    exit 1
  fi
fi

if [[ "$MODE" == "auto" ]]; then
  if ! ui_changed_since_last_tag; then
    echo "No UI changes since last tag - skipping screenshots (pass --screenshots to force)."
    exit 0
  fi
  echo "UI changes detected since last tag - refreshing $OUTPUT_PATH..."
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

if [[ ! -f "$SAMPLE_IMAGE" ]]; then
  echo "Error: sample screenshot image not found: $SAMPLE_IMAGE" >&2
  exit 1
fi
if ! command -v hyprctl >/dev/null 2>&1; then
  echo "Error: hyprctl is required for deterministic window capture." >&2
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
if command -v dms >/dev/null 2>&1; then
  CAPTURE_TOOL="dms"
elif command -v grim >/dev/null 2>&1; then
  CAPTURE_TOOL="grim"
else
  echo "Error: either 'dms' or 'grim' is required for Wayland window capture." >&2
  exit 1
fi

TMP_DIR="$(mktemp -d /tmp/aeronote-shots.XXXXXX)"
CHILD_PID=""
cleanup() {
  if [[ -n "$CHILD_PID" ]] && kill -0 "$CHILD_PID" 2>/dev/null; then
    kill "$CHILD_PID" 2>/dev/null || true
    wait "$CHILD_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

VAULT_DIR="$TMP_DIR/vault"
mkdir -p "$VAULT_DIR/.aeronote" "$VAULT_DIR/archive" "$VAULT_DIR/attachments"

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
  cat > "$VAULT_DIR/.aeronote/settings.toml" <<EOF
theme_mode = "dark"
matugen = false
preview_on_open = true
window_preference = "${win_pref}"
hide_on_blur = false
start_on_startup = false
auto_sync_wifi = false
mcp_enabled = false
mcp_http_enabled = false
trash_days = 30
EOF
}

capture_surface() {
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
  AERONOTE_IPC_SOCKET="$sock" "$BIN_PATH" --vault "$VAULT_DIR" ${extra_flag:+"$extra_flag"} >/dev/null 2>&1 &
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
    exit 1
  fi

  hyprctl dispatch focuswindow "address:${win_addr}" >/dev/null 2>&1 || true
  if [[ -n "$park_lua" ]]; then
    hyprctl eval "$park_lua" >/dev/null 2>&1 || true
  fi
  sleep 0.22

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

capture_surface "full" "--expanded" "studio"
capture_surface "compact" "" "compact"

mkdir -p "$(dirname "$OUTPUT_PATH")"

# Composite Expanded Studio (left) + Compact Popover (right) onto the Orbit dark canvas,
# masking each window to its exact 23px rounded frame with 4x4 supersampled anti-aliasing
# so desktop wallpaper never bleeds into the rounded window corners.
python3 - "$TMP_DIR/studio.png" "$TMP_DIR/compact.png" "$OUTPUT_PATH" <<'PY'
import math
import subprocess
import sys

studio_path, compact_path, out_path = sys.argv[1], sys.argv[2], sys.argv[3]

BG = (0x11, 0x11, 0x1E)       # Orbit preview canvas
FRAME = (0x41, 0x46, 0x64)    # Orbit dark theme.frame
SURFACE = (0x18, 0x1A, 0x2B)  # Orbit dark theme.surface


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


sw, sh, sbuf = decode_rgba(studio_path)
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
