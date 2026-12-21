# `GET /bots/{id}/inbox` — per-bot inbox contract

Additive, read-only projection of persisted `Ask` records over the daemon's
UNIX-socket HTTP API. It answers `200` with a JSON object for a known bot and
`404` for an unknown bot (never an empty inbox). It writes no state and creates
no queue: the store's existing asks are the only source.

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

## Shape

```json
{
  "bot": "01m...",
  "kind": "root",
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
