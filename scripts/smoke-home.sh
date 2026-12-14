#!/usr/bin/env bash
#
# Live smoke: bots replace captains, proved on a migrated state root.
#
# This is not part of `cargo test`. It costs money (a few cents at most: three
# real turns) and needs three things cargo cannot provide: omp 19.6.1 on this
# machine, a model credential, and a minute.
#
# It proves, in order:
#   1. a version 1 project (captains, plain-id threads) is upgraded in place on
#      open: bots written, thread.toml adds, transcripts untouched, the old
#      project file kept as project.toml.v1, one root bot created;
#   2. `GET /home` serves its three bands: the root bot's catch-up, what needs the
#      person, and the conversations with the root bot's first;
#   3. the person asks **Monkey** on its own thread — no project in the URL — and a
#      real model answers through omp into the transcript;
#   4. a bash ask the engine raises mid-turn appears under "what needs you" and is
#      answered in place through `POST /asks/:id/answer`, after which it runs;
#   5. the daemon restarts and the root bot's conversation and cost resume.
#
# Requirements:
#   - omp 19.6.1 (`omp --version`), found at $MONKEY_OMP, ~/.bun/bin/omp, or PATH;
#   - the model credential, either as a 0600 key file (MONKEY_KEY_FILE, used where it
#     lies and never read by this script) or SYNTHETIC_API_KEY in the environment;
#   - cargo, and curl (for the socket reads).
#
# Usage:
#   MONKEY_KEY_FILE=~/.local/share/monkey/engine.key scripts/smoke-home.sh
#   SYNTHETIC_API_KEY=... scripts/smoke-home.sh
#   KEEP=1 ...            # keep the state root
#
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
MODEL=${MONKEY_MODEL:-synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017}
BASE_URL=${MONKEY_BASE_URL:-https://api.synthetic.new/openai/v1}

say() { printf '\n== %s\n' "$*"; }
die() { printf 'smoke-home: %s\n' "$*" >&2; exit 1; }
sock() { curl -s --unix-socket "$STATE/monkey.sock" "http://localhost$1"; }

command -v curl >/dev/null || die "curl is needed to read the daemon's socket"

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

STATE=${MONKEY_STATE:-$(mktemp -d -t monkey-home-XXXXXX)}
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
"$MONKEYD" --state "$STATE" config set --base-url "$BASE_URL" --model "hf:deepseek-ai/DeepSeek-V4.1-Flash-1017" >/dev/null
"$MONKEYD" --state "$STATE" config engine set --model "$MODEL" \
  --agent-dir engine/omp --key-file "$KEY_FILE" >/dev/null

# --- a version 1 state root, as the demo root holds one ---------------------
say "seeding a version 1 project: captains, plain-id threads"
PROJECT=01m9jp43f1000
BOT=01m9jp43f1001
THREAD=01m9jp43f1002
PDIR="$STATE/projects/$PROJECT"
mkdir -p "$PDIR/threads/$THREAD" "$PDIR/asks"
cat >"$PDIR/project.toml" <<EOF
id = "$PROJECT"
name = "monkey"
roots = ["$STATE"]
created = "2026-12-11T13:54:14.625Z"

[[captains]]
id = "$BOT"
name = "monkey"
threads = ["$THREAD"]
EOF
cat >"$PDIR/captain.md" <<'EOF'
# Captain for monkey

You keep this project's notes and answer the person.
EOF
printf 'The captain notes.\n' >"$PDIR/notes.md"
printf 'The crew rules.\n' >"$PDIR/crew.md"
printf '{"id":"01m9jp43f1003","at":"2026-12-11T13:54:20.000Z","role":"person","parts":[{"kind":"text","text":"hello from before the upgrade"}]}\n' \
  >"$PDIR/threads/$THREAD/transcript.jsonl"
printf 'id = "a1"\nthread = "%s"\nat = "2026-12-11T13:54:21.000Z"\ntitle = "Allow tool: bash"\nresolution = "answered"\nanswer = "Approve"\napproval = true\noptions = ["Approve"]\n' \
  "$THREAD" >"$PDIR/asks/a1.toml"
BEFORE_TRANSCRIPT=$(sha256sum "$PDIR/threads/$THREAD/transcript.jsonl" | cut -d' ' -f1)
BEFORE_V1=$(sha256sum "$PDIR/project.toml" | cut -d' ' -f1)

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

# --- 1. the upgrade happened on open, in place ------------------------------
say "the upgrade: bots, thread files, and nothing else moved"
grep -q 'version = 2' "$PDIR/project.toml" || die "project.toml is not version 2"
grep -q "bots = \[\"$BOT\"\]" "$PDIR/project.toml" || die "the bots list is not written"
[ -f "$PDIR/project.toml.v1" ] || die "the old project file was not kept"
[ "$(sha256sum "$PDIR/project.toml.v1" | cut -d' ' -f1)" = "$BEFORE_V1" ] || die "project.toml.v1 is not the old file"
[ "$(sha256sum "$PDIR/threads/$THREAD/transcript.jsonl" | cut -d' ' -f1)" = "$BEFORE_TRANSCRIPT" ] \
  || die "the transcript moved"
[ -f "$STATE/bots/$BOT/bot.toml" ] || die "no bot record for the old captain"
[ -f "$STATE/bots/$BOT/rules.md" ] || die "the captain kit did not become the bot's rules"
[ -f "$PDIR/threads/$THREAD/thread.toml" ] || die "the thread has no file of its own"
[ "$(find "$STATE/bots" -name bot.toml -path '*/*/bot.toml' | wc -l)" -ge 2 ] \
  || die "the root bot was not created"
ROOT_BOT=$("$MONKEYD" --state "$STATE" bot list | awk '$2 == "root" {print $1; exit}')
[ -n "$ROOT_BOT" ] || die "no root bot"
say "root bot $ROOT_BOT, project bot $BOT, thread $THREAD"

# --- 2. home serves three bands -------------------------------------------
say "home: what needs you, what changed, threads"
sock /home | python3 -c '
import json,sys
home = json.load(sys.stdin)
assert home["root"]["bot"], "no root bot on home"
assert isinstance(home["root"]["catch_up"], str), "no root catch-up"
assert set(home["needs"]) == {"asks","proposals"}, home["needs"].keys()
assert set(home["changed"]) == {"bots","dispatches","plans"}, home["changed"].keys()
assert home["threads"], "no threads"
assert home["threads"][0]["bot_kind"] == "root", "the root bot conversation is not first"
assert any(t["bot_kind"] == "project" for t in home["threads"]), "the project bot has no row"
assert any(b["bot"] for b in home["changed"]["bots"]), "no per-bot catch-up line"
print("bands ok:", len(home["threads"]), "thread(s)")
'

# --- 3. the person asks Monkey on its own thread ---------------------------
say "turn 1: the root bot answers on its own thread"
ROOT_THREAD=$(sock "/bots/$ROOT_BOT" | python3 -c '
import json,sys
bot = json.load(sys.stdin)
print(bot["threads"][0]["id"])
')
[ -n "$ROOT_THREAD" ] || die "the root bot has no thread"
ANSWER=$(curl -s --unix-socket "$STATE/monkey.sock" \
  -X POST "http://localhost/bots/$ROOT_BOT/threads/$ROOT_THREAD/messages" \
  -H 'content-type: application/json' \
  -d '{"text":"Answer with exactly the one line: monkey-bots-ok"}' \
  | python3 -c 'import json,sys; print(" ".join(p.get("text","") for e in json.load(sys.stdin)["entries"] for p in e["parts"]))')
printf '%s\n' "$ANSWER"
case "$ANSWER" in
  *monkey-bots-ok*) ;;
  *) die "the root bot did not answer: $ANSWER" ;;
esac
sock "/bots/$ROOT_BOT/threads/$ROOT_THREAD" | python3 -c '
import json,sys
t = json.load(sys.stdin)
assert t["entries"], "the answer is not in our store"
assert t["project"] is None, "the root bot thread is not about a folder"
print("stored:", len(t["entries"]), "entries")
'
sock /home | python3 -c '
import json,sys
home = json.load(sys.stdin)
line = home["root"]["catch_up"]
assert "monkey-bots-ok" in line, line
print("root catch-up names the turn:", line.splitlines()[0][:80])
'

# --- 4. a bash ask, answered in place on home -------------------------------
say "turn 2: the engine asks, home answers in place, the tool runs"
curl -s --unix-socket "$STATE/monkey.sock" \
  -X POST "http://localhost/bots/$ROOT_BOT/threads/$ROOT_THREAD/messages" \
  -H 'content-type: application/json' \
  -d '{"text":"Run this exact bash command: echo monkey-home-ask-ok . Then echo its output back."}' \
  >"$STATE/ask-turn.out" 2>&1 &
TURN=$!
ASK=
for _ in $(seq 1 240); do
  ASK=$(sock /home | python3 -c '
import json,sys
asks = json.load(sys.stdin)["needs"]["asks"]
print(asks[0]["id"] if asks else "")
')
  [ -n "$ASK" ] && break
  sleep 0.5
done
[ -n "$ASK" ] || die "no ask appeared on home; log: $STATE/daemon.log"
sock /home | python3 -c '
import json,sys
home = json.load(sys.stdin)
ask = home["needs"]["asks"][0]
assert ask["bot"], "the ask names no bot"
assert ask["thread"], "the ask names no thread"
assert ask["project"] is None, "the root bot ask should carry no project"
print("needs you:", ask["title"])
'
curl -s --unix-socket "$STATE/monkey.sock" -X POST "http://localhost/asks/$ASK/answer" \
  -H 'content-type: application/json' -d '{"answer":"Approve"}' | head -c 200; echo
wait "$TURN" || die "the turn failed after its ask was answered: $(cat "$STATE/ask-turn.out")"
tail -2 "$STATE/ask-turn.out"
sock "/bots/$ROOT_BOT/threads/$ROOT_THREAD" | python3 -c '
import json,sys
t = json.load(sys.stdin)
text = json.dumps(t)
assert "monkey-home-ask-ok" in text, "the approved command output is not in the transcript"
print("the tool ran and its output is stored")
'
sock /home | python3 -c '
import json,sys
home = json.load(sys.stdin)
assert not home["needs"]["asks"], "the answered ask is still open"
print("needs you is clear")
'

# --- 5. restart, and the root bot resumes -----------------------------------
say "restart: the same conversation, one more turn"
stop_daemon
start_daemon
sock /home | python3 -c '
import json,sys
home = json.load(sys.stdin)
assert home["root"]["bot"], "no root bot after the restart"
assert not home["needs"]["asks"], "a restart re-opened a settled ask"
print("home survived:", len(home["threads"]), "thread(s)")
'
sock "/bots/$ROOT_BOT/threads/$ROOT_THREAD" | python3 -c '
import json,sys
t = json.load(sys.stdin)
assert t.get("cost"), "no cost was recorded for the root bot thread"
assert len(t["entries"]) >= 4, "the history is not all there"
print("session", t["session"][:8], "entries", len(t["entries"]), "cost", t["cost"]["tokens"], "tokens")
'
ANSWER=$(curl -s --unix-socket "$STATE/monkey.sock" \
  -X POST "http://localhost/bots/$ROOT_BOT/threads/$ROOT_THREAD/messages" \
  -H 'content-type: application/json' \
  -d '{"text":"In one line: which bot are you, and what did you run before this message?"}' \
  | python3 -c 'import json,sys; print(" ".join(p.get("text","") for e in json.load(sys.stdin)["entries"] for p in e["parts"]))')
printf '%s\n' "$ANSWER"
[ -n "$ANSWER" ] || die "the resumed turn answered nothing"
sock "/bots/$ROOT_BOT/threads/$ROOT_THREAD" | python3 -c '
import json,sys
t = json.load(sys.stdin)
assert len(t["entries"]) >= 6, "the resumed turn is not in the transcript"
print("smoke-home: ok")
'

# --- the key never leaked ---------------------------------------------------
say "checking the key did not leak"
if grep -qF -f "$KEY_FILE" "$STATE/daemon.log" 2>/dev/null; then die "the key is in the daemon log"; fi
if grep -rqF -f "$KEY_FILE" "$AGENT_DIR" 2>/dev/null; then die "the key is in the agent directory"; fi
if [ "$(grep -cF -f "$KEY_FILE" "$STATE/config.toml" 2>/dev/null || true)" != "0" ]; then
  die "the key is in config.toml"
fi
printf 'the key is only in %s (0600)\n' "$KEY_FILE"
