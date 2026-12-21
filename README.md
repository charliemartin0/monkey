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
in. No account, no billing, no cloud to rent. If the model endpoint is missing, that
is an error the window shows, not an upsell.

Monkey is a Rust daemon (`monkeyd`) and a Rune window (`monkey`). The daemon owns
every record, every engine session and every process; the window is a client of the
daemon over a unix socket and holds no product rule. The default agent engine is
[`omp`](https://github.com/can1357/oh-my-pi), pinned to **19.6.1** and driven as a
subprocess over its RPC. Other engines are planned behind the same engine port; see
[Direction](docs/direction.md).

## The shape of it

- **Bots.** One root bot, **Monkey**, is created with the state root, cannot be
  deleted, and owns the person's attention. Every project gets its own bot when it
  is created, and the person can add **specialist** bots beside them for a repeated
  process (CI/CD, a PR reviewer, and so on). The root bot can act in every project;
  every other bot acts only in projects whose bot list names it. The root bot
  proposes a new specialist when it sees the same process repeated, as an ask the
  person accepts or dismisses.
- **Projects and threads.** A project is one or more folders on this machine, not an
  owner. A **thread** belongs to exactly one bot and may name a project as its
  execution context; the root bot's own threads have none and work in the state
  root. A thread is bound to one engine session whose id is minted when the thread
  is created and never changes. The transcript in Monkey's store is the truth the
  window draws.
- **Issues.** An issue is the unit of work a bot files — not a ticket, not an
  external task tracker. It has a title, a description, a status
  (`todo`, `in_progress`, `in_review`, `done`, `canceled`), a filing bot, an
  optional assignee bot, bot comments, and an optional linked GitHub pull request.
  It is also the record that carries a piece of work's goal. Issues are worked by
  bots and shown in the window's right-hand Issues pane.
- **Dispatches.** A dispatch is background work one bot hands to another: one `task`
  item run headless in an isolated git worktree of the project folder, with a typed
  result. It is not a conversation thread and it can never ask anyone mid-work or
  wait for a reply. Any genuinely unresolved decision or question — for the parent
  bot or the person — goes in its typed result; the child continues independent
  work and yields without waiting. On settlement the parent bot answers first, and
  only a question the parent cannot answer escalates to the person as an ask. Its
  changes stay on a branch until the person chooses to apply them or open a draft
  pull request.
- **Asks.** An ask is a question with a resolution — open, answered, or declined —
  answered in the window or with `monkeyd ask answer`. Bots ask instead of deciding
  for the person. A bot proposal is also an ask. Tool-approval prompts are not asks
  and do not exist in Monkey: no tool call is gated on the person.
- **Routines.** A routine wakes a bot on an interval by appending a routine entry
  to a project thread; it makes no model call by itself. The bot answers on its next
  turn.
- **Plans.** The plan document, annotations and gate still exist as daemon records
  and API routes for compatibility, but Plans are retired as a user surface: the
  window renders no plan surface, no bot parks work on one, and an issue carries the
  goal instead. Do not restore plan UI.
- **Engines.** The agent behind a thread is an engine behind one port
  (`Engine` / `Dispatcher`). `omp` 19.6.1 is the default. Claude Code
  (`monkey-claude`), Codex CLI (`monkey-codex`) and Grok Build (`monkey-grok`) are
  built adapters driving those CLIs as subprocesses behind the same port, with their
  own sign-in, never reimplemented or forked.

## Deliberately out of scope

- **No account, no billing, no hosted cloud, no upsell.** The daemon runs on a
  laptop, another personal computer, or a VPS the person controls — the same daemon
  in all three. A missing model endpoint is an error the window shows, not a sales
  pitch.
- **No tool-approval prompts.** A tool call is never gated on the person. The
  engine adapter auto-approves a permission dialog with the engine's allow
  response rather than turning it into an ask. What still holds: a dispatch cannot
  ask mid-work, and nothing lands on the project tree or as a pull request until
  the person chooses it for that dispatch.
- **No fork of omp and no second agent runtime.** Monkey spawns the engine and
  speaks its protocol; it does not vendor a copy. Other vendor CLIs are wrapped, not
  reimplemented.
- **No webview, CSS stack or chart crate in the window.** The window is Rune at a
  pin recorded in [`rune-pin.toml`](rune-pin.toml). The Monkey mascot and logo mark
  come from [`brand/`](brand); the surface theme is the measured Capy dark token
  ladder (`project-monkey/design/capy-reference/web-capture/CATALOG.md`; Charlie's
  2026-12-18 call).

## Build and run

### Requirements

- Linux with Rust and Cargo. `Cargo.toml` states `rust-version = "1.85"`, but the
  pinned Rune revision builds with **Rust 1.99.1**, which is what the Actions
  workflow pins.
- For real agent turns: `omp` 19.6.1 on `PATH`, at `$MONKEY_OMP`, or at
  `~/.bun/bin/omp`, plus a model endpoint and its key. `omp` on this install is a
  Bun script, so Bun and the directory holding `omp` need to be usable by the
  daemon's children.
- Optional: `git` and a signed-in `gh` for dispatch landing and draft pull
  requests; `gh` authentication also lets the window clone a GitHub repository into
  a project.

### Install in one command

Linux or macOS with `git` and a shell — [scripts/install.sh](scripts/install.sh)
does the whole thing:

```sh
git clone https://github.com/charliemartin0/monkey
monkey/scripts/install.sh
```

It finds Cargo (offering to install Rust through `rustup` with your consent),
uses the checkout it just cloned or one that is already there, builds `--release`
inside that checkout, installs exactly `monkey` and `monkeyd` into `~/.local/bin`
(atomically, and never over a binary that is not one of ours), creates the
default state root with owner-only permissions, and prints the next steps. It
needs no sudo, collects nothing, and stops with its own explanation at the first
step that fails. `MONKEY_SRC`, `MONKEY_STATE` and `BIN_DIR` move where it works.

After it, see what your machine has and fix what it names:

```sh
monkeyd doctor
```

### Build and test

```sh
cargo build
cargo test --workspace
cargo clippy --all-targets --workspace
```

Tests need no network, no model endpoint and no `omp`: they use in-process fakes
and a mock OpenAI-compatible server on localhost. Live smoke scripts under
`scripts/` need the real engine and a credential and are not part of `cargo test`.
See [CONTRIBUTING.md](CONTRIBUTING.md).

### Start the daemon

```sh
./target/debug/monkeyd --state ~/.local/share/monkey serve
```

`--state DIR` selects the state root; when omitted, `$MONKEY_STATE` is used, then
`$XDG_DATA_HOME/monkey`, then `~/.local/share/monkey`. A server install uses
`/var/lib/otter/monkey`; nothing here needs root. The daemon creates the state root
if needed, makes the root bot, and listens on `<state>/monkey.sock`. A second
daemon on the same state root refuses to start.

The window's first-run onboarding configures the model endpoint, the optional image
endpoint (for bot avatars) and the first project. Everything can also be done on the
command line.

### Add a project

```sh
# from a folder on this machine, with its project bot
./target/debug/monkeyd project new ~/code/some-folder
```

The window can also add a project from a local folder or a GitHub repository
(`owner/name`, cloned with the machine's `gh` authentication into `~/Projects`).
Creating a project creates its resident project bot and that bot's first thread. A
project folder's own `AGENTS.md` stays in that folder and is read fresh on every
turn; the project's `crew.md` lives in the state root and is read fresh too.

### Configure a model endpoint

There are two endpoint shapes in `<state>/config.toml`:

- **`[engine]` — the engine path (default product path).** With a model pinned and
  `omp` 19.6.1, one `omp` child per awake thread answers, and dispatches run as
  `omp` `task` items.
- **`[model]` — the plain endpoint path.** Without `[engine]`, the daemon answers
  turns through one OpenAI-compatible `POST <base_url>/chat/completions` call behind
  the same engine port. This is the pre-engine path and still works; conversations
  do not get tools, dispatches or asks from it.

Command-line setup for the engine path:

```sh
# omp's agent dir lives inside monkey's state root; models.yml names the provider
mkdir -p ~/.local/share/monkey/engine/omp
cp scripts/omp-models.yml ~/.local/share/monkey/engine/omp/models.yml   # then edit it

./target/debug/monkeyd config engine set \
    --model synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017
./target/debug/monkeyd ask list
./target/debug/monkeyd ask answer <ask> Approve
```

`<state>/config.toml` grows:

```toml
[engine]
model = "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"
# overlay = "engine/extra.yml"   # optional extra omp overlay, relative
# key_file = "model.key"         # defaults to the model's key
# agent_dir = "engine/omp"       # defaults to inside the state root
```

The omp adapter refuses to start without the daemon's laws: the model is pinned,
`models.yml` names the provider and the environment variable for the key, the
credential is read from a 0600 file and exported under that name, `--no-extensions`
is set, telemetry and memory are off, and every built-in provider is disabled so a
stray environment key cannot move the session. The engine runs with approval mode
`yolo`: no tool-approval prompts; any permission dialog that still arrives is
auto-approved with the engine's allow response. The daemon writes
`engine/omp/monkey-law.yml` and `engine/omp/monkey-dispatch.yml` fresh; edit
`config.toml` or pass an overlay rather than editing those files.

The plain endpoint is configured with:

```sh
./target/debug/monkeyd config set --base-url http://127.0.0.1:8080/v1 --model some-model
./target/debug/monkeyd config key          # reads the key from stdin, mode 0600
```

`<state>/config.toml`:

```toml
[model]
base_url = "http://127.0.0.1:8080/v1"
model = "some-model"
# key_file = "model.key"   # relative to the state root
```

Keys live in 0600 files (`model.key`, and `image.key` for the optional image
endpoint). A key file other users can read is refused rather than used. The key is
never in argv, never in a log, never in the window and never in a request body: it
travels as `Authorization: Bearer` or in the engine child's environment. The image
endpoint is optional and additive; absent, bots simply have no generated avatar.

### Start the window

```sh
./target/debug/monkey
```

`monkey` takes the same `--state`, plus `--project ID` when more than one project
exists. Start `monkeyd` first: the window is a client and says so when the daemon is
not there. The window opens Home, the root bot's mission-control dashboard, with a
rail of bots, a centred conversation column, conversation tabs, and a right-hand
Issues pane. Onboarding opens when the endpoint is not configured.

You can also render a named window scene without a daemon or a model:

```sh
./target/debug/monkey --scene home --snap /tmp/monkey-home.png
./target/debug/monkey --scene issue --snap /tmp/monkey-issue.png
```

### Run without a model endpoint

- `cargo test --workspace` works with no endpoint, no key and no `omp`.
- `monkey --scene NAME --snap OUT.png` renders the window from fixtures with no
  daemon and no model. `monkey --scene NAME --script CASE.json --at 3.5 --snap OUT.png`
  drives a scripted scene on the clock. `--tree` prints the element tree.
- `monkeyd --state /tmp/monkey-dev serve` starts without `config.toml`; `/health`
  answers, `/bootstrap` reports `{"state":"unconfigured","step":"engine"}`, projects
  can be created, and the window opens onboarding. Anything that needs a model turn
  fails with an `Unconfigured` error rather than crashing or inventing an answer.

## Where things live

In the repository:

```text
crates/monkey-domain   domain model and invariants (no serde, files, clock, HTTP or processes)
crates/monkey-app      use cases and ports (store, model, engine, dispatcher, landing, clock)
crates/monkey-fs       the store over a state root and the on-disk TOML/JSONL shapes
crates/monkey-omp      the engine adapter for omp over its NDJSON RPC
crates/monkey-claude   the Claude Code engine adapter over stream-json
crates/monkey-codex    the Codex CLI engine adapter over exec --json
crates/monkey-grok     the Grok Build engine adapter over streaming-json
crates/monkeyd         the daemon: socket, MCP stdio server, wiring, config, scheduler, git/gh landing
crates/monkey          the Rune window (client, state, view, scenes, onboarding, theme)
docs/                  architecture, direction decisions, contributor rules, MCP server
scripts/               engine model sample and live smoke scripts
brand/                 approved brand assets, palette tokens and provenance
packaging/             Linux desktop entry and icons (no Otter package yet)
.github/workflows/     pull-request test job and GitHub release workflow
rune-pin.toml          the single Rune revision pin
NOTICES                third-party and brand attribution
```

State lives under `<state>/`:

```text
<state>/
  config.toml              endpoint/model configuration, never the key
  model.key                the model key, mode 0600
  image.key                the optional image endpoint's key, mode 0600
  monkey.sock              the daemon's unix socket, mode 0600
  bots/<id>/
    bot.toml               record: id, name, kind, charter, engine tunables
    avatar.toml, avatar.png  optional generated or custom avatar
    rules.md               the bot's own rules, read fresh every turn
    notes.md               the bot's notes, editable
    AGENTS.md              the person's rules for this bot, read fresh every turn
    catch-up.md            what changed, rewritten by the daemon from facts
    threads/<id>/thread.toml, transcript.jsonl, cost.toml
    asks/<id>.toml         asks of threads that belong to this bot
    proposals/<id>.toml    the root bot's suggested specialists
  projects/<id>/
    project.toml           version 2: id, name, roots, created, bots allowed
    project.toml.v1        the old file, kept by the in-place upgrade
    crew.md                rules every thread in the project reads
    threads/<id>/thread.toml, transcript.jsonl, cost.toml
    asks/<id>.toml         asks for project threads
    issues/<id>.toml
    routines/<name>.toml
    plans/<id>/plan.toml, v1.md, ..., annotations.jsonl   # legacy record
  dispatches/<id>.toml     state, typed result, branch, handles, artifact, cost
  engine/omp/              omp's agent dir: sessions/, agents/<bot-id>.md (projected
                           from bot records), models.yml, monkey-law.yml,
                           monkey-dispatch.yml
  engine/managed/          provider projections written by window onboarding
```

A project's `AGENTS.md` is never copied into the state root: it stays in the project
folder and is injected into every turn from there. A bot's own `AGENTS.md` lives in
the bot's folder and is created empty; an existing file is never overwritten. See
[Architecture](docs/architecture.md) for the full layout and the wire.

## The window

The window is a Rune application, pinned by [`rune-pin.toml`](rune-pin.toml) to one
revision; every Rune crate and patch in `Cargo.toml` uses that revision. It is a
driving adapter: it draws what `monkeyd` last said, sends what the person types and
decides nothing about the product.

- **Home** is the root bot's full-width mission control, not the previous messages:
  projects and their open issues, each with status, assignee and whether a dispatch
  is working it; sessions; and a control to open the root conversation. Suggestions
  for unworked issues or failing pull-request checks are asks, so the bot asks before
  acting.
- **The rail** lists the bots, root first, then project bots, then specialists, with
  a status glyph. The root conversation has a Home glyph at the top; other bots get
  stable monkey portraits (or a deliberate custom image).
- **Conversation** is one centred reading column at the theme measure. Entries are
  parts — text, table, graph, report, crew roster, dispatch journal — drawn in Rune.
  The timeline is virtualized: the conversation is flattened into keyed rows and only
  the viewport plus one viewport of overscan is built, with measured heights kept by
  row key, the bottom pinned while turns stream, each tab's scroll position remembered
  and off-screen rows reachable by focus and scroll-into-view. Bot reply text streams a
  character at a time at a reader's pace with Rune's word fade — no snap-in chunks, no
  reflow of lines already read — and the stored entry keeps the same key and words at
  settle. Thinking starts collapsed to a muted hint with its word count and folds open
  smoothly; streamed thought words fade in as they arrive. Tool calls do not take a
  row each: one compact activity summary counts the real tool names that arrive
  (`bash × 7 · read × 5`), freezing at settle, with every call's name, summary and
  output one expansion away. Several conversations can be open as tabs; each tab
  keeps its draft.
- **Issues pane** is a right-hand sidebar (wider than the bot rail) with the issue
  list and an issue detail tab: title, status control, filing bot, description, and
  comments. It stays alongside the conversation.
- **Lists.** Plans have no window surface and the palette does not offer one. The
  accent `#456af6` is used for the send control, an open item's mark, focus rings
  and primary actions, never body text. The surface theme is the measured Capy dark
  token ladder (bg `#09090a`, panel `#121213`, raised `#1a1a1b`, text `#ebebec`,
  muted `#a3a3a6`/`#8e8e93`/`#5d5d60`, accent `#456af6`); the Monkey mascot and
  wordmark remain from [`brand/README.md`](brand/README.md).
- **Onboarding and settings.** First run asks for the model endpoint, model id,
  context and output limits, key file, optional image endpoint, and first project.
  Settings can rerun the same flow. A newer public GitHub release becomes an ask;
  accepting downloads the assets to a temp directory, checks `SHA256SUMS`, and stops
  with the path without replacing a running binary.

## The engine

[`omp`](https://github.com/can1357/oh-my-pi) is pinned to **19.6.1** and driven over
its RPC (`omp --mode rpc`, newline-delimited JSON on stdio). `monkeyd` owns every
child: one per awake thread, parked when quiet, resumed with `--resume <session-id>`
when the person comes back. The window never talks to `omp` itself.

A thread is bound to one engine session: the uuid is minted when the thread is
created and never changes, and the transcript in our store is the one the window
draws. The engine keeps its own history alongside it. Each bot is projected into an
omp agent definition at `engine/omp/agents/<bot-id>.md` from its record, charter,
rules and `AGENTS.md`, so a dispatch can name the bot as a `task` agent.

`scripts/omp-models.yml` is a sample provider entry for `models.yml`. The daemon
checks `omp --version` and treats anything other than `omp/19.6.1` as incompatible.
`scripts/smoke-engine.sh`, `smoke-home.sh`, `smoke-live.sh`, `smoke-live-ids.sh` and
`smoke-dispatch.sh` exercise the real daemon and engine, print what they proved, and
are not part of `cargo test`; they need `omp` 19.6.1, a credential and a model.

## Two binaries

- `monkeyd` is the daemon: bots, projects, threads, issues, dispatches, routines,
  asks, the store, the engine supervisor, the model client and the landing actions.
  It has no window. It speaks HTTP JSON over `<state>/monkey.sock`, and the same
  binary runs the `monkeyd mcp` stdio server for external agents.
- `monkey` is the Rune window. It stores nothing that would be a second source of
  truth; everything it shows comes from a local `monkeyd`.

## Drive Monkey from an MCP client (`monkeyd mcp`)

`monkeyd --state DIR mcp` is a Model Context Protocol server on stdio:
newline-delimited JSON-RPC 2.0 in and out. It is a thin typed adapter over the same
daemon socket the CLI talks to: every tool sends one request to
`<state>/monkey.sock` for the state root it was started with and returns the
daemon's answer. It owns no state, reimplements no product rule, opens no port,
needs no account or token, and **never starts the daemon**. Start `monkeyd --state
DIR serve` first; if it is not running, every tool answers with a typed
`daemon_not_running` error naming the socket and the start command.

Register it with any MCP client that spawns stdio servers:

```json
{
  "mcpServers": {
    "monkey": {
      "command": "monkeyd",
      "args": ["--state", "/home/you/.local/share/monkey", "mcp"]
    }
  }
}
```

There are 45 tools grouped by noun: projects, issues (file, update, list, get,
status, assign, link a pull, comment), bots (threads, rules, live,
say with attachments and reply_to), dispatches (file, get, list, steer, cancel,
land, files, diff), pull
requests (list, get, checks, comments, create a draft, comment, edit), asks, routines,
read-only plans, `home_get`, and `activity_get` (the read-only snapshot behind
`GET /activity`, contract in [docs/activity.md](docs/activity.md)). External agents use them to exercise
real workflows end to end — file an issue, dispatch it, read progress, the typed
result and the journal in the bot's thread — and review what changed before
anything lands. Configuration and credentials, daemon lifecycle, bot creation,
`AGENTS.md` writes and plan writes are deliberately withheld. Landing on the
project tree or opening a draft pull request is a separate explicit
`dispatches_land` call for a settled dispatch — never a side effect of another
tool, and it never merges or marks a pull request ready. See
[docs/mcp.md](docs/mcp.md) for the full tool list, protocol details and a worked
workflow.

## The socket

`monkeyd` answers HTTP/1.1 on `<state>/monkey.sock`: one request per connection,
JSON in and JSON out, `Connection: close`. A turn runs on its own connection's
thread, so every other route keeps answering while the bot works. Errors are
`{"error": "..."}` with an HTTP status. The socket is mode 0600 under a state root
the daemon creates 0700; there is no network listener and no authentication
layer on it — reaching the state root is being the machine.

| Route | What it answers |
| --- | --- |
| `GET /health` | the daemon is up |
| `GET /bootstrap`; `POST /bootstrap/restart`, `/bootstrap/engine`, `/bootstrap/engine/kind`, `/bootstrap/engine/settings`, `/bootstrap/image`, `/bootstrap/engine/probe`, `/bootstrap/image/probe`, `/bootstrap/image/skip`, `/bootstrap/project` | first-run setup and settings rerun |
| `GET /config`, `POST /config/engine`, `POST /config/engine/kind`, `POST /config/engine/settings`, `POST /config/image` | the current configuration, with keys reported as a status, never a value; the per-engine settings route saves the model, overlay and agent directory one engine kind supports |
| `GET /home` | one read: the root bot's catch-up, what needs the person, what changed, projects with open issues, threads |
| `GET /briefing` | grounded root briefing: person asks and child-routing count, bot/issue status, active dispatches, settled results with evidence and recorded draft links, recorded linked PR references with unknown status (current PR reads stay on `/pulls`), and explicit coverage ([docs/briefing.md](docs/briefing.md)) |
| `GET /bots`, `POST /bots`, `GET /bots/:id` | bots, their rules and their threads |
| `POST /bots/:id/rules`, `POST /bots/:id/agents` | the rules a turn is built from; explicit set of a bot's `AGENTS.md` |
| `GET /bots/:id/avatar`, `POST /bots/:id/avatar`, `DELETE /bots/:id/avatar` | a bot's avatar bytes, generate one, clear it |
| `GET /bots/:id/inbox` | open asks on the bot's own threads across projects, with ownership, linked proposal metadata, `audience` and `actionable`; also unacknowledged settled completions ([docs/inbox.md](docs/inbox.md)) |
| `GET /bots/:id/inbox/wait` | bounded change hint for re-reading that inbox: handshake/changed/timeout/reset cursor only, never rows ([docs/inbox.md](docs/inbox.md)) |
| `POST /bots/:id/inbox/completions/:dispatch/ack` | acknowledge one exact observed completion revision ([docs/inbox.md](docs/inbox.md)) |
| `GET /bots/:id/threads`, `POST /bots/:id/threads` | a bot's threads; start one |
| `GET /bots/:id/threads/:thread`, `GET …/live`, `POST …/messages` | the transcript; what is happening now; one turn (answers when it settles). A message body takes optional `attachments` (`[{ "path", "name"? }]`, copied into thread storage, 10 MiB per file and 50 MiB per message) and `reply_to` (an entry id in the same thread) |
| `GET /bots/:id/threads/:thread/tools/:call_id` | one tool call's whole output while live; 410 with the stored row after it settles |
| `GET /projects`, `POST /projects` | projects; create from an absolute folder or a GitHub `repo` |
| `GET /projects/:id`, `GET /projects/:id/threads/:thread`, `POST …/messages` | one project; a thread's transcript; a turn (legacy aliases over bots) |
| `GET /projects/:id/live` | what is happening **now**, per thread and per bot |
| `GET /asks`, `POST /asks/:ask/answer` | open asks, answer or decline in place |
| `GET /projects/:id/asks`, `POST /projects/:id/asks/:ask/answer`, `GET /projects/:id/threads/:thread/asks`, `POST /projects/:id/threads/:thread/asks/:ask` | asks by project or thread, answered or declined |
| `GET /issues`, `GET /issues/:project/:issue` | every issue across projects (each with `project` and `qualified_id`); one issue with explicit project resolution |
| `POST /issues/:project/:issue/status`, `…/edit`, `…/comments`, `…/pull`, `…/assign` | the cross-project issue actions: edit fields/links, move status, comment, link a PR, assign |
| `GET /projects/:id/issues`, `POST /projects/:id/issues`, `GET /projects/:id/issues/:issue` | a project's issues (create accepts priority, labels, assignee and PR/dispatch/thread links) |
| `POST /projects/:id/issues/:issue/status`, `…/edit`, `…/comments`, `…/pull`, `…/assign` | project aliases of the issue actions |
| `GET /projects/:id/captains/:bot/issues`, `GET /bots/:bot/issues` | issues filed by one bot, in a project or across projects (legacy `captains` name) |
| `GET /projects/:id/routines`, `POST /projects/:id/routines` | routines |
| `GET /projects/:id/plans`, `POST …`; `GET …/:plan`; `POST …/:plan/versions`, `…/approve`, `…/annotations`; `GET …/:plan/annotations` | legacy plan record; the window renders no plan surface |
| `POST /dispatches`, `GET /dispatches`, `GET /dispatches/:id` | background work: file one, list them, read one in full |
| `POST /dispatches/:id/steer`, `…/cancel` | hand a running agent new words; stop it |
| `POST /dispatches/:id/apply`, `…/pull` | copy a settled branch into the project folder; push it and open a draft PR |
| `GET /dispatches/:id/files`, `…/diff` | what a settled branch changed, and its diff (read-only, capped at 512 KiB) |

The live route is an ephemeral projection of engine state, not a record: a poll
every ~100 ms is fine. When a turn settles its entry is dropped and the store is
the only truth again, so a thread with nothing running reads as settled and empty
rather than missing.

```json
{
  "project": "01m9jp43f1000",
  "captains": [{ "id": "01m9jp43f1001", "status": "working", "open_asks": 0 }],
  "threads": [{
    "id": "01m9jp43f1002",
    "captain": "01m9jp43f1001",
    "bot": "01m9jp43f1001",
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
      "thinking": "the thought as it streams",
      "thinking_blocks": [{
        "id": "msg-3",
        "text": "the thought as it streams",
        "started_at": "2026-12-14T09:59:59.600Z",
        "duration_ms": 860
      }],
      "tools": [{
        "call": "toolu_1",
        "call_id": "toolu_1",
        "name": "bash",
        "summary": "seq 1 40",
        "tail": "21\n22\n…\n40",
        "lines": 40,
        "done": false,
        "at": "2026-12-14T10:00:00.000Z",
        "duration_ms": null,
        "exit_code": null,
        "status": null
      }],
      "started_at": "2026-12-14T09:59:59.500Z"
    }
  }]
}
```

`status` is `waiting` while the bot is blocked on an ask, `working` while a turn is
in flight, and `idle` otherwise; a bot's status is the worst of its threads'.
`captains` and `captain` are compatibility names the wire still carries; the values
are bots, and a thread carries `bot` beside them. `text` is the message being
streamed — a finished message is cleared, because by then it is in the transcript.

`message_id` is the id the streaming message will be stored under: the block the
window is drawing and the entry that replaces it are one row, by key, so a turn
settles without a redraw. It is derived from the engine's own `messageId` and the
turn's start, because omp counts message ids per session and two wakes of one
thread would otherwise name the same entry twice.

`tools[]` is every call the turn has made, finished ones included, each with its
output cut to a tail — the last 20 lines, at most 4 KiB, whole lines, never half
a character — and `lines`, the count of the whole output. A finished call also
carries `duration_ms`, `exit_code` and `status` (`"ok"`/`"failed"`) when the
engine reported them; all three are `null` while running or when the engine
reported none. Each work in flight (and the top-level live view) carries
`thinking_blocks[]` with one `{ "id", "text", "started_at", "duration_ms" }` per
thought block; `duration_ms` is the engine's own figure when it reported one
(omp does; the vendor adapters leave it `null`). A stored transcript entry
carries `duration_ms` when it completes a turn or terminal dispatch work, a
stored tool part carries the same optional `duration_ms`, `exit_code` and
`status`, and a terminal dispatch carries `duration_ms` from `at` to its
terminal state. `tail` is what a poll may
draw; the whole thing is one fetch away:

```text
GET /projects/:id/threads/:thread/tools/:call_id   ->  200 text/plain, every line
```

Once the turn settles that fetch answers `410` with `{ "settled": true, "entry":
"<row>", "transcript": "/projects/:id/threads/:thread" }`: the store is the truth,
and the row it names carries the call as a `tool` part. An unknown call is `404`
either way. The `/bots/:bot/threads/:thread/...` routes have the same shapes.

### The remote listener (opt-in)

The same table — the same routes, JSON bodies and statuses — can be served over
TCP for a window driving this daemon from another machine (everything runs
server; the client is just the driving surface). Off unless `config.toml` opts
in:

```toml
[server]
enabled = true
bind = "100.72.14.9"   # this machine's tailnet address; required when enabled
port = 7636            # the default
# token_file = "server.token"   # relative to the state root; the default
```

Every TCP request must carry `Authorization: Bearer <token>`; anything else is a
bare `401` before any route runs. The token lives in a 0600 file — generated at
first enable, never printed; copy it to the client machine for the window's
connect flow. A wildcard bind is refused, and the listener never starts when the
token cannot be enforced. `monkeyd doctor` (and `GET /doctor`) reports the
listener: disabled, listening on `<addr>`, or failed — never the token.

The wire is plain HTTP with a token, so it is safe **only on a private network**
— the tailnet or a LAN; on an Otter server the tailnet ACL, the token and the
named bind are three independent gates, and TLS is deliberately future work.
The no-code stopgap for driving a server daemon from another machine today is
an SSH socket forward:

```sh
ssh -L /tmp/monkey-remote/monkey.sock:<state>/monkey.sock otter-server
monkeyd --state /tmp/monkey-remote home
```

The full contract — config fields, token lifecycle, the security boundary and
the doctor checks — is in
[docs/architecture.md](docs/architecture.md#the-remote-listener).

The full architecture — crates, wire, engine port, state layout, dispatch worktree
lifecycle — is in [docs/architecture.md](docs/architecture.md).

## Dispatches

A dispatch is background work one bot hands to another: one omp `task` item, run
headless in an isolated git worktree of the project folder, with a typed result. It
is not a conversation thread — the person does not write into it — and it can be
steered or cancelled while running. The window shows its progress and typed result
as a dispatch block in the handing thread's conversation, and the executing bot's
own thread receives the work journal entries.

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

A dispatch moves `queued → running → settled | failed | cancelled` and never moves
again; a cancellation is a terminal state, not a missing row. A cancel writes the
record before it stops the engine, and the driver's own writes go through a
compare-and-set, so the aborted result the stop causes can never turn a cancel into
a failure. A daemon that stops mid-dispatch fails what it was running, with that
reason, at its next boot.

The dispatch time budget defaults to 30 minutes. To change it, set
`[dispatch] timeout_ms` in the daemon's `config.toml` to an integer from 1000
through 86400000 and restart the daemon. For omp this is the task's runtime
limit; a daemon deadline 30 seconds later is the fallback for a silent engine.
Timeout cleanup may take a few more seconds. A timed-out dispatch is failed,
not settled. If omp leaves a branch with changes, Monkey verifies the branch
against the dispatch's starting commit and records it for read-only inspection;
verification currently requires the retained commit's first parent to be that
starting commit, so some multi-commit work may not be exposed. Otherwise the
branch is absent. A failed dispatch cannot be applied or opened
as a pull request. The window offers a read-only changes view when a branch
exists, and a **Retry fresh** action that starts a new dispatch without those
partial changes. A repeat of the same issue, or the same unlinked assignment
in the same bot/project/conversation, is refused after a timeout unless the
caller explicitly selects a fresh retry. On `POST /dispatches` and MCP
`dispatches_file` pass `"retry": "fresh"`; the CLI uses `--retry-fresh`
(and `--issue <id>` for an issue). This does not resume the old run.

The root bot can also call the host tool `monkey.dispatch` with `bot`, `project`,
`instruction` and an optional `issue` id. The daemon binds the handing thread
itself, checks the target bot's project scope, assigns the issue to the executing
bot and moves it to `in_progress` when an issue is given, and returns a queued
dispatch ID without waiting for the engine to start or finish. `GET
/bots/:bot/threads/:thread` and its `/live` route include a `dispatches` array for
that handing thread; each record contains the lifecycle state and, on settlement,
the typed `result` below. This does not change the executing bot's own dispatch
list.

The root bot's host tools also include `monkey.status_snapshot` (a bounded,
read-only snapshot of recorded projects, issues, dispatch results/evidence,
comments and recorded PR references, scoped to a project or an explicit issue;
remaining work is explicitly unknown unless cited evidence supports it) and
`monkey.pr_list` (the existing cached `GET /pulls` listing service, root-only,
returning repo errors, counts, bounds, `cached` and `fetched_at`). Both are
recorded/service reads, not live bot outreach; neither adds a new HTTP/MCP
route or a PR write. The root prompt in
`crates/monkey-app/prompts/root.md` names the registered tools, separates
snapshots from outreach, and directs `monkey.file_issue` to check the scoped
existing issue list before filing and report an issue raised only after the
tool returns successfully.

**The result is a record, not prose.** The engine is handed this schema and the
dispatch stores exactly what it yields:

```json
{
  "summary": "what it did and found",
  "changed": ["files it changed, relative to the project root"],
  "findings": ["what the person or the dispatching bot needs to know"],
  "questions": ["any genuinely unresolved decision or question for the parent bot or the person; empty when there is none"],
  "report": "the path of a report it wrote in its worktree, if any"
}
```

`summary` is required; the rest may be empty. A result that does not fit the schema
fails the dispatch — nothing about a dispatch is inferred from text. A settled
dispatch also keeps the engine's own handles: its session, the subagent id, the
worktree branch (only when something changed), the engine's artifact file for the
agent's report, and the agent's per-spawn cost in dollars. A failed or cancelled
dispatch stores why, and no result.

**Where a dispatch's question goes.** `questions` is how a dispatch reports a
genuinely unresolved decision or question — for its parent bot or the person —
without stopping its work. It is a typed result field, not live Q&A: the child
continues independent work and yields its normal result without waiting. When it
settles, the question reaches the parent bot through the durable terminal report
(the handing thread when one is given, else mirrored by the daemon into the
parent's thread). The parent gets one automatic attempt to answer from its own
context; only a question the parent cannot answer escalates to the person as an
ask in the root conversation. The settled dispatch does not resume after the
answer — follow-up work takes a new dispatch. The window shows the bot's journal,
progress and typed result, not the child's whole session; an ask is conversational,
work is not.

**What happens to its worktree branch.** A dispatch's changes are committed to
`omp/task/<dispatch id>` and left there: the dispatch overlay sets
`task.isolation.apply: false`, so nothing is written to the project folder and no
pull request is opened until the person chooses, per dispatch. The branch stays
either way. At least one project root must be a git repository; a dispatch refuses
to start without one.

`POST /dispatches/:id/apply` copies that branch's changes into the project folder
and records that it was applied. It refuses a dispatch that is not settled, one
already applied, and one whose paths already have uncommitted changes, and it names
those paths. `POST /dispatches/:id/pull` pushes the branch with the machine's
existing `gh` auth and opens a draft pull request. The work is an issue: if the
dispatch is not already tied to one, the pull files it from the instruction and
assigns it to the executing bot, then links the draft to it. A retry returns the
same draft and does not file a second issue. Neither route marks a pull request
ready or merges it. A failed or cancelled dispatch cannot land. `GET
/dispatches/:id/files` and `/diff` show what the branch changed without landing it.

## Releases

A tag `vMAJOR.MINOR.PATCH` — the same number as `workspace.package.version` in
`Cargo.toml`, for example `v0.1.0` — builds the Linux binaries and attaches
`monkey`, `monkeyd` and `SHA256SUMS` to a GitHub release. The workflow also runs on
`workflow_dispatch` when that tag is given. Pull requests run the `test` job
(`cargo test --workspace` on Ubuntu with Rust 1.99.1). Nothing is published to a
package registry, and there is no Otter package.

The window reads the latest public release once. A newer tag becomes an ask.
Accepting downloads the assets to a temp directory, checks the checksum, and stops
with that path. It does not replace a running binary. Declining installs nothing.
If the network is down, the window says so once and keeps working.

## Documentation

- [docs/architecture.md](docs/architecture.md) — crates, daemon/window wire, engine
  port, state layout and dispatch execution.
- [docs/direction.md](docs/direction.md) — dated product and architecture decisions
  a contributor has to respect, and what is planned rather than built.
- [docs/mcp.md](docs/mcp.md) — `monkeyd mcp` registration, protocol, full tool
  table and a worked external-agent workflow.
- [CONTRIBUTING.md](CONTRIBUTING.md) — build, test, CI, branches, draft PRs, the
  engine pin and running without an endpoint.
- [AGENTS.md](AGENTS.md) — the same direction as short rules for coding agents.

## Crates

- `monkey-domain`: the pure model and invariants — `Bot` (with kinds and charter),
  `Project`, `Thread` with its parts, `Issue`, `Ask`, `Plan`/`Annotation`/`Gate`,
  `Routine`, `Dispatch` with its states and typed result, `Proposal`, avatar and
  release records. No serde, no files, no clock, no HTTP, no processes.
- `monkey-app`: the use cases and the ports they need — `ProjectStore`, `Model`,
  `Image`, `Engine`/`Session`, `Dispatcher`/`DispatchRun`, `Clock`, `PullReader`,
  `Landing`. No filesystem, no HTTP client, no processes.
- `monkey-fs`: `ProjectStore` over a state root; the TOML and JSONL shapes live here.
- `monkey-omp`: the default engine adapter. Spawns and supervises `omp`, speaks its
  NDJSON RPC, projects its frames into `EngineEvent`, projects bots into agent
  definitions, and runs one dispatch as one headless `task` item in an isolated
  worktree. It holds no product rule.
- `monkey-claude` / `monkey-codex` / `monkey-grok`: the vendor-CLI engine adapters.
  Each spawns its CLI in its headless JSON mode with a curated environment (the CLI's
  own sign-in), maps the stream to `EngineEvent`, probes version (and the CLI's own
  sign-in check where it documents one), and runs a dispatch in its own worktree with
  Monkey's terminal contract. They hold no product rule.
- `monkeyd`: the composition root. The socket, the MCP stdio server, the
  chat-completions and image clients, the scheduler, the supervisor, the git/gh
  landing, the wiring.
- `monkey`: the Rune window, a driving adapter that holds no rule.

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
