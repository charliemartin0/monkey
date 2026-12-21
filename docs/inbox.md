# `GET /bots/{id}/inbox` — per-bot inbox contract

Additive projection of persisted `Ask` records and settled `Dispatch` records
over the daemon's UNIX-socket HTTP API. It answers `200` with a JSON object for
a known bot and `404` for an unknown bot (never an empty inbox). Reading creates
no work queue and writes no state: open asks and unacknowledged completions are
projections of existing store records. The explicit acknowledgement route below
is the only write.

The route is scoped by the bot's **actual threads** (`store.threads()` filtered
by the bot) across every project, plus any threads the bot owns outside a
project. Membership in a project's `bots` roster alone does not add a row.
Only asks whose resolution is `open` are listed, oldest `at` first, with thread
id and then ask id as deterministic tie-breaks. Resolved asks (answered or
declined) disappear on the next read.

## Audience and actionability

| owning bot | `audience` | `actionable` | meaning |
|---|---|---|---|
| root bot | `"person"` | `true` | the ask is addressed to the person and can be answered via the existing ask routes |
| project or specialist bot | `"parent"` | `false` | the ask is addressed to the bot's parent, not the person; it is not person-answerable in this projection and stays out of `GET /asks` and Home until escalated |

When an ask belongs to a proposal on its owning bot, the row's `ask` object
also carries the existing `proposal` metadata (`ask_with_proposal` lookup and
`proposal_json` shape, identical to `/asks` rows): `id`, `pattern`, `name`,
`charter_draft`, `ask`, `state`, `bot`, `created_at` and `evidence`. It is
absent when no proposal links the ask. Root-owned proposal cards remain
answerable through the existing ask answer route; reading the inbox changes
nothing.

The existing `GET /asks` and answer/decline routes are unchanged.

## Completed dispatch items

`completions[]` lists settled dispatches whose `bot` is the route's bot, newest
`at` first with dispatch id ascending as the deterministic tie-break. A settled
dispatch appears only while no stored acknowledgement record matches its
current `revision`. Non-terminal, failed and cancelled dispatches are not
completions. The dispatch's recorded result, evidence and draft link are exposed
as a projection; acknowledgement never changes them.

Each row carries `bot`, `revision` and `dispatch`. `dispatch` uses the same row
shape as `GET /briefing`'s `completed[].dispatch`: `id`, `bot`, `thread`,
`project`, `assignment`, `state` (`"settled"`), `at`, `duration_ms`, `cost`,
`branch`, `artifact`, `applied`, `issue`, `issue_qualified_id`, `summary`,
`reason`, `pull` and `result`. `result` is `{summary, changed, findings,
questions, report, evidence[]}` with questions kept as the typed result record,
not copied into `asks`. Each evidence item carries `index`, `kind`, `label`,
`size`, `path` or `content`, `available`, `url` and `raw_url`, using local
captured-file availability only. `pull` is the recorded draft link
`{url, number, repo}` or `null`; it carries no fetched PR state, draft flag,
checks or merge state, and this route makes no GitHub or `gh` call.

`revision` is the dispatch record's monotonic, persisted content revision. The
store bumps it under its write lock whenever a durable dispatch write changes
any content field (a late draft link, a revised result or evidence, an issue
tie, an applied flag, and so on); identical content keeps the stored revision.
It is not a hash: an acknowledgement names one exact revision, and any later
content change surfaces again as a new revision. Legacy dispatch files without
a recorded revision read as revision `0` and start at `1` on their next content
change. Existing dispatch wire shapes are unchanged.

## Acknowledge a completion

`POST /bots/{id}/inbox/completions/{dispatch}/ack` with JSON
`{"revision": <integer from the completion row>}` records the person's explicit
acknowledgement of that exact observed completion revision. It answers `200`
with `{"bot", "dispatch", "revision", "acknowledged_at"}`. The same exact
revision retried is idempotent and returns the stored acknowledgement; once the
dispatch changes to a new revision and resurfacing is acknowledged, the newer
acknowledgement is recorded too. Each acknowledged revision stays on disk under
`bots/<bot>/dispatch-acks/<dispatch>-<revision>.toml` as audit evidence.

Acknowledging removes only that exact revision from the inbox projection. It
writes no dispatch, issue, pull request, ask, transcript or landing change and
never applies or merges anything; parent-routed questions and recorded evidence
remain untouched. It answers:

| status | when |
|---|---|
| `200` | recorded, or this exact revision was already acknowledged |
| `404` | unknown bot, unknown dispatch, or a dispatch owned by another bot |
| `409` | the dispatch is not settled, or the observed revision is stale; a stale request writes nothing and cannot hide newer content |
| `400` | the body is not a JSON object with a non-negative integer `revision` |

The existing `GET /asks` and answer/decline routes are unchanged.

## Wait for a change

`GET /bots/{id}/inbox/wait` is a bounded, loss-tolerant change hint. It returns
only a cursor, a reason and the effective timeout — never asks, completions or
other authoritative rows. `GET /bots/{id}/inbox` remains the sole truth; every
wait response is a reason to read it again.

Query parameters:

| parameter | meaning |
|---|---|
| `since` | optional opaque cursor from an earlier wait response. Omitted: return immediately with reason `handshake` and a fresh cursor. Malformed or empty: `400`. |
| `timeout_ms` | optional non-negative integer; default `8000`, clamped to `30000`. `0` checks once and returns. Empty or non-integer: `400`. |

A known bot answers `200` with:

```json
{"bot": "01m...", "cursor": "i1:...", "reason": "changed", "timeout_ms": 8000}
```

| reason | when |
|---|---|
| `handshake` | no `since`; establishes a cursor before the first inbox read |
| `changed` | this bot's generation advanced after `since` |
| `timeout` | the deadline elapsed without an observed advance; read the inbox anyway |
| `reset` | the cursor names another epoch, bot or an impossible future generation, including after a daemon restart |

An unknown bot is `404`. The route admits at most 128 concurrent waiting
requests; another wait that would actually block fails fast with `503` and a
retryable error instead of exhausting daemon threads.

### Client ordering

1. Call `GET /bots/{id}/inbox/wait` without `since` and keep the returned
   cursor `C`.
2. Read `GET /bots/{id}/inbox` for the authoritative snapshot.
3. Call `/inbox/wait?since=C` (a bounded socket read timeout must exceed
   `timeout_ms`). Replace `C` with the returned cursor, then read `/inbox` again
   after **every** response: `changed`, `reset`, `timeout` or `handshake`.

Acquiring the handshake cursor before the first inbox GET closes the race: a
write that lands between the handshake and the GET causes the next wait to
return `changed` (or `reset`), never to absorb the event silently. A client that
takes its cursor after reading the inbox can miss a write between the two.

### What wakes it and what does not

The store advances a bot's in-memory generation after the durable commit of a
relevant write: bot creation/update, thread creation/update for that bot, open
or resolved asks, proposal metadata, settled dispatch writes (including late
revision bumps), and a newly recorded completion acknowledgement. Queued,
running or failed dispatch writes, transcript appends, seen cursors, cost,
issues, projects, avatars, plans and routines do not wake it. Parent-addressed
child asks remain on the child bot's inbox and do not become root wakes; only
the existing parent routing and escalation writes touch another bot's inbox.

Generations and the per-process epoch are hints, not persisted state. A daemon
restart changes the epoch, so an old cursor returns `reset`; the persisted
inbox records are still read from `GET /inbox`. Direct out-of-band edits to the
state directory bypass these in-process marks and are observed only through a
`timeout` response followed by an authoritative GET. There is no reliable push
guarantee and no replay queue. A disconnected waiter is released early when the
transport detects the peer is gone; transport-level failure still requires the
client to reconnect, handshake again and re-read.

The current window does not yet call this route; Frontend integration is a
separate change. The existing window `/live` poll cadence is unchanged.

## Shape

```json
{
  "bot": "01m...",
  "kind": "root",
  "completions": [
    {
      "bot": "01m...",
      "revision": 7,
      "dispatch": {
        "id": "01m...",
        "bot": "01m...",
        "state": "settled",
        "pull": {"url": "https://github.com/acme/demo/pull/12", "number": 12, "repo": "acme/demo"},
        "result": {"summary": "Fixed the bug", "changed": [], "findings": [], "questions": [], "report": null, "evidence": []}
      }
    }
  ],
  "asks": [
    {
      "bot": "01m...",
      "thread": "01m...",
      "project": "01m...",
      "audience": "person",
      "actionable": true,
      "ask": {
        "id": "01m...",
        "at": "2026-12-20T12:00:00.000Z",
        "title": "Which branch?",
        "detail": null,
        "options": ["main", "release"],
        "resolution": "open",
        "answer": null,
        "answered_at": null,
        "declined_at": null
      }
    }
  ]
}
```

| field | type | meaning |
|---|---|---|
| `bot` | string | the bot id from the route. |
| `kind` | string | `root`, `project` or `specialist`. |
| `asks[]` | array | open ask rows, oldest first. |
| `asks[].bot` | string | owning bot id. |
| `asks[].thread` | string | owning thread id. |
| `asks[].project` | string or null | the thread's project, or null for a bot-level thread. |
| `asks[].audience` | string | `person` for root-owned asks, `parent` for child-owned asks. |
| `asks[].actionable` | bool | whether the person may answer the row (`true` only for root-owned asks). |
| `asks[].ask` | object | the existing ask JSON (`ask_json`), always with all fields present, plus the existing `proposal` metadata object when the ask is linked to a proposal on that bot. |
| `completions[]` | array | unacknowledged settled dispatch rows owned by this bot, newest `at` first. |
| `completions[].bot` | string | owning bot id (same as the route). |
| `completions[].revision` | integer | exact persisted content revision to send back when acknowledging. |
| `completions[].dispatch` | object | the briefing dispatch row: typed result, indexed evidence and recorded draft link only. |
