#!/usr/bin/env bash
# Extract GitHub Release notes for a release tag `vX.Y.Z`.
#
# Priority:
#   1. Matching `## [X.Y.Z]` section in CHANGELOG.md
#   2. Multi-line annotated git tag message (ignoring trivial single-line titles)
#   3. Release commit body (or commit subjects since the previous `v*` tag)
#
# Always appends a Downloads section (unless already present) and a Full Changelog
# compare link against the previous `v*` tag (when one exists).
#
# Usage:
#   scripts/extract-release-notes.sh v0.3.0 [--repo owner/name] [--changelog CHANGELOG.md]

set -euo pipefail

if [[ $# -lt 1 ]]; then
  echo "Usage: $0 <tag> [--repo owner/name] [--changelog path]" >&2
  exit 2
fi

TAG="$1"
shift

REPO="${GITHUB_REPOSITORY:-}"
CHANGELOG="CHANGELOG.md"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --repo)
      REPO="${2:?--repo requires owner/name}"
      shift 2
      ;;
    --changelog)
      CHANGELOG="${2:?--changelog requires a file path}"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT_DIR"

if [[ -z "$REPO" ]]; then
  REMOTE_URL="$(git remote get-url origin 2>/dev/null || true)"
  if [[ "$REMOTE_URL" =~ github\.com[:/]([^/]+/[^/.]+)(\.git)?$ ]]; then
    REPO="${BASH_REMATCH[1]}"
  else
    REPO="soulis-1256/AeroNote"
  fi
fi

VERSION="${TAG#v}"

# Resolve previous v* release tag before TAG (works even when HEAD == TAG).
PREV_TAG=""
if git rev-parse -q --verify "${TAG}^{commit}" >/dev/null 2>&1; then
  PREV_TAG="$(git describe --tags --abbrev=0 --match 'v*' "${TAG}^" 2>/dev/null || true)"
else
  PREV_TAG="$(git tag --list 'v*' --sort=-v:refname | grep -Fxv "$TAG" | head -n 1 || true)"
fi

BODY="$(python3 - "$CHANGELOG" "$TAG" "$VERSION" <<'PY'
import pathlib, re, sys

changelog_path, tag, version = sys.argv[1], sys.argv[2], sys.argv[3]
p = pathlib.Path(changelog_path)
if not p.is_file():
    sys.exit(0)

text = p.read_text(encoding="utf-8")
# Match headings like `## [0.3.0] - 2026-12-27`, `## [v0.3.0]`, or `## 0.3.0`
heading_re = re.compile(
    r"^##\s+\[?v?" + re.escape(version) + r"\]?(?:\s+-\s+.*)?\s*$",
    re.MULTILINE,
)
m = heading_re.search(text)
if not m:
    sys.exit(0)

rest = text[m.end():]
# Stop at the next `## ` heading or markdown link reference block (`[0.3.0]: ...`).
next_sec = re.search(r"^(?:##\s+|\[[^\]]+\]:\s+https?://)", rest, re.MULTILINE)
section = rest[:next_sec.start()] if next_sec else rest
print(section.strip())
PY
)"

# Fallback 2: multi-line annotated tag message (skip trivial "AeroNote vX.Y.Z" one-liners).
if [[ -z "$BODY" ]] && git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null 2>&1; then
  TAG_MSG="$(git tag -l --format='%(contents)' "$TAG" | sed '/^[[:space:]]*$/d' || true)"
  TAG_LINES="$(printf '%s\n' "$TAG_MSG" | sed '/^[[:space:]]*$/d' | wc -l)"
  if [[ "$TAG_LINES" -ge 2 ]]; then
    BODY="$(git tag -l --format='%(contents)' "$TAG")"
  fi
fi

# Fallback 3: release commit body, or commit subjects since previous tag.
if [[ -z "$BODY" ]] && git rev-parse -q --verify "${TAG}^{commit}" >/dev/null 2>&1; then
  COMMIT_BODY="$(git log -1 --format='%b' "${TAG}^{commit}" | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}')"
  COMMIT_SUBJECT="$(git log -1 --format='%s' "${TAG}^{commit}")"
  if [[ -n "$COMMIT_BODY" ]]; then
    BODY="${COMMIT_SUBJECT}"$'\n\n'"${COMMIT_BODY}"
  elif [[ -n "$PREV_TAG" ]]; then
    COMMITS="$(git log --no-merges --pretty='- %s' "${PREV_TAG}..${TAG}^{commit}")"
    if [[ -n "$COMMITS" ]]; then
      BODY="## Changes"$'\n\n'"${COMMITS}"
    fi
  else
    BODY="$COMMIT_SUBJECT"
  fi
fi

if [[ -n "$BODY" ]]; then
  printf '%s\n' "$BODY"
fi

if ! printf '%s\n' "$BODY" | grep -q '^## Downloads'; then
  cat <<EOF

## Downloads

- **Arch / CachyOS:** \`aeronote-${VERSION}-1-x86_64.pkg.tar.zst\` (\`sudo pacman -U ./aeronote-*.pkg.tar.zst\`)
- **Debian / Ubuntu:** \`aeronote_${VERSION}_amd64.deb\` (\`sudo apt install ./aeronote_*_amd64.deb\`)
- **Fedora / RHEL:** \`aeronote-${VERSION}-1.x86_64.rpm\` (\`sudo dnf install ./aeronote-*.x86_64.rpm\`)
- **Generic Linux (x86_64):** \`aeronote-${TAG}-linux-x86_64.tar.gz\` or \`bash install.sh --from-release\`
- **Windows (x86_64):** \`aeronote-${TAG}-windows-x86_64.zip\`
- **Android (ARM64):** \`aeronote-${TAG}-android.apk\`
- **Checksums:** \`SHA256SUMS\`
EOF
fi

if [[ -n "$PREV_TAG" ]] && ! printf '%s\n' "$BODY" | grep -q "Full Changelog"; then
  printf '\n**Full Changelog**: https://github.com/%s/compare/%s...%s\n' "$REPO" "$PREV_TAG" "$TAG"
fi
