# `GET /briefing` — grounded root briefing contract

Version 1. Additive, read-only JSON projection for the root bot's grounded
briefing over the daemon's HTTP API. It takes no query parameters, starts no
model call and no engine turn, makes **no GitHub or `gh` call**, and never
mutates state: it reads the same persisted facts as `home()` and `open_asks()`
(not `mission_home()`, which may write derived ask records).

A store read failure fails the route with the daemon's normal error response
(for example `500 {"error":"…"}`); it never returns an empty briefing in place
of readable state.

Contract tests: `crates/monkeyd/tests/briefing.rs`. The forked per-turn root
snapshot used by the optional typed root answer can add opaque `refs=[...]`
tokens on eligible host-tool turns; the `/briefing` JSON shape and the
no-ref snapshot used by digest and ordinary turns stay unchanged. See
`docs/root-answer.md`.

## Scope and non-fabrication

- Only persisted Monkey records are carried. No model-generated summary,
  suggestion or next step is included (`coverage.model_generated` says so);
  `suggestions` is not a field.
- No pull request state is claimed from a local link. Recorded links appear in
  `linked_pulls[]` with `status: "unknown"` and `fetched: false`; current
  state, draft flag and checks must be read through the daemon's existing
  pull routes: `GET /pulls` lists from a 30-second per-repo TTL cache with
  `cached`, `fetched_at` and per-repo `readable`/`error`, while
  `POST /pulls/get` and `POST /pulls/checks` perform separate direct reads and
  surface failures as route errors. This briefing does not check whether `gh`
  is installed, logged in or configured.
- Dispatch settlement is not equated with readiness or landing: a settled
  dispatch appears under `completed` with its typed result, evidence and
  recorded draft link; `applied` is the dispatch record's own flag. Settling
  does not mark changes applied, a pull request ready, or a pull request
  merged.
- No external issue tracker or communications integration is built or
  configured. `coverage.external_trackers` and `coverage.communications` say so
  separately from the supported GitHub pull routes; `Issue.external` is a
  reserved field and is not surfaced as connected work.
- Child routing is preserved: only root-owned open asks are person-addressed.
  Child-owned open asks are counted in `child_routing.open_child_asks` and stay
  out of `needs.asks`; an escalated ask filed on the root thread appears in
  `needs.asks` like any other root ask.
- Plans are not rendered or included. Live streaming turn progress remains on
  `/activity` and the thread live routes.

## Top-level shape

```json
{
  "briefing_version": 1,
  "generated_at": "2026-12-20T22:00:00.000Z",
  "root": { "bot": "01m…", "name": "Monkey", "catch_up": "…", "updated_at": "…" },
  "needs": { "asks": [], "proposals": [] },
  "child_routing": { "open_child_asks": 0, "note": "…" },
  "bots": [],
  "projects": [],
  "active_dispatches": [],
  "completed": [],
  "linked_pulls": [
    {
      "url": "https://github.com/acme/demo/pull/12",
      "repo": "acme/demo",
      "number": 12,
      "status": "unknown",
      "fetched": false,
      "valid_github_url": true
    }
  ],
  "coverage": {
    "state": { "status": "ok", "read_at": "…", "note": "…" },
    "github_pulls": {
      "availability": "via_daemon_pull_routes",
      "read_via_daemon": true,
      "read_in_briefing": false,
      "fetched": false,
      "auth_checked": false,
      "linked_refs": 1,
      "addressable_refs": 1,
      "unaddressable_refs": 0,
      "routes": {
        "list": "GET /pulls",
        "overview": "POST /pulls/get",
        "checks": "POST /pulls/checks"
      },
      "note": "…"
    },
    "external_trackers": { "available": false, "note": "…" },
    "communications": { "available": false, "note": "…" },
    "model_generated": { "included": false, "suggestions_included": false, "note": "…" },
    "limitations": ["…"]
  }
}
```

| field | meaning |
|---|---|
| `briefing_version` | `1` for this contract. |
| `generated_at` | RFC 3339 UTC with milliseconds, from the daemon clock when the request began. |
| `root` | the root bot (`bot`, `name`), its derived catch-up line and the stored catch-up timestamp, or `null`. |
| `needs.asks[]` | root-owned open person asks, oldest `at` first (the existing `/asks` shape: ask fields plus `bot`, `captain`, `project`, `thread` and any linked `proposal`). Child-owned asks are not included. |
| `needs.proposals[]` | the root bot's proposals, existing `proposal_json` shape. |
| `child_routing.open_child_asks` | count of open asks on non-root bot threads, routed to their parent bot and excluded from `needs.asks`. |
| `bots[]` | every bot, root first: `id`, `name`, `kind`, `is_root`, `catch_up`, `updated_at` and `threads[]` (`id`, `project`, `status`, `open_asks`, `unread`, `unread_count`). |
| `projects[]` | each project (`id`, `name`, `roots`), its open issues (`id`, `project`, `qualified_id`, `title`, `status`, `assignee`, `dispatch_running`, `pull_request`, `priority`, `labels`) and its `recently_completed` Done issues (home's 10-per-project cap, same row shape plus `project`, `project_name`, `qualified_id`). |
| `active_dispatches[]` | non-terminal (`queued`, `running`) dispatches, newest `at` first, at most 25, in the dispatch row shape below. |
| `completed[]` | settled dispatches, newest `at` first, at most 25, each `{ "dispatch": …, "issue": … }` where `issue` is the linked persisted issue snapshot or `null`. |
| `linked_pulls[]` | recorded pull request references from included issues and dispatches, deduplicated; never fetched and never given a PR state. |
| `coverage` | explicit source coverage, freshness, routes for current PR reads, and limitations. |

## Dispatch row

Both `active_dispatches[]` and `completed[].dispatch` use:

`id`, `bot`, `thread`, `project`, `assignment`, `state`, `at`, `duration_ms`,
`cost`, `branch`, `artifact`, `applied`, `issue`, `issue_qualified_id`,
`summary` (first line cut to 160 chars when a result exists), `reason`, `pull`,
and `result` (`null` until a typed result exists). `result` is
`{ summary, changed, findings, questions, report, evidence[] }`; `questions`
remain part of the typed result record and are not person-addressed asks by
themselves.

`pull` is the recorded link `{ url, number, repo }` from the dispatch record
(`repo` parsed from a valid GitHub URL, else `null`) or `null`. It records that
a draft pull was linked at settle time and carries no live PR state.

Each `result.evidence[]` entry is indexed and carries the existing evidence
shape (`kind`, `label`, `size`, plus `content` for inline text or `path` for a
captured file) with:

- `index`: position in the dispatch result's evidence list;
- `available`: `true` for inline text, and for file artifacts only when the
  captured file exists under the dispatch's evidence directory and was sized;
  a missing artifact keeps `size: null` and `available: false`;
- `url`: `/dispatches/{dispatch}/evidence/{index}`;
- `raw_url`: `/dispatches/{dispatch}/evidence/{index}/raw` for file artifacts,
  `null` for inline text.

The linked issue snapshot under `completed[].issue` carries `project`,
`project_name`, `id`, `qualified_id`, `title`, `status`, `assignee`,
`priority`, `labels`, `pull_request` and `completed_at`.

## `linked_pulls[]` and coverage

Recorded pull request URLs are collected from the briefing's included issues
(open, recently completed, and issues linked by completed dispatches) and from
`dispatch.pull` on included active and completed dispatches. Valid GitHub pull
request URLs are canonicalized and deduplicated; an unparseable recorded
reference is kept with its raw string, `repo: null`, `number: null` and
`valid_github_url: false`.

Each `linked_pulls[]` row has exactly:

| field | meaning |
|---|---|
| `url` | canonical GitHub pull request URL, or the raw recorded string when invalid. |
| `repo` | `owner/name` for a valid GitHub URL, else `null`. |
| `number` | pull request number for a valid GitHub URL, else `null`. |
| `status` | always `"unknown"`: no fetch was made by this route. |
| `fetched` | always `false`. |
| `valid_github_url` | whether the reference is addressable by the existing pull routes. |

No `title`, `state`, `draft`, `checks`, `error` or per-pull `fetched_at` is
present on these rows. The rows are derived from the briefing sections above;
there is no GitHub fetch cap because no fetch occurs.

`coverage.github_pulls` keeps GitHub PR availability and read coverage separate
from unavailable integrations:

- `availability` is `"via_daemon_pull_routes"`; `read_via_daemon: true` and
  `read_in_briefing: false`.
- `fetched` is always `false` and `auth_checked` is always `false`: this route
  makes no GitHub/`gh` call and never claims that machine `gh` authentication
  is configured. The existing pull routes handle failures in their own ways:
  `GET /pulls` keeps per-repo `readable`/`error` rows and per-repo freshness
  from its 30-second TTL cache, while `POST /pulls/get` and `POST /pulls/checks`
  are separate direct reads that surface install/login/read failures as route
  errors.
- `linked_refs`, `addressable_refs` and `unaddressable_refs` count the
  `linked_pulls[]` rows.
- `routes` names `GET /pulls`, `POST /pulls/get` and `POST /pulls/checks`.

`coverage.external_trackers.available` and `coverage.communications.available`
are `false`: no external issue tracker (Jira or otherwise) and no email/chat
integration is built or configured.

`coverage.state` says the persisted sections were read during this request and
reports `read_at` (equal to `generated_at`). There are no external reads inside
this route, so the only freshness stamp it owns is `generated_at`; current PR
freshness comes from the existing pull routes: `GET /pulls`'s `fetched_at` and
`cached` fields from its 30-second per-repo TTL cache, or each direct
`POST /pulls/get` / `POST /pulls/checks` read.
`coverage.limitations` lists the source gaps in plain words: no model-generated
summary/suggestions/next steps, no GitHub/`gh` call and unknown PR status, the
existing pull routes to use, settlement is not readiness/merge, child routing,
no external tracker/communications integration, no live streaming progress,
the list bounds, and unaddressable reference handling.

## Tests

`crates/monkeyd/tests/briefing.rs` covers:

- an empty daemon (well-formed empty sections, no fabricated suggestions, no
  GitHub calls, explicit GitHub/external/communications coverage);
- a populated daemon with root asks/proposals, child ask routing, open and Done
  issues, running and settled dispatches, typed result, inline/captured/missing
  evidence, deduplicated linked pull references with `status: "unknown"` and
  no PR-state fields, zero GitHub calls, and a full before/after state-tree
  comparison proving the route writes nothing;
- 26 recorded linked references returned without truncation or GitHub calls;
- an unaddressable recorded pull reference kept as unknown with
  `valid_github_url: false`;
- a corrupted store failing the route with an error instead of returning empty
  data.
