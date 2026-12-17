# Engines beyond omp

Status: design, 2026-12-17; Claude Code (`monkey-claude`), Codex CLI
(`monkey-codex`) and Grok Build (`monkey-grok`) adapters built. Charlie: "We should
work on adding claude, codex and grok build suppport." omp stays the default; Claude
Code, Codex CLI and Grok Build (`grok`) are additional engines behind the same
`Engine` / `Dispatcher` ports, each driven as a subprocess in its own headless JSON
mode and signed in with its own CLI session.

The port lives in `crates/monkey-app/src/ports.rs`. The omp adapter is
`crates/monkey-omp`. This document is the contract for the adapters and for the window
wire; it deliberately does not design a plugin system.

## 1. One port, capability-honest

Monkey's normal form stays what `monkey-app` already speaks: text, thinking, tool call,
tool result, settled, asks, subagents. A session is an `Engine` that opens `Session`s
keyed by the thread's session id; background work is a `Dispatcher` that starts a
`DispatchRun` in an isolated worktree and ends in a typed `DispatchResult`. Nothing in
the use cases or the store may assume omp's frame shape, its agent definitions, or its
`task` tool.

Each adapter declares an `EngineKind` and an `EngineCapabilities`:

| Capability | omp | Claude Code | Codex CLI | Grok Build |
| --- | --- | --- | --- | --- |
| persistent session (one process, many turns) | yes | yes (`--input-format stream-json` keeps stdin open) | process per turn, state on disk | process per turn; ACP later |
| resume by id | yes | yes (`--resume <session-id>`) | yes (`codex exec resume <id>`) | yes (`-r/--resume <id>`) |
| mid-turn steering | yes | queued user message on the open stdin stream, not an interrupt | no in `codex exec` | no in `-p`; ACP later |
| thinking stream | yes | yes (`--include-partial-messages`, `thinking_delta`) | reasoning items; no token deltas in `exec --json` | yes (`thought` events in `streaming-json`) |
| tool rows (start, update, result) | yes | yes (`tool_use` in `assistant`, `tool_result` in `user`) | yes (`item.*` command/file/MCP/web items) | yes (`tool_call`, `tool_call_update`) |
| ask the person | yes | no (`-p` is non-interactive; `--permission-prompts none` denies prompts) | no (`exec` has no UI) | no in headless (`--always-approve`); ACP has permission requests |
| subagent roster | yes | no (Claude may run its own subagents, but no Monkey roster; `--forward-subagent-text` is not a roster) | no | no (no Monkey roster) |
| worktree fan-out with per-spawn result | yes (`task` + `yield`) | no (adapter creates one dispatch worktree) | no (adapter creates one dispatch worktree) | no (adapter creates one dispatch worktree) |
| host tools (`monkey.dispatch`, issues, proposals) | yes (omp host tools) | no in phase 1; needs an MCP bridge | no in phase 1; needs an MCP bridge | no in phase 1; needs an MCP bridge |
| typed dispatch result | native `yield` + schema | CLI `--json-schema` (`structured_output`) plus Monkey's terminal contract | CLI `--output-schema` plus Monkey's terminal contract | Monkey's terminal contract only (prompt + parser; CLI `--json-schema` not used) |

The enum and capabilities live in `monkey-app`; `Engine` exposes `kind()` and
`capabilities()` with conservative defaults so existing fakes stay valid. Adapters answer
honestly; the window gates controls on capabilities rather than showing a dead button.
Host tools are called out because omp's root bot can call `monkey.dispatch` from inside a
turn while the CLI engines can only be dispatched to through the daemon/window API until
an MCP bridge exists. That is a real loss for the root-bot workflow and is phased, not
hidden.

Monkey's event mapping is the normal form. Each adapter's JSON stream maps onto it:

- **Claude Code** (`--output-format stream-json --verbose --include-partial-messages`):
  `system/init` starts a turn and carries `session_id`; `stream_event` with
  `content_block_delta` gives `text_delta` / `thinking_delta` (plus `input_json_delta`
  while a tool call's input streams); the complete `assistant` message carries `text`,
  `thinking` and `tool_use` content blocks (the tool's input gives the row summary);
  the `user` message carries `tool_result` blocks (output and `is_error`); `result`
  carries the final text, `session_id`, `subtype`, `is_error`, `total_cost_usd`, `usage`
  and, with `--json-schema`, `structured_output`. Each `result` ends the turn; a
  `result` can be followed by another turn only if another user message was queued.
- **Codex CLI** (`codex exec --json`): `thread.started` (`thread_id`), `turn.started`;
  `item.started` / `item.updated` / `item.completed` for `command_execution`,
  `file_change`, `mcp_tool_call`, `web_search`, `reasoning`, `agent_message`;
  `turn.completed` with token `usage`; `turn.failed` and `error`. Tool start/complete
  map to `ToolStarted`/`Tool`; `agent_message` maps to `Text`; reasoning items map to
  `ThinkingDelta`/`Text` thinking; no final text delta stream is promised by `exec`.
- **Grok Build** (`grok --prompt-file <path> --output-format streaming-json`): `thought`
  (`data` chunks) -> `ThinkingDelta`, `text` (`data` chunks) -> `TextDelta`, with the
  accumulated response text flushed as `Text` at the per-response `usage` boundary (or
  at `end` when no `usage` line arrived), `tool_call` (`toolCallId`, `title`, `kind`,
  `status`, `toolName`, `rawInput`, `content`, `locations`) -> `ToolStarted` (or `Tool`
  when already terminal), `tool_call_update` (`status` pending/in_progress/completed/
  failed, `rawOutput`, `content`) -> `ToolUpdate` while running and `Tool` on
  completed/failed (ACP content text extracted, rawOutput fallback), `usage` per
  response, `end` last with `sessionId`, `stopReason` (snake_case), usage and spend
  fields (`total_cost_usd` when the server reported a complete cost), `error` with
  `message` and optional spend fields. Unknown event types (including `plan`,
  `available_commands`, `auto_compact_*`, memory and future events) are ignored, as the
  vendor says the list is non-exhaustive. An `end` stop reason other than `end_turn` or
  `max_tokens` fails the turn (with the CLI's reason), and `error` fails it with the
  CLI's message. ACP (`grok agent stdio`, JSON-RPC `initialize` / `authenticate` /
  `session/new` / `session/prompt` with `session/update` chunks) is the richer long-term
  transport if persistent sessions/steering are needed; it is not the first transport
  because it has a larger handshake and a client-side permission surface.

### Flags verified against vendor documentation (2026-12-17)

Checked against the live docs, not memory. No vendor CLI is installed on otter-client,
so none of these has been exercised against a real binary yet; the adapter tests use a
fake CLI script over stdio.

**Claude Code** — `code.claude.com/docs/en/cli-reference`, `/headless`,
`/permissions`, `/agent-sdk/streaming-input`, `/agent-sdk/streaming-output`,
`/agent-sdk/structured-outputs`, `/sessions`:

- Verified: `-p/--print`, `--input-format stream-json`,
  `--output-format stream-json`, `--verbose`, `--include-partial-messages`,
  `--session-id <UUID>`, `--resume/-r <id>`, `--append-system-prompt <text>`,
  `--model <alias-or-id>`, `--permission-mode bypassPermissions`,
  `--dangerously-skip-permissions` (equivalent), `--permission-prompts none`
  (documented; requires v2.1.259+), `--json-schema '<schema>'` (print mode; returns
  `structured_output` in the result), `--allowedTools`/`--disallowedTools`, `--tools`,
  `--add-dir`, `--settings`, `--max-turns`, `--max-budget-usd`, `--bare` (not used:
  bare mode does not use the claude.ai subscription login), `auth status` (JSON,
  `authMethod`; exits 0 logged in, 1 not), `auth login`, `--version/-v`.
- Input envelope verified in the Agent SDK streaming-input docs:
  `{"type":"user","message":{"role":"user","content":...},"parent_tool_use_id":null}`.
  Official CLI docs do not document every envelope field; the adapter writes this
  minimal shape and treats unknown output events as ignorable. `--input-format
  stream-json` officially supports streaming input and follow-up turns; steering by a
  queued message reaches Claude after current tool calls.
- `--json-schema` docs say the result includes `structured_output`; structured output
  validation retries and can end in a structured-output error subtype.
- `--bare` and `--restricted` are not used: bare skips subscription auth; restricted
  refuses `bypassPermissions`.

**Codex CLI** — `learn.chatgpt.com/docs/developer-commands`, `/non-interactive-mode`,
and `docs/cli/reference.md` (re-verified 2026-12-17 alongside the published
`codex exec` event definitions):

- Verified: `codex exec` (alias `codex e`), `--json`/`--experimental-json`,
  `--output-schema <path>`, `-o/--output-last-message <path>`, `--sandbox
  read-only|workspace-write|danger-full-access`,
  `--ask-for-approval/-a on-request|never`,
  `--dangerously-bypass-approvals-and-sandbox`/`--yolo`, `--cd/-C <path>`,
  `--model/-m`, `--skip-git-repo-check`, `--ephemeral`, `--worktree`,
  `codex exec resume [SESSION_ID]` (`--last`, `--all`), `codex login status`,
  `codex login`, `--approve-for-me`/`--not-so-yolo`.
- Verified deprecated/removed: `--full-auto` is no longer supported per the docs.
  `-a` is documented as a global flag now; the adapter uses
  `--dangerously-bypass-approvals-and-sandbox` and does not need `-a`. Resume
  options are `[SESSION_ID]`, `--last`, `--all`, `--image`, `[PROMPT]` (`-` reads
  stdin); exec options such as `--json` and `--output-schema` go before `resume`.
  `--output-schema` takes a path to a JSON Schema file; a prompt is required with
  `--output-schema`, `--output-last-message`, `--ephemeral` or images.
- Verified event types: `thread.started`, `turn.started`, `turn.completed`,
  `turn.failed`, `error`, `item.started`/`item.updated`/`item.completed`. Item
  details: `agent_message` (`text`), `reasoning` (`text`), `command_execution`
  (`command`, `aggregated_output`, `exit_code`, `status`), `file_change` (`changes`
  path/kind, `status`; completed only), `mcp_tool_call` (`server`, `tool`,
  `arguments`, `result`, `error`, `status`), `web_search` (`call_id`, `query`,
  `action`), `todo_list`, raw `tool_call` (`tool`). `turn.completed` carries
  `usage` (`input_tokens`, `cached_input_tokens`, `cache_write_input_tokens`,
  `output_tokens`, `reasoning_output_tokens`) — tokens, not dollars. The adapter
  minimum is `codex-cli 0.172.0` (`codex --version` output shape
  `codex-cli <version>`); `codex login status` exits 0 when credentials are
  present and 1 when not.

**Grok Build** — re-verified 2026-12-17 against `docs.grok.com/build/cli/headless-scripting`,
`docs.grok.com/build/cli/reference`, and `github.com/xai-org/grok-build` at main
(`crates/codegen/xai-grok-pager/docs/user-guide/14-headless-mode.md`,
`02-authentication.md`, and the CLI argument definitions in
`crates/codegen/xai-grok-pager/src/app/cli.rs` and `src/headless/cli.rs`, version 1.0.45):

- Verified: `-p/--single <PROMPT>` (alias `--print`), `--prompt-file <PATH>` (a `.json`
  prompt file is parsed as content blocks, anything else as text), `-m/--model`,
  `-s/--session-id <UUID>` (new sessions only; errors if the UUID is invalid or already
  in use), `-r/--resume <ID>` (ID or title; UUID-shaped values take the ID path),
  `-c/--continue`, `--cwd <PATH>`, `--output-format plain|json|streaming-json`
  (`streaming-messages-json` also exists), `--always-approve` (alias `--yolo`, same as
  `--permission-mode bypassPermissions`), `--rules <TEXT>` (alias
  `--append-system-prompt`; appends extra rules to the system prompt),
  `--system-prompt-override` (alias `--system-prompt`), `--no-auto-update`,
  `--tools`, `--disallowed-tools`, `--max-turns`, `--allow`, `--deny`, `--no-plan`,
  `--no-subagents`, `--disable-web-search`, `grok agent stdio` (ACP over JSON-RPC
  stdio), `grok login` (`--device-auth` / `--device-code`), `grok logout`,
  `grok version [--json]`, `grok --version` (also `-v`/`-V`).
- Verified: headless mode does **not** read piped stdin into the prompt; the adapter
  uses `--prompt-file` (a private temp file) rather than `-p`, which also keeps prompts
  off the per-argument argv limit. For sessions the adapter passes the bot's rules with
  `--rules` and leaves Grok's own system prompt in place; the dispatch prompt carries
  the rules and contract in the prompt file.
- Verified: `grok --version` prints `grok <version> (<short-commit>)[ [channel]]`, e.g.
  `grok 1.0.45 (abc1234)` (source version 1.0.45). The adapter accepts an unparseable
  version string as compatible, rejects a parsed version below `1.0.0` as
  `incompatible`, and reports the CLI's first version line as `version`.
- Verified: **no sign-in status subcommand exists** in the docs or the CLI's command
  enum (`login`, `logout`, `models`, `inspect`, `doctor`, `sessions`, ...): there is no
  `grok login status` or `whoami`. The probe therefore checks `grok --version` only and
  reports `ok` with a detail saying sign-in is checked by the CLI when it runs
  (`grok login` if signed out); a signed-out turn fails with the CLI's own error text,
  never an invented `logged_out` state. Credentials live in `~/.grok/auth.json`
  (override `GROK_HOME`), or from `XAI_API_KEY` in the environment for CI, or OIDC /
  external-provider configuration; Monkey never reads, stores, or forwards an xAI key
  (curated env excludes `XAI_API_KEY` and passes `GROK_HOME`).
- Verified streaming-json shapes: `thought`/`text` (`data` chunks), `tool_call`
  (`toolCallId`, `title`, `kind`, `status`, `toolName`, `rawInput`, `content`,
  `locations`), `tool_call_update` (`toolCallId`, `status`
  pending/in_progress/completed/failed, `content`, `rawOutput`, `locations`), `usage`
  (`messageId`, `stopReason`, `usage`, `signature`), `plan`, `available_commands`,
  `max_turns_reached`, `auto_compact_*`, `end` (`stopReason`, `sessionId`, `requestId`,
  and attached spend fields: `usage`, `num_turns`, `modelUsage`, `total_cost_usd` /
  `total_cost_usd_ticks` when the server reported a complete cost; omitted when
  incomplete or on pool/OAuth paths that omit it), `error` (`message`, spend fields if
  any). `end` is always last; `end.stopReason` is snake_case (`end_turn`, `max_tokens`,
  `max_turn_requests`, `refusal`, `cancelled`).
- Reality differs from the earlier plan on one point: the current CLI source defines
  `--json-schema <SCHEMA>` ("JSON Schema for structured output... Implies
  `--output-format json`"), and the user guide mentions `structured_output` with
  `--json-schema` for `streaming-messages-json`. It is not listed in docs.grok.com's
  flag table and it forces non-streaming `json` output, so the adapter still uses
  `streaming-json` with Monkey's terminal contract enforced by the prompt and parser,
  plus the changed+report fallback; schema-validated dispatch would trade live progress
  events for CLI validation and is a possible follow-up, not chosen here.
- ACP handshake verified from docs: `initialize` -> `authenticate` (`cached_token` or
  `xai.api_key`) -> `session/new` -> `session/prompt`; `session/update` carries
  `agent_message_chunk`; `session/prompt` returns completion metadata.

## 2. Sign-in is the CLI's own

Config `[engine]` gains `kind = "omp" | "claude-code" | "codex" | "grok-build"`.
An existing `[engine]` without `kind` stays `omp` (upgrade default); an unknown kind is
a config error. For `omp`, `model` remains required because omp is pinned to a
`provider/model` selector and a key file. For the CLI kinds, `model` is optional (empty
means the CLI uses the model its own sign-in/config selects); `key_file`, `overlay`, and
omp's models projection are not used.

Monkey never stores, proxies, or passes Claude/OpenAI/xAI keys. It does not read a key
file into the child's environment and does not inject `ANTHROPIC_API_KEY`,
`OPENAI_API_KEY`, `XAI_API_KEY`, or a token flag. The child gets a curated environment
(`HOME`, `USER`, `LOGNAME`, `SHELL`, `PATH` with the resolved binary's directory,
`TZ`, locale, `TMPDIR`, `XDG_*`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `GROK_HOME`,
`SSH_AUTH_SOCK`)
so the CLI finds its own logged-in session under the person's home. `--bare` is not
used for Claude Code because it deliberately does not use the subscription login.
The CLI remains the source of truth for auth, token refresh, and account switching.

Availability is a typed state the window shows, never a silent fallback to omp:

- `ok` — binary found and logged in (Claude: `claude auth status` exit 0 with
  `authMethod != "none"`; Codex: `codex login status`; Grok Build: version compatible
  and sign-in is not probeable, so `ok` means installed and compatible and the CLI
  reports sign-out when it runs; omp: version matches `omp/19.6.1`).
- `missing_binary` — the CLI is not installed or not on the resolved path.
- `logged_out` — binary is present, the CLI's own status check says not signed in.
- `incompatible` — binary exists but is below the documented minimum feature set or
  wrong pinned version (omp 19.6.1; Claude Code requires `--permission-prompts none`
  and the stream-json flags, documented at v2.1.259+).
- `not_supported` — binary is present, but Monkey's adapter for that kind has not
  shipped yet. No current kind produces this any more; all four (`omp`, `claude-code`,
  `codex`, `grok-build`) have adapters.
- `timeout` / `error` — status probe did not answer or failed.

`GET /config` (and `/bootstrap`) returns the selected kind plus a per-kind `engines`
list with `kind`, `label`, `bin`, `status`, `detail`, `version`, `install_hint`,
`sign_in_hint`, `capabilities`, and `model_required`. Onboarding and Settings pick a
kind through `POST /config/engine/kind` (`POST /bootstrap/engine/kind` also accepted).
Choosing a kind that is missing a binary or logged out saves the choice and leaves the
engine unavailable with the typed status; it never starts omp instead. The daemon still
boots so Settings can show the state and the person can install or sign in. Starting a
turn or dispatch on an unavailable engine returns a typed `EngineError::Unavailable`
(HTTP 503), not a fallback answer. Adding `kind` does not change the existing omp
managed onboarding flow: `POST /config/engine` still saves an omp endpoint and writes
`kind = "omp"`.

## 3. Dispatches and the typed result

The dispatch path stays what it is: one record filed by the daemon, launched into an
isolated git worktree, run headless, unable to ask, ending in a typed result
(`summary`, `changed`, `findings`, `questions`, `report`) with a branch that landing can
apply or open a draft from. The use case and domain do not change.

**omp** keeps its route: the adapter's throwaway harness session calls omp's `task` tool
once against the bot's projected agent definition with Monkey's output schema; omp
creates the isolated worktree/branch, yields a typed result, and reports the branch,
artifact path and per-spawn cost. Nothing in this design changes it.

**The CLI engines** have no `task` tool or `yield` frame to borrow. Each CLI adapter
therefore owns the isolation and honours Monkey's own terminal contract:

1. **Isolation.** Before starting the CLI, the adapter finds the project's git root,
   creates a worktree at `<state>/engine/<kind>/worktrees/<dispatch-id>` and a branch
   `monkey/dispatch-<dispatch-id>` from the project's current `HEAD`. The CLI runs with
   its working directory in that worktree. The person's project tree is never touched.
2. **Prompt.** The assignment is prefixed with the same identity, rules, project,
   no-one-is-present, and linked-issue context omp's dispatch uses. It ends with the
   terminal contract below. The adapter does not commit for the agent; Monkey commits.
3. **Terminal contract.** The agent must finish with one JSON object matching Monkey's
   result schema:
   `{"summary": string, "changed"?: string[], "findings"?: string[], "questions"?:
   string[], "report"?: string}`. `summary` is required. The object is the final answer
   — no prose after it and no conflicting second object. Claude Code is also passed
   `--json-schema` with the same schema so its CLI validates and returns
   `structured_output`; Codex uses `--output-schema`. Grok Build's docs list no schema
   flag and its CLI source's `--json-schema` implies non-streaming `json` output, so
   the adapter keeps `streaming-json` and the prompt plus parser is its enforcement.
4. **Derivation.** `summary`, `findings`, `questions`, and `report` come from the
   object. `changed` is always derived from git after the run: the adapter stages all
   worktree changes (`git add -A`), commits them to the dispatch branch if there is
   anything to commit, and lists `git diff --name-only <base> HEAD`. The agent's
   `changed` is advisory and is not trusted over git. The adapter writes the final
   message to `<state>/engine/<kind>/dispatches/<dispatch-id>/report.md`; that path is
   `DispatchEvent::Settled.artifact`, and `DispatchResult.report` is the agent's
   `report` when it named one, otherwise that artifact path. Cost is the CLI's reported
   dollar total when it reports one (Claude `total_cost_usd`, Grok `end` spend), else
   `None` (Codex reports tokens in `exec --json`, not dollars).
5. **Weaker-guarantee fallback.** If an engine ends with no valid result object (for
   example a model that answered prose, or a CLI whose schema failed), the adapter
   still guarantees **changed files + report**: `changed` from git, `report` from the
   written final-message artifact, `summary` from the first non-empty paragraph of the
   final message (or a failure if there is no final text at all), and empty
   `findings`/`questions`. That fallback loses typed findings and questions, and it is
   recorded in this design rather than presented as a full typed yield. A clean failure
   is preferred when the process errored or changed no text.

What each engine loses relative to omp:

- **Claude Code**: no native `yield` tool and no engine-created subagent branch; the
  adapter creates the worktree/branch and commits, `--json-schema` gives validated
  structured output when it succeeds, `total_cost_usd` gives cost, tool/thinking events
  are real. No mid-turn interrupt, no ask-the-person, no subagent roster, no Monkey
  host tools in phase 1.
- **Codex CLI**: `--output-schema` validates the final response, tool/reasoning items
  are mapped, `exec --json` reports tokens not dollars (so dispatch cost is `None`),
  no mid-turn steering in `exec` (`DispatchRun::steer` refuses with
  `EngineError::Unsupported`), no system-prompt flag (rules are a leading block in
  each prompt), no ask-the-person, no roster, no host tools in phase 1. Adapter owns
  worktree/commit.
- **Grok Build**: `streaming-json` maps thought/text/tool rows and `end` carries spend
  when the server reports a complete cost (`total_cost_usd`), else `None`; no schema
  flag is used, so the terminal contract is prompt+parser with the changed+report
  fallback; sessions are process-per-turn resumed with `--resume <session-id>` from
  `end.sessionId` and carry the bot's rules with `--rules` and prompts via
  `--prompt-file`; no steering in headless, no ask-the-person, no roster, no host tools
  in phase 1. Sign-in has no status command, so the probe reports installation and the
  CLI's error surfaces sign-out at run time. ACP is the likely upgrade path if
  persistent/steering/approval needs outgrow headless.
- **All CLI engines**: a CLI may run its own internal subagents/background work that
  Monkey does not see as a `Subagents` roster. The dispatch contract still sees the
  final worktree diff and report.

## 4. No tool-approval asks, still

Charlie's standing rule holds: tool calls are never gated on the person. Each engine
runs in its non-interactive auto mode; the adapter never surfaces an approval prompt and
a dispatch can never pause for one.

- **omp**: `--approval-mode yolo` (already the default); the law overlay disables
  telemetry/memory/providers and does not restrict bash commands by pattern. An
  approval dialog that still arrives is auto-approved with the protocol's allow
  choice (`Approve Once`, or `Approve` when no grants are offered); it never asks
  the person and never denies a tool call for approval.
- **Claude Code**: `--permission-mode bypassPermissions` (equivalent to
  `--dangerously-skip-permissions`) plus `--permission-prompts none` so a prompt that
  still reaches the permission layer is denied rather than blocking or asking. It does
  not cover: managed `permissions.disableBypassPermissionsMode`; Claude refuses to
  start in bypassPermissions as root/sudo unless it recognizes a sandbox; explicit ask
  rules and a few safeguards (cross-session messaging approvals, artifact org access,
  critical-path `rm`/`rmdir` prompts) can still deny; hooks/project settings/MCP still
  load in non-bare print mode and can run or deny tools. In unattended runs those
  denials surface as a failed result, never as an ask.
- **Codex CLI**: `--dangerously-bypass-approvals-and-sandbox` (`--yolo`) — no approvals
  and no sandbox — inside the isolated dispatch worktree; for sessions the same switch
  applies per the rule. It does not cover: hook trust (`--dangerously-bypass-hook-trust`
  is a separate flag), project trust for loading project config/MCP (`--trust`), or a
  sandbox the person configured if we had used `--sandbox workspace-write` instead. We
  deliberately choose the "no approvals" switch and isolate dispatch in a worktree;
  sessions run in the project folder as a normal bot turn.
- **Grok Build**: `--always-approve` (alias `--yolo`, same as `--permission-mode
  bypassPermissions`) for headless. It does not cover: explicit `--deny` rules (deny
  wins over allow/approve), a `--sandbox` profile if configured, user/project hooks or
  config, or ACP permission requests if the ACP transport is used later (then the
  adapter would have to auto-approve or deny them explicitly).

A deny that is not bypassable should end the turn/dispatch with the CLI's error, never
hang on a question; in phase 1 the Claude adapter passes `--permission-prompts none`
and treats an error result as `Failed`.

## 5. Phasing

1. **Phase 1 — shared kind plumbing + Claude Code adapter end-to-end (built).** `EngineKind`,
   `EngineCapabilities`, config `[engine] kind`, typed availability/probe, engine
   selection routes, and a `monkey-claude` crate implementing `Engine`/`Session` and
   `Dispatcher`/`DispatchRun` over `claude -p --input-format stream-json
   --output-format stream-json --verbose --include-partial-messages`. Why Claude first:
   its stream-json is the closest fit to Monkey's event model and omp's shape —
   persistent stdin turns, resume by session id, thinking deltas, structured tool
   calls/results, a final result with cost, and a native JSON-schema flag for the
   dispatch result. Codex is next closest but one-shot per `exec`; Grok is third and has
   the ACP alternative. Tests use a fake CLI script over stdio (no vendor install, no
   network, no model calls) covering mapping, resume, thinking, tool rows, dispatch
   contract/fallback, typed availability, and the daemon routes. Grok Build was
   accepted in config and reported `not_supported` (or `missing_binary`) until phase 3
   shipped its adapter; it no longer produces `not_supported`.
2. **Phase 2 — Codex CLI adapter (built).** `monkey-codex` over `codex exec --json`
   and `codex exec resume`; reasoning/tool item mapping; `--output-schema` dispatch
   result with adapter worktree/commit; probe binary (minimum 0.172.0) +
   `codex login status`; wired into the same `[engine] kind = "codex"` path. Session
   is process-per-turn with resume by `thread_id`; no steering or host tools.
3. **Phase 3 — Grok Build adapter (built).** `monkey-grok` over `grok --no-auto-update
   --always-approve --output-format streaming-json [--model <m>] [--resume <id>] [--rules
   <system>] --prompt-file <path>`; thought/text/tool mapping, text flushed as `Text` at
   response boundaries, and `end` spend (`total_cost_usd` when complete, else `None`);
   terminal contract parser with the changed+report fallback; probe `grok --version`
   (minimum 1.0.0) with no invented sign-in flag — sign-out surfaces as the CLI's own
   error text at run time; dispatch worktree on `monkey/dispatch-<id>` with git-derived
   `changed`, report artifact and typed steering refusal. ACP (`grok agent stdio`)
   remains the upgrade path for persistent sessions/steering and would add an explicit
   permission handler that auto-approves or denies without asking.
4. **Phase 4 — engine-specific window work.** Frontend consumes the wire contract:
   engine picker in onboarding/Settings with typed `status` and install/sign-in hints,
   capability-gated steering/subagent/host-tool affordances, and a clear unavailable
   state instead of fake controls. No engine-specific UI language beyond the picker and
   states; dispatch result rendering stays the same shape for every engine. Host tools
   for CLI engines via MCP (a daemon-owned stdio MCP server presenting
   `monkey.dispatch` and issue tools) is the next daemon slice if root-bot autonomy on
   non-omp engines matters; it is not built in phase 1.

Not in scope: a plugin system, forking or reimplementing any vendor CLI, a second
agent runtime, or changing the domain's dispatch record/result shape.
