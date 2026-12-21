# monkeyd mcp

`monkeyd mcp` is a Model Context Protocol server on stdio, newline-delimited
JSON-RPC 2.0 in and out. It is a thin typed adapter over the daemon the CLI
already talks to: every tool sends exactly one request to the socket of the
state root it was started with, and returns the daemon's answer. It owns no
state, reimplements no rule, opens no TCP port, needs no account or token, and
**never starts the daemon**. If `monkeyd serve` is not running for that state
root, every tool answers with a typed error (`daemon_not_running`) that names
the socket and the command to start it.

## Registration

Start the daemon for the state root first (the MCP server only talks to it):

```sh
monkeyd --state /path/to/state serve
```

Then register the server with any MCP client that spawns stdio servers. The
command, arguments and state root are all a person needs to paste:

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

Use the absolute path of the installed `monkeyd` binary as `command` if it is
not on the client's `PATH`. `--state` defaults to `$MONKEY_STATE`, else
`$XDG_DATA_HOME/monkey`, else `~/.local/share/monkey`, exactly like the CLI;
pass it explicitly whenever the daemon runs on a non-default root.

## Remote daemons

The MCP server is unchanged by the daemon's opt-in remote listener
([docs/architecture.md](architecture.md#the-remote-listener)): it always
speaks to the **local** unix socket of its `--state` root, and it never
carries or learns the TCP listener's token. The split is deliberately:

- **An MCP client on the same machine** as the daemon needs nothing new:
  register the server with that machine's state root, exactly as above,
  whether or not the remote listener is enabled. A TCP-enabled daemon serves
  `monkeyd mcp` over its socket unchanged — that parity is part of the
  listener's tests.
- **An MCP client on another machine** does not talk to the TCP listener in
  this slice. The supported path today is the SSH socket forward, with no
  Monkey code on the client:

  ```sh
  ssh -L /tmp/monkey-remote/monkey.sock:/var/lib/otter/monkey/monkey.sock otter-server
  monkeyd --state /tmp/monkey-remote mcp
  ```

  The forwarded folder only needs to exist; the MCP server never opens a
  store. It is the same stopgap the CLI uses, and it inherits SSH's own
  authentication and encryption.
- A token-authed remote MCP endpoint (stdio bridged straight to the listener)
  is later work with the window's remote-connect slice; nothing here implies
  it is built.

## Protocol

- Transport: one JSON-RPC 2.0 message per line on stdin, one response line per
  request on stdout. Notifications (no `id`) are never answered. Logs, if any,
  stay off stdout.
- Handshake revisions: `initialize` negotiates `2025-11-25`, `2025-06-18`,
  `2025-03-26` or `2024-11-05`; any other requested version is answered with
  the newest of those. `notifications/initialized` and `ping` are accepted.
  `tools/list` and `tools/call` are the only capabilities.
- Stateless revision: a request that carries its version in
  `params._meta["io.modelcontextprotocol/protocolVersion"]` is served without
  a handshake; `2026-07-28` is supported, `server/discover` returns the
  supported versions, capabilities and server identity, every result carries
  `_meta["io.modelcontextprotocol/serverInfo"]`, and an unknown version is
  refused with code `-32022` and `{ "supported": [...], "requested": ... }`.
- Every tool result has the MCP shape: `content: [{ "type": "text", "text": "<pretty JSON>" }]`,
  `structuredContent: <the JSON value>`, and `isError`.
- Errors are honest and typed, never invented results:
  - Malformed JSON is `-32700`; a non-object message or a batch is `-32600`;
    an unknown method is `-32601`; an unknown tool, an argument that does not
    fit the schema, or an id containing `/`, `?`, `#`, `%` or whitespace is
    `-32602` and the daemon is never asked.
  - A daemon refusal is `isError: true` with
    `structuredContent.error = { "type", "status", "message" }`: `type` is
    `invalid_request` (400), `not_found` (404), `conflict` (409), `gone`
    (410), `store_failed` (500), `upstream_failed` (502), `not_configured`
    (503), `daemon_not_running` (no socket), `daemon_io_error` or
    `daemon_protocol_error`.
  - `routines_get` for a missing routine and `dispatches_files`/`dispatches_diff`
    for a dispatch with no branch are `isError: true` with `type: "not_found"`
    or `"invalid_request"` in the same `error` shape.

## Tools

Grouped by noun. Every tool's `inputSchema` is on the wire from `tools/list`;
this is the same table. There are 45 typed tools: the global pull list added
`pulls_list` and the activity snapshot added `activity_get`; the composer slice
widened `bots_say` (optional `attachments`
and `reply_to`) and `bots_thread_get` (entries carry `reply_to` and file parts),
and the trace-durations slice widened `bots_thread_get`, `bots_thread_live`,
`bots_say` and the dispatch payloads with optional `duration_ms`, `exit_code`,
`status` and `thinking_blocks` fields (always `null`/empty on legacy rows and
engines that do not report them) without adding a tool. Arguments
marked `*` are required. No tool deletes state, changes credentials or
endpoints, exposes key bytes or paths, or touches daemon lifecycle. Plans are
read-only: no tool writes, approves or gates a plan.

### projects

| tool | arguments | what it does |
|---|---|---|
| `projects_list` | — | List every project with its bots, threads (each with `unread` and `unread_count`) and folder roots. |
| `projects_create` | `folder` (absolute path) **or** `repo` (`owner/name`), exactly one | Create a project from a local folder or by cloning a GitHub repository with the machine's `gh` login into `~/Projects`. Its own bot and thread are created with it. Fails if the folder overlaps an existing project or the destination exists. |
| `projects_get` | `project*` | Read one project: name, roots, creation time, bots and their threads (each with `unread` and `unread_count`). |

### issues

| tool | arguments | what it does |
|---|---|---|
| `issues_file` | `project*`, `title*`, `description`, `status` (`todo`\|`in_progress`\|`in_review`\|`done`\|`canceled`), `bot`, `external_ticket`, `priority` (`urgent`\|`high`\|`medium`\|`low`), `labels` (string array), `assignee`, `pull_request` (URL), `dispatch`, `thread` | File an issue. Write `description` as a brief another bot can work from — context, expected behavior, acceptance criteria, affected surfaces when known, evidence or reproduction steps — as guidance rather than a fixed template. `bot` defaults to the project's own bot and must be allowed to act in the project. `assignee` must be allowed to act in the project; `dispatch` must belong to the same project; `thread` must exist. |
| `issues_update` | `project*`, `issue*`, `title`, `description`, `status`, `assignee`, `priority` (`urgent`\|`high`\|`medium`\|`low`\|`none`), `labels` (string array), `pull_request`, `dispatch`, `thread`, `external_ticket` | Edit an issue in place. Only named fields change; null or an empty string clears a nullable field, and `[]` clears labels. A blank title, invalid priority/status, unknown link or foreign project's dispatch is refused without saving. |
| `issues_list` | `project`, `bot`, `status` | List issues, oldest first, across every project when `project` is omitted, optionally filtered by bot and status. Each row carries `project` and `qualified_id` (`"<project>/<issue>"`). |
| `issues_get` | `project*`, `issue*` | Read one issue: `project`, `qualified_id`, status, description, assignee, `priority`, `labels`, `pull_request`, explicit `dispatch`/`thread` links, `completed_at`, comments, open asks, and linked chips: `pulls[]` (url, repo, number, title, state, draft, checks verdict, readable/error), `dispatches[]` (id, issue, project, bot, thread, state, summary, pull, at), `threads[]` (id, bot, project, session, unread, unread_count). |
| `issues_set_status` | `project*`, `issue*`, `status*` | Move an issue to `todo`, `in_progress`, `in_review`, `done` or `canceled`. |
| `issues_assign` | `project*`, `issue*`, `bot*` | Assign an issue to a bot that may act in its project. Nothing else about the issue changes. |
| `issues_link_pull` | `project*`, `issue*`, `url*` | Record a pull request URL on an issue (credentials in the URL are stripped). |
| `issues_comment` | `project*`, `issue*`, `bot*`, `body*` | Add a comment as a bot that may act in the project. |

### bots

| tool | arguments | what it does |
|---|---|---|
| `bots_list` | — | List every bot: root, each project's own, specialists; kind and catch-up line. |
| `bots_get` | `bot*` | Read one bot with its threads (each with `unread` and `unread_count`), rules and dispatches. |
| `bots_rules` | `bot*`, `project` | Read the rules a turn is built from: scene, AGENTS.md, charter, rules, crew notes, project AGENTS.md files. |
| `bots_threads` | `bot*` | List a bot's threads with the project each runs in, their session ids and unread state (`unread`, `unread_count`). |
| `bots_threads_start` | `bot*`, `project` | Start a new thread for a bot, optionally in a project; returns its id and session id. |
| `bots_thread_get` | `bot*`, `thread*` | Read a thread: entries (including dispatch journal entries), unread state, asks (with `answered_at`/`declined_at`), cost, dispatches. Every entry carries `reply_to` (an entry id in the same thread, or `null`) and `duration_ms` (elapsed ms of the turn/work on the entry that completes it, or `null` on ordinary or legacy entries); a person's attached file is a part `{ "kind": "file", "name", "size", "path" }` alongside the text part. A tool part is `{ "kind": "tool", "call", "name", "command", "output", "done", "duration_ms", "exit_code", "status" }`; `duration_ms`/`exit_code`/`status` (`"ok"` or `"failed"`) are `null` when the engine did not report them or the row predates them. |
| `bots_thread_live` | `bot*`, `thread*` | Read what is happening right now: the live view and the `works` in flight with their progress. Each work (and the top-level live view) carries `started_at` and `thinking_blocks[]` (`{ "id", "text", "started_at", "duration_ms" }`, empty when no thought is streaming); each live tool row carries `duration_ms`, `exit_code` and `status` (`"ok"`/`"failed"`, `null` while running or when the engine did not report it). |
| `bots_say` | `bot*`, `thread*`, `text*` (optional when `attachments` is non-empty), `attachments` (array of `{ "path", "name"? }`), `reply_to` (entry id in the same thread) | Say something to a bot in its thread; returns when the turn settles, with entries, asks and cost. Attachments are copied into the thread's durable storage (`attachments/<entry-id>/<n>-<slug>`) before the entry is stored; a missing or unresolvable file is a typed `400 invalid_request` naming the path, and a file over the 10 MiB per-file or 50 MiB per-message cap is a typed `400` naming the file and cap, with nothing stored. `reply_to` must name an entry already in this thread (`404 not_found` otherwise). The engine prompt names each stored absolute path as a file the person attached and quotes a bounded (400-character) excerpt of the replied-to entry. Drives the engine directly and can take minutes. |

### dispatches

| tool | arguments | what it does |
|---|---|---|
| `dispatches_file` | `bot*`, `project*`, `instruction*`, `thread`, `issue` | File a dispatch: one piece of background work for a bot in a project, run isolated in a worktree. It never asks the person: questions in its typed result report through the handing thread when `thread` is given; without one the daemon mirrors the settled report into the parent bot's thread, the parent answers first, and only a question the parent cannot answer escalates to the person as an ask. If `issue` is given it is assigned to the executing bot and moved to `in_progress`. Returns the dispatch as it starts. |
| `dispatches_get` | `dispatch*` | Read one dispatch: state (`queued`, `running`, `settled`, `failed`, `cancelled`), live `progress` (text and tools), typed `result` (`summary`, `changed`, `findings`, `questions`, `report`, `evidence`), `branch`, `reason`, `cost`, `issue`, `issue_qualified_id`, `pull`, `applied`, and `duration_ms` (elapsed ms from `at` to the terminal state, `null` while live or on legacy records). Each evidence item is `{ kind, label, size, content }` inline or `{ kind, label, size, path }` for a captured image; `kind` is one of `image_before`, `image_after`, `diagram_before`, `diagram_after`, `proof_before`, `proof_after`, or `note` (a typed truncation/missing note). |
| `dispatches_list` | `project`, `bot`, `thread`, `state` | List dispatches, newest first, filtered by any of the four. |
| `dispatches_steer` | `dispatch*`, `text*` | Send a message to a running dispatch without stopping it. |
| `dispatches_cancel` | `dispatch*`, `reason` | Cancel a dispatch, recording why. A cancelled dispatch cannot be landed. |
| `dispatches_land` | `dispatch*`, `as*` (`apply`\|`pull`) | Land a settled dispatch. `apply` copies the branch's changes into the project folder; `pull` pushes the branch and opens a draft pull request through the machine's `gh` login. This is the only call that lands anything, and neither option merges or marks a pull request ready. |
| `dispatches_files` | `dispatch*` | Read the paths the dispatch's branch changed against where it diverged: `{ status, path, from }`. Read-only. |
| `dispatches_diff` | `dispatch*` | Read the unified diff of the dispatch's branch, capped at 512 KiB with `truncated` when cut. Read-only. |
| `dispatches_evidence` | `dispatch*`, `index`, `path` | Read a dispatch's evidence: with no `index`/`path`, list `{ kind, label, size, content or path }`; with a zero-based `index` or a state-relative `path` from the list, read one item (inline `content`, or for an image `mime` and base64 `content_base64`). A path containing `..` or an absolute path is refused. Read-only. |

### pull requests

| tool | arguments | what it does |
|---|---|---|
| `pulls_list` | `project`, `state` (`open`\|`closed`) | List open pull requests across every project's GitHub repositories (the GitHub `origin` remote of each project root), optionally scoped to one project. Each row carries `repo`, `number`, `title`, `state` (`open`\|`closed`\|`merged`), `draft`, `url`, `author`, `base`, `head`, `additions`, `deletions`, `created_at`, `updated_at`, the checks verdict rollup (`verdict`, `checks_total`), `readable` and `error`. `state=closed` also includes the 25 most recently updated closed or merged pull requests per repository; open per repository is capped at 100. A repository whose `gh` read fails stays in `repos[]` with `readable: false` and a scrubbed `error`. Results are cached in process for 30 seconds with immediate serve (no background refresh), and the payload carries `fetched_at`, `cached`, `ttl_secs` and `bounds`. Read-only; never merges, marks ready or approves. Mirrors `GET /pulls`. |
| `pr_get` | `repo` (owner/name) + `number`, **or** `url` | Read a pull request overview through the machine's `gh` login: title, state, draft, base/head, mergeable, review decision, approvals, additions/deletions, body, url, and `issues[]` (linked issues with `id`, `project`, `qualified_id`, `title`, `status`). Read-only. |
| `pr_checks` | `repo` + `number`, **or** `url` | Read the check rollup: verdict (`passing`\|`failing`\|`pending`\|`none`), `total`, failing/pending checks (name, status, conclusion, url), and `issues[]`. Read-only. |
| `pr_comments` | `repo` + `number`, **or** `url` | List issue and inline review comments, newest first, with `kind`, author, body, created-at, path/line and resolved state for inline review threads, and `issues[]`. Read-only. |
| `pr_create` | `repo*`, `title*`, `base*`, `head*`, `body`, `project` + `issue` | Open a draft pull request from a branch already on the remote. Always `--draft`; never merges, marks ready or approves. With both `project` and `issue`, the pull request URL is linked onto that issue after it opens; the result carries `linked_issue` and `issues[]`. |
| `pr_comment` | `repo` + `number` **or** `url`, `body*` | Post a comment on a pull request; returns its URL. Never merges, marks ready or approves. |
| `pr_edit` | `repo` + `number` **or** `url`, `title` and/or `body` | Edit a pull request's title and/or body. Never merges, marks ready or approves. |

The global pull list route is `GET /pulls` (optional query `?project=<id>` and
`?state=open|closed`). No tool merges, marks a pull request ready, approves, or force-pushes: those stay the person's call. There is no `pr_merge`, `pr_ready` or `pr_approve`.

### asks

| tool | arguments | what it does |
|---|---|---|
| `asks_list` | — | List every open ask across all bots and threads, with the bot, project and thread each lives in, any bot proposal it carries (with `bot` and `created_at`), and `answered_at`/`declined_at` (null while open). |
| `asks_answer` | `ask*`, `answer*` | Answer an ask in place. For a bot-proposal ask the answer is `Accept` (which creates the bot) or `Decline`. |
| `asks_decline` | `ask*` | Decline an ask, or turn down a bot proposal. |

### routines

| tool | arguments | what it does |
|---|---|---|
| `routines_list` | `project*` | List a project's routines: prompt, `every_secs`, `last_run_ms`, `enabled`. |
| `routines_create` | `project*`, `name*`, `every_secs*` (positive integer), `prompt*` | Add or replace a routine that prompts its bot every N seconds. |
| `routines_get` | `project*`, `name*` | Read one routine by name. |

### plans (read-only)

| tool | arguments | what it does |
|---|---|---|
| `plans_list` | `project*` | List a project's plans. |
| `plans_get` | `project*`, `plan*` | Read one plan with its versions, gate and annotations. |

### home

| tool | arguments | what it does |
|---|---|---|
| `home_get` | — | Read the payload an agent needs to know what needs attention: `needs` (open asks with `answered_at`/`declined_at`, bot proposals with `bot` and `created_at`), `changed` (bots, dispatches, plans), `projects` with their issues, `suggestions`, and every thread with its `status`, `unread` and `unread_count`. |

### activity

| tool | arguments | what it does |
|---|---|---|
| `activity_get` | — | Read one cheap, read-only activity snapshot: daemon health (version, uptime, cached engine states), the roster (bots with kind and threads with status/unread/unread_count), works in flight with live progress, active and recent dispatches per bot (most recent 25 per bot), pending child questions and open escalations, open person asks, recent routine records and wake entries (no per-run history is stored), and recently completed issues. No `gh` subprocess and no engine spawn on the path; mirrors `GET /activity`. The exact JSON contract is in [activity.md](activity.md). |

The activity snapshot route is `GET /activity`; its full JSON contract lives in
[activity.md](activity.md).

## Worked example

One whole workflow, in order, by an external agent: create a project, file an
issue, dispatch work to the project's bot, watch progress, read the typed
result, read the journal entry in the executing bot's thread, review the diff,
and open and answer an ask. Each line is one request line on stdin (shown as
the JSON object inside the line) and the next line is the response.

1. **Handshake.**

   ```json
   {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1.0"}}}
   {"jsonrpc":"2.0","method":"notifications/initialized"}
   ```

2. **Create a project from a local folder.**

   ```json
   {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"projects_create","arguments":{"folder":"/home/you/Projects/otter-notes"}}}
   ```

   Result `structuredContent`: `{ "id": "01m...", "name": "otter-notes", "bots": ["01m..."], "thread": "01m...", "roots": ["/home/you/Projects/otter-notes"], ... }`.
   Keep `project` and the project's own bot id `bots[0]`.

3. **File an issue and assign it.**

   ```json
   {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"issues_file","arguments":{"project":"01m...","title":"Bound the retry backoff","description":"notes.txt says the backoff grows without bound."}}}
   ```

   Keep `issue` from the result. Assigning by hand is optional when the
   dispatch names the issue, but the tool exists:

   ```json
   {"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"issues_assign","arguments":{"project":"01m...","issue":"01m...","bot":"01m..."}}}
   ```

4. **Dispatch the work.** Find the bot's thread first, or omit `thread` and let
   the daemon journal into its thread in the project.

   ```json
   {"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"bots_threads","arguments":{"bot":"01m..."}}}
   {"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"dispatches_file","arguments":{"bot":"01m...","project":"01m...","instruction":"Read notes.txt and report what the retry backoff does.","issue":"01m..."}}}
   ```

   Keep `dispatch` from the result. The dispatch starts in `queued`/`running`;
   the call returns immediately, not when the work is done.

5. **Read progress, then the typed result.** Poll until `state` is terminal
   (`settled`, `failed` or `cancelled`).

   ```json
   {"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"dispatches_get","arguments":{"dispatch":"01m..."}}}
   ```

   While running, `progress` is `{ "text": "...", "tools": [{ "call": "...", "name": "read" }] }`.
   Once settled, `result` is `{ "summary": "...", "changed": ["notes.txt"], "findings": ["..."], "questions": [], "report": null }`,
   `branch` names the branch the work is on, and `duration_ms` carries the elapsed time.

6. **Read the journal in the executing bot's thread.** The dispatch's
   assignment, queued/running/settled entries and typed result are entries
   whose `work` is the dispatch id; the terminal entry carries `duration_ms`,
   and `bots_thread_live`'s `works` shows it while it is running (with
   `started_at`, `thinking_blocks` and per-tool `duration_ms`/`exit_code`/
   `status`) and is empty once settled.

   ```json
   {"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"bots_thread_get","arguments":{"bot":"01m...","thread":"01m..."}}}
   {"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"bots_thread_live","arguments":{"bot":"01m...","thread":"01m..."}}}
   ```

7. **Review what it changed, read-only.**

   ```json
   {"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"dispatches_files","arguments":{"dispatch":"01m..."}}}
   {"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"dispatches_diff","arguments":{"dispatch":"01m..."}}}
   ```

   Landing is an explicit choice: `apply` writes into the project tree, and
   `pull` reuses (or opens) the dispatch's **draft** pull request — a settled
   dispatch that changed files has already opened one by itself. Neither ever
   marks a PR ready or merges:

   ```json
   {"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"dispatches_land","arguments":{"dispatch":"01m...","as":"apply"}}}
   ```

8. **Open an ask and answer it.** A bot opens an ask (for example a bot
   proposal from the root bot's thread, or a dispatch question the parent could
   not answer that escalated as an ask in the root thread). An external agent can also open one on
   the person's behalf by saying something in a bot's thread; here is the
   proposal path:

   ```json
   {"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"bots_say","arguments":{"bot":"<root bot>","thread":"<root thread>","text":"..."}}}
   {"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"home_get","arguments":{}}}
   ```

   `home_get`'s `needs.asks` names the ask id. Answer or decline it:

   ```json
   {"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"asks_answer","arguments":{"ask":"01m...","answer":"Accept"}}}
   ```

   `Accept` on a proposal creates the bot; `asks_decline` dismisses it.
   `asks_list` then no longer lists the ask.

## What a caller can do today, and what still needs a code path

The tools cover every route the CLI and the window use, plus two read routes
added for external review (`dispatches_files`, `dispatches_diff`) and one write
route the API lacked (`issues_assign`). Routes with no tool, and why:

| route | why no tool |
|---|---|
| `GET /health` | The MCP server is only reachable through the daemon; a tool call already proves it answers. |
| `/bootstrap*`, `/config*` | Config reads and writes can carry credentials, key paths and endpoints. That includes the per-engine settings routes: the settings carry no key bytes, but the write is still a config write. |
| `GET|POST|DELETE /bots/:id/avatar`, `POST /bots` | Avatar bytes and generation are a window concern; a bot is created through its proposal ask, accepted with `asks_answer` (`Accept`). |
| `POST /bots/:id/agents` | Writes a bot's AGENTS.md. |
| `GET /projects/:id/threads/:t`, `POST .../messages`, `GET /projects/:id/live`, `GET /projects/:id/asks` | Project-scoped aliases of `bots_thread_get`, `bots_say`, `bots_thread_live` and `asks_list`. Both `POST .../messages` forms take the same optional `attachments` and `reply_to` fields as `bots_say`. |
| `POST /bots/:id/threads/:t/seen`, `POST /projects/:id/threads/:t/seen` | Marks a thread seen from the window; an external agent only reads `unread`/`unread_count`. |
| `GET .../tools/:call` | A live tool call's output is carried by `bots_thread_live`; settled output is an entry in `bots_thread_get`. |
| `POST /projects/:id/plans*` | Plans are retired as a user surface; reads only. |

What is deliberately withheld:

- No engine key bytes or paths; no config read or write that changes
  credentials or endpoints; no avatar generation or clearing; no daemon
  lifecycle; no deletes of any state.
- No plan writes, revisions, approvals or annotations: Plans are retired as a
  user surface, so `plans_list` and `plans_get` are the only plan tools.
- No starting the daemon: a tool call never spawns `monkeyd serve`. Start it
  yourself (the CLI or the window does), then register `monkeyd mcp`.
- No approval workflow on tool calls, by design: a dispatch cannot ask, and
  nothing lands on the project tree or as a pull request until
  `dispatches_land` is called for that dispatch.
- `dispatches_land` with `as: "apply"` or `"pull"` runs git and `gh` under the
  machine's own credentials, exactly as the daemon's routes do; it never merges
  or marks a pull request ready.
- The pull-request tools (`pr_get`, `pr_checks`, `pr_comments`, `pr_create`,
  `pr_comment`, `pr_edit`) shell out to the machine's `gh` CLI with its own login;
  no token is passed in argv, returned or stored. They never merge, mark a pull
  request ready, approve or force-push. A missing or logged-out `gh` is a typed
  `503 not_configured` error; a refusal is `502 upstream_failed` with credentials
  redacted; a missing pull request is `404 not_found`.
- `bots_say` drives the engine and blocks until the turn settles; it is not a
  background call. Use `dispatches_file` for background work.
