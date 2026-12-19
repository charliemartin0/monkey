#!/usr/bin/env bash
#
# Measures the Monkey window's perf budget on a real state root over the real daemon socket.
#
# Requires Xvfb and xdotool on PATH, a state root made by scripts/perf-fixture.py (or a
# copy of a real state root with configured engine and a usable 0600 key file), and the
# window built with the env-gated trace (MONKEY_TRACE). It starts its own monkeyd and a
# fresh Xvfb display, and kills both on exit. The Xvfb display, depth and scale are the
# screen's: 1440x900x24 at scale 1 unless Xvfb is wrapped.
#
# Usage:
#   scripts/perf-budget.sh --state DIR --bin-dir DIR --out DIR
#     [--modes cold,scroll,stream,idle-home,idle-thread,idle-offline]
#     [--cold-runs 5] [--scroll-clicks 500] [--scroll-delay-ms 8]
#     [--stream-count 8] [--stream-gap-ms 1100] [--idle-secs 30]
#     [--display :97] [--thread-title "Talk to Monkey"]
#
# Environment: PYTHON (default ~/.local/bin/python3 if present, else python3);
# RUNE/GPU env (VK_ICD_FILENAMES, LD_LIBRARY_PATH, MONKEY_CPU_FIRST...) is inherited.
#
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
STATE=""
BIN_DIR=""
OUT=""
MODES="cold,scroll,stream,idle-home,idle-thread"
COLD_RUNS=5
SCROLL_CLICKS=500
SCROLL_DELAY_MS=8
STREAM_COUNT=8
STREAM_GAP_MS=1100
IDLE_SECS=30
DISPLAY_NUM=":97"
THREAD_TITLE="Talk to Monkey"
THREAD_BOT=${PERF_ROOT_BOT:-}
ROOT_BOT_ID=${PERF_ROOT_BOT:-47578ec678ad41abb362cc9648d64db6}
ROOT_THREAD_ID=${PERF_ROOT_THREAD:-4bb6151bbb6b457b83f9d02c5a1f7509}
ENTRIES_MIN=${PERF_ENTRIES_MIN:-1000}

while [ $# -gt 0 ]; do
  case "$1" in
    --state) STATE=$2; shift 2 ;;
    --bin-dir) BIN_DIR=$2; shift 2 ;;
    --out) OUT=$2; shift 2 ;;
    --modes) MODES=$2; shift 2 ;;
    --cold-runs) COLD_RUNS=$2; shift 2 ;;
    --scroll-clicks) SCROLL_CLICKS=$2; shift 2 ;;
    --scroll-delay-ms) SCROLL_DELAY_MS=$2; shift 2 ;;
    --stream-count) STREAM_COUNT=$2; shift 2 ;;
    --stream-gap-ms) STREAM_GAP_MS=$2; shift 2 ;;
    --idle-secs) IDLE_SECS=$2; shift 2 ;;
    --display) DISPLAY_NUM=$2; shift 2 ;;
    --thread-title) THREAD_TITLE=$2; shift 2 ;;
    --root-bot) ROOT_BOT_ID=$2; shift 2 ;;
    --root-thread) ROOT_THREAD_ID=$2; shift 2 ;;
    --entries-min) ENTRIES_MIN=$2; shift 2 ;;
    -h|--help) sed -n '2,25p' "$0"; exit 0 ;;
    *) echo "perf-budget: unknown argument $1" >&2; exit 2 ;;
  esac
done

[ -n "$STATE" ] || { echo "perf-budget: --state is required" >&2; exit 2; }
[ -n "$BIN_DIR" ] || { echo "perf-budget: --bin-dir is required" >&2; exit 2; }
[ -n "$OUT" ] || { echo "perf-budget: --out is required" >&2; exit 2; }
[ -d "$STATE" ] || { echo "perf-budget: no state root at $STATE" >&2; exit 2; }
MONKEY="$BIN_DIR/monkey"
MONKEYD="$BIN_DIR/monkeyd"
[ -x "$MONKEY" ] && [ -x "$MONKEYD" ] || { echo "perf-budget: need monkey and monkeyd in $BIN_DIR" >&2; exit 2; }
if [ -z "${PYTHON:-}" ]; then
  if [ -x "$HOME/.local/bin/python3" ]; then PYTHON="$HOME/.local/bin/python3"; else PYTHON=python3; fi
fi
for tool in Xvfb xdotool; do
  command -v "$tool" >/dev/null || { echo "perf-budget: $tool is not on PATH" >&2; exit 2; }
done

mkdir -p "$OUT"
export DISPLAY="$DISPLAY_NUM"
unset WAYLAND_DISPLAY || true
export XDG_CONFIG_HOME="$OUT/xdg-config"
export XDG_DATA_HOME="$OUT/xdg-data"
export XDG_CACHE_HOME="$OUT/xdg-cache"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME"
export NO_AT_BRIDGE=1

now_ms() { date +%s%3N; }

XVFB_PID=""
DAEMON_PID=""
WINDOW_PID=""
cleanup() {
  if [ -n "$WINDOW_PID" ] && kill -0 "$WINDOW_PID" 2>/dev/null; then
    kill -TERM "$WINDOW_PID" 2>/dev/null || true
    sleep 0.2
    kill -KILL "$WINDOW_PID" 2>/dev/null || true
  fi
  if [ -n "$DAEMON_PID" ] && kill -0 "$DAEMON_PID" 2>/dev/null; then
    kill -TERM "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  if [ -n "$XVFB_PID" ] && kill -0 "$XVFB_PID" 2>/dev/null; then
    kill -TERM "$XVFB_PID" 2>/dev/null || true
    wait "$XVFB_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT

say() { printf 'perf-budget: %s\n' "$*"; }

has_mode() { case ",$MODES," in *",$1,"*) return 0 ;; *) return 1 ;; esac; }

kill_window() {
  if [ -n "$WINDOW_PID" ] && kill -0 "$WINDOW_PID" 2>/dev/null; then
    kill -TERM "$WINDOW_PID" 2>/dev/null || true
    for _ in $(seq 1 30); do
      kill -0 "$WINDOW_PID" 2>/dev/null || break
      sleep 0.1
    done
    kill -KILL "$WINDOW_PID" 2>/dev/null || true
    wait "$WINDOW_PID" 2>/dev/null || true
  fi
  WINDOW_PID=""
}

# --- fresh Xvfb ---------------------------------------------------------------
rm -f "/tmp/.X${DISPLAY_NUM#:}-lock" 2>/dev/null || true
Xvfb "$DISPLAY_NUM" -screen 0 1440x900x24 -nolisten tcp -ac >"$OUT/xvfb.log" 2>&1 &
XVFB_PID=$!
for _ in $(seq 1 50); do
  xdotool getdisplaygeometry >/dev/null 2>&1 && break
  sleep 0.1
done
xdotool getdisplaygeometry >/dev/null 2>&1 || { echo "perf-budget: Xvfb $DISPLAY_NUM did not come up; see $OUT/xvfb.log" >&2; cat "$OUT/xvfb.log" >&2; exit 1; }
SCREEN=$(xdotool getdisplaygeometry)
say "Xvfb $DISPLAY_NUM $SCREEN 24-bit (pid $XVFB_PID)"

# --- daemon -------------------------------------------------------------------
if has_mode idle-offline; then
  DAEMON_NEEDED=1
else
  DAEMON_NEEDED=1
fi
if [ "$(du -sb "$STATE" | awk '{print $1}')" -lt 1048576 ] && [ ! -f "$STATE/config.toml" ]; then
  say "warning: $STATE has no config.toml; run scripts/perf-fixture.py make first" >&2
fi
rm -f "$STATE/monkey.sock" 2>/dev/null || true
"$MONKEYD" --state "$STATE" serve >"$OUT/daemon.log" 2>&1 &
DAEMON_PID=$!
for _ in $(seq 1 100); do
  [ -S "$STATE/monkey.sock" ] && break
  sleep 0.1
done
[ -S "$STATE/monkey.sock" ] || { echo "perf-budget: monkeyd did not open $STATE/monkey.sock; see $OUT/daemon.log" >&2; tail -20 "$OUT/daemon.log" >&2; exit 1; }
say "monkeyd pid $DAEMON_PID on $STATE ($(du -sh "$STATE" | awk '{print $1}'))"

wait_for_trace() {
  local trace=$1 pattern=$2 tries=${3:-80}
  for _ in $(seq 1 "$tries"); do
    if [ -f "$trace" ] && grep -q "$pattern" "$trace" 2>/dev/null; then return 0; fi
    sleep 0.1
  done
  return 1
}

wait_for_window() {
  local deadline=$(( $(now_ms) + 4000 ))
  while [ "$(now_ms)" -lt "$deadline" ]; do
    WID=$(xdotool search --onlyvisible --name '^Monkey$' 2>/dev/null | head -1 || true)
    if [ -n "$WID" ]; then return 0; fi
    sleep 0.02
  done
  return 1
}

launch_window() {
  local trace=$1 log=$2
  local t0
  t0=$(now_ms)
  env MONKEY_TRACE="$trace" "$MONKEY" --state "$STATE" >"$log" 2>&1 &
  WINDOW_PID=$!
  if wait_for_window; then
    MAP_MS=$(( $(now_ms) - t0 ))
    EXEC_TO_MAP_MS=$MAP_MS
  else
    EXEC_TO_MAP_MS=""
  fi
  EXEC_MS=$t0
}

open_root_thread() {
  local wid=$1 trace=$2
  local X=0 Y=0 WIDTH=1080 HEIGHT=720
  eval "$(xdotool getwindowgeometry --shell "$wid" 2>/dev/null || true)"
  local cx=$(( X + WIDTH / 2 ))
  local cy=$(( Y + HEIGHT / 2 ))
  xdotool mousemove "$cx" "$cy" 2>/dev/null || true
  local attempt
  for attempt in 1 2; do
    xdotool windowfocus "$wid" 2>/dev/null || true
    sleep 0.3
    xdotool key --clearmodifiers ctrl+k
    sleep 0.6
    xdotool type --delay 35 "$THREAD_TITLE"
    sleep 0.6
    xdotool key Return
    if wait_for_trace "$trace" '"monkey.thread.ready"' 40; then
      sleep 1.0
      return 0
    fi
    xdotool key Escape
    sleep 0.3
  done
  echo "perf-budget: the thread did not open; trace tail:" >&2
  tail -5 "$trace" >&2 || true
  return 1
}

proc_mem() {
  local pid=$1 label=$2
  "$PYTHON" - "$pid" "$label" <<'PY'
import json, sys
pid, label = sys.argv[1], sys.argv[2]
out = {"label": label, "pid": int(pid)}
try:
    status = open(f"/proc/{pid}/status").read()
    for line in status.splitlines():
        key, _, value = line.partition(":")
        if key in ("VmRSS", "VmHWM", "VmPeak", "VmSize", "Threads"):
            out[key] = value.strip()
except OSError as error:
    out["error"] = str(error)
try:
    rollup = open(f"/proc/{pid}/smaps_rollup").read()
    for line in rollup.splitlines():
        key, _, value = line.partition(":")
        if key in ("Rss", "Pss", "Pss_Anon", "Pss_File", "Shared_Clean", "Shared_Dirty", "Private_Clean", "Private_Dirty"):
            out["rollup_" + key] = value.strip()
except OSError as error:
    out["rollup_error"] = str(error)
try:
    stat = open(f"/proc/{pid}/stat").read()
    rest = stat[stat.rfind(")") + 2:].split()
    out["cpu_ticks"] = int(rest[11]) + int(rest[12])
except OSError as error:
    out["stat_error"] = str(error)
print(json.dumps(out))
PY
}

env_record() {
  "$PYTHON" - "$OUT" "$MONKEY" "$STATE" "$DISPLAY_NUM" <<'PY'
import hashlib, json, os, platform, subprocess, sys, time
out, monkey, state, display = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
sha = hashlib.sha256(open(monkey, "rb").read()).hexdigest() if os.path.exists(monkey) else None
version = subprocess.run([monkey, "--version"], capture_output=True, text=True).stdout.strip() if os.path.exists(monkey) else None
state_bytes = 0
for root, _, files in os.walk(state):
    for name in files:
        try:
            state_bytes += os.path.getsize(os.path.join(root, name))
        except OSError:
            pass
record = {
    "hostname": platform.node(),
    "kernel": platform.release(),
    "time": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    "loadavg": open("/proc/loadavg").read().strip(),
    "display": display,
    "screen": subprocess.run(["xdotool", "getdisplaygeometry"], capture_output=True, text=True).stdout.strip(),
    "monkey": monkey,
    "monkey_sha256": sha,
    "monkey_version": version,
    "state": state,
    "state_bytes": state_bytes,
    "vk_icd_filenames": os.environ.get("VK_ICD_FILENAMES"),
    "vk_driver_files": os.environ.get("VK_DRIVER_FILES"),
    "cpu_first": os.environ.get("RUNE_CPU_FIRST"),
    "gpu_backend": os.environ.get("RUNE_GPU_BACKEND"),
    "ld_library_path": os.environ.get("LD_LIBRARY_PATH"),
}
json.dump(record, open(os.path.join(out, "env.json"), "w"), indent=2)
PY
}

# --- cold start ----------------------------------------------------------------
if has_mode cold; then
  say "cold start: $COLD_RUNS fresh processes"
  RUNS_JSON="$OUT/cold-runs.json"
  rm -f "$RUNS_JSON"
  for i in $(seq 1 "$COLD_RUNS"); do
    TRACE="$OUT/cold-$i.trace.jsonl"
    LOG="$OUT/cold-$i.log"
    rm -f "$TRACE"
    launch_window "$TRACE" "$LOG"
    wait_for_trace "$TRACE" '"monkey.home.ready"' 150 || say "warning: run $i produced no monkey.home.ready mark"
    sleep 0.3
    kill_window
    "$PYTHON" "$ROOT/scripts/perf-trace.py" collect-cold "$RUNS_JSON" "$TRACE" "${EXEC_TO_MAP_MS:-0}"
    say "cold run $i: external map ${EXEC_TO_MAP_MS:-?} ms"
  done
  "$PYTHON" "$ROOT/scripts/perf-trace.py" cold "$RUNS_JSON" > "$OUT/cold-summary.json"
  cat "$OUT/cold-summary.json"
fi

# --- scroll --------------------------------------------------------------------
if has_mode scroll; then
  say "scroll: $SCROLL_CLICKS wheel events, ${SCROLL_DELAY_MS} ms apart"
  TRACE="$OUT/scroll.trace.jsonl"
  LOG="$OUT/scroll.log"
  rm -f "$TRACE"
  launch_window "$TRACE" "$LOG"
  wait_for_trace "$TRACE" '"monkey.home.ready"' 150 || true
  sleep 0.5
  open_root_thread "$WID" "$TRACE"
  # Start at the bottom of the thread; wheel up (button 4) sweeps toward the top.
  SCROLL_START=$(now_ms)
  xdotool click --repeat "$SCROLL_CLICKS" --delay "$SCROLL_DELAY_MS" 4
  SCROLL_END=$(now_ms)
  sleep 0.6
  kill_window
  "$PYTHON" - "$OUT/scroll.json" "$SCROLL_START" "$SCROLL_END" "$ROOT_THREAD_ID" "$ENTRIES_MIN" <<'PY'
import json, sys
out, start, end, thread, entries = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4], int(sys.argv[5])
json.dump({"from_wall_ms": start, "to_wall_ms": end, "thread": thread, "entries_min": entries}, open(out, "w"), indent=2)
PY
  "$PYTHON" "$ROOT/scripts/perf-trace.py" summary "$TRACE" \
    --from-wall "$SCROLL_START" --to-wall "$SCROLL_END" --page Thread --entries-min "$ENTRIES_MIN" \
    > "$OUT/scroll-summary.json"
  "$PYTHON" "$ROOT/scripts/perf-trace.py" summary "$TRACE" \
    --from-wall "$SCROLL_START" --to-wall "$SCROLL_END" --page Thread --entries-min "$ENTRIES_MIN" --input-only \
    > "$OUT/scroll-input-summary.json"
  say "scroll frames: $( "$PYTHON" -c "import json,sys; d=json.load(open(sys.argv[1])); print(d['frames_selected'], 'fps', d['fps_span'], 'p95', d['frame_interval_ms']['p95'], 'max', d['frame_interval_ms']['max'], 'over16.7', d['dropped_over_16_7'])" "$OUT/scroll-summary.json")"
fi

# --- streaming appends -----------------------------------------------------------
if has_mode stream; then
  say "stream: appending $STREAM_COUNT entries, ${STREAM_GAP_MS} ms apart, while at the bottom"
  TRACE="$OUT/stream.trace.jsonl"
  LOG="$OUT/stream.log"
  rm -f "$TRACE"
  launch_window "$TRACE" "$LOG"
  wait_for_trace "$TRACE" '"monkey.home.ready"' 150 || true
  sleep 0.5
  open_root_thread "$WID" "$TRACE"
  STREAM_START=$(now_ms)
  "$PYTHON" "$ROOT/scripts/perf-fixture.py" append "$STATE" "$STREAM_COUNT" --gap-ms "$STREAM_GAP_MS" > "$OUT/stream-append.json"
  sleep 1.6
  STREAM_END=$(now_ms)
  sleep 0.3
  kill_window
  "$PYTHON" "$ROOT/scripts/perf-trace.py" summary "$TRACE" \
    --from-wall "$STREAM_START" --to-wall "$STREAM_END" --page Thread --entries-min "$ENTRIES_MIN" --by-entries \
    > "$OUT/stream-summary.json"
  say "stream frames: $( "$PYTHON" -c "import json,sys; d=json.load(open(sys.argv[1])); print(d['frames_selected'], 'entries', len(d['bursts']), 'p95 interval', d['frame_interval_ms']['p95'], 'p95 work', d['work_ms']['p95'], 'max work', d['work_ms']['max'])" "$OUT/stream-summary.json")"
fi

# --- idle memory -----------------------------------------------------------------
idle_measure() {
  local name=$1 open_thread=$2 trace="$OUT/$3.trace.jsonl" log="$OUT/$3.log"
  rm -f "$trace"
  launch_window "$trace" "$log"
  if [ "$open_thread" = "yes" ]; then
    wait_for_trace "$trace" '"monkey.home.ready"' 150 || true
    sleep 0.5
    open_root_thread "$WID" "$trace"
  else
    wait_for_trace "$trace" '"monkey.home.ready"' 150 || true
    sleep 1.0
  fi
  local before after rss_before
  before=$(proc_mem "$WINDOW_PID" before)
  sleep "$IDLE_SECS"
  after=$(proc_mem "$WINDOW_PID" after)
  "$PYTHON" - "$OUT/$name.json" "$before" "$after" "$IDLE_SECS" "$trace" <<'PY'
import json, sys
out, before, after, secs, trace = sys.argv[1], json.loads(sys.argv[2]), json.loads(sys.argv[3]), float(sys.argv[4]), sys.argv[5]
marks, notes = {}, {}
for line in open(trace, errors="replace"):
    try:
        row = json.loads(line)
    except Exception:
        continue
    if row.get("k") == "marks":
        marks.update(row.get("marks", {}))
        notes.update(row.get("notes", {}))
ticks0, ticks1 = before.get("cpu_ticks"), after.get("cpu_ticks")
cpu_secs = (ticks1 - ticks0) / 100.0 if ticks0 is not None and ticks1 is not None else None
json.dump({
    "before": before,
    "after": after,
    "idle_seconds": secs,
    "idle_cpu_seconds": cpu_secs,
    "marks": marks,
    "notes": notes,
}, open(out, "w"), indent=2)
PY
  say "$name: $( "$PYTHON" -c "import json,sys; d=json.load(open(sys.argv[1])); a=d['after']; print('VmRSS', a.get('VmRSS'), 'Pss', a.get('rollup_Pss'), 'idle_cpu_s', d.get('idle_cpu_seconds'))" "$OUT/$name.json")"
  kill_window
}

if has_mode idle-home; then
  say "idle home: ${IDLE_SECS}s with the state loaded"
  idle_measure idle-home no idle-home
fi

if has_mode idle-thread; then
  say "idle thread: ${IDLE_SECS}s with the root thread open"
  idle_measure idle-thread yes idle-thread
fi

if has_mode idle-offline; then
  say "idle offline baseline: stopping the daemon first"
  kill -TERM "$DAEMON_PID" 2>/dev/null || true
  wait "$DAEMON_PID" 2>/dev/null || true
  DAEMON_PID=""
  rm -f "$STATE/monkey.sock" 2>/dev/null || true
  rm -f "$OUT/idle-offline.trace.jsonl"
  launch_window "$OUT/idle-offline.trace.jsonl" "$OUT/idle-offline.log"
  sleep 2
  before=$(proc_mem "$WINDOW_PID" before)
  sleep "$IDLE_SECS"
  after=$(proc_mem "$WINDOW_PID" after)
  "$PYTHON" - "$OUT/idle-offline.json" "$before" "$after" "$IDLE_SECS" <<'PY'
import json, sys
out, before, after, secs = sys.argv[1], json.loads(sys.argv[2]), json.loads(sys.argv[3]), float(sys.argv[4])
json.dump({"before": before, "after": after, "idle_seconds": secs}, open(out, "w"), indent=2)
PY
  say "idle-offline: $( "$PYTHON" -c "import json,sys; d=json.load(open(sys.argv[1])); a=d['after']; print('VmRSS', a.get('VmRSS'), 'Pss', a.get('rollup_Pss'))" "$OUT/idle-offline.json")"
  kill_window
fi

env_record
say "done; output in $OUT"
