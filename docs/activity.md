# `GET /activity` — activity snapshot contract

Version 1. `GET /activity` is one read-only JSON snapshot over the daemon's
UNIX-socket HTTP API, meant to be the single ~1 s poll behind a status TUI
(Otter's server-role ratatui TUI). It takes no query parameters, changes no
state, and always answers `200` with a JSON object on a healthy daemon. More
fields may be added over time; clients ignore keys they do not know.

The MCP tool `activity_get` mirrors this route one-to-one (`get /activity`, no
arguments).

## Cost

A poll runs no `gh` subprocess and spawns no engine process. Every section is
translated from a projection the daemon already keeps:

- store reads over the state root (bots, thread metadata and unread counts,
  asks, dispatches, routines, issues, and thread transcripts for the
  child-question read model and routine wake entries);
- the in-memory `Live` projection for works in flight;
- the in-flight dispatch registry for active dispatch progress;
- engine states come from the daemon's shared `EngineRegistry`, whose probes
  are cached for 60 seconds, so a poll does not probe binaries. Only after the
  TTL expires does one poll do a probe round (the same registry dispatch
  routing uses).

The payload is bounded: at most 25 dispatches per bot, 25 routine records, 25
routine wakes, and home's cultivated list of at most 10 recently completed
issues per project. Transcript reads make the cost grow with stored history,
not with process spawns; there is no network or subprocess I/O on the path.

## Top-level shape

```json
{
  "snapshot_version": 1,
  "generated_at": "2026-12-19T14:00:00.000Z",
  "health": { "...": "see health" },
  "roster": { "bots": [] },
  "works": [],
  "dispatches": { "per_bot_limit": 25, "bots": [] },
  "questions": { "pending_child_questions": [], "open_escalations": [] },
  "asks": { "open": [] },
  "routines": {
    "run_history_stored": false,
    "note": "Routine records keep only last_run_ms; per-run history is not stored. Each row carries the last run and the next due time, and recent_wakes lists routine wake-up entries found in project threads (role routine, no work).",
    "limit": 25,
    "routines": [],
    "recent_wakes": []
  },
  "recently_completed": []
}
```

| key | meaning |
|---|---|
| `snapshot_version` | `1` for this contract. |
| `generated_at` | RFC 3339 UTC with milliseconds, from the daemon clock. |
| `health` | daemon version, uptime, live turn count and cached engine states. |
| `roster.bots` | every bot in roster order (root first) with kind and its threads. |
| `works` | every live turn in flight (conversation turns and dispatch works) with live progress. |
| `dispatches` | active and recent dispatches per bot, bounded per bot. |
| `questions` | pending parent-answer questions and open child escalations. |
| `asks.open` | open person asks with `answered_at`/`declined_at`. |
| `routines` | routine records with last-run state, plus recent routine wake entries; no per-run history is stored today (see `run_history_stored`). |
| `recently_completed` | flattened projects' cultivated Done lists, newest completion first. |

## `health`

| field | type | meaning |
|---|---|---|
| `version` | string | `monkeyd` package version. |
| `uptime_ms` | number | milliseconds since `monkeyd serve` started (the first snapshot call sets the start if no serve recorded it). |
| `started_at` | RFC 3339 string | the daemon clock time corresponding to `uptime_ms`. |
| `live_turns` | number | turns in the `Live` map right now (conversation turns plus dispatch works). |
| `engine.selected` | string or null | engine kind from `[engine]` in `config.toml`: `omp`, `claude-code`, `codex`, `grok-build`; `null` means no `[engine]` section (the plain model endpoint answers). |
| `engine.managed` | bool | whether `[engine]` carries its managed `base_url` (`is_managed`). |
| `engine.omp_version_status` | string | `ok`, `missing`, `incompatible`, `timeout`, `error` or `unchecked` (no omp binding). |
| `engine.probe_ttl_secs` | number | `60`: the cached probe TTL. |
| `engine.config_error` | string or null | `EngineConfig::load` error, when `config.toml` does not parse. |
| `engine.states` | array | one entry per engine kind in `omp`, `claude-code`, `codex`, `grok-build` order. |

Each `engine.states[]` entry is the cached probe:

| field | type | meaning |
|---|---|---|
| `kind` | string | `omp`, `claude-code`, `codex`, `grok-build`. |
| `label` | string | display label (`omp`, `Claude Code`, `Codex CLI`, `Grok Build`). |
| `selected` | bool | whether this kind is `engine.selected`. |
| `status` | string | `ok`, `missing_binary`, `logged_out`, `not_supported`, `incompatible`, `timeout`, `error`, `unchecked`. |
| `version` | string or null | the engine's own version when probed. |
| `detail` | string or null | the engine's own detail words when it has any. |

## `roster`

```json
{
  "bots": [
    {
      "id": "01m...",
      "name": "Monkey",
      "kind": "root",
      "is_root": true,
      "threads": [
        {
          "id": "01m...",
          "project": null,
          "status": "working",
          "open_asks": 0,
          "unread": true,
          "unread_count": 2
        }
      ]
    }
  ]
}
```

- `kind` is `root`, `project` or `specialist`; bots are in roster order, root
  first.
- Each thread is one `home` thread row: `id`, `project` (id or null),
  `status`, `open_asks`, `unread`, `unread_count`.
- `status` is `working`, `waiting` or `idle`: `waiting` when the thread has at
  least one open ask, else `working` when its live view is unsettled, else
  `idle` (`live::activity`).

## `works[]`

One row per live turn in flight, including dispatch work. Empty when nothing
is running.

| field | type | meaning |
|---|---|---|
| `bot` | string | the bot that owns the turn. |
| `thread` | string | the thread it runs in. |
| `project` | string or null | the thread's project. |
| `status` | string | the thread's status (`working`, `waiting`, `idle`). |
| `kind` | string | `conversation` when `view.work` is null, else `dispatch`. |
| `view` | object | the live projection, identical to the `live` / `works[]` element of `GET /bots/:bot/threads/:thread/live`. |

`view` carries: `work` (dispatch id or null), `message_id`, `streaming`,
`settled`, `has_pending_async_work`, `context_percent`, `queued`, `text`,
`thinking`, `thinking_blocks` (`{ id, text, started_at, duration_ms }`),
`progress` (`{ steps, last_tool, last_activity }`), `tools` (`{ call, call_id,
name, summary, tail, lines, done, at, duration_ms, exit_code, status }`),
`started_at`. `tools[].status` is `"ok"`, `"failed"` or null; `duration_ms`
and `exit_code` are the engine's own figures, null when the engine did not
report them or the tool is still running.

## `dispatches`

```json
{
  "per_bot_limit": 25,
  "bots": [
    {
      "bot": "01m...",
      "name": "Project bot",
      "kind": "project",
      "total": 4,
      "active": [ { "...": "dispatch row" } ],
      "recent": [ { "...": "dispatch row" } ]
    }
  ]
}
```

- `bots` has one row per roster bot, in roster order, plus a row with
  `name: ""` and `kind: null` for any bot id that owns a dispatch but is not
  in the roster.
- `total` is every dispatch in the store for that bot before the cap.
- `active` holds non-terminal dispatches (`queued`, `running`), newest `at`
  first, at most 25.
- `recent` holds terminal dispatches (`settled`, `failed`, `cancelled`),
  newest `at` first, filling whatever budget remains of 25 after `active`.
  Hence `active.length + recent.length <= 25`.

Each dispatch row:

| field | type | meaning |
|---|---|---|
| `id` | string | dispatch id. |
| `bot`, `thread`, `project` | string / string / string or null | owner, handing thread, project. |
| `assignment` | string | the instruction. |
| `state` | string | `queued`, `running`, `settled`, `failed`, `cancelled`. |
| `at` | RFC 3339 string | when it was filed. |
| `duration_ms` | number or null | elapsed ms to the terminal state; null while live or on legacy records. |
| `branch` | string or null | worktree branch. |
| `cost` | number or null | cost in US dollars, when recorded. |
| `summary` | string or null | the typed result's summary line (first line, cut to 160 chars); null while it has no result. |
| `reason` | string or null | failure or cancel reason. |
| `issue`, `issue_qualified_id` | string or null | linked issue and `"<project>/<issue>"`. |
| `applied` | bool | whether the dispatch was applied to the project tree. |
| `pull` | object or null | `{ "url", "number" }` of a pull opened from its branch. |
| `progress` | object or null | `{ "text", "tools": [{ "call", "name" }] }` from the in-process dispatch registry for a non-terminal dispatch; null when this daemon holds no run for it or it is terminal. |

The full typed result (changed, findings, questions, report, evidence) stays
on `GET /dispatches/:id`; the snapshot carries the summary line only.

## `questions`

```json
{
  "pending_child_questions": [
    {
      "id": "child-question-...",
      "parent_bot": "01m...",
      "parent_thread": "01m...",
      "origin_bot": "01m...",
      "dispatch": "01m...",
      "thread": null,
      "question": "Should I delete the tests?"
    }
  ],
  "open_escalations": [ { "...": "ask row" } ]
}
```

- `pending_child_questions` is the `ChildQuestion` read model's pending list:
  parent-visible questions with no parent-answer attempt marker on disk yet,
  in thread order. `dispatch` names the dispatch that carried the question
  when one did; `thread` names the child conversation when one did.
- `open_escalations` are the open asks whose id starts with
  `child-escalation-` (the escalation ask filed in the root thread when a
  parent could not answer). Each row has the same shape as an `asks.open`
  row; these asks also appear in `asks.open`.

## `asks.open[]`

Open person asks across the root bot's threads, oldest first, identical to a
row of `GET /asks` and `home_get`'s `needs.asks`:

`id`, `at`, `title`, `detail`, `options`, `resolution` (`"open"` for every
row here), `answer`, `answered_at`, `declined_at`, `bot` (also mirrored as
`captain` for older readers), `project`, `thread`, and, when the ask carries
a bot proposal, `proposal` (`id`, `pattern`, `name`, `charter_draft`, `ask`,
`state`, `bot`, `created_at`, `evidence[]`).

`answered_at` and `declined_at` are always present and null while the ask is
open. An answered or declined ask is not in this list.

## `routines`

Routine records keep only `last_run_ms` and `enabled` today; per-run history
is not stored, so `run_history_stored` is `false` and `note` says so. The
snapshot surfaces what exists:

| field | type | meaning |
|---|---|---|
| `run_history_stored` | bool | `false`: the daemon stores no per-run routine records. |
| `note` | string | the gap in one sentence. |
| `limit` | number | `25`: max routine rows and max wake rows. |
| `routines[]` | array | up to 25 routine records, newest `last_run_ms` first (never-run last). |
| `recent_wakes[]` | array | up to 25 routine wake-up entries from project threads, newest first. |

Each `routines[]` row: `project`, `project_name`, `name`, `prompt`,
`every_secs`, `enabled`, `due` (whether the routine is due now), `last_run_ms`
(number or null), `last_run_at` (RFC 3339 string or null), `next_run_ms`
(`last_run_ms + every_secs * 1000`, null until it has run).

Each `recent_wakes[]` row: `project`, `bot`, `thread`, `entry` (the transcript
entry id), `at`, `routine` (routine name when its prompt matches the thread
project's routine by prompt text, else null), `prompt` (the entry text).

## `recently_completed[]`

Home's cultivated list: each project's at most 10 newest `Done` issues,
flattened across projects and sorted by `completed_at` descending (ties and
legacy rows without a completion time last). Each row:

`project`, `project_name`, `qualified_id` (`"<project>/<issue>"`), `id`,
`title`, `status` (`"done"`), `assignee` (bot id or null), `pull_request`
(url or null), and `completed_at` (RFC 3339 string; omitted on a legacy Done
issue that never had a completion time). `Canceled` issues are not included.

## Testing against a fixture daemon

`crates/monkeyd/tests/activity.rs` spins the route over fixture state with no
engine or network:

- **Empty daemon**: a state root with only the root bot and its thread. The
  snapshot is well formed and every list is empty.
- **Populated daemon**: one project (project bot + thread) with an unread
  person entry, a streaming conversation turn (text, thinking block with
  `duration_ms`, a finished tool with `duration_ms`/`exit_code`/`status`), an
  active dispatch with live work progress in `works`, a settled dispatch with
  duration/branch/cost/summary, a failed dispatch, an open ask, an answered
  ask, an open `child-escalation-` ask, a pending child question,
  a fired routine with its wake entry, a Done issue and an open unassigned
  issue (verifying the poll writes no ask).
- **Bound test**: 30 settled dispatches for one bot yield `total: 30` and 25
  rows in `recent`.

For a live daemon with fake state, start `monkeyd --state DIR serve` on a
scratch state root and drive it through the same routes (`POST /projects`,
`POST /bots`, `POST /bots/:bot/threads/:thread/messages` with a fake engine, or
save records with `monkey-fs`), then poll `GET /activity` at `DIR/monkey.sock`.
