# AGENTS.md

Instructions for coding agents working in `charliemartin0/monkey`. Read
`docs/direction.md` before changing product behavior, and `docs/architecture.md`
before changing crates, the wire, the engine adapter or storage. `CONTRIBUTING.md`
has the full build, test and PR workflow.

## Layering (a rule, not a preference)

- `crates/monkey-domain` is pure: records and invariants only. No serde, files,
  clock, HTTP or processes.
- `crates/monkey-app` holds use cases and ports (`ProjectStore`, `Model`, `Image`,
  `Engine`/`Session`, `Dispatcher`/`DispatchRun`, `Clock`, `PullReader`,
  `Landing`). No filesystem, HTTP client or process code.
- `crates/monkey-fs` is the only crate that knows on-disk shapes.
- `crates/monkey-omp` spawns and translates `omp`; it holds no product rule.
- `crates/monkeyd` wires adapters and owns the socket/scheduler; no product rule.
- `crates/monkey` is the Rune window, a driving adapter. A product rule in the
  view or wire translation is a bug.

## Direction (respect these)

- **Bots own threads.** One root bot **Monkey**, a project bot created with each
  project, specialists beside them. No thread exists without a bot. The root bot
  acts everywhere; other bots act only where the project lists them. Prefer "bot"
  in new prose and code; `captain` in existing fields/routes (`Role::Captain`,
  `captains`, `Issue::captain()`) is compatibility vocabulary, not a second
  concept.
- **Home is mission control.** The root bot's full-width dashboard shows what
  needs the person, projects/open issues, sessions and a root-conversation door.
  Do not turn it back into a transcript or a chooser page. Suggestions become asks
  and never act on their own.
- **Issues carry the goal.** Issues are the unit of work a bot files, with status
  `todo`/`in_progress`/`in_review`/`done`/`canceled`; comments are bot-authored.
  A dispatch linked to an issue receives its persisted goal as context, not
  permission.
- **Plans are retired as a user surface.** The plan record/routes exist for
  compatibility, but no window surface renders a plan and no bot parks work on a
  gate. Do not restore plan UI or add plan-centric flows; something that needs the
  person is an ask in that bot's conversation.
- **Asking is person-facing.** An ask is a question with a resolution, answered in
  the window or CLI. Bots do not decide for the person. A proposal is an ask; a
  dispatch cannot ask mid-work — its `questions` become asks after settlement.
- **No tool-approval prompts.** A tool call is never gated on the person; the
  engine adapter auto-approves a permission dialog with the engine's allow
  response rather than surfacing an ask. Nothing is applied to the project tree
  until the person chooses `apply` for that dispatch; a dispatch that settles
  with changes pushes its branch and opens its own **draft** pull request, and
  a refusal degrades honestly (the typed reason is journalled, `pull` stays
  null, the person retries). Never mark a PR ready, merge or approve from
  background work.
- **Dispatches are isolated background work.** One `task` item in a worktree,
  typed result (`summary` required; `changed`, `findings`, `questions`, `report`),
  terminal state only. When a dispatch tied to an issue settles without
  questions, the issue moves to In review (never off Done or Canceled). A late
  frame must not walk back a cancel. Do not infer a result from prose.
- **Engines behind one port.** `omp` 19.6.1 is the default and is never forked or
  vendored; `monkeyd` owns every child and the window never talks to omp. Claude
  Code (`monkey-claude`), Codex CLI (`monkey-codex`) and Grok Build (`monkey-grok`)
  are built adapters behind the same port. Do not add engine-specific branches to
  the domain/app/store/window. opencode may be a donor for MIT
  components with attribution and a pin, never the app shell.
- **External agents drive Monkey through its tools.** `monkeyd mcp` is a thin
  stdio MCP adapter over the daemon socket: 42 typed tools by noun, no state/port/
  token, never starts the daemon. Keep tools one-to-one with daemon behavior; do
  not expose config/credential writes, daemon lifecycle, bot creation, `AGENTS.md`
  writes or plan writes; landing is only the explicit `dispatches_land` call and
  never merges or marks a PR ready (see `docs/mcp.md`).
- **The product is not a service.** No account, billing, hosted cloud or upsell.
  A missing endpoint is an error the window shows.
- **The window is Rune at the pin in `rune-pin.toml`.** No webview, CSS stack or
  chart crate. The surface theme is the measured Capy dark token ladder
  (`project-monkey/design/capy-reference/web-capture/CATALOG.md`; Charlie's
  2026-12-18 call): bg `#09090a`, panel `#121213`, raised `#1a1a1b`, popover
  `#222223`, text `#ebebec`, muted `#a3a3a6`/`#8e8e93`/`#5d5d60`, borders white
  .09/.14/.20, accent `#456af6`, radii 4/6/10, motion 150/200ms
  `cubic-bezier(.23,1,.32,1)`. The Monkey mascot/logo mark remains from `brand/`;
  brand assets are not GPL; do not re-encode them. Preserve the approved
  mascot/wordmark/tagline and the Issues pane and conversation tabs.

## Safety and secrets

- No secrets in argv, logs, tests, PR bodies, request bodies or the window. A
  model key lives in a 0600 file and travels as `Authorization: Bearer` or the
  engine child's environment. Never commit a key, token or private data.
- Do not delete or overwrite inferred data carelessly: a daemon restart reconciles
  interrupted turns and fails in-flight dispatches; keep compare-and-set writes
  for live dispatch state and never overwrite an existing bot/project `AGENTS.md`
  from the creation path.
- Do not run destructive git commands (`git reset --hard`, `git checkout --`,
  `git clean`) unless explicitly asked. Do not rename public wire/on-disk fields
  as drive-by refactors.

## Verify and ship

- Run `cargo test --workspace` and `cargo clippy --all-targets --workspace` before
  reporting; both must be green/clean. State what you ran and what you did not
  verify.
- Branch with a conventional prefix (`feat/`, `fix/`, `docs/`, `refactor/`,
  `chore/`). Open pull requests as drafts first; do not mark a PR ready, merge it,
  enable auto-merge, force-push or amend unless explicitly asked.
- Say "planned" or "not yet" for anything not built. Every factual claim in docs
  must be true against the code at the time you write it.
- Keep changes minimal and match nearby conventions. Comments only when asked or
  where a non-obvious invariant needs naming; no scratch/repro files in commits.
