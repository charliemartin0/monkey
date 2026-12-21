# Direction

This is the product and architecture direction a contributor has to respect to
avoid building the wrong thing. Each section records a decision with the date it
was set (or recorded with the base decision), followed by what it means for the
code. The state of the code was checked against `main` on 2026-12-17. Where a
decision is planned rather than built, this document says so plainly.

## 2026-12-14 — Our own app, an engine behind a port

**Decision.** Monkey is our own application — Rune window, Rust daemon, our
domain and store — and `omp` (`can1357/oh-my-pi`) is the **default agent engine
behind it**. omp is spawned and supervised as a subprocess and driven over its own
RPC (`omp --mode rpc`, newline-delimited JSON over stdio). We pin the version we
use (19.6.1 today), never fork omp, and never add a second agent runtime beside it.
The window never talks to omp itself: the daemon owns every session.

**What this means for contributors.**

- The engine is a port in `monkey-app` (`Engine`/`Session` and
  `Dispatcher`/`DispatchRun`), not a dependency spread through the app.
- An engine adapter translates protocol frames and spawns processes; it holds no
  product rule. Product rules live in `monkey-domain` and `monkey-app`.
- `monkey-omp` is the default engine adapter; `monkey-claude`, `monkey-codex` and
  `monkey-grok` are also built behind the same port.

**Standing companion rules (2026-12-14 base).**

- **No account, no billing, no hosted cloud, no upsell.** Monkey is local
  software. The daemon can run on a laptop, a personal computer or a VPS someone
  controls — that is a placement, never a product. A missing model endpoint is an
  error the window shows, not a sales pitch. There is no telemetry or memory
  storage in the engine by default.
- **No tool-approval prompts.** A tool call is never gated on the person. The
  adapter auto-approves an engine permission dialog with the engine's allow
  response instead of turning it into an ask.
  Safety comes from the worktree/landing boundary, not from interrupting the
  person: a dispatch cannot ask mid-work, and nothing lands on the project tree
  or as a pull request until the person chooses it for that dispatch.
- **opencode is a donor, never the shell.** Standalone MIT component crates from
  opencode's tree may be borrowed with attribution and a pin; do not adopt its app
  shell, and do not build an "omp behind an opencode-protocol server" seam. We are
  building our own app.
- **No webview, CSS stack or chart crate in the window.** The window is Rune,
  pinned to one revision in `rune-pin.toml`; the Monkey mascot and logo mark come
  from `brand/`. The approved look is direction A: no header, one centred reading
  column at the theme measure, a quiet rail of bots, no fill behind the person's
  message, a status glyph per rail row. The surface theme is the measured Capy
  dark token ladder (`project-monkey/design/capy-reference/web-capture/CATALOG.md`;
  Charlie's 2026-12-18 call): bg `#09090a`, panel `#121213`, raised `#1a1a1b`,
  popover `#222223`, text `#ebebec`, muted `#a3a3a6`/`#8e8e93`/`#5d5d60`, borders
  white .09/.14/.20, accent `#456af6`, radii 4/6/10, motion 150/200ms
  `cubic-bezier(.23,1,.32,1)`. The mascot is the no-hat monkey over a terminal
  with a `>_` prompt; lowercase `monkey` wordmark; tagline "Your project. Your
  captain. Your machine." The brand is © 2026 Charlie Martin and is not GPL; see
  `NOTICES` and `brand/README.md`.

## 2026-12-14 — Bots own threads

**Decision.** One root bot, **Monkey**, is created with the store, is never
deleted, and owns the person's attention. A **project gets its own bot** when the
project is created. Specialist bots sit beside them for repeated processes. A bot
owns every thread — no thread exists without one — and the optional project is the
thread's execution context, not its owner. The root bot acts everywhere; other bots
act only where the project's bot list allows them.

Monkey proposes a specialist when it sees the person repeat a process ("any process
a user does more than once should have its own bot"). A proposal is an ask with a
resolution and must cite at least two durable pieces of evidence from the root
thread; the person accepts (a specialist is created) or dismisses it (that pattern
is dismissed).

**What this means for contributors.**

- New product surfaces are bot-first: `/home`, `/bots/...`, bot-owned threads. The
  `/projects/...` routes stay for compatibility, populated from the same records.
- A project is folder context, not an owner. Thread records name their bot and
  optional project; the store locates them by where they live.
- The persisted vocabulary still has `captain` in compatibility places
  (`Role::Captain`, `captains`/`captain` payload keys, `Issue::captain()`, a legacy
  `/projects/:id/captains/:bot/issues` route). Those are old names for the same
  records. Use **bot** in new prose and code; do not build new surfaces around the
  old word and do not add a second owner concept.
- Specialist creation is a person decision through an ask; do not auto-create
  bots behind their back.

## 2026-12-14 — Dispatches are background work with a typed result

**Decision.** A **dispatch** is one engine `task` item a bot hands to another bot:
headless, isolated in a worktree of the project folder, ending in a typed result
record (`summary`, `changed`, `findings`, `questions`, `report`). It is not a
conversation thread: there is no transcript the person writes into, it cannot ask
anyone mid-work or wait for a reply, and when it settles it never comes back to
life. Any genuinely unresolved decision or question — for the parent bot or the
person — goes in `questions`; the child continues independent work and yields its
normal typed result without waiting. On settlement they go to the parent bot first
(through the handing thread when one is given, else mirrored by the daemon into
the parent thread), and only a question the parent cannot answer becomes an ask
for the person. Answering a settled dispatch's question does not resume it;
follow-up work takes a new dispatch.

A dispatch's changes stay on their branch (`omp/task/<dispatch id>`), with
`task.isolation.apply: false`. Nothing is applied to the project folder unless
the person chooses, per dispatch, to apply it. Since 2026-12-19 a dispatch that
settles with changes pushes its branch and opens its own **draft** pull request
(see the 2026-12-19 section); marking a PR ready, merging it, or approving it is
never done from background work. A daemon that stops mid-dispatch fails it at
next boot rather than leaving it looking alive. Live work streams in the
executing bot's own conversation and the dispatch record with progress appears
in the handing thread (a bot can have several dispatches at once); the child's
whole session is not copied into the store.

**What this means for contributors.**

- Do not ask a person mid-dispatch, and do not fake a resumable question bridge
  from steering or a typed result. If the engine's isolated child gains a verified
  live-question/resume API, a bridge can be designed then.
- Do not infer a result from prose. The schema is the contract; a result without a
  summary or outside the schema fails the dispatch.
- Applying is the person's explicit action (`apply`), at settle time or later; a
  settled dispatch with changes opens its own draft pull request by itself
  (2026-12-19). Never mark a pull request ready, merge it or approve it from
  background work, and never write into a dirty project tree. `files` and `diff`
  reads are read-only.
- A cancelled or failed dispatch cannot land. A late engine frame must never walk
  back a cancellation — writes from the driver go through compare-and-set.

## 2026-12-14, reaffirmed 2026-12-16 — Asking is a person-facing act

**Decision.** An **ask** is a question with a resolution: open, answered with one
of its options (or free text), or declined. It is answered in the window (Home and
the bot's conversation) or with the CLI. A bot does not decide for the person. If
something needs the person, it is an ask in that bot's conversation — not a plan
gate, not a hidden prompt, not an automatic action.

**What this means for contributors.**

- Asks are durable records (`Ask`) with an answer or decline; they survive a
  restart and are listed open-first on Home.
- A dispatch's questions reach its parent only after it settles — through the
  handing thread when one is given, else mirrored by the daemon into the parent
  thread — and only a question the parent cannot answer becomes an ask for the
  person; the dispatch itself never blocks on the parent or the person — it
  continues independent work and yields its normal typed result without waiting.
- A bot proposal is an ask with a resolution; accepting it creates the bot,
  dismissing it closes the ask and dismisses the pattern.
- A tool-approval dialog is **not** an ask. The adapter auto-approves it with the
  engine's allow response; there are no approval prompts and no approval ask.
- Nothing lands unasked: no merge, no apply to the project tree, and no PR is
  marked ready, merged or approved unless the person chose that action. The one
  thing background work does itself is opening a settled dispatch's draft pull
  request (2026-12-19), which asks nothing of the person and decides nothing
  for them.

## 2026-12-16 — Home is mission control (superseded 2026-12-18)

**Decision.** **Home is the root bot's full-width mission-control dashboard**, not
the previous messages and not a chooser between two doors. It shows what needs the
person and what the projects are doing: the root bot's catch-up, projects with
their open issues (title, status, assignee, whether a dispatch is working it),
sessions, and a control to open the root conversation. Chat stays centred in its
own reading column. Suggestions for unworked issues or failing pull-request checks
are asks, so the bot asks before acting. A project can be added from a local folder
or a GitHub repository; the window clones `owner/name` with the machine's `gh`
authentication.

**What this means for contributors.**

- Do not turn Home back into a transcript or a landing page with two big actions.
  The dashboard is the front door; the root conversation is one click away.
- Suggestions must not act on their own: they surface as asks the person answers in
  place.
- Project-level issues are the work shown on Home; a project with no open issues
  says so.
- GitHub **issue** import and external work state (Jira, sprint boards) are
  deferred; do not present them as built. What is built: GitHub repo cloning,
  linked pull-request polling (`gh pr view`, every 60s) that asks once about a
  failing check, a new comment or an unreadable repo, and opening draft PRs from a
  settled dispatch.

## 2026-12-18 — Home v3: Inbox and recently completed issues

**Decision.** Charlie's review of the person-inbox Home cut it down to two bands
below the root bot's catch-up. Home is **Inbox** (every ask as a structured card —
proposal, option, free-text and the muted settled card for a decided ask, unchanged)
and **Landing**: a visual typographic list of recently completed issues. Attention,
Active work and the "Open root conversation" door are removed; the rail carries
which bots are working.

**What this means for contributors.**

- Landing draws `GET /home`'s `projects[].recently_completed[]` in the daemon's own
  order (newest-first Done issues, Canceled excluded; each row carries `id`, `title`,
  `status`, `completed_at` omitted on legacy Done rows, `assignee` and
  `pull_request`). The daemon caps the list at 10 per project; the window does not
  sort, re-cap or re-filter it. Each row is an issue: done glyph, short id, title,
  project and assigned bot, and at the right either the linked pull request's
  `repo#number` with its state (`Draft`/`Open`/`Merged`/`Closed`) and checks verdict
  from the PR pane's typed `/pulls/get` + `/pulls/checks` reads — one bounded read per
  visible linked URL, cached, no timer and never comments — or the honest no-PR state:
  `Applied` when a tied settled dispatch record carries `applied`, else `Done`.
- When `recently_completed[]` is empty (or absent, as on an older daemon) the window
  shows the honest `No completed issues yet.` empty state and never invents completed
  rows.
- No Attention band: open asks are the Inbox cards. Failed dispatches stay in their
  conversation and engine trouble stays on the health/settings surface rather than
  a Home band.
- No Active work band: each bot row in the rail carries the quiet working/waiting
  mark from the daemon's per-bot live rollup, Home's thread status, live works and
  non-terminal dispatch records. The root bot's home control carries the same mark;
  no heavy polling is added for it.
- No "Open root conversation" door on Home; the palette ("Talk to monkey"), the
  Home composer and the bot's own thread remain the ways in.
- Projects with open issues and the sessions/conversations list stay off Home; the
  Work page and the rail own them. Keep Inbox cards unchanged and answer every ask
  card in place (one accent primary, quiet secondary/Decline, inline free text,
  keyboard reachable), and keep Landing's empty state honest and quiet: no cards,
  no heavy borders, accent only for primary action/focus.

## 2026-12-16 — Issues are the unit of work, and issues carry the goal

**Decision.** An **issue** is the unit of work a bot files. It is not a ticket, not
a task, and it is local to Monkey. It has a title, description, status (`todo`,
`in_progress`, `in_review`, `done`, `canceled`), a filing bot, an optional assignee
bot, bot-authored comments (there is no person comment), an optional linked pull
request URL and a reserved external-ticket field. **Because Plans are retired, an
issue is also the record that carries a piece of work's goal.** When a dispatch is
linked to an issue, the issue's persisted title and description travel to the agent
as context — context, not permission to bypass rules.

**What this means for contributors.**

- Issues are filed by bots (the root bot via `monkey.file_issue` for an ask the
  person brings; the pull flow files one if a dispatch is not already tied to one).
  The window has no "New issue" button; a bot files issues.
- Statuses are the five above; moving between them is not gated. Assignment is to a
  bot that may act in the project.
- A dispatch can be tied to an issue; filing a linked dispatch assigns the issue to
  the executing bot and moves it to `in_progress`. The issue stays the durable goal
  record; the dispatch result is the work record.
- The window's right-hand **Issues pane** is the issue surface: a wider sidebar
  with the list grouped by status and a detail tab (title, status control, filing
  bot, description, comments), alongside the conversation. Per-issue history is
  distinct from a global activity list. There is no separate Issues nav row in the
  bot rail.
- Jira/external tickets are deferred; `external_ticket` is stored as a field and
  nothing calls an external tracker.

## 2026-12-16 — Plans are retired as a user surface

**Decision.** **Plans are retired as a user surface.** The domain record (a
versioned markdown plan, annotations and a gate) and its daemon/API routes still
exist for compatibility, and `/home` still reports open plan gates on the wire,
but no window surface renders a plan, the palette offers no plan action, and no bot
parks work on a plan. If something needs the person, it is an ask in that bot's
conversation. Issues carry the goal.

**What this means for contributors.**

- Do not restore plan UI, a plan sidebar, a plan nav item or a plan palette entry
  because a row went missing. Tests pin that Plans stay hidden in the window.
- Do not add new plan-centric flows (no bot parking work at a gate, no Home card
  for a plan). Existing plan records and routes may remain for compatibility and
  migration.
- Work that predates the retirement and still works: files and diffs, git landing
  and draft pull requests from a dispatch. Keep those; the user surface is the
  conversation, Issues pane, asks and dispatch journal, not a document gate.
- Conversation tabs and the Issues pane are the current window layout; keep them
  alongside each other.

## 2026-12-17 — Other vendor CLIs are engines too

**Decision.** Claude Code, Codex CLI and Grok Build (`grok`) are to become
additional **engines** behind the same `Engine` port as omp. They are driven as
subprocesses in their own headless JSON modes, with their own sign-in, never
reimplemented and never forked. **omp stays the default.** We still do not write a
second agent runtime: we wrap the CLIs that exist.

**Status.** Built for Claude Code, Codex CLI and Grok Build, with the design in
`plans/engines.md`: `monkey-claude`, `monkey-codex` and `monkey-grok` implement the
`Engine` / `Dispatcher` ports behind `[engine] kind`, with typed probe/status,
sessions with resume, event mapping, and dispatch worktrees honouring Monkey's
terminal contract. No vendor CLI is installed on otter-client, so all three adapters
are tested against fake CLI scripts over stdio, not against real vendor binaries yet.

**What this means for contributors.**

- New engine work implements the existing ports; it does not add engine-specific
  branches to the domain, the use cases, the store or the window.
- Engine selection must not change the product: bots own threads, issues carry
  goals, asks are person-facing, dispatch results stay typed records, and nothing
  lands unasked regardless of which engine runs.
- Do not vendor or copy a vendor CLI's code or prompts. Drive the installed CLI
  as a subprocess with the user's own sign-in.
- Keep omp working as the default while other engines are added.

## 2026-12-17 — External agents drive Monkey through its tools

**Decision.** External agents — Capy or any MCP client — drive Monkey through its
tools, not by describing what Monkey would do. `monkeyd mcp` is the stdio Model
Context Protocol server for that: a thin typed adapter over the same daemon socket
the CLI talks to, with 45 tools by noun (projects, issues, bots, dispatches, pull
requests, asks, routines, read-only plans, home, activity). The point is real workflows exercised end to
end: create or open a project, file an issue, dispatch it, follow its progress, read
the typed result and the journal in the bot's thread, review files and diff, and
answer asks. Landing on the project tree or opening a draft pull request remains a
person's explicit call: it is a separate `dispatches_land` tool for a settled
dispatch, never a side effect of another call, and no path merges or marks a pull
request ready.

**What this means for contributors.**

- Each tool validates its arguments and sends exactly one request to the daemon;
  the MCP layer owns no state, no port and no token, reimplements no rule, and never
  starts, stops or configures the daemon. When the daemon is not running, tools
  answer with the typed `daemon_not_running` error naming the socket and the start
  command.
- Keep the withholdings honest: no config or credential reads/writes, no daemon
  lifecycle, no bot creation or avatar writes (a bot is created through its
  proposal ask, accepted with `asks_answer`), no `AGENTS.md` write, no plan writes
  or approvals (Plans stay retired; the plan tools are read-only), no state deletes,
  and no tool-approval workflow.
- An external-agent workflow goes through the real records — issues, dispatches,
  asks and bot threads — not a shortcut or a fabricated result. Progress is a live
  projection; the typed result is the dispatch record; the journal entries are in
  the executing bot's thread.
- If a route gains or loses MCP coverage, update `docs/mcp.md`, the README and this
  architecture together; the tool table stays grouped by noun and one-to-one with
  daemon behavior.

## 2026-12-19 — Global pull list wire

**Decision.** The window's all-pull-requests surface reads one additive route,
`GET /pulls` (and MCP `pulls_list`), listing every open pull request across each
project's GitHub repositories, optionally scoped by `?project=<id>` with
`?state=closed` to include recently closed or merged ones.

**What this means for contributors.**

- Repositories are discovered from each project root's GitHub `origin` remote
  (`https`, `ssh` or `git@github.com` form; credentials never leave the adapter).
  A root without `.git` or with a non-GitHub origin contributes nothing.
- Rows carry `repo`, `number`, `title`, `state` (`open`/`closed`/`merged`),
  `draft`, `url`, `author`, `base`, `head`, `additions`, `deletions`,
  `created_at`, `updated_at` and the checks verdict rollup (`verdict`,
  `checks_total`) from the same computation as `/pulls/checks`.
- Bounds: at most 100 open and 25 most recently updated closed-or-merged pull
  requests per repository. A repository whose `gh pr list` read fails is never
  dropped: `repos[]` keeps a `readable:false` row with a scrubbed `error`.
- Freshness: each repository's read is cached in process for 30 seconds with
  immediate-serve semantics — a fresh entry answers without running `gh`, an
  expired one is fetched before answering, and no background refresh runs. The
  payload discloses `fetched_at`, `cached`, `ttl_secs` and `bounds`.
- Additive only: the single-PR `/pulls/get|checks|comments|comment|edit|create`
  routes are unchanged.

## 2026-12-19 — Settle reaches the person: In-review and a draft of its own

**Decision.** A settled dispatch must surface on the person's own reads, not
only in the bot's conversation. When a dispatch tied to an issue settles —
changed or not — the issue moves to **In review**: a set-aside state the person
can see, never overwriting a state the person chose themselves (Done and
Canceled stay exactly as they are). A dispatch that settles with a question
keeps the question ladder and issue status unchanged. A dispatch that settles with a non-empty
`changed` set, including one with questions, pushes its worktree branch and opens its own **draft** pull
request against the repository's default base — recorded on the dispatch
(`pull`), linked on the issue (`pull_request`), journalled in the executing
bot's thread. Investigation results (no changed files) open nothing.

**What this means for contributors.**

- The status move lives in the domain (`Issue::begin_review`): a settle-driven
  move may take an issue from Todo or In progress into In review, never off
  Done or Canceled. It happens exactly once per dispatch, with the terminal
  issue comment, so a restart or reconciliation cannot move a status again.
- Existing wire surfaces carry it with no route changes and no new fields:
  `issues[]` reads `in_review`, and the terminal report and journal entries
  push the bot's threads' unread past the person's seen cursor, so Home and
  list rows surface the settled work.
- The draft pull is opened at settle time through the same landing port the
  person's own routes use: push, then `gh pr create --draft`, reusing an
  already-open draft rather than opening a second one. It is a draft only;
  background work never marks a PR ready, never merges, never approves.
- Degradation is typed and honest. If `git` has no repository under the
  project roots, the push is refused, or `gh` is not authenticated, the settle
  still succeeds: the dispatch's `pull` stays null, the typed reason is
  journalled in the executing bot's thread (`pull_refused`), and the retry
  belongs to the person through the existing `apply`/`pull` routes. On restart,
  an already-open draft is reconciled without pushing or creating another pull.

## What is built vs planned (2026-12-17)

Built and verified against `main`:

- Root bot, project bots, specialists; bot-owned threads; proposals as asks.
- Global pull list (`GET /pulls`, MCP `pulls_list`): every project's GitHub
  repositories, open/closed/draft rows, checks verdict rollup, per-repo
  `readable:false` degradation and a 30-second in-process cache.
- Home v3: person Inbox (structured ask cards) and a recently completed Landing list
  fed by `/home`'s `projects[].recently_completed[]` (monkey#101), with linked-PR
  state and verdict from `/pulls/get` + `/pulls/checks`; per-bot working marks in the
  rail; Work page with project issues and sessions; conversation tabs; right-hand
  Issues pane; Settings and first-run onboarding; optional bot avatars via an image
  endpoint.
- Issues with statuses, bot comments, assignee, linked pull request and poll asks.
- Dispatches: worktree isolation, typed result, steering and cancellation, live
  projection and bot-thread journal, questions answered by the parent before
  escalation, apply/draft-pull landing, issue tie-in, files/diff reads,
  settle-time In-review and the settled dispatch's own draft pull request with
  typed refusal degradation.
- omp 19.6.1 adapter over RPC, process laws, idle parking and resume, host tools,
  recorded-frame tests; plain OpenAI-compatible model endpoint fallback.
- Claude Code (`monkey-claude`), Codex CLI (`monkey-codex`) and Grok Build
  (`monkey-grok`) engine adapters behind the same ports: typed probe/status with
  install and sign-in hints, sessions with resume by id, event mapping, dispatch
  worktrees on `monkey/dispatch-<id>` with the terminal result contract and
  changed+report fallback, git-derived `changed`, and report artifacts. Tested
  against fake CLI scripts, not a live vendor binary; omp remains the default.
- `monkeyd mcp`: stdio MCP server with 45 typed tools over the daemon socket
  (projects, issues, bots, dispatches, pull requests, asks, routines, read-only plans, home, activity), no
  state/port/token, typed errors including `daemon_not_running`, and honest
  withholdings for config, lifecycle, bot creation, `AGENTS.md` and plan writes.
- Routines; release check and update ask; Linux packaging files; GitHub release
  workflow with a pull-request test job.

Planned or deferred, not built:

- GitHub issue import / external work state on the Work page (GitHub pull
  requests are polled when linked; Jira and sprint boards are deferred).
- Any Otter package or tailnet distribution (there is no `otter-monkey` package;
  the release path is GitHub release attachments).
- Restoring or extending the plan UI (retired; do not build).
