# Grounded assistant digest contract

Version 1. Additive backend contract for a bot's short, grounded digest card:
a typed model output (summary lines plus next-step suggestions) over one
bounded local snapshot, with every rendered citation and suggestion target
resolved in code against that snapshot. The raw routes (`GET /briefing`,
`GET /bots/{id}/inbox`, `GET /asks`, pull routes and thread reads) remain the
sole truth; the digest is a projection beside them and is always at least as
old as they are.

Contract tests: `crates/monkeyd/tests/digest.rs`. Use-case tests:
`crates/monkey-app/tests/use_cases.rs` (`digest_use_case_*`). Store tests:
`crates/monkey-fs/tests/state.rs` (`digest_record_*`).

## Routes

| route | meaning |
|---|---|
| `GET /bots/{id}/digest` | Read-only: the bot's current stored digest with on-the-fly `stale` and typed generation availability, or `{"digest": null, "generated": ...}`. Never calls a model, never fetches GitHub, writes nothing. A store failure fails the route (`500`), never an empty digest. |
| `POST /bots/{id}/digest` | Generate now. Optional JSON object body; `{"force": true}` (default `false`) re-runs even when the input fingerprint is unchanged. A malformed body is `400`. |

The root bot uses the same two routes with its bot id; its input scope is the
root briefing. There is no separate `/digest` route.

| status | when |
|---|---|
| `200` | generated and stored; input unchanged → stored record with `regenerated: false` and no model call; empty input → `{"status":"empty"}` with no model call and no record write |
| `404` | unknown bot |
| `400` | body present but not a JSON object / non-bool `force` |
| `409` | one generation for this bot is already in flight (one per state-root+bot; a second POST changes nothing) |
| `409` | no model endpoint configured (`[model]` base_url/model missing, key unreadable, or `[digest]` invalid) |
| `502` | model call failed (unreachable, refused, empty, oversized response, or invalid/unparseable answer) — nothing written, previous record survives untouched |
| `500` | store read/write failure |

Status order for `POST`: malformed body (`400`), unknown bot (`404`), in-flight
(`409`), unavailable endpoint (`409`), then empty/unchanged/generate. The
in-flight guard is a daemon-side mutex map keyed by state root and bot; no
scheduler, background generation, polling or queue exists.

## Record shape

A stored record is one current TOML file per bot:
`<state>/digests/<bot>/current.toml`, written write-then-rename so a reader
never sees a partial record. Getting and POST answers serialize these
always-present fields at the top level:

```json
{
  "digest_version": 1,
  "bot": "01m…",
  "kind": "root",
  "scope": "root",
  "generated_at": "2026-12-21T09:00:00.000Z",
  "input_at": "2026-12-21T08:59:57.000Z",
  "input_fingerprint": "sha256-hex",
  "regenerated": null,
  "lines": [
    { "kind": "attention", "text": "…", "refs": ["ask:01m…", "dispatch:01m…"] }
  ],
  "suggestions": [
    {
      "kind": "answer_ask",
      "target": { "ask": "01m…" },
      "title": "…",
      "detail": null,
      "refs": ["ask:01m…"]
    }
  ],
  "coverage": {
    "state": { "status": "ok", "read_at": "…" },
    "model": { "model": "…", "generated_ms": 4210 },
    "github_pulls": { "read": "cache_only", "cached_rows": 2, "unknown_refs": 3 },
    "dropped": { "lines": 1, "suggestions": 0, "unresolved_refs": 2, "kinds": ["fact"] },
    "limitations": ["…"]
  }
}
```

- `kind` is the bot's kind (`root`, `project`, `specialist`); `scope` is
  `root` only for the root bot's root-briefing input and `bot` for every other
  bot's inbox input.
- `lines[]`: 0–8 items, `kind` ∈ `attention | fact`, `text` ≤ 240 chars,
  `refs` 1–6 items. `suggestions[]`: 0–5 items, `title` ≤ 80 chars, `detail`
  ≤ 240 chars or `null`, `refs` 1–6. A record with no lines and no suggestions
  is never stored. There are no confidence, urgency, score or numeric ranking
  fields; ordering is the only ranking signal.
- `GET` adds `stale: "unchanged" | "changed"` (fresh bounded input fingerprint
  recomputed on the read; a hint only) and `generated: { available, note }`
  beside the record, with `regenerated: null`. `generated.available` is true
  when the `[model]` endpoint and key and `[digest]` section resolve; when
  false, `note` names why (for example `"no model endpoint configured"`).
- `POST` answers the stored record with `regenerated: true` (fresh model call)
  or `false` (same input fingerprint; stored record served, no call).
- When no record exists, `GET` answers `{"digest": null, "generated": …}` and
  writes nothing.

## Digest input and citation registry

`POST` renders a bounded text snapshot and keeps the structured registry it
rendered from, in one store read.

- **Root scope** (`scope: "root"`): identical data to #154's per-turn
  snapshot — the `GET /briefing` projection rendered by `prompt_snapshot`
  (8,000-char cap, `<<<UNTRUSTED_LOCAL_STATE_DATA>>>` fencing, caps and
  `shown/omitted` markers). When resident cached pull rows match recorded
  references, a `cached_pull_rows` section is appended inside the same fence
  and the header/footer wording accounts for it; with no cached rows the
  render is byte-identical to #154's snapshot.
- **Bot scope** (`scope: "bot"`, any non-root bot): a sibling renderer over
  `use_cases::bot_inbox` (open asks with `audience`/`actionable`, unacked
  completions with revisions, typed results and local evidence availability)
  plus the bot's projects' open issues, its non-terminal dispatches, its owned
  threads and its catch-up line. Same caps family: ≤ 6 asks, ≤ 6 completions,
  ≤ 6 projects, ≤ 5 open issues per project, ≤ 6 threads, ≤ 6 non-terminal
  dispatches, ≤ 4 evidence rows per completion, field cuts at 160 chars,
  whole snapshot 8,000 chars; every section names its record ids and its
  `shown/omitted` counts.
- **Pull enrichment, cache-only**: recorded pull refs rendered in the input
  are matched against a **peek** at `pull_list`'s resident 30-second TTL
  cache (`pull_list::peek_cached`): hit-only, never `load`, never a `gh`
  process, nothing fetched. A cold or expired entry contributes unknown
  status. Matched rows are listed in `cached_pull_rows`; `coverage.github_pulls`
  has `read: "cache_only"` with `cached_rows` (matched recorded refs) and
  `unknown_refs` (recorded refs without a cached row, including unaddressable
  refs). The prompt restates that settlement is not applied/readiness/merge.
- **Registry**: ids the rendered snapshot actually included —
  `ask:`, `dispatch:` (active and completed), `issue:` (qualified
  `project/issue` when qualified), `project:`, `bot:`, `thread:`,
  `pull:` (recorded canonical GitHub URLs), `pull_row:` (cached-peek repos).
  Nothing else is citable.

## Suggestion kinds and validation

| kind | target | validates only when | existing route the card links to |
|---|---|---|---|
| `answer_ask` | `{"ask": id}` | ask is in the input and actionable (root-owned, open) | `POST /asks/{id}/answer` |
| `decline_ask` | `{"ask": id}` | same | `POST /asks/{id}/decline` |
| `ack_completion` | `{"dispatch": id}` | dispatch is an unacked settled completion in the input | `POST /bots/{bot}/inbox/completions/{d}/ack` with the fresh inbox row's current revision at click time |
| `read_result` | `{"dispatch": id}` | dispatch in the input has a typed result | evidence URLs under `/dispatches/{d}/evidence/…` |
| `check_pull` | `{"pull": url}` | url is a recorded canonical ref in the input | `POST /pulls/get` / `POST /pulls/checks` |
| `open_thread` | `{"thread": id}` | thread belongs to the bot and is in the input | thread read route / window navigation |

Validation is enforced in code, never repaired or guessed:

1. **Strict parse**: the answer must be exactly one JSON object with `lines`
   and `suggestions` arrays; wrong types, missing required fields (`kind`,
   `text`, `title`, `refs`, `target`), unknown closed kind enums, or over-cap
   line/suggestion counts make the whole answer a typed error (`502`), writing
   nothing. Syntax errors, non-object answers and empty-after-validation
   answers are the same typed error.
2. **Per-item semantic checks**: empty/over-cap text, empty/over-cap refs,
   empty detail or invalid kind/target pairing drop that item (never trim
   text), counted in `coverage.dropped` with its kind.
3. **Citation resolution**: every `refs[]` entry must resolve in the input
   registry. An unresolved ref drops the containing line or suggestion and
   adds to `dropped.unresolved_refs`; `dropped.kinds` lists unique dropped
   kinds in first-seen order.
4. **Actionability resolution**: every suggestion target must resolve against
   the same input, including `actionable` for asks. A child bot's digest may
   summarize parent-addressed asks (`audience=parent`, `actionable=false`) but
   can never suggest the person answer or decline them. Suggestions cannot
   write work, apply changes, open a pull request, mark one ready or merge;
   the closed enum is the whole action vocabulary.
5. **No numbers game**: the record has no confidence/urgency/score fields.
6. **Injection surface**: all persisted data stays inside the untrusted fence
   and is neutralized against fence breakout; even a model obeying injected
   text can only emit closed enums over resolved targets.

A suggestion is never a bot utterance, never enters a transcript, and never
becomes an ask.

## Model integration and bounds

- `monkey-app` declares `Summarizer`:
  `fn summarize(&self, prompt: &Prompt, timeout: Duration) -> Result<String, ModelError>`.
  It reuses `ModelError` (`Unconfigured`/`Unreachable`/`Refused`/`Empty`).
- `monkeyd::digest::DigestChat` calls the configured OpenAI-compatible
  `[model]` endpoint and its 0600 key file (`Authorization: Bearer`, never
  argv, logs, errors or the window). Bounds: connect 5 s, call timeout
  `[digest] timeout_ms` default 20,000 ms clamped 5,000–60,000, response body
  read cap 128 KB. Optional `[digest] model` pins a model on that same
  endpoint; absent or empty uses `[model]`'s model. No new key file, no second
  endpoint. The prompt scene is `crates/monkey-app/prompts/digest.md` (1.7 KB,
  embedded JSON schema and closed enums) beside the ≤ 8,000-char snapshot.
- **Cost**: one call per explicit generate in need; no call when input is
  empty or its fingerprint is unchanged. Fingerprint is SHA-256 hex over the
  rendered snapshot with volatile stamps excluded (`read_at`/`generated_at`
  lines/values and duration fields), so out-of-band state edits still count
  as changed.
- **Routing untouched**: the digest starts no engine session and no dispatch;
  `WorkClass` stays `ConversationTurn | Dispatch`.

## Freshness, unavailable and partial states

| state | GET answer | POST answer |
|---|---|---|
| no record, generation available | `digest: null`, `generated: {available: true}` | generates |
| no record, no model endpoint | `digest: null`, `generated: {available: false, note: "no model endpoint configured"}` | `409`, note |
| record, input unchanged | record, `stale: "unchanged"` | stored record, `regenerated: false` |
| record, input changed | record, `stale: "changed"` | regenerates |
| record, state read now failing | route error (`500`) | route error (`500`), previous record untouched |
| partial model answer (some items dropped) | stored with `coverage.dropped` | `200`, honest partial |
| unparseable model answer | previous record, if any | `502`, nothing written |
| empty inbox/project input | record or null; window shows raw empty lists | `{"status":"empty"}`, no call, no write |

The digest is always rendered beside the raw routes and always older than
them. `stale` is a hint recomputed per GET from a bounded re-render with no
model call; the record itself never claims freshness about anything —
`input_at` and `input_fingerprint` say what it saw. `coverage.limitations`
restates these in plain words: unknown PR status unless a cached row was
present, cache-only/30-second staleness, settlement ≠ applied/readiness/merge,
caps and omitted rows, child routing, no external trackers or communications,
no live streaming progress, suggestions over existing routes only.

## How actions clear items

The digest never clears anything itself. Answer/decline an ask through the
existing ask route; ack a completion through the inbox route with the *fresh*
revision at click time (never carried in the digest, so #151's 409 stale
backstop remains); read/check flows write nothing. Every such write advances
the #155 inbox generation, the next wait wake re-reads the inbox, sees
`stale: "changed"` on the digest, and a single bounded regeneration follows —
or no call if the person did nothing and the fingerprint is unchanged.
Suggestion lifetime is record lifetime: one current record per bot, replaced
write-then-rename; no per-suggestion persistence or dismiss route.

## Non-goals

No scheduler/cron/background generation or auto refresh. No change to
`GET /briefing` (`coverage.model_generated: false` stays true). No new writes,
ask kinds, engines, PR capabilities, landing/merge/ready actions. No MCP tools
added (the 42 stay one-to-one). No `WorkClass::Digest` routing extension. No
window/frontend changes in this contract.
