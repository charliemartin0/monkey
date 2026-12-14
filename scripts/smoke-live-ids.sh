#!/usr/bin/env bash
#
# Live smoke: one identity across a settle, and a command's output on the wire,
# from the real daemon driving the real omp with a real model.
#
# This is not part of `cargo test`. It costs a few cents at most and needs what
# cargo cannot provide: omp 19.6.1 on this machine, a model credential, and a
# minute.
#
# It proves, in order:
#   1. a forty-line command's row on `GET /projects/:id/live` is clamped: its
#      `tail` is the last twenty lines, never more than 4 KiB, and `lines` counts
#      all forty;
#   2. `GET /projects/:id/threads/:thread/tools/:call_id` returns every line
#      while the turn is live, as text;
#   3. the streaming block's `message_id` is the id of the entry the store keeps
#      when that message finishes — one identity across the settle;
#   4. after the settle the same fetch answers 410 and names the transcript row,
#      which carries the call as a `tool` part with all forty lines.
#
# Requirements:
#   - omp 19.6.1 (`omp --version`), found at $MONKEY_OMP, ~/.bun/bin/omp, or PATH;
#   - the model credential, either as a 0600 key file (MONKEY_KEY_FILE, used where
#     it lies and never read by this script) or as SYNTHETIC_API_KEY in the
#     environment. It is never printed, never in argv;
#   - cargo, python3 and a minute.
#
# Usage:
#   MONKEY_KEY_FILE=~/.local/share/monkey/engine.key scripts/smoke-live-ids.sh
#   MONKEY_STATE=/tmp/monkey-live-ids scripts/smoke-live-ids.sh   # a root you keep
#   KEEP=1 ...                                                    # keep the root
#
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
MODEL=${MONKEY_MODEL:-synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017}
BASE_URL=${MONKEY_BASE_URL:-https://api.synthetic.new/openai/v1}

say() { printf '\n== %s\n' "$*"; }
die() { printf 'smoke: %s\n' "$*" >&2; exit 1; }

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

STATE=${MONKEY_STATE:-$(mktemp -d -t monkey-live-ids-XXXXXX)}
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

start_daemon
PROJECT_JSON=$("$MONKEYD" --state "$STATE" project new "$STATE/demo" | head -2)
PROJECT=$(printf '%s\n' "$PROJECT_JSON" | awk -F'[()]' '/^created/{print $2}')
THREAD=$(printf '%s\n' "$PROJECT_JSON" | awk '/^thread/{print $2}')
[ -n "$PROJECT" ] && [ -n "$THREAD" ] || die "the CLI did not name the project: $PROJECT_JSON"
printf 'project %s\nthread %s\n' "$PROJECT" "$THREAD"

say "one turn: a forty-line command, its tail, its whole output, and the block's id"
"$MONKEYD" --state "$STATE" say \
  "Run exactly this bash command: seq 1 40 . Then reply with a paragraph of at least five sentences summarising what the numbers are." \
  >"$STATE/turn.out" 2>&1 &
TURN=$!

python3 - "$STATE/monkey.sock" "$PROJECT" "$THREAD" <<'PY'
import http.client, json, socket, sys, time

SOCKET, PROJECT, THREAD = sys.argv[1], sys.argv[2], sys.argv[3]


class UnixConnection(http.client.HTTPConnection):
    def __init__(self, path):
        super().__init__("localhost", timeout=30)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(self.path)


def raw(path, method="GET", body=None):
    connection = UnixConnection(SOCKET)
    payload = json.dumps(body) if body is not None else None
    headers = {"Content-Type": "application/json"} if payload is not None else {}
    connection.request(method, path, body=payload, headers=headers)
    response = connection.getresponse()
    text = response.read().decode()
    connection.close()
    return response.status, response.getheader("Content-Type"), text


def call(path, method="GET", body=None):
    status, _, text = raw(path, method, body)
    if status not in (200, 201):
        raise SystemExit(f"{method} {path} -> {status}: {text}")
    return json.loads(text)


LIVE = f"/projects/{PROJECT}/live"
ASKS = f"/projects/{PROJECT}/asks"
TRANSCRIPT = f"/projects/{PROJECT}/threads/{THREAD}"

message_id = None
call_id = None
tail_lines = 0
tail_bytes = 0
answered = set()
fetched = None
samples = 0
deadline = time.time() + 240

while time.time() < deadline:
    live = call(LIVE)
    view = live["threads"][0]["live"]
    samples += 1
    if view["message_id"]:
        message_id = view["message_id"]

    for tool in view["tools"]:
        if tool["lines"] != 40:
            continue
        call_id = tool["call_id"]
        tail = tool["tail"]
        tail_lines = max(tail_lines, len(tail.splitlines()))
        tail_bytes = max(tail_bytes, len(tail.encode()))
        if len(tail.splitlines()) > 20:
            raise SystemExit(f"tail is not clamped: {len(tail.splitlines())} lines")
        if len(tail.encode()) > 4096:
            raise SystemExit(f"tail is over 4 KiB: {len(tail.encode())} bytes")
        if tail.splitlines() and tail.splitlines()[-1] != "40":
            raise SystemExit(f"tail does not end at the last line: {tail.splitlines()[-1:]!r}")
        if fetched is None:
            status, kind, text = raw(f"/projects/{PROJECT}/threads/{THREAD}/tools/{call_id}")
            if status == 200:
                fetched = text
                print(f"  fetch while live: {status} {kind}, {len(text.splitlines())} lines")

    if not view["settled"]:
        listed = call(ASKS)
        for ask in listed["asks"]:
            if ask["resolution"] != "open" or ask["id"] in answered:
                continue
            answered.add(ask["id"])
            answer = ask["options"][0] if ask["options"] else "Approve"
            call(
                f"/projects/{PROJECT}/asks/{ask['id']}/answer",
                method="POST",
                body={"answer": answer},
            )
            print(f"  approved {ask['title'].splitlines()[0]!r} with {answer!r}")
    if view["settled"] and call_id and fetched and message_id:
        break
    time.sleep(0.05)

if not call_id:
    raise SystemExit("no forty-line call ever appeared on the live route")
if not fetched:
    raise SystemExit("the live fetch never returned the command's output")
if fetched.splitlines() != [str(line) for line in range(1, 41)]:
    raise SystemExit(f"the live fetch is not the forty lines: {fetched[:60]!r}")
if not message_id:
    raise SystemExit("the live route never named the streaming block")
print(f"  polls {samples}; tail {tail_lines} lines / {tail_bytes} bytes of 40 lines")
print(f"  block id while streaming: {message_id}")

# Settled: the fetch is gone, and it says where the output went.
status, _, body = raw(f"/projects/{PROJECT}/threads/{THREAD}/tools/{call_id}")
if status != 410:
    raise SystemExit(f"a settled fetch answered {status}: {body}")
gone = json.loads(body)
if not gone.get("settled") or not gone.get("entry"):
    raise SystemExit(f"a 410 carries no pointer: {gone}")
row = gone["entry"]

transcript = call(TRANSCRIPT)
entries = transcript["entries"]
found = [entry for entry in entries if entry["id"] == row]
if not found:
    raise SystemExit(f"the pointer names no entry: {row}")
part = found[0]["parts"][0]
if part["kind"] != "tool":
    raise SystemExit(f"the pointed row is not a tool part: {part}")
if len(part["output"]) != 40:
    raise SystemExit(f"the store kept {len(part['output'])} of 40 lines")
ids = {entry["id"] for entry in entries}
if message_id not in ids:
    raise SystemExit(f"the block's id {message_id} is not the stored entry's: {sorted(ids)}")
print(f"  after the settle: 410 -> {row}, a {part['kind']} part with {len(part['output'])} lines")
print(f"  the block became the entry: {message_id} is in the transcript")
print("smoke: ok")
PY

wait "$TURN" || die "the turn failed: $(cat "$STATE/turn.out")"

say "the key never leaked"
if grep -qF -f "$KEY_FILE" "$STATE/daemon.log" 2>/dev/null; then
  die "the key is in the daemon log"
fi
if grep -rqF -f "$KEY_FILE" "$AGENT_DIR" 2>/dev/null; then
  die "the key is somewhere in the agent directory"
fi
printf 'the key is only in %s (0600)\n' "$KEY_FILE"
