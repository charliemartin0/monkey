#!/usr/bin/env bash
#
# Live smoke: the real daemon driving the real omp with a real model.
#
# This is not part of `cargo test`. It costs money (a few cents at most: the spike's
# whole five-session pass was about one cent) and needs three things cargo cannot
# provide: omp 19.6.1 on this machine, a model credential, and a minute.
#
# It proves, in order:
#   1. a person's prompt lands in our store and a real model answers through omp;
#   2. a permission ask (`approval: true`) is stored as an ask and the answer goes
#      back over the engine's own protocol, so the tool runs;
#   3. SIGKILL the daemon mid-turn, restart it, and the thread carries a
#      "this turn was interrupted" entry instead of silence;
#   4. the restarted session resumes with its history and its cost intact.
#
# Requirements:
#   - omp 19.6.1 (`omp --version`), found at $MONKEY_OMP, ~/.bun/bin/omp, or PATH;
#   - the model credential, either as a 0600 key file (MONKEY_KEY_FILE, used where it
#     lies and never read by this script) or as SYNTHETIC_API_KEY in the environment
#     (written to a 0600 file in the state root). It is never printed, never in argv;
#   - cargo, and curl (for the socket reads).
#
# Usage:
#   SYNTHETIC_API_KEY=... scripts/smoke-engine.sh            # fresh temp state root
#   MONKEY_STATE=/tmp/monkey-smoke scripts/smoke-engine.sh   # a state root you keep
#   KEEP=1 ...                                               # keep the state root
#   MONKEY_MODELS=/tmp/models.yml ...                        # another provider entry
#     (a local OpenAI-compatible double, to exercise this script without a credential)
#   MONKEY_KEY_FILE=~/.local/share/monkey/engine.key ...     # use a key file as it is
#
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
MODEL=${MONKEY_MODEL:-synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017}
BASE_URL=${MONKEY_BASE_URL:-https://api.synthetic.new/openai/v1}

say() { printf '\n== %s\n' "$*"; }
die() { printf 'smoke: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null || die "curl is needed to read the daemon's socket"

OMP=${MONKEY_OMP:-}
if [ -z "$OMP" ]; then
  if [ -x "$HOME/.bun/bin/omp" ]; then OMP="$HOME/.bun/bin/omp"; else OMP=$(command -v omp || true); fi
fi
[ -n "$OMP" ] && [ -x "$OMP" ] || die "omp not found: set MONKEY_OMP"
export MONKEY_OMP="$OMP"
# omp is a bun script on this install: its own directory must be on PATH, both for
# this check and for the children the daemon spawns.
export PATH="$(dirname "$OMP"):$PATH"
OMP_VERSION=$("$OMP" --version 2>/dev/null | head -1)
[ "$OMP_VERSION" = "omp/19.6.1" ] || die "omp is pinned to 19.6.1, found ${OMP_VERSION:-nothing}"

say "building monkeyd"
cargo build -q -p monkeyd
MONKEYD="$ROOT/target/debug/monkeyd"

STATE=${MONKEY_STATE:-$(mktemp -d -t monkey-smoke-XXXXXX)}
mkdir -p "$STATE"
say "state root: $STATE"

# --- the daemon's laws, from the spike -------------------------------------
# omp's agent dir lives inside monkey's state root; the key is a 0600 file the
# daemon reads and exports under the name models.yml gives the provider.
if [ -n "${MONKEY_KEY_FILE:-}" ]; then
  # The key stays where its owner put it: this script only checks the mode.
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
  # Our children carry the state root in their agent dir, so this cannot hit
  # anybody else's omp.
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
# `created <name> (<id>)`, then `thread <id>`.
PROJECT=$(printf '%s\n' "$PROJECT_JSON" | awk -F'[()]' '/^created/{print $2}')
THREAD=$(printf '%s\n' "$PROJECT_JSON" | awk '/^thread/{print $2}')
[ -n "$PROJECT" ] && [ -n "$THREAD" ] || die "the CLI did not name the project: $PROJECT_JSON"
read_thread() { curl -s --unix-socket "$STATE/monkey.sock" "http://localhost/projects/$PROJECT/threads/$THREAD"; }
last_text() { read_thread | python3 -c 'import json,sys; es=json.load(sys.stdin)["entries"]; print(es[-1]["parts"][0].get("text",""))'; }

# --- 1. a real turn ---------------------------------------------------------
say "turn 1: the model answers"
ANSWER=$("$MONKEYD" --state "$STATE" say "Answer with exactly the one line: monkey-engine-ok")
printf '%s\n' "$ANSWER"
case "$ANSWER" in
  *monkey-engine-ok*) ;;
  *) die "the model did not answer as asked: $ANSWER" ;;
esac
case "$(last_text)" in
  *monkey-engine-ok*) ;;
  *) die "the answer is not in our store: $(last_text)" ;;
esac

# --- 2. a permission ask ----------------------------------------------------
say "turn 2: the engine asks, we answer, the tool runs"
"$MONKEYD" --state "$STATE" say "Run this exact bash command: echo monkey-ask-ok . Then echo its output back." >"$STATE/ask-turn.out" 2>&1 &
TURN=$!
# The ask list is JSON over the same socket; the first open ask is the one.
first_ask() {
  curl -s --unix-socket "$STATE/monkey.sock" http://localhost/asks \
    | python3 -c 'import json,sys; a=json.load(sys.stdin)["asks"]; print(a[0]["id"] if a else "")'
}
ASK=
for _ in $(seq 1 120); do
  ASK=$(first_ask)
  [ -n "$ASK" ] && break
  sleep 0.5
done
[ -n "$ASK" ] || die "no ask appeared; is the approval mode always-ask? log: $STATE/daemon.log"
"$MONKEYD" --state "$STATE" ask list
"$MONKEYD" --state "$STATE" ask answer "$ASK" Approve
wait "$TURN" || die "the turn failed after the ask was answered: $(cat "$STATE/ask-turn.out")"
tail -3 "$STATE/ask-turn.out"
case "$(read_thread)" in
  *monkey-ask-ok*) ;;
  *) die "the approved command's output is not in the transcript" ;;
esac

# --- 3. a kill mid-turn -----------------------------------------------------
say "turn 3: kill the daemon mid-turn, restart, and look"
"$MONKEYD" --state "$STATE" say "Run this exact bash command: sleep 20; echo monkey-late . Then answer in one line." >"$STATE/killed-turn.out" 2>&1 &
TURN=$!
# Approve the command, then kill the daemon while it is still running: a turn that
# is genuinely mid-flight, not one that finished first.
ASK=
for _ in $(seq 1 120); do
  ASK=$(first_ask)
  [ -n "$ASK" ] && break
  sleep 0.5
done
[ -n "$ASK" ] || die "the tool ask never appeared in turn 3; log: $STATE/daemon.log"
"$MONKEYD" --state "$STATE" ask answer "$ASK" Approve >/dev/null
sleep 2
stop_daemon
wait "$TURN" 2>/dev/null || true
start_daemon
LAST=$(last_text)
printf '%s\n' "$LAST"
case "$LAST" in
  *"this turn was interrupted"*) ;;
  *) die "a killed turn left silence: $LAST" ;;
esac

# --- 4. resume with history and cost ---------------------------------------
say "turn 4: the same session, resumed"
"$MONKEYD" --state "$STATE" say "In one line: what did you run before this message?"
say "the thread as the engine left it"
read_thread | python3 -c '
import json,sys
t=json.load(sys.stdin)
print("session", t.get("session"))
print("entries", len(t["entries"]))
print("cost", json.dumps(t.get("cost")))
print("asks", json.dumps(t.get("asks")))
'
read_thread | python3 -c '
import json,sys
t=json.load(sys.stdin)
assert t.get("session"), "the thread carries no session"
assert t.get("cost"), "no cost was recorded"
assert len(t["entries"]) >= 6, "the history is not all there"
print("smoke: ok")
'

# --- the key never leaked ---------------------------------------------------
say "checking the key did not leak"
# grep reads the pattern straight out of the key file, so the credential never
# becomes a shell variable, an argument, or a line in this script's output.
if grep -qF -f "$KEY_FILE" "$STATE/daemon.log" 2>/dev/null; then
  die "the key is in the daemon log"
fi
if grep -rqF -f "$KEY_FILE" "$AGENT_DIR" 2>/dev/null; then
  die "the key is somewhere in the agent directory"
fi
if [ "$(grep -cF -f "$KEY_FILE" "$STATE/config.toml" 2>/dev/null || true)" != "0" ]; then
  die "the key is in config.toml"
fi
printf 'the key is only in %s (0600)\n' "$KEY_FILE"
