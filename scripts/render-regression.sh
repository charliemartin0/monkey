#!/usr/bin/env bash
#
# Renders the window's fixed scene set with Rune's headless offscreen driver and
# checks every scene against its committed golden PNG, or accepts new goldens.
#
# No Xvfb, window manager or monkeyd is needed: `monkey --scene NAME --snap OUT.png`
# renders with Rune's deterministic virtual clock on an offscreen Vulkan device and
# never opens a window. That device is a software Vulkan ICD: SwiftShader (the one
# Playwright's Chromium headless shell ships, which is what the committed goldens
# were rendered with) or Mesa lavapipe if that is what the machine has. Every scene
# is pinned to 1440x900 at scale 1, reduced motion on, MONKEY_NOW_MS pins the wall
# clock the pull rows' ages read, and fixtures carry fixed timestamps; no moving
# clock or pointer hover reaches the pixels.
#
# Usage:
#   scripts/render-regression.sh [--check | --update]
#     [--bin PATH | --bin-dir DIR] [--goldens DIR] [--out DIR]
#     [--scenes a,b] [--max-fraction 0.0005] [--max-delta 2]
#     [--icd PATH] [--no-build]
#
# Environment: MONKEY_BIN (window binary), CARGO (default cargo), PYTHON (default
# ~/.local/bin/python3 if present, else python3), VK_ICD_FILENAMES / VK_DRIVER_FILES /
# LD_LIBRARY_PATH (inherited; discovered automatically when unset).
#
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
MODE="check"
MONKEY="${MONKEY_BIN:-}"
BIN_DIR=""
GOLDENS="$ROOT/crates/monkey/tests/goldens"
OUT="$ROOT/target/render-regression"
FOCUS=""
MAX_FRACTION="0.0005"
MAX_DELTA="2"
ICD=""
NO_BUILD=0

while [ $# -gt 0 ]; do
  case "$1" in
    --check) MODE="check"; shift ;;
    --update) MODE="update"; shift ;;
    --bin) MONKEY=$2; shift 2 ;;
    --bin-dir) BIN_DIR=$2; shift 2 ;;
    --goldens) GOLDENS=$2; shift 2 ;;
    --out) OUT=$2; shift 2 ;;
    --scenes) FOCUS=$2; shift 2 ;;
    --max-fraction) MAX_FRACTION=$2; shift 2 ;;
    --max-delta) MAX_DELTA=$2; shift 2 ;;
    --icd) ICD=$2; shift 2 ;;
    --no-build) NO_BUILD=1; shift ;;
    -h|--help) sed -n '2,27p' "$0"; exit 0 ;;
    *) echo "render-regression: unknown argument $1" >&2; exit 2 ;;
  esac
done

[ -n "$BIN_DIR" ] && MONKEY="$BIN_DIR/monkey"
[ -n "$MONKEY" ] || MONKEY="$ROOT/target/debug/monkey"
if [ -x "$MONKEY" ]; then
  MONKEY="$(cd "$(dirname "$MONKEY")" && pwd)/$(basename "$MONKEY")"
fi

if [ -z "${PYTHON:-}" ]; then
  if [ -x "$HOME/.local/bin/python3" ]; then PYTHON="$HOME/.local/bin/python3"; else PYTHON=python3; fi
fi
command -v "$PYTHON" >/dev/null 2>&1 || { echo "render-regression: python3 is not on PATH (set PYTHON)" >&2; exit 2; }

mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
GOLDENS=$(mkdir -p "$GOLDENS" && cd "$GOLDENS" && pwd)

say() { printf 'render-regression: %s\n' "$*"; }

if [ ! -x "$MONKEY" ]; then
  if [ "$NO_BUILD" = "1" ]; then
    echo "render-regression: no executable window binary at $MONKEY (build with: cargo build -p monkey --features rune/tooling)" >&2
    exit 2
  fi
  say "building $MONKEY with Rune's headless snap tooling"
  ( cd "$ROOT" && "${CARGO:-cargo}" build -p monkey --features rune/tooling )
  if [ ! -x "$MONKEY" ] && [ -x "$ROOT/target/debug/monkey" ]; then
    MONKEY="$ROOT/target/debug/monkey"
  fi
  [ -x "$MONKEY" ] || { echo "render-regression: build did not produce $MONKEY" >&2; exit 2; }
  MONKEY="$(cd "$(dirname "$MONKEY")" && pwd)/$(basename "$MONKEY")"
fi

find_icd() {
  local candidate
  if [ -n "$ICD" ]; then
    [ -f "$ICD" ] && { printf '%s\n' "$ICD"; return 0; }
    return 1
  fi
  for variable in VK_ICD_FILENAMES VK_DRIVER_FILES; do
    candidate=${!variable:-}
    if [ -n "$candidate" ] && [ -f "$candidate" ]; then printf '%s\n' "$candidate"; return 0; fi
  done
  local pattern
  for pattern in \
    "/opt/ms-playwright/chromium_headless_shell-*/chrome-headless-shell-linux64/vk_swiftshader_icd.json" \
    "$HOME/.cache/ms-playwright/chromium_headless_shell-*/chrome-headless-shell-linux64/vk_swiftshader_icd.json" \
    "$HOME/.cache/ms-playwright/chromium_headless_shell-*/*/vk_swiftshader_icd.json" \
    "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json" \
    "/usr/share/vulkan/icd.d/lvp_icd.json" \
    "/usr/share/vulkan/icd.d"/*.json; do
    for candidate in $pattern; do
      if [ -f "$candidate" ]; then printf '%s\n' "$candidate"; return 0; fi
    done
  done
  return 1
}

FOUND_ICD=$(find_icd || true)
if [ -z "$FOUND_ICD" ]; then
  echo "render-regression: no Vulkan software ICD found. Install mesa-vulkan-drivers (lavapipe) or pass --icd /path/to/vk_swiftshader_icd.json (and put its directory, which holds libvulkan.so.1 and libvk_swiftshader.so, on LD_LIBRARY_PATH)." >&2
  exit 2
fi
export VK_ICD_FILENAMES="$FOUND_ICD"
export VK_DRIVER_FILES="$FOUND_ICD"
ICD_DIR=$(cd "$(dirname "$FOUND_ICD")" && pwd)
export LD_LIBRARY_PATH="$ICD_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export MONKEY_NOW_MS="${MONKEY_NOW_MS:-1797696120000}"
say "window $MONKEY"
say "software Vulkan ICD $FOUND_ICD"
say "pinned wall clock $MONKEY_NOW_MS ms"

# name | --scene | optional script under scripts/render-regression/
SCENES=(
  "home-attention|attention-rail-fixture|"
  "home-landing|attention-rail-fixture|scroll-home.json"
  "conversation-tools|busy-tools-open-fixture|"
  "conversation-worked|trace-worked-fixture|"
  "composer-pending|composer-pending-fixture|"
  "palette-keyboard|palette-keyboard|"
  "settings-shortcuts-credits|settings-shortcuts-fixture|scroll-settings.json"
  "issues-full|issues-full-fixture|"
  "issue-detail-popover|issue-detail-status-fixture|"
  "issue-compose|issue-compose-enriched-fixture|"
  "pulls-list|pulls-list-fixture|"
  "pr-detail-checks|pr-detail-fixture|"
  "diff-unified|diff-unified-fixture|"
  "toast-home|toast-home-fixture|"
  "live-chip-running|live-chip-running-fixture|"
  "home-digest|home-digest-fixture|"
  "home-digest-stale|home-digest-stale-fixture|"
  "home-digest-unavailable|home-digest-unavailable-fixture|"
  "bot-inbox-digest|bot-inbox-digest-fixture|"
)

selected() {
  [ -z "$FOCUS" ] && return 0
  case ",$FOCUS," in *",$1,"*) return 0 ;; *) return 1 ;; esac
}

RENDERED="$OUT/rendered"
LOGS="$OUT/logs"
mkdir -p "$RENDERED" "$LOGS"
if [ -z "$FOCUS" ]; then
  rm -f "$RENDERED"/*.png
else
  IFS=',' read -ra WANTED <<< "$FOCUS"
  for name in "${WANTED[@]}"; do rm -f "$RENDERED/$name.png"; done
fi

say "rendering scenes at 1440x900, scale 1, reduced motion"
TOTAL=0
RENDERED_COUNT=0
for row in "${SCENES[@]}"; do
  IFS='|' read -r NAME SCENE SCRIPT <<< "$row"
  selected "$NAME" || continue
  TOTAL=$((TOTAL + 1))
  LOG="$LOGS/$NAME.log"
  SNAP="$RENDERED/$NAME.png"
  ARGS=(--scene "$SCENE" --prefer reduce-motion --size 1440x900 --scale 1 --snap "$SNAP")
  if [ -n "$SCRIPT" ]; then
    ARGS+=(--script "$ROOT/scripts/render-regression/$SCRIPT" --at 0.5 --fps 2)
  fi
  if ! ( cd "$ROOT" && env -u DISPLAY -u WAYLAND_DISPLAY timeout "${RENDER_TIMEOUT_SECS:-180}" "$MONKEY" "${ARGS[@]}" >"$LOG" 2>&1 ); then
    echo "render-regression: scene $NAME failed to render; log tail:" >&2
    tail -20 "$LOG" >&2 || true
    exit 1
  fi
  [ -s "$SNAP" ] || { echo "render-regression: scene $NAME produced no PNG" >&2; exit 1; }
  RENDERED_COUNT=$((RENDERED_COUNT + 1))
done
say "rendered $RENDERED_COUNT of $TOTAL scenes into $RENDERED"

if [ "$MODE" = "update" ]; then
  "$PYTHON" "$ROOT/scripts/render-diff.py" accept \
    --goldens "$GOLDENS" --rendered "$RENDERED" --out "$OUT" --scenes "$FOCUS"
  say "review the diff images in $OUT, then commit the updated goldens in $GOLDENS"
  exit 0
fi

set +e
"$PYTHON" "$ROOT/scripts/render-diff.py" compare \
  --goldens "$GOLDENS" --rendered "$RENDERED" --out "$OUT" --scenes "$FOCUS" \
  --max-fraction "$MAX_FRACTION" --max-delta "$MAX_DELTA"
STATUS=$?
set -e
if [ "$STATUS" -ne 0 ]; then
  say "visual drift detected; see the list above and diff artifacts in $OUT"
fi
exit "$STATUS"
