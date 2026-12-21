# Architecture

This document describes what Monkey is made of and how the pieces fit. It is
checked against `main` on 2026-12-19. Where a piece is planned rather than built,
it says so.

## The shape

Monkey is a local development ADE: a Rust daemon (`monkeyd`), a Rune desktop
window (`monkey`), and an agent engine behind a port. The daemon owns every
record and every engine session. The window, the CLI and `monkeyd mcp` are
clients of the daemon. The daemon, window and CLI speak HTTP/1.1 over a unix
socket inside the user's state root, the MCP server speaks JSON-RPC 2.0 on
stdio, and — one opt-in exception — a daemon can also serve the same HTTP wire
over an authenticated TCP listener for a window on another machine (the
[remote listener](#the-remote-listener)). That listener is off by default;
nothing else in the system listens on a network port.

```mermaid
flowchart LR
    W["monkey (Rune window)"] -->|"HTTP/1.1 JSON over<br/>&lt;state&gt;/monkey.sock"| D["monkeyd (daemon)"]
    CLI["monkeyd CLI"] -->|"HTTP/1.1 JSON over the same socket"| D
    R["monkey on another machine<br/>(opt-in, token-authed)"] -.->|"HTTP/1.1 JSON + Bearer token<br/>over TCP"| D
    M["MCP client (Capy or any stdio client)"] -->|"JSON-RPC 2.0 over stdio"| MCP["monkeyd mcp<br/>(typed tools)"]
    MCP -->|"HTTP/1.1 JSON over<br/>&lt;state&gt;/monkey.sock"| D
    D --> UC["monkey-app (use cases + ports)"]
    UC --> DOM["monkey-domain (pure model)"]
    UC --> FS["monkey-fs (ProjectStore)"]
    UC --> ENG["monkey-omp (Engine / Dispatcher)"]
    ENG -->|"omp --mode rpc<br/>NDJSON over stdio"| OMP["omp 19.6.1 child"]
    UC --> MOD["OpenAI-compatible model client"]
    UC --> IMG["optional images client"]
    D --> GH["git / gh landing, PR tools + poll"]
```

The rule is layering, not preference:

- `monkey-domain` is pure: records and invariants, no serde, files, clock, HTTP or
  processes.
- `monkey-app` holds use cases and the ports they need; it chooses what happens
  and in what order, and knows nothing about files, HTTP or child processes.
- Adapters implement the ports: `monkey-fs` is the store, `monkey-omp` is the
  engine and dispatcher, the daemon's clients are the model, image, landing and
  pull-reader adapters.
- `monkeyd` is the composition root: it wires adapters, owns the socket,
  scheduler and supervisor, translates JSON to use-case calls, and hosts the thin
  `monkeyd mcp` stdio adapter over the same daemon client.
- `monkey` is a driving adapter: it draws state, sends input and holds no product
  rule. A rule in the view or in a wire translation is a bug.

## The crates

- **`monkey-domain`** — the model and its invariants. It owns `Bot` and `BotKind`
  (`root`, `project`, `specialist`) with the charter limit and `may_act_in`;
  `Project` (roots and the ordered list of bots allowed to act there, default
  first); `Thread` with ordered `Entry` values and `Part` values (`Text`, `Table`,
  `Graph`, `Report`, `Tool`); `Issue`, `IssueStatus` and `IssueComment`;
  `Ask` and `AskResolution`; `Plan`, `PlanVersion`, `Annotation`, `Gate`;
  `Routine`; `Dispatch`, `DispatchState`, `DispatchEngine`, `DispatchResult`,
  `DispatchEvidence` (`EvidenceKind`, `EvidenceContent`), `DispatchPull` and an
  optional `RouteRecord` (`model`, `reason`, `backend`, `degraded`) with
  `RouteBackend`; `Proposal` with its evidence floor and state; `Avatar`;
  `ReleaseVersion`; and `Id`, `SessionId` and `Timestamp`. Its only dependency is
  `thiserror`. It has no serde, no filesystem, no clock, no HTTP and no process
  types.
- **`monkey-app`** — the use cases and ports. `use_cases.rs` owns the flows:
  projects, bots and proposals; threads and turns; asks; issues; dispatches and
  their lifecycle; plans (legacy); routines; home; pull polling. `ports.rs`
  declares `Clock`, `Model`, `Image`, `ProjectStore`, `Engine`, `Session`,
  `Dispatcher`, `DispatchRun`, `PullReader`, `Landing` and `GitHub`, plus the
  routing ports `QuotaProvider` and `Router` in `route.rs` with the pure
  deterministic `RulesRouter` and subscription-first rules. `prompt.rs` assembles
  the system message and conversation from fresh rules; `live.rs` folds engine
  events into an in-memory live projection; `tail.rs` bounds streaming and tool
  output; `pulls.rs` turns pull snapshots into asks; `prs.rs` holds the pull
  request use cases (read overview/checks/comments, open a draft, comment, edit
  title/body, optionally link the URL onto an issue); `release.rs` compares release
  versions; `avatar.rs` builds the avatar brief and validates generation;
  `dispatch` result parsing and dispatch transitions also live here. `digest.rs`
  renders the bounded root/bot digest inputs, keeps the citation registry, hashes
  fingerprints excluding volatile stamps, strictly parses and validates the
  model answer, and exposes `read_digest`/`generate_digest` beside the
  `Summarizer` port; its scene is `prompts/digest.md`. It depends
  on `monkey-domain`, `thiserror`, `uuid` and `sha2`, and on no filesystem, HTTP
  or process crate.
- **`monkey-fs`** — the store adapter. `FsStore` implements `ProjectStore` over a
  state root. `dto.rs` holds the on-disk TOML and JSONL shapes and their mapping
  to and from domain records, including the per-bot current digest at
  `digests/<bot>/current.toml`; no other crate knows that a transcript is JSONL or
  that a bot record is TOML. Opening a root creates the directories, upgrades a
  version 1 project in place (keeping `project.toml.v1`), ensures the one root bot
  and its thread, and creates empty per-bot `AGENTS.md` files without overwriting
  existing text.
- **`monkey-omp`** — the engine adapter for `omp`. `OmpEngine` implements `Engine`:
  one child per awake thread, `omp --mode rpc`, newline-delimited JSON on stdio,
  an idle supervisor, and bot-to-agent projection. `codec.rs` decodes the RPC
  frames and reassembles chunked frames; `project.rs` maps omp frames to
  `EngineEvent`s; `dispatch.rs` implements `Dispatcher` as one headless `task` item
  in a worktree and replaces the harness `--model` argument when a dispatch
  carries a routed model (the Claude Code, Codex and Grok Build dispatchers do
  the same with their own `--model` argument). It holds the daemon's process laws (model pinning, agent directory,
  0600 key, no extensions, telemetry and memory off, providers disabled) but no
  product rule.
- **`monkeyd`** — the composition root. `server.rs` binds the socket, starts the
  store, engine binding, live projection, dispatcher registry, reconcilers,
  scheduler threads and pull watch; `remote.rs` is the same wire behind an
  opt-in, token-authenticated TCP listener. `api.rs` translates HTTP requests into use-case
  calls and JSON responses. `http.rs` is a deliberately small HTTP/1.1 codec over
  a unix socket. `engine.rs` chooses and binds the engine (`OmpEngine`, or the
  plain `ModelEngine` when there is no `[engine]`), enforces the omp version pin,
  and supplies the host-tool handler. `config.rs`, `model.rs`, `image.rs`, `quota.rs` and
  `onboarding.rs` handle configuration and endpoint clients; `quota.rs` holds the
  `SyntheticQuota` adapter. `landing.rs` implements
  `Landing` with `git` and `gh`. `pulls.rs` implements `PullReader` with `gh pr
  view`. `github.rs` implements `GitHub` with `gh pr view/list/create/comment/edit`
  and `gh api` (issue comments plus GraphQL review threads for resolved state): it
  strips token env vars so the machine's own `gh` login is used, types `gh`
  missing/not logged in/not found/refused, redacts credentials, and never merges,
  marks ready or approves. `pull_list.rs` builds the cross-project list for
  `GET /pulls` (and MCP `pulls_list`): it discovers repositories from project
  roots' GitHub `origin` remotes, reuses the checks rollup, reports a failed
  repository as a readable:false row with a scrubbed error, and serves each
  repository from a 30-second in-process TTL cache (immediate serve, no
  background refresh). `briefing.rs` translates `monkey_app::briefing`'s
  grounded root projection for `GET /briefing`: persisted home/issues/dispatch
  results with evidence and recorded linked draft references, no GitHub/`gh`
  call, explicit GitHub/external/communications coverage, child-owned asks kept
  with their parent, no model work and no state mutation; contract
  `docs/briefing.md`. `digest.rs` owns the `DigestChat` summarizer adapter over
  the configured `[model]` endpoint, `[digest]` config, the per-bot in-flight
  guard and the two digest routes (`GET`/`POST /bots/:id/digest`), peeking the
  pull-list cache without fetching; its contract is `docs/digest.md`.
  `dispatch.rs` owns the in-flight dispatch registry and its journaler.
  `scheduler.rs` runs routines, the pull watch and the idle-session supervisor.
  `bots.rs` rewrites engine agent definitions from bot records. `activity.rs`
  builds `GET /activity` (and MCP `activity_get`), one cheap read-only snapshot
  from `home()`, the live projection, the cached engine probe registry and
  routine records; its JSON contract is `docs/activity.md`. `mcp/mod.rs` and
  `mcp/tools.rs` implement `monkeyd mcp`, a stdio MCP server with 45 typed tools
  that sends one request per tool to the same socket the CLI uses; it opens no
  store and owns no state.
- **`monkey`** — the Rune window. `client.rs` and `state.rs` poll the daemon and
  hold the snapshot, drafts and navigation; `view.rs` draws the window from that
  state only, flattening the transcript into keyed rows inside Rune's
  `El::virtual_rows` window (visible range plus overscan, measured heights by key)
  and pacing live reply text a character at a time from `state.rs`'s per-row reveal
  clock; `theme.rs` holds the palette and type scale; `parts.rs`,
  `markdown.rs` and `mermaid.rs` draw transcript parts; `onboarding.rs` implements
  the setup flow; `demo.rs` provides named scenes rendered without a daemon;
  `avatars.rs`, `github.rs`, `release.rs` and `sigil.rs` cover portraits, the
  update check and the mark. It depends on `monkey-app` for shared view-side types,
  but does not write to the store or drive the engine.

### Model routing (slices 1–5)

Routing is opt-in: `[route]` in `<state>/config.toml` is read with
`enabled = false` by default, `mode = "subscription"` by default and
`backend = "rules"`. When disabled nothing changes: no quota request, no route
record, and the configured engine/model are left alone. With `backend = "rules"`
no Jev endpoint is contacted; `backend = "jev"` runs the deterministic rules
first and asks the configured Jev System One endpoint to refine the rules'
eligible shortlist, falling back to the rules decision with a typed degraded
reason on any failure or weak answer.

- **Ports and rules (`monkey-app`).** `route.rs` declares `QuotaProvider`
  (`read_quotas -> Budget { usage_pct, renews_at, limit, source, fetched_at }`),
  `BudgetError`
  (`Unreachable`, `Refused`, `Malformed`, `KeyUnavailable`, `Config`) and `Router`
  (`RouteRequest` -> `RouteDecision { model, reason, backend, degraded }`). The
  deterministic `RulesRouter` uses the user-supplied `[[route.models]]` entries
  (model, strength, burn, subscription eligibility, optional context limit): it
  filters by engine capability, context fit and subscription eligibility; prefers
  subscription-eligible models above `reserve_pct`; spends the allowance down on
  the strongest eligible model, labelling the near-renewal case
  `spend_down_before_renewal` within `spend_down_hours`; switches to the
  lowest-burn eligible model at or below the reserve; and degrades to the engine
  default (`quota_unknown`, `quota_unavailable`, `quota_exhausted`,
  `no_eligible_candidate`, unsupported mode/backend) instead of inventing a
  percentage, ability, price or overage. **Priced mode** (`mode = "priced"`)
  ignores quota and scores configured candidates with the embedded ability and
  Synthetic price snapshots plus user overrides: it filters by engine capability,
  ability floor (`[route] ability_floor`, else 0.35 dispatch / 0.45
  conversation turn), context fit and a known `(model, engine kind)` price,
  computes expected cost as input tokens + output reserve at the usage rates
  (cached fraction 0; unknown context compares normalized per-Mtok input +
  output and records `context_unknown`), and picks the lowest expected cost,
  tie-breaking by higher ability, lower wall time, then model id
  (`priced_lowest_cost`). Effective price lookup prefers user overrides over
  snapshot rows (exact engine kind, then base `*`) and snapshot harness rows
  over base rows; a model missing ability or price data is excluded with
  `ability_unknown`/`price_unknown` notes unless a user override supplies the
  number. `[[route.price_overrides]]` rows carry `model`, optional
  `engine_kind`, `input_usd_per_mtok`, `cached_input_usd_per_mtok`,
  `output_usd_per_mtok`, optional `context_tokens`, `currency` and
  `billing_route`. Priced mode with no configured models degrades with
  `priced_without_models` (and `POST /config/route/settings` refuses that save
  with the same code); no eligible priced candidate degrades with
  `no_priced_candidate`.
- **Snapshots and provenance (`monkey-app/data.rs`).** Runtime snapshots are
  checked-in JSON embedded at compile time with `include_str!`:
  `crates/monkey-app/data/abilities.json`
  (`aa-coding-agents-2026-12-18`, Artificial Analysis Coding Agent Index v2.1,
  14 rows with per-row `source_url`/`fetched_at`, explicit reviewed
  `model_map_for_monkey` and `harness_map_for_monkey` where `omp` is null and
  never mapped to Pi) and `crates/monkey-app/data/synthetic-prices.json`
  (`synthetic-prices-2026-12-18`, 9 Synthetic models with usage and
  subscription-discounted rates, base `engine_kind: "*"` rows, and
  `syn:`/`infinite:` aliases). Parsing is pure data in `monkey-app`; the daemon
  never fetches Artificial Analysis or Synthetic pricing at runtime, and no
  missing ability or price is ever defaulted or invented. Provenance tests
  assert schema, snapshot version, required provenance fields, per-row source
  and fetch stamps, no missing numbers, and value parity with
  `plans/jev-routing.reference.json`. Abilities and prices are separately
  versioned; both versions appear in `GET /config` (`route.abilities` and
  `route.prices`) and on every `RouteRecord` (domain, DTO, dispatch/thread
  JSON). Refresh is manual and offline: `python3 scripts/refresh-abilities.py
  abilities --from-page saved.html` / `prices --from-json saved.json` stamp a
  new `fetched_at` and version from locally saved files, and `check` validates
  provenance; the script makes no network calls and leaves the snapshot
  unchanged on bad input. A person reviews and commits the diff.
- **Quota adapter (`monkeyd/quota.rs`).** `SyntheticQuota` sends
  `GET <quota_base_url>/v2/quotas` with the engine key from the existing 0600 key
  file in an `Authorization: Bearer` header (never in argv, logs or errors),
  default timeout 5 s, default cache TTL 60 s (`refresh_secs`; 0 disables the
  cache). Its parser accepts the documented
  `subscription { limit, requests, renewsAt }` shape and newer weekly-lane fields
  (`planWeeklyLimit`/`weeklyTokenLimit`, `percentRemaining`, `nextRegenAt`, ...)
  at the root or under `data`, ignores unknown fields, and leaves unusable
  numbers `None` rather than 0%. A read failure degrades that dispatch to no
  budget (a typed error class) and never fails the dispatch.
- **Jev backend (`monkey-app/jev.rs`, `monkeyd/jev.rs`).** `backend = "jev"`
  uses the deterministic rules as the eligibility filter and asks Jev to refine
  only the ranked eligible shortlist (rules choice first, capped at 8): one
  typed System One `Choice` (`route`) over candidate ids whose criteria
  descriptions carry engine kind, model, ability + source, subscription burn or
  expected price, subscription eligibility, context limit and quota headroom,
  plus a companion `Noul` (`fits`) guard. The state is minimal and bounded: work
  class, mode, estimated context tokens, normalized quota (usage/remaining,
  renewal, reserve, source) and candidate features, with the instruction
  excerpt capped at `max_instruction_chars` (default 2000; never transcripts,
  files or secrets). The pinned model defaults to `jev-1.16.0`. Answer
  validation requires a typed `Choice` whose option is one of the shortlisted
  ids, probabilities covering the criteria, finite in `[0, 1]` and summing to 1
  within `1e-3`, a finite reported confidence, and a finite `Noul`. Thresholds
  live in `JevPolicy`: `min_probability = 0.65`, `min_margin = 0.10`,
  `min_fits_noul = 0.70`. Jev is skipped without a network call when rules leave
  the engine default or fewer than two candidates are eligible. Every failure
  returns the rules decision with `backend: rules`, a typed `degraded` code and
  the Jev suggestion as context in the reason: `jev_not_configured` (absent
  `[route.jev]`/missing key), `jev_key_rejected` (insecure/empty/unreadable
  key), `jev_unreachable` (DNS/TLS/timeout/connection), `jev_auth_rejected`
  (401/403), `jev_request_rejected` (400/413/415/422), `jev_rate_limited`
  (429), `jev_overloaded` (529), `jev_upstream_error` (other 5xx),
  `jev_invalid_response` (malformed JSON, missing/wrong answer type, choice
  outside the shortlist, invalid probabilities) and `jev_low_confidence` (top
  probability, top-two margin or `fits` noul below threshold). The `JevClient`
  adapter posts JSON to `<base_url>/v1/systemone` with the pinned model, the
  `timeout_ms` timeout (default 2000 ms) and the key from its 0600 file
  (`jev.key` under the state root) in an `Authorization: Bearer` header only;
  keys, bodies and URLs never enter logs or typed errors. `RouteRecord`/route
  JSON gain `confidence` and `jev` metadata (answered model, suggested choice,
  top probability, margin, fits noul, reported confidence, probabilities, token
  usage).
- **Recording and spawn.** `use_cases::route_dispatch` runs when routing is
  enabled, before the engine spawns, and persists a `RouteRecord` on the
  dispatch (`dispatches/<id>.toml`; old files without one still load). The
  dispatch JSON carries `"route": { engine, model, reason, backend, degraded,
  confidence, jev, abilities_version, prices_version }` (or `null` when routing
  was off). Adapters read the chosen model from the
  dispatch via `DispatchRequest::model_override()`; `None` leaves the configured
  model in place. On a thread turn, `use_cases::route_thread_session` routes the
  session (re)open with the thread's last recorded entry route as `previous`:
  an eligible previous model is kept (`sticky_kept`), and when it is no longer
  eligible the rules reroute with `reroute_previous_ineligible` in the reason.
  The routed model travels in `SessionRequest.model` to a newly opened engine
  session (omp, Claude Code, Codex and Grok Build honor it; a live session keeps
  its model). The decision is attached to the turn's answer or interrupted
  entry, persisted in the transcript DTO and exposed as `"route"` on thread
  entries (absent on old entries).
- **Config and wire.** `[route]`, `[route.subscription]` and `[route.jev]` are preserved when
  other config writers rewrite `config.toml`. `GET /config` carries the settings
  in the #88 settings style (`route.enabled`, `mode`, `backend`, `modes`,
  `backends`, `reserve_pct`, `spend_down_hours`, `allow_overage`, `models`,
  `jev { base_url, model, key_file, key: present|missing|insecure|empty|
  unreadable|not_file, configured, min_probability, timeout_ms,
  max_instruction_chars }`,
  `subscription { provider, quota_base_url, key_file, key: present|missing,
  refresh_secs }`, `ability_floor`, `price_overrides`, per-model `ability`,
  and snapshot metadata `abilities { snapshot_version, source, index_version,
  fetched_at }` / `prices { snapshot_version, source, fetched_at }`).
  `POST /config/route/settings` (alias `POST /bootstrap/route/settings`) saves
  `enabled`, `mode`, `backend`, `reserve_pct` (0–100), `spend_down_hours`
  (0–8760), `allow_overage`, `models` (optional `ability` in 0–1),
  `ability_floor` (0–1), `price_overrides` and `jev { base_url|endpoint,
  model, key_file, min_probability, timeout_ms, max_instruction_chars }` with
  the #88 rules (`null` clears to the default or removes `[route.jev]`, absent
  keeps); it returns the updated config view and refuses with a typed 400
  `{ section: "route", field, reason }` naming `unknown_mode`,
  `unknown_backend`, `invalid_reserve_pct`, `invalid_spend_down_hours`,
  `invalid_model_entry`, `invalid_ability_floor`, `invalid_price_entry`,
  `invalid_jev_entry` or `priced_without_models` (`backend = "jev"` is
  selectable; an absent `[route.jev]` degrades at routing time with
  `jev_not_configured`), and 409 `active_turn` while work runs. Keys are never
  accepted or echoed through settings JSON. `GET /config/route` is the explicit
  quota view: `{ config_version: 1, route, quota: { state, budget, reason } }`
  where `state` is `ok` or a typed error (`unreachable`, `refused`, `malformed`,
  `key_unavailable`, `config`) and `budget` is
  `{ usage_pct, renews_at, limit, source, fetched_at }`; `GET /config` never reads
  the quota endpoint. `POST /route/preview` takes
  `{ work?, instruction?, context_tokens?, engine_kind? }` (`work` is `dispatch`
  or `conversation_turn`) and returns `enabled`, `work`, `engine_kind`, `target`
  (`model` or `engine_default`), `model`, `reason`, `backend`, `degraded`,
  `confidence`, `rules` (the rules decision before Jev refinement), `jev` (when
  `backend = "jev"`: `called`, `status` `refined`/`degraded`/`skipped`, asked
  and answered model, choice, probabilities, `top_probability`, `margin`,
  `fits_noul`, token usage, `degraded` and `notes`),
  `abilities_version`, `prices_version`, the `candidates` list with
  `eligible`/`chosen`/`notes` plus priced columns (`ability`,
  `ability_source`, `wall_time_sec`, `expected_cost_usd`,
  `input_usd_per_mtok`, `cached_input_usd_per_mtok`, `output_usd_per_mtok`,
  `price_source`), `budget` and a typed `budget_error { code, reason }`; it is
  read-only, calls the quota provider only for subscription mode (priced preview
  makes no HTTP call), and never echoes a key. The design and later slices are
  in [plans/jev-routing.md](../plans/jev-routing.md).

### A vocabulary note

The product vocabulary is **bot** and **thread**. Some older code and wire fields
still say **captain** for compatibility: `Role::Captain` for a bot's transcript
entries, `captains`/`captain` keys on project and live payloads (with `bot` beside
them on threads), `Issue::captain()` for the bot that filed an issue, and legacy
`/projects/:id/captains/:bot/issues` routes. Those are compatibility names, not a
second kind of record. Prefer bot in new prose and new code, and do not build new
product surfaces around the old word.

## The wire between daemon and window

The daemon opens `<state>/monkey.sock` (mode 0600 inside a 0700 state root). It
refuses to start if a live daemon already answers on that socket; a stale socket
from a dead daemon is removed. Each accepted connection is handled on its own
thread. The protocol is HTTP/1.1 with one request per connection:

- request: `METHOD path`, optional `Content-Length` body, `Connection: close`;
  request bodies are JSON and capped at 4 MiB; headers are capped at 64 KiB;
- response: status line, `Content-Type`, `Content-Length`, `Connection: close`,
  then the body. Responses are JSON (`application/json; charset=utf-8`), or
  `text/plain; charset=utf-8` for a live tool's full output, or the raw bytes and
  content type for a bot avatar or a dispatch evidence image;
- errors: `{"error": "..."}` with a status (`400`, `404`, `405`, `409`, `410`,
  `502`, `503`, or `500`).

There is no authentication layer on the socket because there is no network
surface to it: access to the state root is access to the daemon. The opt-in
TCP listener is the one exception, and it adds exactly one rule — a bearer
token — with nothing else about the wire changed ([the remote
listener](#the-remote-listener)). The window never talks to `omp` and never
writes state.

Two route families share the API:

- `/home`, `/bots/...`, `/asks/...` and `/dispatches/...` are the current bot-first
  axis. `/home` is one read for the dashboard; `/bots/:id` carries a bot's record,
  rules and threads; thread routes exist under the bot that owns them.
- `/projects/...` routes are kept with every key they had, populated from bots, so
  a client built against the earlier project/captain shape keeps working. They are
  compatibility routes, not a second data model.

Reads and polling:

- The window builds a snapshot from `GET /home`, `GET /projects/:id`, that
  project's issues and asks, `/live`, and the bots and thread reads (`GET /bots`,
  `GET /bots/:id`, `GET /bots/:id/threads/:thread`); the legacy plans route is
  still read into the snapshot for compatibility but no window surface renders it.
- `GET /bots/:id/inbox` is a read-only per-bot projection of persisted open asks
  on that bot's actual threads across projects, plus settled dispatches owned by
  that bot that the person has not acknowledged at their current exact content
  revision. Ask rows carry ownership (`bot`/`thread`/`project`), the existing ask
  JSON with any linked proposal metadata, and explicit `audience`/`actionable`:
  root-owned asks are `person`/`true`; child-owned asks are `parent`/`false` and
  stay out of `GET /asks` until escalation. Completion rows expose the settled
  typed result, indexed evidence and recorded draft link with no fabricated PR
  state; `POST /bots/:id/inbox/completions/:dispatch/ack` records the person's
  acknowledgement of one exact observed revision without touching the dispatch,
  issue, pull request, questions or landing state. `GET /bots/:id/inbox/wait`
  is a bounded long-poll hint over the same transport: it returns only an
  opaque cursor, `handshake`/`changed`/`timeout`/`reset` and the effective
  timeout, never inbox rows; the client handshakes before its first inbox GET
  and re-reads the authoritative inbox after every response. Store commits mark
  per-bot in-memory generations after the write; the epoch resets across daemon
  restarts, concurrent waiters are capped at 128 with fast `503`, and
  out-of-band filesystem edits rely on timeout resync. Contract:
  `docs/inbox.md`.
- `GET /briefing` is an additive read-only root projection for designed UI:
  the root catch-up, person-addressed open asks (child-owned asks stay routed to
  their parent and are only counted), bot/thread status, open and recently
  completed project issues, active dispatches, settled dispatch results with
  indexed evidence and recorded draft links, recorded linked pull references
  with `status: "unknown"` and `fetched: false`, and explicit coverage. It makes
  no GitHub or `gh` call, performs no model work, invents no suggestions or PR
  states, and never writes state; current PR status and checks stay on
  `GET /pulls`, `POST /pulls/get` and `POST /pulls/checks`. Store failures fail
  the route rather than returning empty data. Contract: `docs/briefing.md`.
  Root person turns also ground the root bot in a fresh bounded snapshot of the
  same projection (`monkey_app::briefing::prompt_snapshot`) read at turn start
  and injected into the per-turn session prompt payload (so reused persistent
  sessions see fresh state) and the legacy model prompt history; root person
  turns only. Stored text is flattened, JSON-quoted and fenced as untrusted
  data with no instructions, fence delimiters inside stored values are
  neutralized, lists/fields/total characters are capped with explicit
  omissions, shown/total counts state that they are counts within the briefing
  projection and its caps, recorded PR links keep unknown status with no
  external fetch and current PR state is marked unavailable in the snapshot,
  and a failed read renders an explicit unavailable/unknown snapshot instead of
  failing the turn or implying no work.
- `GET /bots/:id/digest` and `POST /bots/:id/digest` are the grounded assistant
  digest: one stored typed record per bot (`digests/<bot>/current.toml`) with
  capped summary lines and closed-enum next-step suggestions over existing
  routes. GET serves the record with computed staleness and generation
  availability and writes nothing; POST renders a bounded root or bot snapshot,
  makes one time-boxed `Summarizer` call on the configured `[model]` endpoint
  only when the input fingerprint changed (or `force` is true) and the input is
  non-empty, strictly parses and citation-validates the answer, and stores it
  write-then-rename. GitHub truth is limited to a hit-only peek at the
  pull-list cache; no fetch or `gh` call happens, no scheduler exists, and a
  second POST while one is in flight returns `409`. Contract: `docs/digest.md`.
- `GET /activity` is a separate read-only snapshot for polling status TUIs
  (Otter's server-role TUI): health with cached engine states, roster, works in
  flight, active/recent dispatches per bot, pending questions/escalations, open
  asks, routine records/wakes and recently completed issues, with no `gh`
  subprocess or engine spawn on the path. Contract: `docs/activity.md`.
- `GET /projects/:id/live` and `GET /bots/:id/threads/:thread/live` return an
  ephemeral projection from `monkey_app::Live`: streaming text and thinking, tool
  rows with bounded output tails and line counts, context use, queue length, open
  dispatches and live work for the thread. It is never persisted; when a turn
  settles the projection entry is dropped and the store is the only truth.
- The window polls `/live` every 400 ms while a turn streams and every 1 s when
  quiet; a full store read happens every eighth quiet live read (~8 s) and on a
  settle, a changed open-ask count, or a newly appearing dispatch. A tool call's
  full output is fetched separately with `GET …/tools/:call_id`: while the call is
  live it answers `text/plain`; after the turn settles it answers `410` with the
  stored transcript row.
- Mutating routes that need a model turn (`POST …/messages`) run the turn on that
  connection's thread and answer only when it settles (or fails), so other routes
  keep answering while a bot works.

The live payload's shape, tool tail rules and the full route table are in the
[README](../README.md#the-socket).

## The remote listener

Everything above runs server. The window, the CLI and the MCP server are
driving surfaces, and a window can drive a daemon on another machine over the
tailnet: run `monkeyd` on the server, and on the laptop point the window at
the daemon's opt-in TCP listener instead of a local socket. The listener is a
transport seam and nothing else — the same routes, JSON bodies and statuses
over `HTTP/1.1` with `Connection: close`, no new endpoints, one thread per
connection, the unix socket untouched.

It is off unless `<state>/config.toml` opts in:

```toml
[server]
enabled = true
bind  = "100.72.14.9"   # this machine's tailnet address; required when enabled
port  = 7636            # the default; 0 lets the OS pick, logged at start
# token_file = "server.token"   # relative to the state root; the default
```

- **Off by default, and never wildcard.** No `[server]` section, or
  `enabled = false`, means no TCP listener at all. When enabled, `bind` must
  name one interface address — a `0.0.0.0`/`::` wildcard is a load-time
  refusal, not a warning — because the security model below depends on
  reaching the listener only through the private network. The default port
  7636 is unassigned in the IANA registry and away from Otter's documented
  services (sshd on TCP 22 is the only one; the panel serves a local unix
  socket), so nothing races it on an Otter server.
- **Every TCP request must carry a bearer token.** The token lives in a file
  — `server.token` under the state root unless `token_file` names another —
  mode 0600. A file that is missing is generated at first enable: 32 random
  bytes as hex, written 0600 from birth through a temp file and a rename,
  and never printed, logged or served; the window's connect flow reads it
  from the file. A file that is empty, or readable by other users, refuses
  the listener instead of weakening it, and the daemon still serves its unix
  socket — a failed listener is a named line in the daemon log, never a
  silent 500. The comparison is constant-time, the refusal is a bare
  `401 {"error":"unauthorized"}` before any route runs, and the token is
  never part of the response, the log or the store.
- **The daemon prints where it listens.** On start the log carries
  `monkeyd remote listener on <addr>`; the unix socket's line is unchanged.
  `port = 0` lets the OS pick a port for one-off runs, and the doctor warns
  on it: a fixed port keeps Otter's port-scoped tailnet ACL grant stable
  across restarts.

**The security boundary, honestly.** The wire between a remote window and the
listener is plain HTTP with a bearer token. That is accepted **only** on a
private network — the tailnet or a LAN — never on the public internet. On an
Otter server the host firewall stays closed by design: the model is the
tailnet ACL over machine tags (a port-scoped grant such as *src
`tag:raft-client` → dst `tag:raft-server` tcp/7636*), the token on the wire,
and a named bind address are three independent gates. On a path beyond that
boundary, plain HTTP exposes the token and the JSON to anyone on it: do not
expose the listener publicly. TLS is deliberately **future work** — not built,
not implied by anything here; the interim rule is the private network.

**The stopgap while a window's remote connect is not built yet** is one SSH
command, no Monkey code: forward the daemon's socket and point a client at
the forwarded path.

```sh
ssh -L /tmp/monkey-remote/monkey.sock:/var/lib/otter/monkey/monkey.sock otter-server
monkeyd --state /tmp/monkey-remote home     # the CLI drives the server daemon
```

The MCP server takes the same path (`monkeyd --state /tmp/monkey-remote mcp`)
and talks to the forwarded socket without ever opening a store.

**What the doctor says** (`monkeyd doctor` and `GET /doctor`, one source):
the `remote listener` check reports the state — *disabled* (skipped: the
opt-in is not set), *listening on `<addr>`, a bearer token is required*
(probed without a token; the 401 is the healthy answer), *answered without a
token* / *nothing answers* (failures), or *enabled with `port = 0`* (warned,
not probed, with the fix named) — and the `server token` check reports the
token file's presence and mode, metadata only. No check ever reads or prints
the token bytes.

## External agents: `monkeyd mcp`

`monkeyd --state DIR mcp` is a Model Context Protocol server on stdio, with
newline-delimited JSON-RPC 2.0 in and out. It is a thin typed adapter over the same
daemon socket the CLI talks to: each tool validates its arguments and sends
exactly one request through `monkeyd::client::Client` to `<state>/monkey.sock`,
then returns the daemon's answer. It derives the socket path without opening the
store, so it never creates or upgrades a state root; it owns no state, opens no
port, needs no account or token, reimplements no rule, and never starts, stops or
configures the daemon.

Registration is one client entry:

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

The server negotiates the MCP handshake (revisions `2025-11-25`, `2025-06-18`,
`2025-03-26`, `2024-11-05`, plus the stateless `2026-07-28` revision carried in
`_meta`) and exposes `tools/list` and `tools/call`. Every result carries the MCP
`content` text rendering, `structuredContent` with the daemon's JSON, and
`isError`; an unknown tool or invalid argument is a `-32602` protocol error before
the daemon is asked. Daemon failures return `isError: true` with
`structuredContent.error = { type, status, message }`, where `type` includes
`daemon_not_running`, `invalid_request`, `not_found`, `conflict`, `gone`,
`store_failed`, `upstream_failed`, `not_configured`, `daemon_io_error` and
`daemon_protocol_error`. A missing daemon is `daemon_not_running` naming the
socket and the command to start it.

The 45 tools are grouped by noun:

- **projects (3):** `projects_list`, `projects_create`, `projects_get`.
- **issues (8):** `issues_file`, `issues_update`, `issues_list`, `issues_get`,
  `issues_set_status`, `issues_assign`, `issues_link_pull`, `issues_comment`.
  Issues carry optional `priority`, `labels` and explicit PR/dispatch/thread
  links, and their payloads expose linked `pulls`, `dispatches` and `threads`
  chips; `GET /issues` and the `/issues/:project/:issue` family address issues
  across projects while `/projects/:id/issues` stays as an alias.
- **bots (8):** `bots_list`, `bots_get`, `bots_rules`, `bots_threads`,
  `bots_threads_start`, `bots_thread_get`, `bots_thread_live`, `bots_say`.
- **dispatches (9):** `dispatches_file`, `dispatches_get`, `dispatches_list`,
  `dispatches_steer`, `dispatches_cancel`, `dispatches_land`, `dispatches_files`,
  `dispatches_diff`, `dispatches_evidence`.
- **pull requests (7):** `pulls_list`, `pr_get`, `pr_checks`, `pr_comments`,
  `pr_create`, `pr_comment`, `pr_edit`. They use the machine's `gh` login;
  `pulls_list` is the cross-project open/closed list backed by `GET /pulls`, and
  the six single-PR tools are also registered as `monkey.pr_*` omp host tools
  alongside the root-only `monkey.pr_list` host tool (a wrapper over the same
  cached `/pulls` listing service). No tool merges, marks ready or approves.
- **asks (3):** `asks_list`, `asks_answer`, `asks_decline`.
- **routines (3):** `routines_list`, `routines_create`, `routines_get`.
- **plans, read-only (2):** `plans_list`, `plans_get`.
- **home (1):** `home_get`.
- **activity (1):** `activity_get`, mirroring `GET /activity` (contract in
  `docs/activity.md`).

What is deliberately withheld: configuration and credential reads or writes
(`/bootstrap*`, `/config*`), daemon lifecycle (the server never starts or stops
`monkeyd`), bot creation and avatar routes (a bot is created only through its
proposal ask accepted with `asks_answer`), `AGENTS.md` writes
(`POST /bots/:id/agents`), plan writes/revisions/approvals/annotations (Plans are
retired; the two plan tools read only), and deletes of any state. There is no
tool-approval workflow: `dispatches_land` with `as: "apply"` or `"pull"` is the
only call that lands a settled dispatch, it is never a side effect of another
tool, and it never merges or marks a pull request ready. The PR tools never merge,
mark ready, approve or force-push either; `pr_create` is always a draft. `bots_say` blocks until
the engine turn settles; background work uses `dispatches_file`. The full tool
table, protocol details and a worked end-to-end workflow are in
[docs/mcp.md](mcp.md).

## The engine port and its adapters

`monkey-app` declares two adjacent ports. Both are implemented by an adapter
outside `monkey-app`; the uses cases choose *what* to run, the adapter translates
the engine's protocol.

### Sessions: `Engine` and `Session`

```rust
pub trait Engine: Send + Sync {
    fn open(&self, request: &SessionRequest<'_>) -> Result<Arc<dyn Session>, EngineError>;
}

pub trait Session: Send + Sync {
    fn prompt(&self, text: &str) -> Result<(), EngineError>;
    fn next(&self, wait: Duration) -> Result<Option<EngineEvent>, EngineError>;
    fn answer(&self, ask: &Id, value: &str) -> Result<(), EngineError>;
    fn decline(&self, ask: &Id) -> Result<(), EngineError>;
    fn cost(&self) -> Result<Option<Cost>, EngineError>;
    fn state(&self) -> Result<EngineState, EngineError>;
    fn park(&self);
}
```

`SessionRequest` carries the bot, the optional project folder, the thread and its
minted session id, and the assembled `Prompt` (rules as the system message, the
conversation as history). `EngineEvent` is the adapter-neutral vocabulary the turn
use case folds: `Started`, `TextDelta`, `ThinkingDelta`, `Text`, `ToolStarted`,
`ToolUpdate`, `Tool`, `Ask(AskDraft)`, `Subagents`, `Settled`, `Interrupted`,
`Failed`.

`open` on the same thread returns the same session (the thread's session id is the
store's identity). Opening a parked thread wakes it and the engine resumes its own
history.

### Background work: `Dispatcher` and `DispatchRun`

```rust
pub trait Dispatcher: Send + Sync {
    fn start(&self, request: &DispatchRequest<'_>) -> Result<Arc<dyn DispatchRun>, EngineError>;
    fn start_with_issue(
        &self,
        request: &DispatchRequest<'_>,
        issue: Option<&Issue>,
    ) -> Result<Arc<dyn DispatchRun>, EngineError>;
}

pub trait DispatchRun: Send + Sync {
    fn session(&self) -> String;
    fn next(&self, wait: Duration) -> Result<Option<DispatchEvent>, EngineError>;
    fn progress(&self) -> DispatchProgress;
    fn steer(&self, text: &str) -> Result<(), EngineError>;
    fn cancel(&self, reason: &str) -> Result<(), EngineError>;
    fn park(&self);
}
```

A dispatch is kept apart from a conversation because it is not one: it cannot ask
anyone mid-work or wait for a reply, has no transcript the person writes into,
and ends forever.
`DispatchEvent` reports progress, the spawned agent, a `Settled` event carrying the
typed `DispatchResult`, branch, artifact and cost, or `Failed`/`Cancelled`.

At turn assembly the app builds a roster from current bot and project records:
the root sees project bots, project bots see specialists, and specialists get no
roster. Entries contain identity, kind, charter and allowed project scope. Every
turn passes the rebuilt system prompt to `Engine::open`; adapters that keep a
cached session refresh it, reopening/resuming the engine child when their
process holds the prompt at spawn time.

A dispatch's handing thread identifies its parent; no additional parent field is
stored. A terminal dispatch is recorded in that conversation with its typed
result or failure reason, and reconciliation retries terminal reporting on
daemon restart. The app derives child reports added since the previous person
message and feeds them, once, as input ahead of the parent's next turn. Isolated
dispatch children and vendor engines expose no host tools, so a dispatch records
any genuinely unresolved decision or question — for the parent bot or the person
— in the typed result's `questions`, continues independent work, and yields its
normal typed result without waiting; this is a result contract, not a live
question channel. Conversational omp sessions can additionally call
`monkey.report_parent` for a dispatch owned by that bot, using status `stuck` or
`finished`, which records a report without pausing work.

#### Escalation ladder: child → parent → person

Parents answer children's questions from their own knowledge and context when
they can; only what needs the person reaches Home.

- **A `ChildQuestion` is read from the parent's thread**, never stored as a new
  record: the origin bot and dispatch/thread come from the durable parent-report
  entries already there. Its three sources are (1) a settled dispatch result's
  typed `questions`, (2) a `stuck` report recorded from a conversational child
  (including `monkey.report_parent`), and (3) an ask filed inside a child
  conversation, mirrored to the parent as a durable parent-report entry with the
  child thread as its work id and `question` as its state. The question's id is
  derived from the report entry and question text.
- **One automatic parent turn per question.** The daemon's parent-answer worker
  (a periodic worker like the routine scheduler, but it runs the turn itself
  instead of only appending a wake-up entry) finds pending child questions,
  atomically records a derived `parent-attempt` marker entry in the parent thread
  via `append_entry_once`, and runs one turn on the parent's main thread with
  the child's question and context. The parent answers with the existing tools
  (`monkey.dispatch`, `monkey.file_issue`, `monkey.comment_issue`, and so on)
  and its answer is recorded in the parent thread. A hard slot table allows at most one
  parent turn in flight per parent bot.
- **Escalation is the only path to the person.** If the parent turn asks a
  question back, fails, or times out, the daemon files one ask to the person in
  the root conversation with the original question, its dispatch/bot/thread
  provenance, and the parent's attempt attached. A question the parent answered
  never produces a person-facing ask; asks filed in child conversations stay out
  of `open_asks` and Home until they escalate. Prompt scenes for root, project
  and specialist bots state this responsibility and that children ask their
  parent, never the person directly.
- **Loop safety.** One attempt per question is enforced by the durable attempt
  marker (no retries, including after a failed answer); an attempt a previous
  daemon left without an outcome is escalated at boot through
  `reconcile_parent_answers` instead of re-run; one parent turn per parent is
  enforced by `ParentSlots`; escalation ask and outcome ids are derived from the
  question id, so retries or concurrent workers cannot duplicate them.

### Adapters today

- **`monkey-omp` (`OmpEngine`, `OmpDispatcher`)** is the default engine adapter. It
  spawns `omp --mode rpc` per awake thread, sends commands as newline-delimited JSON,
  and reads responses and events back. The process is started with:
  - `--model` pinned from `[engine]` (a `provider/model-id` never left to a default);
  - `--approval-mode yolo`, `--no-extensions`, and the daemon-written law overlay
    `engine/omp/monkey-law.yml` (telemetry and memory off, built-in providers
    disabled, task isolation on; it does not restrict bash commands by pattern);
  - `PI_CODING_AGENT_DIR` set to the state-root agent dir, telemetry export off, and
    only `HOME`, `TZ` and a minimal `PATH` kept from the environment;
  - the model credential read from a 0600 file and exported under the environment
    variable `models.yml` names for the provider(s). It is never in argv or a log.

  An approval dialog (`approval: true`) from omp is answered with the engine's
  allow choice (`Approve Once`, or `Approve` when the prompt offers no grants)
  rather than surfaced as an ask: Monkey has no tool-approval prompts and never
  denies a tool call for approval. A dispatch reader answers approval dialogs
  the same way and dismisses any other dialog. Other dialogs a session adapter
  can carry become `Ask`s; forms and unsupported dialogs are cancelled. Asks
  record questions only, not permissions, and the wire carries no approval flag.

  Sessions are parked after 15 minutes idle; their conversations remain on disk and
  the next open resumes with `--resume <session-id>`. The daemon projects each bot
  into `engine/omp/agents/<bot-id>.md` (kind scene, charter, bot `AGENTS.md`, rules)
  and rewrites the definitions on boot and whenever a bot changes, so a dispatch can
  name the bot as an omp agent.

  omp sessions are given host tools registered over the engine RPC:
  `monkey.dispatch`, `monkey.file_issue`, `monkey.comment_issue`,
  `monkey.propose_bot`, `monkey.report_parent`, `monkey.status_snapshot`,
  `monkey.pr_list`, `monkey.submit_root_answer`, and the existing
  `monkey.pr_get`, `monkey.pr_checks`, `monkey.pr_comments`, `monkey.pr_create`,
  `monkey.pr_comment` and `monkey.pr_edit` tools. The handler lives in `monkeyd::engine` and calls the
  same use cases and dispatch registry as the HTTP routes, binding the handing
  thread from the session rather than trusting a model-supplied id. The
  root-only tools check that the calling thread belongs to the root bot (issues
  are filed by the root from the person's ask; proposals cite the root thread;
  status snapshots and pull lists are root reads); `comment_issue` comments as
  the bot that owns the thread. `report_parent` identifies the work by dispatch
  id and uses the handing thread as its destination; it does not accept a
  model-selected parent.

  `monkey.status_snapshot` builds a bounded, typed, read-only projection in
  `monkey_app::status` from persisted projects, open issues (or one explicit
  issue), linked dispatches with typed results/findings/evidence, issue
  comments and recorded pull request references, scoped to a project, an
  explicit issue, or a bounded all-project overview. It returns qualified issue
  ids, title/status/assignee, recorded dispatch state and result facts, source
  ids and observation times, caps, omissions and per-section errors. Remaining
  work is explicitly `unknown` and never inferred from status or dispatch state;
  it makes no live bot query, outreach, model call, GitHub or `gh` fetch, and
  state reads that fail stay visible as errors or unknown counts instead of
  collapsing to `none`. `monkey.pr_list` wraps the existing
  `monkeyd::pull_list::list` service and its shared 30-second per-repository
  cache behind a root-only host tool: it lists every open PR in the selected
  project origins, including unlinked PRs, and returns per-repo readable/error
  rows, counts, bounds, `cached`, `fetched_at`, at-limit/unreadable omissions
  and a detail-read policy. It adds no second GitHub implementation, no new
  HTTP/MCP route and no PR write. `prompts/root.md` names every registered host
  tool, distinguishes a recorded snapshot from bot outreach (no root-to-bot
  status query exists here), directs `file_issue` to check the scoped existing
  issue list first and claim success only after the tool returns, and requires
  honest progress and partial-failure wording. `monkey.submit_root_answer` is
  the optional default-off structured annotation path for a settled root person
  turn: it validates presented briefing refs and navigation-only actions in the
  app, stages one candidate per turn generation, and appends it only on
  settlement (see `docs/root-answer.md`). Host tool names are exposed by
  `monkey_omp::host_tools()` so prompt/registration alignment is tested.

  `OmpDispatcher` writes `engine/omp/monkey-dispatch.yml` with
  `task.isolation.merge: branch` and `task.isolation.apply: false`. A dispatch is
  run by a throwaway harness omp session in the project's git root whose one turn
  calls the `task` tool once, with a strict output schema and `isolated: true`, and
  whose child is the bot's projected agent definition. The reader watches the
  engine frames for the spawned agent, the yielded result, the worktree branch and
  the agent's artifact and cost, and fails the dispatch if the harness spawns the
  wrong agent or yields no valid result. The RPC host tools are registered on
  conversational sessions, not on the throwaway harness or its isolated task
  child. In particular, `monkey.report_parent` is not available inside a running
  omp dispatch; a live child-to-parent tool bridge is not yet built. Dispatches
  must still yield their typed result rather than waiting on a hidden gate.
- **`monkey-claude` (`ClaudeEngine`, `ClaudeDispatcher`)** drives Claude Code as a
  subprocess: one `claude -p --input-format stream-json --output-format stream-json
  --verbose --include-partial-messages` child per awake thread, with
  `--permission-mode bypassPermissions --permission-prompts none`, optional
  `--model`, `--session-id <uuid>` on the first turn and `--resume <uuid>` after
  park or restart, and `--append-system-prompt` for the bot's rules. It maps
  `system/init`, partial text/thinking deltas, assistant `text`/`thinking`/`tool_use`
  blocks, `user` `tool_result` blocks and the final `result` (text,
  `structured_output`, `total_cost_usd`, usage) onto Monkey's events. Its probe is
  `claude --version` (minimum 2.1.259) plus `claude auth status`. The child gets a
  curated environment (home, shell basics, `CLAUDE_CONFIG_DIR`; never an API key).
  `ClaudeDispatcher` creates a worktree at `engine/claude/worktrees/<dispatch-id>`
  on branch `monkey/dispatch-<id>` from the project HEAD, passes the result schema
  with `--json-schema`, commits the worktree, derives `changed` from git, writes
  the final message to `engine/claude/dispatches/<dispatch-id>/report.md`, and can
  steer a queued message through stdin. It has no ask-the-person, subagent roster
  or host tools.
- **`monkey-codex` (`CodexEngine`, `CodexDispatcher`)** drives Codex CLI as
  `codex exec --json --dangerously-bypass-approvals-and-sandbox --skip-git-repo-check
  [--model <m>] -` with the prompt on stdin: one process per turn, resumed on the
  next turn with `codex exec [options] resume <thread-id> -` using the `thread_id`
  from `thread.started` (stored under `engine/codex/sessions/<thread-session>.thread`).
  It maps `turn.started` to `Started`, `reasoning` items to `ThinkingDelta`,
  `command_execution` / `file_change` / `mcp_tool_call` / `web_search` / `tool_call`
  items to tool rows, `agent_message` items to `Text`, and `turn.completed` /
  `turn.failed` / `error` to `Settled` / `Failed`; usage carries tokens, not
  dollars, so a session reports no dollar cost and a dispatch reports `cost: None`.
  Codex has no system-prompt flag, so the bot's rules are carried as a leading block
  in each prompt. The probe is `codex --version` (minimum 0.172.0) plus
  `codex login status` (exit 0 when signed in). The child gets a curated environment
  (home, shell basics, `CODEX_HOME`; never `OPENAI_API_KEY` or `CODEX_API_KEY`).
  `CodexDispatcher` creates a worktree at `engine/codex/worktrees/<dispatch-id>` on
  branch `monkey/dispatch-<id>` from the project HEAD, writes Monkey's schema to
  `engine/codex/dispatches/<dispatch-id>/schema.json` and passes `--output-schema`,
  commits the worktree, derives `changed` from git, writes the final message to
  `report.md`, parses the terminal JSON with the changed+report fallback, and
  refuses mid-turn steering with `EngineError::Unsupported` because `codex exec`
  cannot steer.
- **`ModelEngine` (in `monkeyd::engine`)** is the plain-endpoint fallback behind
  the same `Engine` port when `[engine]` is absent. Each turn makes one
  OpenAI-compatible chat-completions call. It has no tools, no asks and no
  dispatcher; it exists so the store, routes and window see one engine shape.
- **`monkey-grok` (`GrokEngine`, `GrokDispatcher`)** drives Grok Build as a subprocess:
  one `grok --no-auto-update --always-approve --output-format streaming-json
  [--model <m>] [--resume <id>] [--rules <system>] --prompt-file <path>` child per
  turn, with the prompt written to a private temp file (Grok headless does not read
  stdin). It resumes on the next turn with `--resume <session-id>` using the
  `sessionId` from the previous `end` event (stored under
  `engine/grok/sessions/<thread-session>.session`). It maps `thought` chunks to
  `ThinkingDelta`, `text` chunks to `TextDelta` with the accumulated response text
  flushed as `Text` at each `usage` response boundary (or at `end`), `tool_call` /
  `tool_call_update` to `ToolStarted`, `ToolUpdate` and `Tool`, and `end` /
  `error` to `Settled` / `Failed`; `end` spend (`total_cost_usd` when the server
  reported a complete cost) feeds session cost and dispatch `cost`, else `None`. The
  probe is `grok --version` (minimum 1.0.0) only: Grok Build documents no sign-in
  status command, so `ok` means installed and compatible, the detail says sign-in is
  checked by the CLI at run time, and a signed-out run fails with the CLI's own error
  text. The child gets a curated environment (home, shell basics, `GROK_HOME`; never
  `XAI_API_KEY`). `GrokDispatcher` creates a worktree at `engine/grok/worktrees/<dispatch-id>`
  on branch `monkey/dispatch-<id>` from the project head, relies on Monkey's terminal
  contract in the prompt plus the parser (no schema flag; `--json-schema` exists in
  the CLI source but implies non-streaming `json` output), commits the worktree,
  derives `changed` from git, writes the final message to
  `engine/grok/dispatches/<dispatch-id>/report.md` with the changed+report fallback,
  and refuses mid-turn steering with `EngineError::Unsupported` because headless
  `grok` runs one prompt per process.
- Claude Code, Codex CLI and Grok Build are exercised in tests against fake CLI scripts
  over stdio. No vendor CLI is installed on otter-client, so none of the three
  adapters has been run against a real vendor binary yet.

### Per-engine settings

Each entry in `engine.engines[]` carries a `settings` object, and
`POST /config/engine/settings` (alias `POST /bootstrap/engine/settings`) saves
one kind's settings into `[engine]`: a field the request leaves out keeps its
value, `null` clears it. The settings each engine supports:

- **omp**: the model selector (`provider/model-id`, required — the managed
  endpoint also writes it, through the existing `POST /config/engine`), the
  extra overlay, and its agent directory, which must live inside the state
  root. Its settings also report whether the key file is present and its mode
  is 0600 — never the key's path beyond what `/config` already exposes, and
  never its bytes.
- **claude-code, codex, grok-build**: the extra overlay only. A CLI's state
  directory is the adapter's own; it does not take a model from this route, and
  it never holds a key for the daemon.

A save persists even when the kind's binary is missing — availability is the
picker's typed state. Posting a kind other than the one stored selects it, the
same rule the kind route applies. Typed refusals: `invalid_kind`,
`not_a_setting_for_kind`, `overlay_not_found`, `overlay_unreadable`,
`agent_dir_outside_state_root`, `model_required`.

## State root layout

One directory holds all durable state. The default is `$MONKEY_STATE`, else
`$XDG_DATA_HOME/monkey`, else `~/.local/share/monkey`; `--state DIR` overrides.
The daemon creates the root mode 0700 and the socket mode 0600.

```text
<state>/
  config.toml                 [model], [engine], optional [route] and [image]; never a key
  model.key                   the model credential, mode 0600 by default
  image.key                   the optional image endpoint's credential, mode 0600
  monkey.sock                 the daemon's unix socket, mode 0600
  bots/<id>/
    bot.toml                  id, name, kind, charter, engine tunables
    avatar.toml               current avatar record and what made it
    avatar.png                the avatar bytes (optional)
    rules.md                  the bot's own rules, read fresh each turn
    notes.md                  the bot's notes, read fresh each turn
    AGENTS.md                 the person's rules for this bot, read fresh each turn
    catch-up.md               what changed, composed from durable facts
    threads/<id>/
      thread.toml             thread record and its fixed session id
      transcript.jsonl        one entry per line, append-only
      cost.toml               what the engine last reported for the thread
    asks/<id>.toml            asks for threads that live under this bot
    proposals/<id>.toml       the root bot's suggested specialists
  projects/<id>/
    project.toml              version 2: id, name, roots, created, bots allowed
    project.toml.v1           preserved old file after an in-place upgrade
    crew.md                   rules every thread in the project reads
    threads/<id>/thread.toml, transcript.jsonl, cost.toml
    asks/<id>.toml            asks for threads that live under this project
    issues/<id>.toml
    routines/<name>.toml
    plans/<id>/plan.toml, v1.md, v2.md, ..., annotations.jsonl   # legacy record
  dispatches/<id>.toml        record, state, typed result, evidence, branch, handles, cost
  dispatches/<id>/evidence/   captured before/after image artifacts (10 MiB per file, 50 MiB total)
  engine/omp/
    models.yml                providers, model ids, the apiKey env var name
    agents/<bot-id>.md        projected omp agent definitions
    monkey-law.yml            daemon-written process law overlay
    monkey-dispatch.yml       daemon-written worktree overlay
    sessions/...              omp's own session transcripts
  engine/claude/
    sessions/<uuid>.started   session marker
    dispatches/<id>/report.md dispatch report artifact
    worktrees/<id>/           Claude dispatch worktrees
  engine/codex/
    sessions/<uuid>.thread    Codex thread id for resume
    dispatches/<id>/schema.json, report.md
    worktrees/<id>/           Codex dispatch worktrees
  engine/grok/
    sessions/<uuid>.session   Grok Build session id for resume
    dispatches/<id>/report.md dispatch report artifact
    worktrees/<id>/           Grok Build dispatch worktrees
  engine/managed/             onboarding's provider projections (models.yml and
                              preserved config/sessions links)
```

A project has its threads under its own folder; a bot's projectless threads live
under the bot's folder. The store finds a thread by `thread.toml` under the bot or
under a project, so a thread's owning bot and project are explicit in its record
rather than inferred from a path. A project's `AGENTS.md` is never copied into the
state root — it stays in the project folder and is injected fresh on every turn. A
bot's own `AGENTS.md` lives in the bot folder and is created empty; an existing file
is never overwritten by bot creation.

Password/key rules apply throughout: key files are refused if other users can read
them, are never written into `config.toml`, never printed, and never enter the
window. The optional `[image]` endpoint has its own key file (`image.key` by
default), never the engine's or the model's.

## How a dispatch runs in a worktree

A dispatch is the path from "a bot hands work to a bot" to "a branch the person can
choose to land". The record is the truth; the engine handles are references kept
alongside it.

1. **Filing.** `POST /dispatches` (or the root bot's `monkey.dispatch` host tool)
   calls `file_dispatch_linked`. The bot must be allowed to act in the project
   (`Bot::may_act_in`). If an issue id is given, the issue is assigned to the
   executing bot, moved to `in_progress`, and tied to the dispatch. A dispatch
   record is written at `dispatches/<id>.toml` in `queued`, with the handing thread
   as provenance when one was named.
2. **Starting.** The dispatch registry (`monkeyd::dispatch::Dispatches`) spawns a
   driver thread and calls `Dispatcher::start_with_issue`. It journals the start in
   the executing bot's own thread — the thread in the project when it has one, else
   its first, else a newly started conversation (a thread already named on the
   dispatch that the executing bot owns is reused): the assignment as a person-role
   entry carrying the work id, then a system entry with work state `queued`. The
   record moves to `running`.
3. **Choosing the project root.** `OmpDispatcher` picks the project's first root
   that exists and contains `.git`. A dispatch needs a git repository because its
   isolation is a worktree; without one it fails with that reason before spawning.
4. **The harness session.** The adapter starts a throwaway `omp --mode rpc` child
   with a new session id in the project root, the same process laws and the
   `monkey-dispatch.yml` overlay, and a harness system prompt. The harness is told
   its only job is one `task` tool call: copy the JSON task batch into it
   unchanged, wait for the result, then reply `done`. The batch contains:
   - context naming the executing bot, the project folder, that no one is present
     mid-work and any genuinely unresolved decision or question for the parent or
     person belongs in the result's `questions` while the child continues
     independent work, the bot's rules, and — when the dispatch is tied to an
     issue — the issue's persisted title and description as context, not
     permission;
   - one task item named after the dispatch id, whose agent is the bot's id (the
     projected definition at `engine/omp/agents/<bot-id>.md`), whose `task` is the
     person's assignment plus the required yield contract, with the strict
     `outputSchema` matching `DispatchResult` and `isolated: true`.
5. **Isolation.** `task.isolation` is enabled, `merge: branch`, `apply: false`.
   omp creates a worktree and branch for the task. The child agent edits, runs and
   commits there; nothing is written to the person's project working tree. A
   settled dispatch's `branch` is recorded only when the engine reports one (it
   changed something), normally `omp/task/<dispatch id>`.
6. **The typed result.** The child yields `summary` (required), `changed`,
   `findings`, `questions` (any genuinely unresolved decision or question for its
   parent bot or the person; it continues independent work and yields without
   waiting), `report` and optional `evidence`. An evidence item has
   `kind` (`image_before`, `image_after`, `diagram_before`, `diagram_after`,
   `proof_before`, `proof_after`), `label`, and either a `path` relative to the
   private evidence staging directory (images) or inline `content` (mermaid diagrams and
   proof excerpts). All four adapters carry the same evidence contract (strict
   schema for omp/Claude/Codex, prompt plus parser for Grok) and refuse unknown
   kinds or traversal paths. Every dispatch prompt asks for before/after evidence
   when the work type calls for it; absent evidence is not an error. The adapter's
   reader accepts a yield frame as the result even if the task delivery frame is
   absent, checks the spawned agent is the requested bot, and rejects a result
   without a summary. The record stores the result plus the engine's handles:
   session, subagent id, session file, branch, artifact path and per-spawn dollar
   cost.
7. **Settling.** Before `drive_dispatch` writes the terminal state (`settled`,
   `failed` or `cancelled`) through the store's compare-and-set
   (`save_live_dispatch`) so a late frame cannot walk back a cancellation, the
   daemon's staged run intercepts the settled event. Each dispatch receives a
   freshly created private temporary directory and guidance to copy images there
   before yielding; the daemon copies only the declared relative names from that
   directory into `dispatches/<id>/evidence/` and rewrites their paths. A file
   left only in a worktree or branch is not recovered. Files over 10 MiB, a total over
   50 MiB, and artifacts absent from staging are not dropped
   silently: each becomes a typed `note` item with the same label and a
   `truncated:` or `missing:` reason. Descriptor-relative access refuses symlinks
   in source and destination components. The run owns its staging directory and
   attempts to clean it when it ends; an abrupt daemon exit can leave temporary directories
   behind. A cancel writes `cancelled` before
   stopping the engine. A daemon that stops while a dispatch is running fails it
   at next boot (`reconcile_dispatches`) and reconciles journal rows; it is never
   left looking alive.
8. **Questions go to the parent first.** On settlement, the typed result's
   `questions` (any genuinely unresolved decision or question for the parent or
   person) are read as child questions from the durable parent report: in the
   handing thread when the dispatch named one, else mirrored once by the daemon
   into the executing bot's parent thread (project bot to the root thread,
   specialist to its project bot's thread). The parent gets one automatic answer
   attempt; only a question it cannot answer escalates to the person as a root
   ask. The settled dispatch does not resume after an answer; follow-up work is a
   new dispatch. A dispatch without questions and without a handing thread is not
   mirrored. Journal entries
   carrying the work id and state are appended to the executing bot's own thread
   (the project thread if it has one, else its first, else a newly started
   conversation). While it runs, the executing bot's
   `/live` route carries the work stream (text, tools) under `works`, and the
   dispatch record with its progress is listed on the handing thread's `/live` and
   `/home`. The child's whole session transcript is not copied into the store.
9. **Settle moves the issue and opens a draft.** When a dispatch tied to an
   issue settles without questions, the issue moves to In review (`Issue::
   begin_review`: never off Done or Canceled) in the same once-only step as its
   terminal issue comment, so restarts and reconciliation never move it twice.
   When a dispatch settles with a non-empty `changed` set, even with questions, the
   daemon's driving thread calls `settle_dispatch_changes`, which pushes the
   branch and opens a **draft** pull request through the same landing port as
   the person's own routes (reusing an already-open draft), records it on the
   dispatch (`pull`), links it on the issue (`pull_request`), and journals a
   `pull_opened` entry in the executing bot's thread. A refused push, a missing
   repository under the roots or unauthenticated `gh` degrades: the settle
   stands, `pull` stays null and the typed reason is journalled as `pull_refused`;
   the retry belongs to the person. Neither the settle-time path nor a person
   route ever marks a PR ready, merges or approves.
10. **Landing routes.** The branch stays. `POST /dispatches/:id/apply`
   checks the dispatch is settled and not applied, finds the branch's changed paths
   against its merge base with `HEAD`, refuses if any of those paths are dirty in
   the project, and copies the changes with `git restore --source <branch>
   --worktree` (removing deletions) before marking the dispatch applied.
   `POST /dispatches/:id/pull` pushes the branch with the machine's existing
   credentials, ensures an issue (reusing the tied one or filing one from the
   instruction with a marker that prevents duplicates on retry), opens a **draft**
   pull request with `gh pr create --draft`, and records the URL and number. Neither
   route marks a PR ready or merges it. `GET /dispatches/:id/evidence` lists a
   dispatch's evidence (each item: `kind`, `label`, `size`, and `content` or the
   state-relative `path`); `/evidence/:index` reads one item (inline `content`, or
   `mime` and base64 for a file artifact); `/evidence/:index/raw` serves the file
   bytes. Evidence paths are validated to stay inside that dispatch's evidence
   directory. `GET /dispatches/:id/files` and `/diff` are
   read-only views of the same branch, capped at 512 KiB for a diff.
