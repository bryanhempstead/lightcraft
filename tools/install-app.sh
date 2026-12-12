#!/bin/bash
# The ONLY way to put a build into ~/Applications/LightCraft.app. Builds from the MAIN checkout, refuses a binary
# built without Adobe's DNG SDK / LibRaw (raws would render on the fallback colour: this happened twice), quits the
# running app, backs up the old binary, swaps, re-signs, reopens.
#   tools/install-app.sh            build + install
#   tools/install-app.sh --dry-run  build + check, stop before quit/copy/sign/open
set -euo pipefail

DRY=0
case "${1:-}" in
  "") ;;
  --dry-run) DRY=1 ;;
  *) echo "usage: tools/install-app.sh [--dry-run]" >&2; exit 2 ;;
esac

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
GITDIR="$(git rev-parse --path-format=absolute --git-dir)"
COMMON="$(git rev-parse --path-format=absolute --git-common-dir)"
if [ "$GITDIR" != "$COMMON" ]; then
  echo "install-app: refusing to run from a git worktree ($ROOT)." >&2
  echo "  Merge your branch into main, then run tools/install-app.sh from the main checkout: $(dirname "$COMMON")" >&2
  exit 1
fi

APP="$HOME/Applications/LightCraft.app"
DEST="$APP/Contents/MacOS/lightcraft"
PREV_DIR="$HOME/Library/Application Support/LightCraft/bin"
SIGN_ID="A0E1C347C4F8EC13D4924906A6EDDEB8A267AA9B"
export CARGO_TARGET_DIR="$ROOT/target"
BIN="$CARGO_TARGET_DIR/release/lightcraft"
CLI="$CARGO_TARGET_DIR/release/lightcraft-cli"

# symbols that only exist when the C++ shims were compiled in: lc_dng_* (Adobe DNG SDK), lc_libraw_* (LibRaw)
check_symbols() {
  local f="$1" dng raw
  dng=$(nm -U "$f" 2>/dev/null | grep -c lc_dng || true)
  raw=$(nm -U "$f" 2>/dev/null | grep -c lc_libraw || true)
  if [ "$dng" -le 0 ] || [ "$raw" -le 0 ]; then
    echo "install-app: $f was built WITHOUT the Adobe DNG SDK (lc_dng symbols: $dng) or LibRaw (lc_libraw symbols: $raw). Not installing." >&2
    echo "  Run tools/fetch-dng-sdk.sh and tools/fetch-libraw.sh (vendor/ missing?), then build again." >&2
    return 1
  fi
  echo "install-app: $f has the DNG SDK ($dng lc_dng symbols) and LibRaw ($raw lc_libraw symbols)"
}

echo "install-app: building (release) from $ROOT"
cargo build --release -p lightcraft -p lightcraft-cli
check_symbols "$BIN"

if [ "$DRY" = 1 ]; then
  echo "install-app: --dry-run: would quit the running app, back up $DEST to $PREV_DIR/lightcraft.prev,"
  echo "  copy $BIN there, re-sign $APP, re-check symbols, and open it. Stopping here."
  exit 0
fi

echo "$(date '+%m-%d %H:%M') install-app.sh: quit + replace LightCraft binary + relaunch" >> "$HOME/second-brain/.restarts.log"

if pgrep -f "$DEST" >/dev/null 2>&1; then
  echo "install-app: quitting the running app"
  "$CLI" run --connect app.quit >/dev/null 2>&1 || echo "install-app: app.quit did not answer; waiting for it to exit anyway" >&2
  for _ in $(seq 1 60); do
    pgrep -f "$DEST" >/dev/null 2>&1 || break
    sleep 0.5
  done
  if pgrep -f "$DEST" >/dev/null 2>&1; then
    echo "install-app: the app is still running after 30 s; not replacing its binary. Quit it and run again." >&2
    exit 1
  fi
fi

mkdir -p "$PREV_DIR"
[ -f "$DEST" ] && /bin/cp -f "$DEST" "$PREV_DIR/lightcraft.prev"
/bin/cp -f "$BIN" "$DEST"
codesign --force --identifier ai.storyteller.lightcraft --sign "$SIGN_ID" "$APP"
check_symbols "$DEST"
open "$APP"
echo "install-app: installed and opened. macOS may ask to allow removable-volume access: click Allow."
echo "  (previous binary: $PREV_DIR/lightcraft.prev)"
