# Multi-model roles and quota-aware fallbacks

**Design draft, 2026-12-20. Not implemented.** Scope: omp 19.6.1 behind
Monkey's existing engine port; no new runtime, automatic PR landing, or live
configuration changes. This supersedes the proposed separation in
[Jev routing §3.6](jev-routing.md) that leaves all omp roles untouched.

## Today and the constraint

`[engine]` names one model, one key file and one agent directory. Managed
onboarding writes a `models.yml` with one `monkey` provider and one model, then
`start_managed` prepares an omp binding; `start_omp` handles the legacy path.
`POST /config/engine` and `/config/engine/settings` are existing, different
settings paths. In `monkey-omp`, preparation reads one key and gives its value
to every environment name found in the model file. That is **not** multi-key
support. A routed `SessionRequest.model` changes the spawn argument only for a
new session: an already cached session is returned without applying it.

The opt-in `[route]` machinery already has rules, priced and Jev routing,
Synthetic quota, a `RouteRecord` on dispatches and turns, and an engine registry.
It is disabled by default. `jev.rs` is an optional System One client, not a
provider or fallback executor. Do not build another independent router or
silently enable Jev.

## One configuration, two decisions

Monkey owns a **role's ordered candidates** and eligibility. The existing
`[route]` policy may choose the *work class / preferred eligible candidate*;
fallback execution consumes that same role list, never a second model inventory.
With routing disabled, use the role's first eligible entry in declared order.
With rules/priced/Jev enabled, constrain their shortlist to the role candidates;
the router's selected candidate is tried first, then remaining eligible
candidates in declared order. A failed Jev decision degrades to rules as today.
Never permit the router to invent a model or paid route outside the list.
Keep existing `[route.models]` strength, burn, price and ability metadata keyed
to selectors during migration; they are policy annotations, not another chain.
Old `[route]` configurations retain current behavior until an explicit roles
migration; conflicting new and old configuration is refused with guidance, not
merged by guesswork. Retain old record and wire readers.

Expose omp's chat roles `default`, `smol`, `slow`, `vision`, `plan`, `commit`,
`tiny`, `memory`, `task`, `advisor`, and `widget`; unconfigured roles preserve
omp's own automatic selection/inheritance, including its special `tiny` and
`advisor` behavior. Monkey conversation uses `default`, dispatch uses `task`;
omp's internal consumers use their own roles. `plan` is an engine role, not a
return of the retired plan UI. Capability roles `image`, `web`, `speech`,
`dictation`, `judge`, custom roles and presets are not edited in v1; preserve
existing omp configuration and diagnose collisions rather than overwriting it.
omp presets snapshot roles and default effort; a future Monkey preset must be a
single snapshot of these same settings, not a second live source of truth.

Illustrative proposed `config.toml` (not supported by today's parser):

```toml
[engine.roles]
default = ["synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1214", "synthetic/infinite:small:vision"]
task = ["@default"]
slow = ["synthetic/hf:zai-org/GLM-5.3", "openai-codex/REPLACE_WITH_AVAILABLE_TERRA_MODEL"]

[engine.providers.synthetic]
base_url = "https://api.synthetic.new/v1"
key_file = "synthetic.key"
auth = "key_file"

[[engine.providers.synthetic.models]]
id = "hf:deepseek-ai/DeepSeek-V4.1-Flash-1214"
context_window = 512000
# max_output_tokens = verified provider limit, required before enabling

[[engine.providers.synthetic.models]]
id = "infinite:small:vision"
# context_window and max_output_tokens: verify current alias metadata before enabling

[[engine.providers.synthetic.models]]
id = "hf:zai-org/GLM-5.3"
context_window = 512000
# max_output_tokens = verified provider limit, required before enabling
```

This is deliberately **not runnable**: fill exact output limits and alias
capabilities from the current provider catalog or an explicitly entered,
provenanced value. Synthetic's [model catalog](https://dev.synthetic.new/docs/api/models)
currently lists 512k context for those two named models, but does not supply
their output ceilings there; do not substitute context size, arbitrary generic
defaults, or a different model's ceiling. `infinite:small:vision` is the alias
the current catalog actually lists; aliases and underlying models can change.
Infinite requires streaming, is slower, and requires an eligible subscription.
Do not infer that every `infinite:*` alias, account, modality, or model supports
the example. Verify endpoint's `api`, reasoning, input modalities, limits and
streaming support too; reject unsupported or unknown capability rather than
claiming a valid projection. Use the catalog's exact integer values rather than
assuming whether a displayed `k` is decimal when machine metadata exists.

Each configured key-backed provider becomes a distinct `models.yml` provider,
with its own unique environment variable name and a list of model entries:
`id`, `name`, actual `api`, `reasoning`, `input`, `contextWindow`, `maxTokens`,
and known cost metadata. The adapter loads each 0600 file into **only** its own
child environment variable; no key in TOML values, argv, logs, response bodies
or generated YAML. Avoid writing zero as an assertion of free pricing: unknown
pricing remains unknown in Monkey and must not drive priced routing. Omp's
required cost field, if any, needs a documented compatibility representation
that is never interpreted as actual cost by Monkey.

Codex subscription is omp's native `openai-codex` OAuth provider, not an
OpenAI API key and not a generic OpenAI-compatible `models.yml` entry. Reuse
omp's supported sign-in and catalog through a secure, persistent agent state;
verify auth availability to the managed child without copying secrets into
config or assuming `terra` is a public Codex model ID. A separate OpenAI or
Z.ai key-backed provider requires its own endpoint, file, model metadata and
explicit paid-route consent. Support for provider-specific auth and metadata is
gated on an integration test against the pinned omp; missing auth is a visible
skip, not a silent provider substitution. Migration maps the legacy managed
`monkey/<id>` and its existing key to an equivalent one-entry role without
changing the endpoint or discarding sessions, custom overlays, or legacy config.

Role entries are exact `provider/model-id` selectors, optionally with an omp
effort suffix, or a sole `@role` inheritance entry. Preserve order; validate
duplicates, empty lists, missing providers, alias cycles, capability and context
fit. No wildcards or fuzzy matching in Monkey v1: omp accepts broader selectors,
but exact entries make eligibility and attribution auditable. An unconfigured
role inherits omp behavior; a configured role's list is the complete chain,
with no implicit global append. `@default` explicitly opts into the whole
default chain. Never override a more specific role with a global fallback.

## Runtime contract

```mermaid
flowchart TD
    A[Turn: default / dispatch: task] --> B[Resolve role inheritance and ordered candidates]
    B --> C[Filter capability, auth, billing consent, fresh quota and cooldown]
    C --> D{Optional existing router enabled?}
    D -->|no| E[First eligible in role order]
    D -->|yes| F[Rules / priced / Jev selects from eligible role candidates]
    F --> G[Selected first; remaining candidates in configured order]
    E --> H[Attempt through engine port]
    G --> H
    H --> I{Result}
    I -->|served with evidence| J[Persist actual model and reason]
    I -->|safe retryable failure| K[Record attempt and cooldown; next candidate]
    K --> H
    I -->|unsafe retry / exhausted| L[Typed refusal, attempts and recovery]
    I -->|no attribution evidence| M[Persist attempted model; actual unknown]
```

* A fresh Synthetic `/v2/quotas` weekly-plan snapshot at or beyond the person's
  reserve excludes only candidates charged against that same account/budget;
  an explicitly configured eligible Infinite candidate is not excluded just
  because the metered weekly budget is exhausted. Reuse the existing cached
  `SyntheticQuota` port and parser, with freshness, timestamp and unknown state.
  Stale/failed/malformed quota is **unknown**, not exhausted or available:
  try the primary normally and react to a real response. Do not expose quota
  credentials. Provider quotas are advisory and may race concurrent requests.
* 429 with a reliable reset/Retry-After cools down the affected account/model
  scope; absent a reliable scope use a conservative bounded candidate cooldown.
  Distinguish weekly exhaustion from a short rate limit where the provider says
  so; do not manufacture a reset time. Codex subscription limits are known
  only when the pinned omp exposes supported evidence; otherwise show unknown,
  use a classified provider response, and do not invent a quota API. Account
  reset or cooldown expiry makes primary eligible **for the next turn or new
  dispatch**; never interrupt a running successful request to revert.
* Fail over on classified quota/rate-limit, unavailable/auth-rejected candidate
  or transient provider failure. Bounded attempts, one per candidate per
  resolution, no cycles. Invalid request, context overflow, cancellation,
  policy refusal and malformed configuration are not blanket retryable. No
  fallback to a metered API merely because a subscription failed: each paid
  candidate must be explicitly enabled. Context and modality must fit each
  candidate; never truncate history silently.
* Retry only before a request has emitted visible output or invoked tools.
  After output or side effects, do not replay a turn/dispatch automatically:
  return a typed partial/unsafe-to-retry outcome and retain evidence. A dispatch
  must not execute tools twice or create duplicate worktrees/PRs. Cancellation
  wins races with late frames and no retry may revive canceled work.
* Monkey's resolver is authoritative for top-level turn/dispatch failover.
  Avoid two retry owners: do not project equivalent omp `retry.fallbackChains`
  for those managed requests. Omp already supports model role comma lists,
  `retry.fallbackChains`, `fallbackOn`, `fallbackRevertPolicy`,
  `usageAwareFallback`, and presets ([roles documentation](https://omp.sh/docs/roles)).
  For internal omp role requests, preserve native settings initially; do not
  claim Monkey quota policy or exact internal attribution covers them. Verify
  the pinned version's overlay precedence and retry-off behavior before enabling
  managed top-level fallback. If it cannot be isolated, refuse conflicting
  native chains, not silently run both.
* Record decision and each sanitized attempt separately from outcome, extending
  existing `RouteRecord` compatibly: role, policy source, attempted selector,
  skip/failure code, actual provider/model **only when evidenced**, and whether
  response was partial. Multiple provider calls in a turn must not be flattened
  to a fictional single serving model. Propagate actual-model evidence from omp
  RPC events/response metadata if available; verify exact pinned protocol in a
  fixture. If absent or ambiguous, report `actual_model: unknown`, never infer
  success from the spawn flag. No raw provider responses or secrets in records.
  Preserve CAS transitions when recording dispatch outcomes.

The session adapter must apply a new target at a safe turn boundary via a
verified omp RPC model switch, or safely reopen/resume with history intact.
Cached `open` alone does neither. If neither is proven, refuse model change for
that live session with a typed reason rather than misroute; cross-engine resume
is deferred because engine-native session histories are incompatible. Dispatch
agent model and session spawn must both receive the same resolved candidate.

## Person-facing surfaces and refusals

Settings needs a roles table (role, inherited/automatic state, ordered
selectors, add/remove/reorder, effort and capability validation), provider
connection cards (endpoint, model catalog with actual context/output limits,
separate key-file status and secure key setup, subscription sign-in status),
and a preview showing selected candidate, quota freshness and why others are
skipped. Indicate Infinite's slower streaming and explicit paid fallbacks.
Never display key bytes. Existing settings writes must preserve unrelated TOML,
be atomic, validate before replacing a binding, and refuse `active_turn` rather
than disturb active sessions. A failed projection/start leaves the old binding
and durable config usable. Keep `/config/engine` and `/settings` compatibility.

Doctor and existing read-only MCP/daemon views expose configuration validity,
auth presence, quota known/stale/unknown, projected roles, candidate eligibility,
and last sanitized decision/actual-unknown. MCP remains one-to-one with daemon
behavior: no credential/config writes, login, daemon control or new automatic
actions. Surface the same `RouteRecord` reason on a turn/dispatch, not a new
independent display source.

Return typed `no_eligible_model` / `fallback_exhausted` with per-candidate
sanitized reason (`quota_exhausted`, `rate_limited`, `auth_unavailable`,
`provider_unavailable`, `context_incompatible`, `paid_not_allowed`), known
retry time if supplied, and corrective action. `unsafe_to_retry` distinguishes
partial output/tool activity; explicit cancel stays canceled. These are
refusals, not asks from an active dispatch. Preserve existing results and make
unknown observations explicit in wire, doctor and UI.

## Draft implementation stack, bottom up

Each layer has its own draft PR against the preceding branch, remains
independently useful on merge, and leaves the feature disabled until its own
contract is verified. No layer enables auto-merge or marks a PR ready.

1. **Role schema and read-only diagnostics (small).** Parse/validate optional
   role lists, inheritance and legacy mapping; read-only settings/doctor view.
   No projection or routing change. Tests: old config round-trip and identical
   behavior, ordering, cycles, bad selectors, unknown fields, redaction.
2. **Multi-provider projection.** Add typed provider/model metadata, separate
   secure key bindings and atomic managed projection; preserve sessions and
   legacy settings. One-entry config still works. Fixture tests inspect YAML,
   two distinct child envs, permissions, rollback and `active_turn`; native
   Codex auth only after pinned-omp integration proves the state path.
3. **Top-level role selection and evidence.** Resolve `default`/`task`, reuse
   the existing router's shortlist, pass selection through both ports; extend
   `RouteRecord` and wire with attempted versus observed actual. Tests cover
   cached sessions, resume, old records, explicit unknown and disabled routing.
   If safe switching/attribution cannot be proven, refuse that operation.
4. **Quota and bounded fallback.** Reuse Synthetic quota, add freshness and
   classified response/cooldown handling, safe retries, no paid drift, typed
   exhaustion and cancellation. Fake providers and pinned-omp RPC fixtures
   cover weekly exhaustion → Infinite, unknown quota, 429, reset, unsafe partial
   output/tool call, context mismatch and concurrent cancellation.
5. **Window and read-only visibility.** Roles/provider settings, diagnostics,
   preview and reason display backed by the same daemon state. Test edit/reorder,
   busy/rollback/refusal, accessible unknown/partial states and no secrets.
   MCP exposes only matching daemon reads; no config/credential write tools.

Run workspace tests and clippy for every implementation layer; use fake
providers and no real credentials. Pinned-omp protocol/auth behavior, real
provider limits and billing semantics require explicit integration verification
before claiming end-to-end support. This design PR changes no runtime behavior.

## Decisions for Charlie to confirm

1. Should `task` explicitly inherit `default`, or start with its own slower,
   subscription-preserving Infinite chain?
2. Is opt-in per paid fallback sufficient, or should all usage-priced fallbacks
   be disabled until a separate spending policy is set?
3. Should unconfigured specialized omp roles remain automatic, or should
   Settings offer a one-click preset that pins them?
4. Is returning to primary on the next turn after cooldown preferable to a
   sticky fallback for the whole session?
