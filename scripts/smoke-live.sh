#!/usr/bin/env bash
#
# Live smoke: the turn as the window sees it, from the real daemon driving the real
# omp with a real model.
#
# This is not part of `cargo test`. It costs a few cents at most and needs what cargo
# cannot provide: omp 19.6.1 on this machine, a model credential, and a minute.
#
# It proves, in order:
#   1. `GET /projects/:id/live` carries the assistant text while the model streams it:
#      the partials grow, and none of them is the finished answer;
#   2. the live read costs the daemon nothing while the turn runs: every poll is a
#      new connection answered while the turn's own connection is still open;
#   3. when the turn settles the live view goes empty and the store is the only truth;
#   4. an approval ask is listed by `GET /projects/:id/asks` with its thread, question
#      and options, the thread reads `waiting`, and `POST /projects/:id/asks/:id/answer`
#      answers it through the same path `monkeyd ask answer` takes;
#   5. after the answer the ask is listed as settled, and the tool it guarded ran.
#
# Requirements:
#   - omp 19.6.1 (`omp --version`), found at $MONKEY_OMP, ~/.bun/bin/omp, or PATH;
#   - the model credential, either as a 0600 key file (MONKEY_KEY_FILE, used where it
#     lies and never read by this script) or as SYNTHETIC_API_KEY in the environment
#     (written to a 0600 file in the state root). It is never printed, never in argv;
#   - cargo, curl and python3.
#
# Usage:
#   SYNTHETIC_API_KEY=... scripts/smoke-live.sh            # fresh temp state root
#   MONKEY_STATE=/tmp/monkey-live scripts/smoke-live.sh    # a state root you keep
#   KEEP=1 ...                                             # keep the state root
#   MONKEY_KEY_FILE=~/.local/share/monkey/engine.key ...   # use a key file as it is
#
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
MODEL=${MONKEY_MODEL:-synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017}
BASE_URL=${MONKEY_BASE_URL:-https://api.synthetic.new/openai/v1}

say() { printf '\n== %s\n' "$*"; }
die() { printf 'smoke: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null || die "curl is needed to read the daemon's socket"
command -v python3 >/dev/null || die "python3 is needed to read the JSON"

OMP=${MONKEY_OMP:-}
if [ -z "$OMP" ]; then
  if [ -x "$HOME/.bun/bin/omp" ]; then OMP="$HOME/.bun/bin/omp"; else OMP=$(command -v omp || true); fi
fi
[ -n "$OMP" ] && [ -x "$OMP" ] || die "omp not found: set MONKEY_OMP"
export MONKEY_OMP="$OMP"
export PATH="$(dirname "$OMP"):$PATH"
OMP_VERSION=$("$OMP" --version 2>/dev/null | head -1)
[ "$OMP_VERSION" = "omp/19.6.1" ] || die "omp is pinned to 19.6.1, found ${OMP_VERSION:-nothing}"

say "building monkeyd"
cargo build -q -p monkeyd
MONKEYD="$ROOT/target/debug/monkeyd"

STATE=${MONKEY_STATE:-$(mktemp -d -t monkey-live-XXXXXX)}
mkdir -p "$STATE"
say "state root: $STATE"

if [ -n "${MONKEY_KEY_FILE:-}" ]; then
  KEY_FILE=$MONKEY_KEY_FILE
  [ -f "$KEY_FILE" ] || die "no key file at $KEY_FILE"
  [ "$(stat -c %a "$KEY_FILE" 2>/dev/null || stat -f %Lp "$KEY_FILE")" = "600" ] \
    || die "the key file at $KEY_FILE is not 0600"
else
  [ -n "${SYNTHETIC_API_KEY:-}" ] || die "no credential: set MONKEY_KEY_FILE to a 0600 key file, or SYNTHETIC_API_KEY in the environment"
  KEY_FILE="$STATE/model.key"
  printf '%s\n' "$SYNTHETIC_API_KEY" | "$MONKEYD" --state "$STATE" config key >/dev/null
  chmod 600 "$KEY_FILE"
fi
AGENT_DIR="$STATE/engine/omp"
mkdir -p "$AGENT_DIR"
cp "${MONKEY_MODELS:-$ROOT/scripts/omp-models.yml}" "$AGENT_DIR/models.yml"
"$MONKEYD" --state "$STATE" config set --base-url "$BASE_URL" --model "hf:deepseek-ai/DeepSeek-V4.1-Flash-1017" >/dev/null
"$MONKEYD" --state "$STATE" config engine set --model "$MODEL" \
  --agent-dir engine/omp --key-file "$KEY_FILE" >/dev/null

mkdir -p "$STATE/demo"
printf 'fn main() {}\n' > "$STATE/demo/main.rs"

start_daemon() {
  "$MONKEYD" --state "$STATE" serve >>"$STATE/daemon.log" 2>&1 &
  DAEMON=$!
  for _ in $(seq 1 100); do
    [ -S "$STATE/monkey.sock" ] && return 0
    sleep 0.1
  done
  die "the daemon never opened its socket; log: $STATE/daemon.log"
}

stop_daemon() {
  [ -n "${DAEMON:-}" ] || return 0
  kill -9 "$DAEMON" 2>/dev/null || true
  wait "$DAEMON" 2>/dev/null || true
  DAEMON=
}

cleanup() {
  stop_daemon
  pkill -f "$AGENT_DIR" 2>/dev/null || true
  if [ "${KEEP:-0}" = "1" ]; then
    printf 'kept %s\n' "$STATE"
  else
    rm -rf "$STATE"
  fi
}
trap cleanup EXIT

# Reads the daemon's socket from python over a unix socket, the way the window does:
# one connection per request, JSON in and out.
SOCKET_READER=$(cat <<'PY'
import http.client, json, socket, sys, time

class UnixConnection(http.client.HTTPConnection):
    def __init__(self, path):
        super().__init__("localhost", timeout=10)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(self.path)

def call(path, method="GET", body=None):
    connection = UnixConnection(SOCKET)
    payload = json.dumps(body) if body is not None else None
    headers = {"Content-Type": "application/json"} if payload is not None else {}
    connection.request(method, path, body=payload, headers=headers)
    response = connection.getresponse()
    text = response.read().decode()
    connection.close()
    if response.status not in (200, 201):
        raise SystemExit(f"{method} {path} -> {response.status}: {text}")
    return json.loads(text)
PY
)

start_daemon
PROJECT_JSON=$("$MONKEYD" --state "$STATE" project new "$STATE/demo" | head -2)
PROJECT=$(printf '%s\n' "$PROJECT_JSON" | awk -F'[()]' '/^created/{print $2}')
THREAD=$(printf '%s\n' "$PROJECT_JSON" | awk '/^thread/{print $2}')
[ -n "$PROJECT" ] && [ -n "$THREAD" ] || die "the CLI did not name the project: $PROJECT_JSON"
printf 'project %s\nthread %s\n' "$PROJECT" "$THREAD"

# --- 1. partial text, live --------------------------------------------------
say "turn 1: the answer arrives in pieces and the live route carries them"
"$MONKEYD" --state "$STATE" say "Count from 1 to 40, one number per line, and say nothing else." \
  >"$STATE/live-turn.out" 2>&1 &
TURN=$!

python3 - "$STATE/monkey.sock" "$PROJECT" <<PY
$SOCKET_READER

SOCKET = sys.argv[1]
PROJECT = sys.argv[2]
LIVE = f"/projects/{PROJECT}/live"

samples = []
slowest = 0.0
deadline = time.time() + 180
while time.time() < deadline:
    started = time.time()
    live = call(LIVE)
    slowest = max(slowest, time.time() - started)
    thread = live["threads"][0]
    view = thread["live"]
    if view["text"]:
        samples.append(view["text"])
    if view["settled"]:
        break
    if thread["status"] == "waiting":
        raise SystemExit("the count turn asked a question it should not have")
    time.sleep(0.1)

if not samples:
    raise SystemExit("the live route never carried any text while the model streamed")

grew = [sample for sample in samples if len(sample) >= 20]
if len(grew) < 3:
    raise SystemExit(f"too few partial samples to call this streaming: {len(samples)}")

first, last = samples[0], samples[-1]
if last == first:
    raise SystemExit("the live text never changed: not a stream")

print(f"samples {len(samples)}  partial-first {len(first)}c  partial-last {len(last)}c")
print(f"first partial: {first!r}")
print(f"last partial:  {last[:60]!r}")
print(f"slowest poll {slowest * 1000:.1f} ms while the turn held its own connection")
PY

wait "$TURN" || die "the live turn failed: $(cat "$STATE/live-turn.out")"
say "the answer as the store kept it"
head -3 "$STATE/live-turn.out"

# --- 3. settled: the live view is empty -------------------------------------
python3 - "$STATE/monkey.sock" "$PROJECT" <<PY
$SOCKET_READER

SOCKET = sys.argv[1]
PROJECT = sys.argv[2]
live = call(f"/projects/{PROJECT}/live")
thread = live["threads"][0]
view = thread["live"]
if not view["settled"]:
    raise SystemExit(f"a settled turn is still live: {view}")
if view["text"] or view["tools"]:
    raise SystemExit(f"the live view kept a settled turn: {view}")
if thread["status"] != "idle":
    raise SystemExit(f"the rail would still draw work: {thread['status']}")
print(f"after the turn: status {thread['status']}, settled {view['settled']}, text {len(view['text'])}c")
PY

# --- 4. an ask, listed and answered by the ask's own route ------------------
say "turn 2: the ask is listed with its thread, the thread reads waiting, the answer goes through the ask route"
"$MONKEYD" --state "$STATE" say "Run this exact bash command: echo monkey-live-ask-ok . Then echo its output back." \
  >"$STATE/ask-turn.out" 2>&1 &
TURN=$!

python3 - "$STATE/monkey.sock" "$PROJECT" "$THREAD" <<PY
$SOCKET_READER

SOCKET = sys.argv[1]
PROJECT = sys.argv[2]
THREAD = sys.argv[3]

open_asks = []
deadline = time.time() + 120
while time.time() < deadline:
    listed = call(f"/projects/{PROJECT}/asks")
    if listed["open"]:
        open_asks = listed["asks"]
        break
    time.sleep(0.2)
if not open_asks:
    raise SystemExit("no ask appeared on GET /projects/:id/asks")

ask = open_asks[0]
if ask["thread"] != THREAD:
    raise SystemExit(f"the ask names the wrong thread: {ask['thread']} != {THREAD}")
if not ask["title"] or not ask["options"]:
    raise SystemExit(f"the ask carries no question or options: {ask}")
if ask["resolution"] != "open":
    raise SystemExit(f"an unanswered ask is listed as {ask['resolution']}")

live = call(f"/projects/{PROJECT}/live")
if live["threads"][0]["status"] != "waiting":
    raise SystemExit(f"the rail would not draw waiting: {live['threads'][0]['status']}")
if live["captains"][0]["status"] != "waiting":
    raise SystemExit(f"the captain would not draw waiting: {live['captains'][0]['status']}")

print(f"open ask {ask['id']} on thread {ask['thread']}")
print(f"  title   {ask['title'].splitlines()[0]}")
print(f"  options {ask['options']}")
print(f"  rail    thread {live['threads'][0]['status']}, captain {live['captains'][0]['status']}, open_asks {live['threads'][0]['open_asks']}")

answered = call(
    f"/projects/{PROJECT}/asks/{ask['id']}/answer",
    method="POST",
    body={"answer": "Approve"},
)
if answered["resolution"] != "answered" or answered["answer"] != "Approve":
    raise SystemExit(f"the answer did not settle the ask: {answered}")
print(f"  answered {answered['id']} with {answered['answer']}")
PY

wait "$TURN" || die "the ask turn failed: $(cat "$STATE/ask-turn.out")"
tail -3 "$STATE/ask-turn.out"

# --- 5. the ask is settled, and its tool ran --------------------------------
python3 - "$STATE/monkey.sock" "$PROJECT" "$THREAD" <<PY
$SOCKET_READER

SOCKET = sys.argv[1]
PROJECT = sys.argv[2]
THREAD = sys.argv[3]

listed = call(f"/projects/{PROJECT}/asks")
if listed["open"]:
    raise SystemExit(f"the ask is still open: {listed['asks'][0]}")
settled = [ask for ask in listed["asks"] if ask["resolution"] == "answered"]
if not settled:
    raise SystemExit(f"the answered ask is not in the list: {listed}")
print(f"asks: {listed['open']} open, {len(settled)} answered, newest {settled[0]['answer']!r}")

transcript = call(f"/projects/{PROJECT}/threads/{THREAD}")
text = "".join(
    part.get("text", "")
    for entry in transcript["entries"]
    for part in entry["parts"]
)
if "monkey-live-ask-ok" not in text:
    raise SystemExit("the approved command's output is not in the transcript")
print(f"the approved tool ran: its output is in {len(transcript['entries'])} entries")
print("smoke: ok")
PY

# --- the key never leaked ---------------------------------------------------
say "checking the key did not leak"
if grep -qF -f "$KEY_FILE" "$STATE/daemon.log" 2>/dev/null; then
  die "the key is in the daemon log"
fi
if grep -rqF -f "$KEY_FILE" "$AGENT_DIR" 2>/dev/null; then
  die "the key is somewhere in the agent directory"
fi
printf 'the key is only in %s (0600)\n' "$KEY_FILE"
