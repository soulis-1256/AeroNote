#!/usr/bin/env bash
set -euo pipefail

REPO_SLUG="${AERONOTE_REPO:-soulis-1256/AeroNote}"
PREFIX="${AERONOTE_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
DESKTOP_DIR="$PREFIX/share/applications"
ICON_DIR="$PREFIX/share/icons/hicolor/128x128/apps"
SCALABLE_ICON_DIR="$PREFIX/share/icons/hicolor/scalable/apps"

NO_BUILD=0
FROM_RELEASE=0
VERSION_TAG=""

usage() {
  cat <<'EOF'
Usage: scripts/install.sh [OPTIONS]

Build (when run inside a repo checkout) or download (when run standalone / --from-release)
AeroNote for Linux, then install the binary, desktop launcher entry, and hicolor icons.

Defaults to ~/.local (no sudo required). Set AERONOTE_PREFIX=/usr/local for a system install.

Options:
  --no-build        Install existing target/release/aeronote without rebuilding
  --from-release    Download the prebuilt GitHub Release tarball instead of building locally
  --tag <tag>       Release tag to download with --from-release (defaults to latest)
  -h, --help        Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-build) NO_BUILD=1; shift ;;
    --from-release) FROM_RELEASE=1; shift ;;
    --tag) VERSION_TAG="${2:?missing --tag value}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage; exit 2 ;;
  esac
done

SCRIPT_PATH="${BASH_SOURCE[0]:-}"
SCRIPT_DIR=""
if [[ -n "$SCRIPT_PATH" && -e "$SCRIPT_PATH" ]]; then
  SCRIPT_DIR="$(cd "$(dirname "$SCRIPT_PATH")" && pwd)"
fi
REPO_ROOT=""
BUNDLE_ROOT=""
if [[ -n "$SCRIPT_DIR" && -f "$SCRIPT_DIR/../Cargo.toml" ]]; then
  REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
elif [[ -n "$SCRIPT_DIR" && -x "$SCRIPT_DIR/../bin/aeronote" && -f "$SCRIPT_DIR/../contrib/aeronote.desktop" ]]; then
  BUNDLE_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
fi

if [[ -z "$REPO_ROOT" && -z "$BUNDLE_ROOT" ]]; then
  FROM_RELEASE=1
fi

run_install() {
  if [[ "$PREFIX" == "$HOME"* ]] || [[ -w "$PREFIX" ]]; then
    install "$@"
  else
    sudo install "$@"
  fi
}

install_from_dir() {
  local root="$1"
  local bin_path="$2"

  echo "Installing AeroNote into $PREFIX..."
  run_install -Dm755 "$bin_path" "$BIN_DIR/aeronote"

  local desktop_tmp
  desktop_tmp="$(mktemp)"
  trap 'rm -f "$desktop_tmp"' RETURN
  sed "s|^Exec=aeronote$|Exec=$BIN_DIR/aeronote|" "$root/contrib/aeronote.desktop" > "$desktop_tmp"
  run_install -Dm644 "$desktop_tmp" "$DESKTOP_DIR/aeronote.desktop"

  if [[ -f "$root/apps/desktop/icons/128x128.png" ]]; then
    run_install -Dm644 "$root/apps/desktop/icons/128x128.png" "$ICON_DIR/aeronote.png"
  elif [[ -f "$root/contrib/aeronote.png" ]]; then
    run_install -Dm644 "$root/contrib/aeronote.png" "$ICON_DIR/aeronote.png"
  fi

  if [[ -f "$root/apps/desktop/icons/aeronote.svg" ]]; then
    run_install -Dm644 "$root/apps/desktop/icons/aeronote.svg" "$SCALABLE_ICON_DIR/aeronote.svg"
  elif [[ -f "$root/contrib/aeronote.svg" ]]; then
    run_install -Dm644 "$root/contrib/aeronote.svg" "$SCALABLE_ICON_DIR/aeronote.svg"
  fi

  if command -v update-desktop-database >/dev/null 2>&1 && [[ -w "$DESKTOP_DIR" ]]; then
    update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1 && [[ -w "$PREFIX/share/icons/hicolor" ]]; then
    gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
  fi

  echo "Done! Installed:"
  echo "  binary:  $BIN_DIR/aeronote"
  echo "  desktop: $DESKTOP_DIR/aeronote.desktop"
  echo "  icons:   $ICON_DIR/aeronote.png & $SCALABLE_ICON_DIR/aeronote.svg"
  if ! printf ':%s:' "$PATH" | grep -q ":$BIN_DIR:"; then
    echo "Note: add $BIN_DIR to your PATH to run 'aeronote' from the terminal."
  fi
}

if [[ "$FROM_RELEASE" -eq 1 ]]; then
  arch="$(uname -m)"
  if [[ "$arch" != "x86_64" ]]; then
    echo "Prebuilt Linux releases currently target x86_64 (detected $arch). Clone the repo and build from source." >&2
    exit 1
  fi
  tmpdir="$(mktemp -d)"
  trap 'rm -rf "$tmpdir"' EXIT
  echo "Downloading prebuilt AeroNote release from GitHub ($REPO_SLUG)..."
  if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
    if [[ -n "$VERSION_TAG" ]]; then
      gh release download "$VERSION_TAG" -R "$REPO_SLUG" -p "aeronote-*-linux-x86_64.tar.gz" -p "SHA256SUMS" -D "$tmpdir"
    else
      gh release download -R "$REPO_SLUG" -p "aeronote-*-linux-x86_64.tar.gz" -p "SHA256SUMS" -D "$tmpdir"
    fi
  else
    if [[ -n "$VERSION_TAG" ]]; then
      api_url="https://api.github.com/repos/$REPO_SLUG/releases/tags/$VERSION_TAG"
    else
      api_url="https://api.github.com/repos/$REPO_SLUG/releases/latest"
    fi
    asset_urls="$(curl -fsSL "$api_url" | python3 -c '
import json, sys
rel = json.load(sys.stdin)
for a in rel.get("assets", []):
    n = a["name"]
    if (n.startswith("aeronote-") and n.endswith("-linux-x86_64.tar.gz")) or n == "SHA256SUMS":
        print(a["browser_download_url"], n)
')"
    if [[ -z "$asset_urls" ]]; then
      echo "Could not find linux-x86_64 release assets at $api_url (if repo is private, install & auth 'gh' CLI)." >&2
      exit 1
    fi
    while read -r url fname; do
      curl -fsSL -o "$tmpdir/$fname" "$url"
    done <<< "$asset_urls"
  fi

  tarball="$(find "$tmpdir" -maxdepth 1 -name 'aeronote-*-linux-x86_64.tar.gz' | head -n1)"
  if [[ -z "$tarball" ]]; then
    echo "Release tarball missing in $tmpdir" >&2
    exit 1
  fi
  if [[ -f "$tmpdir/SHA256SUMS" ]]; then
    (cd "$tmpdir" && grep "$(basename "$tarball")" SHA256SUMS | sha256sum -c -)
  fi
  tar -xzf "$tarball" -C "$tmpdir"
  extracted="$(find "$tmpdir" -mindepth 1 -maxdepth 1 -type d -name 'aeronote-*' | head -n1)"
  install_from_dir "$extracted" "$extracted/bin/aeronote"
  exit 0
fi

if [[ "$FROM_RELEASE" -eq 0 && -n "$BUNDLE_ROOT" ]]; then
  install_from_dir "$BUNDLE_ROOT" "$BUNDLE_ROOT/bin/aeronote"
  exit 0
fi

cd "$REPO_ROOT"
if [[ "$NO_BUILD" -eq 0 ]]; then
  echo "Building release aeronote-desktop..."
  cargo build --release -p aeronote-desktop
fi

install_from_dir "$REPO_ROOT" "$REPO_ROOT/target/release/aeronote"
