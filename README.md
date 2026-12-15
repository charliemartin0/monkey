<p align="center">
  <img src="brand/assets/banners/readme-banner.png" width="800"
       alt="Monkey banner: a smiling monkey peeking over a graphite terminal outlined in banana yellow with a &gt;_ prompt, next to the lowercase wordmark monkey and the tagline Your project. Your captain. Your machine.">
</p>

# Monkey

**Your project. Your captain. Your machine.**

An open-source development ADE for the [Otter](https://github.com/charliemartin0/otter)
distribution: one root bot, **Monkey**, that routes to a bot per project — each
project is created with one — and to the specialists you add for processes you
repeat. Every thread belongs to a bot, and a project is the folder that thread runs
in. No account, no plan, no cloud to rent. If the model endpoint is missing, that is
an error the window shows, not an upsell.

This repository is being built in slices. The first slice proves the loop on one
machine, before the `otter-monkey` package and the tailnet exist:

1. `monkeyd` creates a project from a folder, and its project bot with it.
2. A message reaches an OpenAI-compatible model and the reply survives a restart.
3. The bot's charter and notes, the project's `crew.md` and an `AGENTS.md` in the
   project folder are in the prompt, read fresh on every turn.
4. A routine wakes a bot on an interval and leaves a transcript entry, with no
   model call.
5. The model URL and name come from a config file; the key from a file only its
   owner can read.
6. A plan document is stored as versioned markdown, and an annotation record
   carries an anchor, a kind, a body and an optional replacement. The window shows
   the plan; it does not edit annotations yet.
7. The Rune window lists the project, shows the transcript, renders the plan and
   sends what the person types.

A transcript entry is a sequence of parts — text, table, graph, report. The first
slice stores all four; the window draws text, a report's body, and names a table
or a graph until the slice that draws them.

Out of the first slice, in order: the annotation gestures and the diff viewer,
crew threads, git and draft pull requests from a bot, then the tailnet and
the package.

## The engine

The agent behind a thread is [`omp`](https://github.com/can1357/oh-my-pi), pinned to
**19.6.1** and driven over its RPC (`omp --mode rpc`, newline-delimited JSON on
stdio). `monkeyd` owns every child: one per awake thread, parked when quiet,
resumed with `--resume <session-id>` when the person comes back. The window never
talks to omp itself.

A thread is bound to one engine session: the uuid is minted when the thread is
created and never changes, and the transcript in our store is the one the window
draws.

```sh
# omp's agent dir lives inside monkey's state root; models.yml names the provider
mkdir -p ~/.local/share/monkey/engine/omp
cp scripts/omp-models.yml ~/.local/share/monkey/engine/omp/models.yml   # then edit it

monkeyd config engine set --model synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017
monkeyd ask list                       # what a bot is waiting on
monkeyd ask answer <ask> Approve
```

`<state>/config.toml` grows:

```toml
[engine]
model = "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"
# overlay = "engine/extra.yml"   # optional extra omp overlay, relative
# key_file = "model.key"         # defaults to the model's key
# agent_dir = "engine/omp"       # defaults to inside the state root
```

The daemon refuses to start without the laws the spike found: the model pinned, the
credential read from a 0600 file and exported under the name `models.yml` gives its
provider, `--no-extensions`, telemetry off, memory off, and every built-in provider
disabled, so a stray `ANTHROPIC_API_KEY` cannot move the session to another model.
Without `[engine]`, the plain model endpoint answers through the same port.

`scripts/smoke-engine.sh` runs the real thing (a real model, a permission ask, a
kill mid-turn, a resumed session) and prints what it proved. It is not part of
`cargo test`: it needs omp and a credential.

## Two binaries

- `monkeyd` is the agent: bots, projects, threads, routines, and the model
  client. It has no window. It speaks HTTP JSON over `<state>/monkey.sock`.
- `monkey` is the Rune window. It is a view of one project on a local `monkeyd`;
  it stores nothing that would be a second source of truth.

## Releases

A tag `vMAJOR.MINOR.PATCH` — the same number as `workspace.package.version`
in `Cargo.toml`, for example `v0.1.0` — builds the Linux binaries and attaches
`monkey`, `monkeyd` and `SHA256SUMS` to a GitHub release. The workflow also
runs on `workflow_dispatch` when that tag is given. Nothing is published to a
package registry, and there is no Otter package.

The window reads the latest public release once. A newer tag becomes an ask.
Accepting downloads the assets to a temp directory, checks the checksum, and
stops with that path. It does not replace a running binary. Declining installs
nothing. If the network is down, the window says so once and keeps working.

## Run it

```sh
cargo build

# 1. the agent
./target/debug/monkeyd --state ~/.local/share/monkey serve &

# 2. a project, with its bot
./target/debug/monkeyd project new ~/code/some-folder

# 3. the model endpoint and its key
./target/debug/monkeyd config set --base-url http://127.0.0.1:8080/v1 --model some-model
./target/debug/monkeyd config key          # reads the key from stdin, mode 0600

# 4. talk to it
./target/debug/monkeyd say "what should I do next?"

# 5. a routine, an interval
./target/debug/monkeyd routine new --name morning --every 3600 \
    --prompt "read the notes and report what changed"

# 6. a plan
./target/debug/monkeyd plan new --title "Ship the loop" --file plan.md

# 7. the window
./target/debug/monkey
```

`monkey` takes the same `--state`, plus `--project ID` when more than one project
exists. The window is a client: start `monkeyd` first.

State lives in `~/.local/share/monkey` unless `--state DIR` (or `$MONKEY_STATE`)
says otherwise. A server install uses `/var/lib/otter/monkey`; nothing here needs
root.

## Model configuration

`<state>/config.toml`:

```toml
[model]
base_url = "http://127.0.0.1:8080/v1"
model = "some-model"
# key_file = "model.key"   # relative to the state root
```

The key lives in `<state>/model.key`, mode 0600. A key file other users can read
is refused rather than used. The key is never in argv, never in a log, never in
the window and never in a request body: it travels as `Authorization: Bearer`.

## The socket

`monkeyd` answers HTTP/1.1 on `<state>/monkey.sock`: one request per connection,
JSON in and JSON out. A turn runs on its own connection's thread, so every other
route keeps answering while the bot works.

| Route | What it answers |
| --- | --- |
| `GET /health` | the daemon is up |
| `GET /projects`, `POST /projects` | projects; create from a folder |
| `GET /projects/:id` | one project with its bots and threads |
| `GET /projects/:id/threads/:thread` | the transcript, the session, the cost, the asks |
| `POST /projects/:id/threads/:thread/messages` | one turn; answers when it settles |
| `GET /projects/:id/asks` | open asks first, then the recent settled ones |
| `POST /projects/:id/asks/:ask/answer` | `{"answer": "..."}`, or `{"decline": true}` |
| `GET /projects/:id/live` | what is happening **now**, per thread and per bot |
| `GET /projects/:id/threads/:thread/tools/:call_id` | one tool call's whole output while the turn is live; 410 with the transcript row after it settles |
| `GET /projects/:id/issues`, `POST …`, `POST …/status` | issues |
| `GET /projects/:id/plans`, `POST …`, `…/versions`, `…/approve`, `…/annotations` | plans |
| `GET /projects/:id/routines`, `POST …` | routines |
| `GET /home` | one read: the root bot's line, what needs you, what changed, threads |
| `GET /bots`, `POST /bots`, `GET /bots/:id` | bots, their rules and their threads |
| `POST /dispatches`, `GET /dispatches`, `GET /dispatches/:id` | background work: file one, list them, read one in full |
| `POST /dispatches/:id/steer`, `POST /dispatches/:id/cancel` | hand a running agent new words; stop it |

The live route is an ephemeral projection of engine state, not a record: a poll
every ~100 ms is fine. When a turn settles its entry is dropped and the store is
the only truth again, so a thread with nothing running reads as settled and
empty rather than missing.

```json
{
  "project": "01m9jp43f1000",
  "captains": [{ "id": "01m9jp43f1001", "status": "working", "open_asks": 0 }],
  "threads": [{
    "id": "01m9jp43f1002",
    "captain": "01m9jp43f1001",
    "status": "working",
    "open_asks": 0,
    "live": {
      "message_id": "msg-4-0p1x2k3q",
      "streaming": true,
      "settled": false,
      "has_pending_async_work": false,
      "context_percent": 8.1,
      "queued": 0,
      "text": "the answer as it streams",
      "tools": [{
        "call": "toolu_1",
        "call_id": "toolu_1",
        "name": "bash",
        "summary": "seq 1 40",
        "tail": "21\n22\n…\n40",
        "lines": 40,
        "done": false,
        "at": "2026-12-14T10:00:00.000Z"
      }],
      "started_at": "2026-12-14T09:59:59.500Z"
    }
  }]
}
```

`status` is `waiting` while the bot is blocked on an ask, `working` while a turn is
in flight, and `idle` otherwise; a bot's status is the worst of its threads'.
`captains` and `captain` are the names the window in flight still reads — the values
are bots, and a thread carries `bot` beside them. `text` is the message being
streamed — a finished message is cleared, because by then it is in the transcript.

`message_id` is the id the streaming message will be stored under: the block the
window is drawing and the entry that replaces it are one row, by key, so a turn
settles without a redraw. It is derived from the engine's own `messageId` and the
turn's start, because omp counts message ids per session and two wakes of one
thread would otherwise name the same entry twice.

`tools[]` is every call the turn has made, finished ones included, each with its
output cut to a tail — the last 20 lines, at most 4 KiB, whole lines, never half
a character — and `lines`, the count of the whole output. `tail` is what a poll may
draw; the whole thing is one fetch away:

```text
GET /projects/:id/threads/:thread/tools/:call_id   ->  200 text/plain, every line
```

Once the turn settles that fetch answers `410` with `{ "settled": true, "entry":
"<row>", "transcript": "/projects/:id/threads/:thread" }`: the store is the truth,
and the row it names carries the call as a `tool` part (`call`, `name`, `command`,
`output[]`, `done`). An unknown call is `404` either way.

## Dispatches

A dispatch is background work one bot hands to another: one omp `task` item, run
headless in a worktree of the project folder, with a typed result. It is not a
thread — there is no conversation to steer into and no transcript in the window —
and **it can never ask the person anything**: a headless subagent runs `yolo`, so
the only place its question can go is its result.

```sh
# file one: the project bot takes the work, and the conversation that handed it
# over is named so the record says where it came from
./target/debug/monkeyd dispatch new --bot <bot> --project <project> \
    --thread <thread> "list the crates and their public modules"

./target/debug/monkeyd dispatch list
./target/debug/monkeyd dispatch show <id>
./target/debug/monkeyd dispatch steer <id> "keep it under a page"
./target/debug/monkeyd dispatch cancel <id> "the person stopped it"
```

A dispatch moves `queued → running → settled | failed | cancelled` and never
moves again; a cancellation is a terminal state, not a missing row. A cancel
writes the record before it stops the engine, and the driver's own writes go
through a compare-and-set, so the aborted result the stop causes can never turn
a cancel into a failure. A daemon that stops mid-dispatch fails what it was
running, with that reason, at its next boot.

The root bot can also call the host tool `monkey.dispatch` with `bot`, `project`,
and `instruction` strings. The daemon binds the handing thread itself, checks
the target bot's project scope, and returns a queued dispatch ID without waiting
for the engine to start or finish. `GET /bots/:bot/threads/:thread` and its
`/live` route include a `dispatches` array for that handing thread; each record
contains the lifecycle state and, on settlement, the typed `result` below. This
does not change the executing bot's own dispatch list.

**The result is a record, not prose.** The engine is handed this schema and the
dispatch stores exactly what it yields:

```json
{
  "summary": "what it did and found",
  "changed": ["files it changed, relative to the project root"],
  "findings": ["what the person or the dispatching bot needs to know"],
  "questions": ["what only a person can decide; empty when there is none"],
  "report": "the path of a report it wrote in its worktree, if any"
}
```

`summary` is required; the rest may be empty. A result that does not fit the
schema fails the dispatch — nothing about a dispatch is inferred from text.
A settled dispatch also keeps the engine's own handles: its session, the
subagent id, the worktree branch (only when something changed), the engine's
artifact file for the agent's report, and the agent's per-spawn cost.
A failed or cancelled dispatch stores why, and no result.

**Where a dispatch's question goes.** `questions` is how a dispatch asks. When it
settles, each question becomes an `Ask` in the owning bot's own thread — the
thread in the project when it has one, else its first, else a new conversation —
so it appears under "what needs you" and is answered like any other ask. The
window never shows a dispatch's transcript: an ask is conversational, work is
not.

**What happens to its worktree branch.** A dispatch's changes are committed to
`omp/task/<dispatch id>` and left there: the dispatch overlay sets
`task.isolation.apply: false`, so nothing is written to the project folder and
no pull request is opened until the person chooses, per dispatch. The branch
stays either way.

`POST /dispatches/:id/apply` copies that branch's changes into the project
folder and records that it was applied. It refuses a dispatch that is not
settled, one already applied, and one whose paths already have uncommitted
changes, and it names those paths. `POST /dispatches/:id/pull` pushes the
branch with the machine's existing `gh` auth and opens a draft pull request.
The work is an issue: if the dispatch is not already tied to one, the pull
files it from the instruction and assigns it to the executing bot, then links
the draft to it. A retry returns the same draft and does not file a second
issue. Neither route marks a pull request ready or merges it. A failed or
cancelled dispatch cannot land.

## State

```text
<state>/
  config.toml              the endpoint and the model id, never the key
  model.key                the key, mode 0600
  monkey.sock              the daemon's socket
  bots/<id>/bot.toml       the record: id, name, kind, charter, engine tunables
  bots/<id>/rules.md       the bot's own rules, read fresh every turn
  bots/<id>/notes.md       the bot's notes, editable
  bots/<id>/catch-up.md    what changed since the person was last here
  bots/<id>/threads/<id>/transcript.jsonl, cost.toml, asks/<id>.toml
  bots/<id>/proposals/<id>.toml
  projects/<id>/project.toml   version 2: id, name, roots, created, the bots that may act here
  projects/<id>/crew.md        rules every thread in the project reads
  projects/<id>/threads/<id>/transcript.jsonl, cost.toml, asks/<id>.toml
  projects/<id>/routines/<name>.toml, plans/<id>/plan.toml, v1.md, ..., annotations.jsonl
  dispatches/<id>.toml     one dispatch: state, typed result, branch, artifact, agent, cost, reason
  engine/omp/              omp's agent dir: sessions/, agents/ (one file per bot), models.yml,
                           the law overlay and the dispatch overlay
```

`AGENTS.md` is never copied here. It stays in the project folder it belongs to and
is injected into every turn from there.

## Crates

- `monkey-domain`: `Bot` (with its kinds and charter), `Project`, `Thread`,
  `Routine`, `Plan`, `Annotation`, `Gate`, `Part`, `Dispatch`, and the invariants.
  No serde, no files, no clock, no HTTP.
- `monkey-app`: the use cases and the ports they need — `ProjectStore`, `Model`,
  `Engine`, `Dispatcher`, `Clock`. No filesystem, no HTTP client, no processes.
- `monkey-fs`: `ProjectStore` over a state root; the TOML and JSON shapes live here.
- `monkey-omp`: the engine adapter. Spawns and supervises `omp`, speaks its NDJSON
  RPC, projects its frames into `EngineEvent`, and runs one dispatch as one
  headless `task` item. It holds no product rule.
- `monkeyd`: the composition root. The socket, the chat-completions client, the
  scheduler, the supervisor, the wiring.
- `monkey`: the Rune window, a driving adapter.

## Licence

GPL-3.0-or-later, the same as Otter. Rune itself is MIT. `omp`, the engine this
repository drives, is MIT (© Stencil Labs; a fork of pi-mono © Mario Zechner): the
pin and the attribution are in [`NOTICES`](NOTICES), and no omp code is copied
here — the adapter speaks its wire protocol.

The brand — the mascot, the wordmark, the palette, the banners and the icons in
[`brand/`](brand) — is © 2026 Charlie Martin and is not covered by the GPL. The
provenance is recorded in [`NOTICES`](NOTICES); production draws a vector redrawn
from the approved reference, and [`brand/README.md`](brand/README.md) says which
files are reference and which are resampled.
