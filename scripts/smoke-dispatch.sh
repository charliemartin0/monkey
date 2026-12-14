#!/usr/bin/env bash
#
# Live smoke: a bot dispatches work to another bot, and it lands.
#
# This is not part of `cargo test`. It costs money (a few cents: three real
# dispatches) and needs three things cargo cannot provide: omp 19.6.1 on this
# machine, a model credential, and about two minutes.
#
# It proves, in order:
#   1. a dispatch is filed against the project bot, runs headless in an isolated
#      worktree of the project folder, and settles into a typed result: summary,
#      changed files, findings — with the engine's own artifact path and the
#      agent's per-spawn cost;
#   2. `GET /home` lists it under "what changed" with its state and one line;
#   3. a second dispatch is cancelled mid-flight and stays cancelled, with the
#      reason, even though stopping the agent makes the engine deliver an
#      aborted result;
#   4. a settled dispatch that needed a person carries its question into an ask
#      in the bot's own thread — a dispatch never asks mid-flight.
#
# Requirements:
#   - omp 19.6.1 (`omp --version`), found at $MONKEY_OMP, ~/.bun/bin/omp, or PATH;
#   - the model credential, either as a 0600 key file (MONKEY_KEY_FILE, used where
#     it lies and never read by this script) or SYNTHETIC_API_KEY in the
#     environment;
#   - cargo, git (a dispatch isolates its worktree), curl and python3.
#
# Usage:
#   MONKEY_KEY_FILE=~/.local/share/monkey/engine.key scripts/smoke-dispatch.sh
#   SYNTHETIC_API_KEY=... scripts/smoke-dispatch.sh
#   KEEP=1 ...            # keep the state root and the project folder
#
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
MODEL=${MONKEY_MODEL:-synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017}
BASE_URL=${MONKEY_BASE_URL:-https://api.synthetic.new/openai/v1}

say() { printf '\n== %s\n' "$*"; }
die() { printf 'smoke-dispatch: %s\n' "$*" >&2; exit 1; }
sock() { curl -s --unix-socket "$STATE/monkey.sock" "http://localhost$1"; }

command -v curl >/dev/null || die "curl is needed to read the daemon's socket"
command -v git >/dev/null || die "git is needed: a dispatch isolates its worktree"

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

STATE=${MONKEY_STATE:-$(mktemp -d -t monkey-dispatch-XXXXXX)}
mkdir -p "$STATE"
say "state root: $STATE"

if [ -n "${MONKEY_KEY_FILE:-}" ]; then
  KEY_FILE=$MONKEY_KEY_FILE
  [ -f "$KEY_FILE" ] || die "no key file at $KEY_FILE"
  [ "$(stat -c %a "$KEY_FILE" 2>/dev/null || stat -f %Lp "$KEY_FILE")" = "600" ] \
    || die "the key file at $KEY_FILE is not 0600"
else
  [ -n "${SYNTHETIC_API_KEY:-}" ] || die "no credential: set MONKEY_KEY_FILE to a 0600 key file, or SYNTHETIC_API_KEY"
  KEY_FILE="$STATE/model.key"
  printf '%s\n' "$SYNTHETIC_API_KEY" | "$MONKEYD" --state "$STATE" config key >/dev/null
  chmod 600 "$KEY_FILE"
fi
AGENT_DIR="$STATE/engine/omp"
mkdir -p "$AGENT_DIR"
cp "${MONKEY_MODELS:-$ROOT/scripts/omp-models.yml}" "$AGENT_DIR/models.yml"
"$MONKEYD" --state "$STATE" config engine set --model "$MODEL" \
  --agent-dir engine/omp --key-file "$KEY_FILE" >/dev/null

# --- a real project folder: a git repo with something to find ----------------
say "seeding a project folder (a git repo with two crates)"
FOLDER=${MONKEY_FOLDER:-$(mktemp -d -t monkey-dispatched-XXXXXX)}
mkdir -p "$FOLDER/crates/alpha/src" "$FOLDER/crates/beta/src"
cat >"$FOLDER/Cargo.toml" <<'EOF'
[workspace]
members = ["crates/alpha", "crates/beta"]
EOF
cat >"$FOLDER/crates/alpha/Cargo.toml" <<'EOF'
[package]
name = "alpha"
version = "0.1.0"
edition = "2021"
EOF
cat >"$FOLDER/crates/alpha/src/lib.rs" <<'EOF'
pub mod first;
pub mod second;
EOF
printf 'pub fn one() -> u8 { 1 }\n' >"$FOLDER/crates/alpha/src/first.rs"
printf 'pub fn two() -> u8 { 2 }\n' >"$FOLDER/crates/alpha/src/second.rs"
cat >"$FOLDER/crates/beta/Cargo.toml" <<'EOF'
[package]
name = "beta"
version = "0.1.0"
edition = "2021"
EOF
printf 'pub mod only;\n' >"$FOLDER/crates/beta/src/lib.rs"
printf 'pub fn only() -> u8 { 3 }\n' >"$FOLDER/crates/beta/src/only.rs"
git -C "$FOLDER" init -q
git -C "$FOLDER" add -A
git -C "$FOLDER" -c user.name=smoke -c user.email=smoke@localhost commit -qm "seed"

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
    printf 'kept %s and %s\n' "$STATE" "$FOLDER"
  else
    rm -rf "$STATE" "$FOLDER"
  fi
}
trap cleanup EXIT

start_daemon

PROJECT=$("$MONKEYD" --state "$STATE" project new "$FOLDER" | sed -n 's/^created .*(\([^)]*\))$/\1/p')
[ -n "$PROJECT" ] || die "no project was created"
BOT=$("$MONKEYD" --state "$STATE" bot list | awk '$2 == "project" {print $1; exit}')
ROOT_BOT=$("$MONKEYD" --state "$STATE" bot list | awk '$2 == "root" {print $1; exit}')
[ -n "$BOT" ] || die "the project has no bot"
[ -n "$ROOT_BOT" ] || die "no root bot"
say "project $PROJECT, project bot $BOT, root bot $ROOT_BOT"

# --- file one, and read it back ---------------------------------------------
say "dispatch 1: the project bot lists the crates"
set +e
FILED=$("$MONKEYD" --state "$STATE" dispatch new --bot "$BOT" --project "$PROJECT" \
  "List the crates in this repository and, for each, its public modules. Change nothing." 2>&1)
FILED_OK=$?
set -e
[ "$FILED_OK" = "0" ] || die "the daemon refused the dispatch: $FILED"
printf '%s\n' "$FILED"
ID1=$(printf '%s\n' "$FILED" | awk '{print $1}')
[ -n "$ID1" ] || die "the dispatch has no id"

wait_state() {
  local id=$1 want=$2
  for _ in $(seq 1 240); do
    local state
    state=$("$MONKEYD" --state "$STATE" dispatch show "$id" | python3 -c 'import json,sys; print(json.load(sys.stdin)["state"])')
    if [ "$state" = "$want" ]; then return 0; fi
    if [ "$state" = "failed" ] || [ "$state" = "cancelled" ] && [ "$want" != "$state" ]; then
      "$MONKEYD" --state "$STATE" dispatch show "$id" >&2
      die "dispatch $id ended $state, not $want"
    fi
    sleep 0.5
  done
  die "dispatch $id never reached $want"
}

say "waiting for it to settle"
wait_state "$ID1" settled
sock "/dispatches/$ID1" | python3 -c '
import json,sys
d = json.load(sys.stdin)
assert d["state"] == "settled", d["state"]
assert d["result"], "a settled dispatch has no typed result"
assert d["result"]["summary"].strip(), "the result has no summary"
assert d["agent"], "no engine agent id"
assert d["session"], "no engine session"
assert d["artifact"], "no artifact path"
assert d["cost"] and d["cost"] > 0, "no cost"
print("summary:", d["result"]["summary"][:160].replace("\n"," "))
print("changed:", d["result"]["changed"], "| findings:", len(d["result"]["findings"]), "| cost:", d["cost"])
'
sock /home | python3 -c '
import json,sys
home = json.load(sys.stdin)
rows = [d for d in home["changed"]["dispatches"] if d["id"] == sys.argv[1]]
assert rows, "the dispatch is not in home"
assert rows[0]["state"] == "settled", rows[0]["state"]
assert rows[0]["summary"], "home has no one-line summary"
print("home:", rows[0]["id"], rows[0]["state"], "—", rows[0]["summary"][:100])
' "$ID1"

# --- a dispatch that changes something keeps its work on a branch -----------
say "dispatch 2: it writes a file, and the change stays on a branch"
FILED=$("$MONKEYD" --state "$STATE" dispatch new --bot "$BOT" --project "$PROJECT" \
  "Create reports/dispatch-smoke.md containing exactly the single line: dispatch smoke ok. Then report that you created it.")
ID2=$(printf '%s\n' "$FILED" | awk '{print $1}')
wait_state "$ID2" settled
BRANCH=$("$MONKEYD" --state "$STATE" dispatch show "$ID2" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("branch") or "")')
printf 'branch: %s\n' "${BRANCH:-none}"
if [ -n "$BRANCH" ]; then
  git -C "$FOLDER" rev-parse --verify "$BRANCH" >/dev/null || die "the branch $BRANCH is not in the project"
  git -C "$FOLDER" show --stat --oneline "$BRANCH" | head -3
fi
git -C "$FOLDER" status --porcelain | grep -q . && die "the project's working tree was changed: a dispatch must not apply itself"
printf 'the project tree is untouched\n'

# --- cancel one mid-flight ---------------------------------------------------
say "dispatch 3: cancelled mid-flight, and it stays cancelled"
FILED=$("$MONKEYD" --state "$STATE" dispatch new --bot "$BOT" --project "$PROJECT" \
  "Read every file in this repository twice and write a two-thousand-word architecture report into reports/architecture.md.")
ID3=$(printf '%s\n' "$FILED" | awk '{print $1}')
sleep 6
CANCELLED=$("$MONKEYD" --state "$STATE" dispatch cancel "$ID3" "the person stopped it mid-flight")
printf '%s\n' "$CANCELLED"
sleep 5
sock "/dispatches/$ID3" | python3 -c '
import json,sys
d = json.load(sys.stdin)
assert d["state"] == "cancelled", "the cancel was overwritten: %s %s" % (d["state"], d.get("reason"))
assert d["reason"] == "the person stopped it mid-flight", d["reason"]
assert d["result"] is None, "a cancelled dispatch has a result"
print("cancelled:", d["id"], "—", d["reason"])
'

# --- a dispatch never asks; its question becomes an ask ----------------------
say "dispatch 4: the question it yielded is an ask in the bot's thread"
FILED=$("$MONKEYD" --state "$STATE" dispatch new --bot "$BOT" --project "$PROJECT" \
  "Set the summary to exactly ask-ok and put exactly one question in your result: Should the window show running dispatches? Change nothing else.")
ID4=$(printf '%s\n' "$FILED" | awk '{print $1}')
wait_state "$ID4" settled
sock /home | python3 -c '
import json,sys
home = json.load(sys.stdin)
asks = [a for a in home["needs"]["asks"] if a["title"] == "Should the window show running dispatches?"]
assert asks, "the question did not become an ask"
ask = asks[0]
assert ask["bot"], "the ask names no bot"
assert ask["thread"], "the ask names no thread"
print("ask:", ask["id"], "in thread", ask["thread"], "of bot", ask["bot"])
'

say "smoke: ok"
