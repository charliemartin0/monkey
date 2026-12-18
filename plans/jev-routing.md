# Jev compatibility and model routing

Status: **design and research, 2026-12-18**, with **slices 1, 2, 3, 4 and 5
implemented** on 2026-12-18 (Synthetic quota provider, subscription rules on
dispatch and session open, priced mode over embedded ability/price snapshots,
engine-kind selection, opt-in `[route]` read and write, `RouteRecord` on
dispatches and thread entries, quota view, route preview, and the Jev System One
backend with typed questions and degradation). No window change
(`crates/monkey`). The reference snapshot beside this file is
`plans/jev-routing.reference.json`; runtime snapshots live in
`crates/monkey-app/data/`.

Charlie's directive (2026-12-18): “integrate Jev compatibility directly into
Monkey. OMP supports Jev for routing etc but I think it's a bit weak so we should
make our own.” Two user types and one constraint shape the design:

- **Subscription users**: usage as a percentage of quota is a routing factor; the
  goal is to get the work done on the subscription allowance and spend it down
  before the next reset rather than leaving it unused or drifting onto priced
  usage.
- **Key-priced users**: price depends on the provider and on the harness serving
  the model (for example an Anthropic model can cost less through an Anthropic
  harness such as Claude Code than through an omp API-key route).
- Charlie uses Synthetic models. Monkey stays local: no cloud, no account, no
  billing, no telemetry. A Jev backend talks to a user-configured TypeSafe
  endpoint with the user's own key in a 0600 file.

This document records what Jev and the surrounding data sources actually expose,
what omp 19.6.1 does with Jev today and where that is weak, then specifies
Monkey's own daemon-side routing layer, its ports, policy, wire/config sketch,
and an ordered slice plan.

---

## 1. Summary of the design

1. **A Router port in `monkey-app`** takes the work class (`ConversationTurn` or
   `Dispatch`), the instruction, an estimate of context size, the available engine
   candidates and their capabilities, and the current budget state. It returns a
   `RouteDecision`: engine kind and model string (or explicitly leave the
   configured engine/model default), a reason, the backend that decided, Jev
   confidence when Jev answered, and any degradation reason.
2. **Deterministic rules are the default backend and the offline fallback.**
   Rules filter candidates by availability, context fit and capability, apply the
   active budget mode, and choose with stable, auditable arithmetic.
3. **Jev is one decision backend, not the default and not the whole router.** It
   receives typed `Choice`/`Noul` questions over TypeSafe's System One HTTP API
   (`POST /v1/systemone`) about candidates that deterministic rules have already
   declared eligible, including their ability, price and quota features. A low
   probability, timeout, error, malformed answer or missing key never produces a
   guessed route: the rules result is used and the failure is recorded with why.
4. **A Budget/Quota port in `monkey-app`** supplies one active mode:
   - `subscription`: a quota snapshot (`usage_pct`, remaining, `renewsAt`) from
     Synthetic first, preferring subscription-eligible models while allowance
     remains and spending allowance down before renewal;
   - `priced`: a per-model price table keyed by model and harness/engine so
     provider-harness discounts are representable.
5. **Routing runs in the daemon, before spawning**: it picks the engine kind and
   `--model` when a dispatch starts and when a thread's session is (re)opened.
   It feeds omp; it does not fork or rewrite omp's internal routing (`judge`,
   `auto-thinking`, `auto-prewalk`, retry/account router). Every decision is
   recorded on the dispatch or turn so the window/Home can explain it later.
6. **Config/wire** follows the post-#88 settings shape: a `route` section on
   `GET /config`, a save route for routing settings, Jev and quota keys through
   the same 0600 key-file machinery, an abilities snapshot version, and a typed
   `POST /route/preview` endpoint for inspecting the current decision and
   candidates.
7. **Slices**: the first is deliberately small — Synthetic quota provider plus
   subscription-aware deterministic rules on the dispatch path, with the route
   decision recorded on the dispatch. Jev backend is a later slice; abilities/prices
   and engine-kind selection sit between them.

---

## 2. Research findings

All web sources were fetched on **2026-12-18**. Source URLs are collected in §8.

### 2.1 Jev / TypeSafe System One: the API contract

Jev is TypeSafe's System One model: send a `state` (string, object or array; may
include images) and a map of typed `questions`; get one typed answer per question
with probability distributions and, for some question types, confidence. It is
not a chat model (no free-text output; output tokens are reported free of charge).
A client can use it with no SDK: one `POST`, JSON in, JSON out.

**Endpoint and authentication**

- `POST https://api.typesafe.ai/v1/systemone`
- `GET https://api.typesafe.ai/v1/models` lists model names/aliases for the
  account (`{ models: [{ name, description, release_date }] }`).
- `Authorization: Bearer <API key>` on every request.
- Optional US-only region endpoint `https://api.us.typesafe.ai`, same path and
  body, priced at 1.1× the model rate. The model's `baseUrl` is therefore a
  configuration field, not a constant.
- `Content-Type: application/json`; UTF-8 without BOM; body at most 32 MiB;
  objects/arrays nested at most 64 levels; finite numbers only. `gzip`/`zstd`
  request bodies are accepted.
- Optional danger-zone headers: `TypeSafe-Danger-Zone-Images: true` for assets/box
  questions; `TypeSafe-Danger-Zone-Long-Context: true` for the 262k-token long
  context limits. Routing does not need either.

**Request body** (OpenAPI 0.2.0, `SystemOneRequest`):

```json
{
  "model": "jev-latest",
  "state": "I was charged twice for my subscription this month.",
  "questions": {
    "billing": { "type": "noul", "instructions": "Is this message about billing?" },
    "department": {
      "type": "choice",
      "instructions": "Which team should handle this?",
      "criteria": {
        "billing": "Charges, invoices, payment problems",
        "technical": "Bugs or integration problems",
        "sales": "Pricing or account questions"
      }
    },
    "severity": {
      "type": "score",
      "instructions": "How severe is the reported issue?",
      "criteria": ["Cosmetic", "Broken, workaround exists", "Blocking, no workaround"]
    }
  }
}
```

- `model` required: a model id or alias (`jev-latest`, `jev-preview`,
  `jev-1.16.0`, `jev-1.14.0`, ...).
- `state` required: `string | object | array`. Every question is evaluated
  against the same state, in parallel and in isolation; adding questions barely
  changes latency but costs tokens.
- `questions` required: non-empty map from client-chosen id to a question; the
  id is not sent to the model and the answer is returned under the same id.
- Question types:
  - `choice`: `criteria` map of option name to description (1–255 options);
    `instructions` optional. Returns `choice`, `probabilities` (keyed by option),
    `confidence`.
  - `score`: ordered `criteria` array of 1–10 levels (level index is 0..n-1);
    `instructions` optional. Returns `score` (probability-weighted expected
    position, can be fractional), `probabilities`, `legend`, `confidence`.
  - `noul`: yes/no probability; `instructions`; optional `criteria: {true, false}`.
    Returns `noul` in 0..1. No separate `confidence`; the value itself is the
    probability.
  - `box`: locate something in an attached image; Jev 1.14+; requires image
    asset handling and the images header. Not used for routing.
- `instructions` and `criteria` entries can be strings, objects or arrays.
  Optionally `assets` maps placeholders to images (`type: "image"`, `format`,
  `data_base64` or multipart `part`) and requires the images header.

**Response** (`SystemOneResponse`):

```json
{
  "model": "jev-1.14.0",
  "answers": {
    "billing": { "type": "noul", "noul": 0.98 },
    "department": {
      "type": "choice",
      "choice": "billing",
      "confidence": 0.31,
      "probabilities": { "billing": 0.35, "technical": 0.35, "sales": 0.30 }
    },
    "severity": {
      "type": "score",
      "score": 1.48,
      "confidence": 0.52,
      "legend": { "0": "Cosmetic", "1": "Broken, workaround exists", "2": "Blocking, no workaround" },
      "probabilities": { "0": 0.0, "1": 0.52, "2": 0.48 }
    }
  },
  "usage": { "input_tokens": 357, "output_tokens": 38 }
}
```

- `response.model` is the versioned model that answered (which may differ from
  the requested alias). Clients should log it.
- `confidence` is computed from the probabilities (1 = all mass on one outcome,
  0 = evenly spread). For a `Choice` it is derived from the top probability, so
  TypeSafe's own guidance is to threshold on `probabilities[choice]` (the
  probability the chosen option is right) rather than treating `confidence` as a
  second independent check; for a `Score`, low confidence can flag an answer
  split between distant levels. Thresholds should scale with risk and are the
  caller's domain policy. `Noul` has no confidence field; its value is the
  probability.
- TypeSafe's patterns relevant here: atomic questions composed in code; multiple
  questions per request (speculative fan-out); a companion `Noul` to catch “none
  of the options fit”; composite scoring by combining several answers with code
  weights; routing by probability/confidence with fallback when uncertain.

**Models, price and limits** (from docs `MODELS` and `/models`):

| Model | Context (per-request / per-question) | Question types | Price |
| --- | --- | --- | --- |
| `jev-1.16.0` (LTSafe, 24 months from 2026-12-16; `jev-preview` points here) | 64k / 32k (262k with long-context header) | Choice, Score, Noul, Box | $0.042/Mtok input standard; $0.021/Mtok intro through 2026-12-31 UTC; output free |
| `jev-1.14.0` (`jev-latest` points here) | 64k / 32k | Choice, Score, Noul, Box | $0.042/Mtok input; output free |
| `jev-1.13.0` | 64k / 32k | Choice, Score, Noul | $0.042/Mtok input; output free |

The per-question 32k default limit matters: a long instruction or state attached
to one question can exceed it even when the whole request fits 64k. Pin a
versioned model id for production and record the answered model, because aliases
move and tuned thresholds are model-version-specific.

**Errors and retry rules**

| Status | Meaning |
| --- | --- |
| 400 | request rule broken (invalid UTF-8, nesting, non-finite number, malformed compressed body, `max_tokens_exceeded` past context length) |
| 401 | missing/invalid API key |
| 413 | body over 32 MiB |
| 415 | unsupported or multiply-layered `Content-Encoding` |
| 422 | body failed validation (missing field, malformed question) |
| 429 | rate limit exceeded (tokens/s or requests/s per org) |
| 529 | TypeSafe temporarily overloaded |

429 and 529 should be retried with exponential backoff honoring `retry-after`
(our SDKs do this; a direct HTTP client must do it itself). Per-organization rate
limits are shown in the TypeSafe console.

**SDK-free call** (the shape Monkey's HTTP adapter implements):

```bash
curl --fail-with-body --silent --show-error \
  https://api.typesafe.ai/v1/systemone \
  -H "Authorization: Bearer $TYPESAFE_API_KEY" \
  -H "Content-Type: application/json" \
  --data-binary @- <<'JSON'
{
  "model": "jev-1.16.0",
  "state": {"work_class": "dispatch", "candidates": ["..."], "quota": {"usage_pct": 12.5}},
  "questions": {
    "route": {
      "type": "choice",
      "instructions": "Which candidate should handle this request?",
      "criteria": {"omp:hf:...": "engine omp; model ...; ability ...; cost ..."}
    }
  }
}
JSON
```

**What “Jev compatibility” means for Monkey**

- Speak the System One HTTP wire directly, SDK-free, from a daemon adapter (and
  allow a configurable `base_url`, so any System One-compatible server that
  implements the same wire works; TypeSafe is the default).
- Send typed questions (`Choice`/`Score`/`Noul`) and parse typed answers with
  their probabilities/confidence; never parse free text and never use Jev as a
  chat completion endpoint.
- Pin/report the answered model version; handle validation/rate-limit/overload
  errors honestly; apply probability thresholds chosen in one place; degrade to
  deterministic rules when the answer is weak or the service is unavailable.
- Keep the key in a 0600 file outside argv, logs, request bodies and the window.
- Do not require Jev to be configured for routing to work: rules are the default
  and the offline path.

### 2.2 What omp 19.6.1 does with Jev, and what is weak

Pinned source: `can1357/oh-my-pi` tag **v19.6.1**, commit
`5ab17fa19e9128932c8cf8a923704e82870fd913` (shallow clone read locally).

**How the integration is built.** omp exposes System One as a *judgment API*
(`packages/ai/src/judgment/native.ts`,
`packages/ai/src/judgment/systemone.ts`): the `typesafe` wire posts the verbatim
`{ model, state, questions }` body to `{baseUrl}/v1/systemone` with
`Authorization: Bearer <key>`; default base URL is `https://api.typesafe.ai`;
default wire model constant is `jev-latest`; the bundled `judge` role in the
catalog/docs uses `typesafe/jev-1.14.0`. Credentials come from
`TYPESAFE_API_KEY` (auth rule `packages/catalog/src/compat/rules/auth/typesafe.kdl`),
with `TYPESAFE_BASE_URL` and `TYPESAFE_DEFAULT_MODEL` overrides. It also supports
other judgment wires in the same abstraction (`openrouter-decisions`,
`openai-decisions`, `google-decisions`, `workers-ai-systemone`,
`liquid-systemone`, `nace-systemone`).

`packages/coding-agent/src/judgment/index.ts` resolves the `judge` role chain
(native judges first, then possible prompted/tiny fallbacks depending on the
caller), retries candidates, caches answers, and journals usage. Questions live
as JSON under `packages/coding-agent/src/prompts/judge/`.

**Call paths that use Jev** (all under `packages/coding-agent/src/` unless noted):

| Path | What it sends | How it reads the answer | What it decides |
| --- | --- | --- | --- |
| `auto-thinking/classifier.ts` + `prompts/judge/auto-thinking.json` | A `Choice` over effort levels (`low`/`medium`/`high`/`xhigh`/`max`, or a local 3-bucket `trivial`/`moderate`/`hard`) with state `{ request }` or `{ solution_space }` (trimmed) | Uses `answers.level.choice` only; ignores probabilities and confidence | Reasoning effort for the current model (not the model itself) |
| `auto-prewalk/classifier.ts` + `prompts/judge/auto-prewalk.json` | A `Choice` over `prewalk`/`primary`/`direct` with state `{ request, previous_request?, previous_response? }` | Validates the distribution; arms prewalk only when `probabilities.prewalk >= 0.7`; 4 s timeout; native judge only | Whether the strong model reasons first and a cheaper target finishes implementing |
| `auto-parallel/planner.ts` + `prompts/judge/auto-parallel.json` | `Choice` of each item's role (`context`/`task`/`wrapup`) and a `Noul` per pair asking whether items are coupled | Uses choices/nouls to split a request | Whether parts of a prompt can run as parallel subagent tasks |
| `tools/act/decide.ts` + `prompts/judge/act.json` | `Choice` over a shortlist of UI elements, then a `Box` second look on a screenshot | Probability threshold 0.85, margin/look-alike checks, box confidence floor 0.6 | Browser/computer-use click target or screen assertion |
| `tools/jfind/*` (cascade), `tools/tool-interceptor.ts`, `edit/magic.ts`, `edit/auto-repair.ts`, `cli/git-tui/ai-stage.ts` | `Choice`/`Noul`/`Score` questions over code, command text or diffs | Probabilities/nouls with thresholds (e.g. find cascade verify threshold) | Search ranking, judged tool policy, edit/staging judgments |
| `session/unexpected-stop-classifier.ts`, `session/precise-stop-classifier.ts`, `session/title-drift-classifier.ts` | `Noul` (e.g. “is this an unexpected stop?”, “does this title still fit?”) with state `{ request?, message }` or `{ title, recent }` | `noul >= 0.5` (stop), `< 0.5` (title drift) | Retry/continuation/title-refresh decisions |
| `auto-graph/planner.ts`, `task/*` (classification/probe), `eval` `judge()` helpers, `metaharness/src/compaction/jev.ts` | Chart-type `Choice`s, task/report `Noul`s, eval judgments, per-turn retention `Noul` (`compaction-keep.json`) | Feature-specific thresholds | Visualisation choice, task completion hints, eval judging, context retention |
| `session/session-advisors.ts`, `modes/...` | Judgment-backed advisor/tool-interception helpers | Same chain | Advisor / policy behaviour |

**What is weak about omp's use for routing**

1. **It does not route engine or model at all in the pinned version.** Jev picks
   reasoning effort (`auto-thinking`), a planning handoff between the active
   primary and a cheap target (`auto-prewalk`), UI targets, search results, or
   classifier booleans. The model and provider come from static roles/settings
   or user choice. Upstream, a Jev model-tier routing PR (#12763) was closed
   following #12604's decision to keep task-specific tier routing outside core;
   it is not in the pinned tree, and #12374 explicitly rules out Jev as `/model`
   (max output tokens is 0).
2. **No budget, quota, price or ability inputs.** The states are request text,
   `{request, previous_request, previous_response}`, problem descriptions, page
   snapshots, diffs or titles. None carry context size, engine capabilities,
   model ability data, per-model prices, provider-harness differences,
   subscription usage percentage, remaining allowance or renewal time. Jev
   cannot see the actual economic choice.
3. **One narrow axis per classifier, with hardcoded thresholds.** Each path asks
   mostly one question (or a small fixed batch) and encodes its policy in a
   constant (0.7, 0.85, 0.5, 0.6). There is no composition of ability, cost,
   quota pressure, context fit and work class in code for model selection, and no
   per-workload weighting that a person can review as one policy.
4. **Confidence/probability handling is inconsistent and often absent.**
   `auto-thinking` ignores both probabilities and confidence and takes the top
   choice; `auto-prewalk` uses `P(prewalk)` but validates/surfaces confidence
   without a unified fallback; `unexpected-stop` and `title-drift` use bare
   `noul >= 0.5`; `act` uses probability thresholds plus box confidence. Some
   paths validate distributions, most do not; a low-confidence answer rarely
   routes to a deterministic fallback with a recorded reason.
5. **Failure is silent or skips an optimization rather than producing an
   explicit route.** If the judge is missing, misconfigured, slow or errors,
   classifiers generally return `undefined`/skip prewalk/leave default, or a
   non-native judge chain may even fall back to a prompted/tiny chat model
   (except native-only paths like prewalk). That is not a deterministic routing
   policy with an explanation, and a prompt fallback is not calibrated Jev.
6. **It cannot choose a different harness/engine where the same model is
   cheaper or better.** omp is one harness; `auto-prewalk` picks a cheap target
   within the omp session, and nothing knows that, say, a model has a different
   measured ability or a provider-harness price on Claude Code/Codex/Grok Build.
7. **No durable, user-visible route record.** Judgment usage is journaled for
   accounting, and some debug/status entries exist, but there is no top-level
   record saying “this dispatch used model X because of backend Y, probability
   p, quota q” that a UI can show as the reason.
8. **No session-level stickiness for a model choice.** omp's effort classifier
   can re-run per request; there is no cache-aware model pinning because it is
   not choosing the model in the first place.
9. **omp does have some quota-aware routing, but not this one.** `retry.usageAwareFallback`,
   `retry.usageReservePct` and `auth.accountPolicies` rank accounts/fallbacks
   using coding-plan quota reports, and explicitly exclude ordinary API keys
   (`docs/settings.md`); they choose credentials/fallback accounts for a provider
   inside omp, not which engine/model Monkey should spawn for a dispatch or
   thread, and they do not read Synthetic's API-key quota. Monkey's layer
   complements this rather than replacing it.

### 2.3 Artificial Analysis coding-agents data

Source: `https://artificialanalysis.ai/agents/coding-agents` (Coding Agent
Benchmarks page, **Artificial Analysis Coding Agent Index v2.1**, fetched
2026-12-18). The index is a composite of three benchmarks, equal weight:

- FrontierCode-AA 2.0 — 132 software-engineering tasks (Cognition, implemented by
  Artificial Analysis)
- Terminal-Bench 4.1 — 66 agentic terminal tasks (Laude Institute)
- SWE-Atlas-QnA-AA — 124 technical Q&A tasks (Scale AI, grading adjusted by AA)

Each benchmark score is the mean over three attempts per task.

**What is exposed per (harness, model, effort)** — we extracted **91 entries**
from the page's embedded payload:

- identity: `agentName`, `agentSlug`, `provider` (model creator), `model.release.shortName`,
  `model.name`, `model.suffix` / `model.effort` (e.g. `Xhigh, Default Fallback`),
  `agentRelease`, creator metadata, `isRouter`, `isUnavailable`,
  `hasTieredPricing`, `variantOf`;
- headline: `indexScore` (Coding Agent Index composite);
- per-benchmark: `evals[]` each with `datasetIndexName`, `weight`,
  `mean.reward`, `mean.inputTokens`, `mean.outputTokens` (plus safety/reward-hacking
  audit counters);
- aggregate `mean`: `reward`, `costUsd` (average pay-per-token API cost per task,
  USD), `agentWallTimeSec`, `steps`, `inputTokens`, `outputTokens`, `cacheTokens`,
  `cacheHitRate`, `totalTokens`;
- `sums.costUsd`, `percentiles.costUsd` / `totalTokens` (p05/p25/p50/p75/p95),
  `versions` per benchmark.

The page states on charts **“No publicly available API”**: there is no official
data API documented for this dataset. However, the page HTML ships a Next.js
Flight payload (`self.__next_f.push` chunks) containing all 91 entries as JSON;
we parsed the objects with `agentSlug` + `indexScore`. That is **fetchable as
data today, but it is scraping an internal page representation**, not a stable
contract; a refresh can break if the page redesigns. Therefore it belongs in a
checked-in snapshot refreshed deliberately, never fetched by the daemon at
runtime.

**Harness matters, not just model** (real values from the 2026-12-18 snapshot):

| Harness | Model (effort) | Index v2.1 | Mean cost/task (USD) | Wall time/task |
| --- | --- | --- | --- | --- |
| Claude Code | Claude Fable 5.2 (Xhigh) | 0.585 | 15.47 | 3195 s |
| Claude Code | Claude Fable 5.2 (Medium) | 0.530 | 2.89 | 908 s |
| Claude Code | Claude Opus 5.5 (Max) | 0.582 | 12.61 | 3919 s |
| Claude Code | Claude Sonnet 5.5 (Max) | 0.563 | 11.40 | 5207 s |
| Claude Code | GLM-5.3-Flash (Max) | 0.389 | 0.58 | 4068 s |
| Opencode | GLM-5.3-Flash (Max) | 0.385 | 0.60 | 4355 s |
| Grok Build | GLM-5.3-Flash (Max) | 0.354 | 0.59 | 7135 s |
| Codex | GLM-5.3-Flash (Max) | 0.278 | 0.59 | 5505 s |
| Codex | GPT-6.3 Astra (Max) | 0.553 | 6.20 | 1360 s |
| Grok Build | Grok 4.7 (Xhigh) | 0.416 | 15.35 | 2198 s |
| Kimi Code CLI | Kimi K3.1 Pro | 0.486 | 2.94 | 2509 s |
| DeepSeek Harness | DeepSeek V4.1 Flash 1214 (Max) | 0.490 | 0.43 | 1163 s |

The same model shows different ability and cost on different harnesses, and
effort changes both sharply (Fable 5.2 Xhigh vs Medium: +0.055 index for 5.4×
cost and 3.5× wall time). That supports per-(model, harness) ability entries.

**Coverage gaps that the design must respect**

- There is **no Synthetic harness** and **no omp row** at this fetch. `Pi` is a
  separate harness; do not silently treat it as omp. Monkey's `omp` engine has
  no direct AA ability row unless one appears later.
- AA model names are display names (`GLM-5.3-Flash`,
  `DeepSeek V4.1 Flash 1214`), not provider model ids
  (`hf:zai-org/GLM-5.3-Flash`). Mapping between them is an explicit, reviewed
  table, never fuzzy matching. An unmapped model has **unknown** ability, not a
  guessed score.
- AA's `costUsd` is pay-per-token API cost, not subscription plan pricing; it
  is useful as a cost dimension for priced mode but not a substitute for
  Synthetic's subscription burn rates.

**Realistic in-repo snapshot approach**

- This PR adds a small reference snapshot at `plans/jev-routing.reference.json`:
  14 AA ability rows across Monkey-relevant harnesses (including the harness
  variance above), 9 Synthetic price rows, and explicit provenance fields
  (`source_url`, `index_version`, `fetched_at`, extraction method, caveats).
  Missing values remain `null`.
- Runtime snapshots live in-repo at `crates/monkey-app/data/abilities.json` and
  `crates/monkey-app/data/synthetic-prices.json` (compile-time embedded via
  `include_str!`, parsed as pure data in `monkey-app/data.rs`; no runtime
  network or filesystem dependency). Configuration overrides live in
  `[route.models]` (`ability`) and `[[route.price_overrides]]`.
- Every snapshot file carries provenance and a `snapshot_version`
  (e.g. `aa-coding-agents-2026-12-18`); tests assert required provenance fields,
  schema validity, and that rows did not appear without a source. The version is
  reported on `GET /config`.
- Refresh procedure: `scripts/refresh-abilities.py` is an offline, manual
  refresh tool. A person saves the source page/JSON locally, runs the script on
  that saved file, reviews the diff, and commits; the script makes no network
  calls, emits sorted pretty JSON with provenance stamps, and leaves the
  committed snapshot unchanged when extraction fails. No daemon/startup fetch,
  no telemetry, no silent updates. If extraction breaks, the committed snapshot
  remains the truth.

### 2.4 Synthetic: subscription, prices and quotas

**Subscription and pricing** (fetched from `synthetic.new/pricing`,
`/pricing/models`, `/rate-limits` and `dev.synthetic.new/docs/api/models`):

- One subscription per plan (Go $9, Standard $30, Big $90, Bigger $300/month in
  the pricing page snapshot); plans include extra usage at API pricing.
- Synthetic uses **weekly credit limits**; there are no separate five-hour or
  monthly limits. Credits regenerate incrementally: +2% of the weekly limit
  every 202 minutes (~3.4 h), so from zero a full week restores the limit. There
  is no penalty for burst usage and no hard lockout waiting for a fixed reset.
  Cheaper models draw less of the weekly limit.
- Pricing has two rates per model: **usage-based price** and **subscription
  discounted rate** (the rate at which tokens draw down the subscription credit
  limit). The model pricing page lists both per Mtok input, cached input and
  output for 9 included models (captured in the reference JSON):

  | Model | Usage input/cached/output per Mtok | Subscription input/cached/output per Mtok | Context |
  | --- | --- | --- | --- |
  | `hf:Amazon-FMR/Ergo` (Beta) | $1.00 / $0.03 / $3.00 | $0.50 / $0.01 / $2.20 | 512k |
  | `hf:deepseek-ai/DeepSeek-V4.1-Flash-1214` | $0.60 / $0.03 / $1.20 | $0.06 / $0.003 / $0.30 | 512k |
  | `hf:moonshotai/Kimi-K3.1-Pro` | $2.00 / $0.20 / $10.00 | $0.75 / $0.07 / $6.00 | 512k |
  | `hf:openai/gpt-oss-120b` | $0.10 / $0.02 / $0.10 | $0.01 / $0.003 / $0.05 | 128k |
  | `hf:Qwen/Qwen3.8-27B` | $0.45 / $0.09 / $2.20 | $0.23 / $0.05 / $1.10 | 256k |
  | `hf:thinkingmachines/Inkling-2-Mini` (Beta) | $0.08 / $0.02 / $0.40 | $0.02 / $0.006 / $0.15 | 1000k |
  | `hf:zai-org/GLM-4.7-Flash` | $0.10 / $0.02 / $0.50 | $0.01 / $0.003 / $0.05 | 192k |
  | `hf:zai-org/GLM-5.3` (Beta) | $1.40 / $0.26 / $4.40 | $0.40 / $0.07 / $2.20 | 512k |
  | `hf:zai-org/GLM-5.3-Flash` | $0.15 / $0.04 / $0.50 | $0.10 / $0.02 / $0.25 | 512k |

- `syn:` aliases resolve server-side and are recommended over pinning rotating
  `hf:` ids: `syn:large:text` → DeepSeek V4.1 Flash 1214; `syn:small:text` →
  GLM-4.7-Flash; `syn:large:vision` → Kimi-K3.1-Pro; `syn:small:vision` →
  Inkling-2-Mini. `infinite:` aliases (currently `infinite:small:vision` →
  DeepSeek V4.1 Flash 1214) do not count against rate limits, are slower, are
  for background agents, and require streaming. `fast:` prefix (or account-wide
  fast mode) runs up to 2× faster and draws 2× rate limit; fast and infinite are
  mutually exclusive. Pinned `hf:` names risk 404 when models rotate.
- Embedding models are included and do not count against the subscription rate
  limit.

**Quotas endpoint** (documented at `dev.synthetic.new/docs/synthetic/quotas`):

```http
GET https://api.synthetic.new/v2/quotas
Authorization: Bearer <SYNTHETIC_API_KEY>
Accept: application/json
```

Documented example response:

```json
{
  "subscription": {
    "limit": 135,
    "requests": 0,
    "renewsAt": "2025-09-21T14:36:14.288Z"
  }
}
```

- `/quotas` requests **do not count against subscription limits**. The docs note
  the API is still under development.
- Secondary source (CodexBar `docs/synthetic.md`, fetched 2026-12-18) observes
  that current Synthetic plans use weekly credit limits and that newer quota
  payloads may carry `planWeeklyLimit` (or older `weeklyTokenLimit`) with
  `percentRemaining`, `nextRegenAt`, `nextRegenPercent`, and `search.hourly`,
  with the legacy `subscription` counter described as retired but still
  returned; it says to ignore the legacy counter when the weekly lane is
  present and to look at root or under `data`. We did not call the endpoint live
  in this research (no key used), so the first implementation must parse
  tolerantly: support the documented `subscription.{limit, requests, renewsAt}`
  shape as the baseline and accept the newer weekly-limit fields when present,
  preserving unknown fields rather than failing. Never invent a percentage: if
  the payload is missing or unusable, quota state is `unknown`, not 0%.
- In practice `requests`/limit may represent quota units; the normalized state
  should carry the raw numbers plus a computed `usage_pct` only when a limit and
  a used/remaining value are present (or a percentage field is supplied).

**Runtime authentication and secrets**

- At runtime Monkey uses the **existing engine key** (the 0600 file configured
  for the engine; default `model.key` under the state root) to read Synthetic
  quotas. The existing key validation (`0600` permissions, non-empty, refuse
  group/world-readable) is reused. The key is never printed, never passed in
  argv, never put in a request body, never logged, never committed, and never
  shown in the window. It travels only as `Authorization: Bearer` on the
  outbound request.
- Jev uses its own optional 0600 file (e.g. `jev.key`) with the same machinery;
  rules mode needs no Jev key. Subscription mode does not need a separate quota
  key when it uses the engine key.
- Quota reads are cached server-side in the daemon with a TTL (default ~60 s)
  and refreshed on demand; on failure the last good snapshot is kept marked
  `stale` with a sanitized error class, matching the safe pattern of not
  inventing numbers and not hammering the endpoint.

---

## 3. Design: Monkey's daemon-side routing layer

### 3.1 Layering and ports

```mermaid
flowchart LR
    UC["monkey-app use cases<br/>(dispatch start, thread session open)"] --> R["Router port"]
    UC --> B["Budget port"]
    B --> Q["Synthetic quota adapter<br/>(monkeyd, ureq, engine key 0600)"]
    B --> P["Price + abilities snapshots<br/>(in-repo JSON, provenance)"]
    R --> RULES["Deterministic rules backend<br/>(pure in monkey-app, always available)"]
    R --> JEV["Jev backend<br/>(monkeyd HTTP adapter, /v1/systemone)"]
    R --> DEC["RouteDecision"]
    DEC --> REC["RouteRecord on Dispatch / turn"]
    DEC --> ENG["Engine adapter spawn<br/>(engine kind + --model override)"]
    REC --> API["GET dispatch / thread / config / route preview"]
```

- **`monkey-app`** declares the ports and owns the rules. It knows no files, HTTP,
  processes or clock; time comes through the existing `Clock` port. New pure
  types: `Router`, `RouteRequest`, `RouteDecision`, `RouteTarget`,
  `RouteBackend`, `RouteRecord`, `WorkClass`, `BudgetState`, `BudgetMode`,
  `QuotaSnapshot`, `PriceTable`, `AbilityTable`, `EngineCandidate`,
  `ModelCandidate`, `DegradeReason`, `RouteReason`.
- **`monkey-domain`** gains a pure `RouteRecord` value (engine/model strings or
  domain-appropriate enum, reason, backend, confidence, degraded reason,
  snapshot versions, timestamp) attached to `Dispatch` and to a turn entry's
  metadata. Existing records without it stay valid (`Option` default `None`).
  Whether `EngineKind` moves to domain or is represented as a validated string
  is an implementation detail for slice 1; the domain invariant is that a
  recorded chosen model is non-empty and the record’s reason is present.
- **`monkey-fs`** serializes/restores `RouteRecord` in `DispatchDto` and the
  thread entry DTO, backward-compatible with existing state files.
- **`monkeyd`** wires: `Budget` adapter (`SyntheticQuota` using `ureq`,
  static/embedded price and ability tables), `JevClient` (`ureq`), the routing
  service used by dispatch/session use cases, and the wire endpoints. No product
  rule lives here beyond translating config/JSON.
- **`monkey-omp` / `monkey-claude` / `monkey-codex` / `monkey-grok`** accept a
  route target/model override in their request and pass it to the CLI
  (`--model`, and for omp the spawn/agent definition). They never decide a route.
- **`monkey`** (window) only reads and renders routing state later; no rule in
  the view.

### 3.2 Router port and input/output types

```rust
pub enum WorkClass { ConversationTurn, Dispatch }

pub struct ModelCandidate {
    pub model: String,               // engine/model id, e.g. "hf:zai-org/GLM-5.3-Flash"
    pub context_tokens: Option<u32>,
    pub price: Option<PriceRow>,     // effective row for (model, engine kind)
    pub subscription_eligible: bool, // for the active subscription provider
    pub ability: Option<AbilityRow>, // exact (harness, model) lookup, else None
    pub is_alias: bool,
}

pub struct EngineCandidate {
    pub kind: EngineKind,
    pub status: EngineStatus,        // only `Ok` can be selected
    pub capabilities: EngineCapabilities,
    pub configured_default: bool,
    pub default_model: Option<String>,
    pub models: Vec<ModelCandidate>,
}

pub struct RouteRequest<'a> {
    pub work: WorkClass,
    pub instruction: &'a str,
    pub context_tokens: Option<u32>, // estimate: prompt + history; None if unknown
    pub engines: &'a [EngineCandidate],
    pub budget: &'a BudgetState,
    pub previous: Option<&'a RouteRecord>, // sticky on session (re)open
}

pub enum RouteTarget {
    Chosen {
        engine: Option<EngineKind>, // None = stay on configured engine kind
        model: Option<String>,      // None = leave model to engine default
    },
    LeaveToEngineDefault,           // no override: configured engine + its default
}

pub enum RouteBackend { Rules, Jev }

pub struct RouteDecision {
    pub target: RouteTarget,
    pub reason: RouteReason,              // typed code + short human detail
    pub backend: RouteBackend,
    pub confidence: Option<f32>,          // Jev confidence/probability when Jev answered
    pub degraded: Option<DegradeReason>,  // why Jev's answer was not used, if any
    pub abilities_version: String,
    pub prices_version: String,
    pub budget: BudgetSummary,            // mode, usage_pct, renews_at, stale, fetched_at
}

pub trait Router: Send + Sync {
    fn route(&self, request: &RouteRequest<'_>) -> RouteDecision;
}
```

- The decision always carries a reason and budget summary. `LeaveToEngineDefault`
  is a real decision: it records “no change” with why (e.g. no eligible
  candidate, no ability data, quota unknown) instead of silently doing nothing.
- Routing must never fail a dispatch or turn: every error path returns a rules
  decision (defaulting to `LeaveToEngineDefault`), and the reason records what
  happened.

### 3.3 Deterministic rules backend (default, offline)

Rules are pure, deterministic and unit-testable, with all thresholds and weights
in one reviewable module (TypeSafe's own guidance for judgment code is to keep
constants in one place). They run in this order:

1. **Build the candidate set.**
   - Start from available engine kinds (`status == Ok`) and their known models:
     the configured default model plus models present in the price/ability
     snapshot for that engine, bounded to configured/known model lists.
   - Eligibility filter:
     - context fit: if `context_tokens` is known and the model has a context
       limit, require `context_tokens + output_reserve <= limit`; unknown limit
       is conservative (not eligible unless it is the configured default);
     - capability requirements: the work class's needed capabilities must be
       present in `EngineCapabilities` (all four engines serve a conversation and
       an isolated dispatch through their adapter; future needs such as omp
       worktree fan-out check `worktree_fan_out`);
     - pricing/quota data requirements per active mode below;
     - availability: never choose a missing binary/logged-out engine.
   - Deduplicate by `(engine kind, model)`, sort deterministically by
     `(engine kind order, model id)` so tie-breaks are stable.
   - If empty: return `LeaveToEngineDefault` with reason `NoEligibleCandidate`.
2. **Mode `subscription`.**
   - Read `BudgetState.quota` for the active provider (Synthetic first). Compute
     `remaining_pct = 100 - usage_pct` only from actual numbers; unknown stays
     `None`.
   - `subscription_eligible` candidates are model rows marked included in the
     subscription for that model/provider (from the price table).
   - If quota is **unknown** and there is no last good snapshot: do not fabricate
     usage; leave the configured default with `QuotaUnknown` (or use the last
     good stale snapshot if one exists, flagged `QuotaStale`).
   - If `remaining <= 0` (or usage is at the limit): do not select
     subscription-only candidates (they would fail/overdraw). Fall through to the
     priced fallback if `allow_overage` is enabled; otherwise
     `LeaveToEngineDefault` / `QuotaExhausted`.
   - While remaining allowance is above the reserve threshold (default
     `reserve_pct = 10`, configurable):
     - never choose a priced route if a subscription-eligible candidate meets the
       capability/context floor (`PreferSubscription` reason records
       `usage_pct` and remaining);
     - among eligible candidates, choose by ability for the work class with a
       lower subscription-burn tie-break. `Dispatch` uses a lower ability floor
       (background work accepts a cheaper working model) and prefers lower
       burn; `ConversationTurn` uses a higher ability floor.
   - **Spend-down before reset**: subscription credits are treated as an
     allowance to use on the work rather than save by paying priced routes. As
     the renewal horizon approaches (time until `renews_at <= spend_down_hours`,
     default 24 h), or whenever allowance remains comfortably above reserve,
     prefer the strongest subscription-eligible model that meets the floor for
     the work class so remaining allowance is spent before it regenerates,
     instead of leaving credits idle. Near the reserve, switch downgrade for
     `Dispatch` to the lowest-burn subscription-eligible model (or a zero-quota
     `infinite:` alias when configured) to protect the tail. Every branch records
     its reason code with `usage_pct`, remaining percentage, `renews_at` and the
     chosen model’s subscription burn rate.
   - Synthetic details that feed this: the subscription-discounted input/cached/
     output rates are the burn rate; `fast:` doubles draw; `infinite:` draws no
     quota but is slower and streaming; `usage_pct` is computed from the quota
     snapshot (`usage_pct = used / limit * 100`, or `100 - percentRemaining` when
     a percent field is supplied). These are data, not hardcoded assumptions.
3. **Mode `priced`.**
   - Use every eligible candidate with a known price row for its
     `(model, engine kind)` harness; a base `(model, *)` row is a fallback only
     when no harness-specific row exists. Unknown price excludes a candidate from
     cost optimization; if no candidate has usable price/ability data, return
     `LeaveToEngineDefault` with `NoPricedCandidate`.
   - Apply the work class’s ability floor. Candidates below the floor, or with
     unknown ability, are not downgraded into blindly while a measured candidate
     exists; unknown ability only allows the configured default.
   - Estimate expected cost from context size and price row: input tokens ×
     input rate + cached portion × cached rate (0 cached fraction assumed unless
     known) + output reserve × output rate; when context is unknown, use price
     per Mtok normalized and record `ContextUnknown`.
   - Choose the lowest expected-cost candidate that meets the ability floor;
     tie-break higher ability, lower wall time if present, then stable id. This is
     where a provider-harness discount wins: e.g. an Anthropic model can have a
     row for `engine: claude-code` (harness price) and a different row for
     `engine: omp` (API-key price); the scorer simply sees the effective row for
     each candidate. No discount is inferred when a row is absent.
4. **Stickiness.** On a session (re)open, if `request.previous` has a chosen
   engine/model that is still eligible under the current candidates, budget mode
   and snapshots, keep it (`StickyKept`) so the provider’s prompt cache and the
   thread’s model continuity survive. Reroute only when the previous target is
   no longer eligible (quota exhausted, model missing, snapshots/mode changed) or
   there is no previous route. Dispatches are fresh decisions per dispatch.
5. **Defaulting.** If the best candidate is the configured default engine/model
   or no candidate improves on it, the target may be `LeaveToEngineDefault` with
   the decision recorded (no unnecessary override).

### 3.4 Jev backend (one decision backend)

Jev is selected only when `[route] backend = "jev"` and an endpoint/key are
configured; the default is `rules`. Jev **refines the rules' eligible set** and
can never introduce a candidate the rules excluded or violate the active budget
constraints.

**Question construction**

1. Rules perform eligibility/context/capability/budget filtering and produce a
   shortlist of candidates with effective features (ability index and provenance
   version, expected price or subscription burn, subscription eligibility, context
   limit, engine kind/capabilities).
2. Build one System One request (one HTTP call; multiple questions are evaluated
   in parallel):
   - `model`: pinned versioned id, default `jev-1.16.0` (LTSafe; configurable;
     `jev-latest` currently resolves to 1.14.0 — pin deliberately).
   - `state`: an object with `work_class`, a bounded `instruction` excerpt
     (default max 2000 chars; no transcript, files, env or secrets),
     `context_tokens` when known, `mode`, normalized quota (`usage_pct`,
     `renews_at`, `reserve_pct`, `stale`), and `candidates`: each with
     `id`, `engine`, `model`, ability score + source/version (or null),
     subscription inclusion and burn rates, usage price, context limit.
   - `questions`:
     - `route`: a `Choice` over candidate ids. Each criterion description carries
       the features (engine/model, ability index and its source, context fit,
       expected price or subscription burn, subscription eligibility) so Jev
       compares the same facts the rules would.
     - `fits`: a companion `Noul` asking whether any listed candidate actually
       satisfies the instruction's capability/context needs (the documented
       “companion Noul” pattern to catch “none of these fit”).
     - Optionally a `Score` for difficulty/capability need when a work class
       wants Jev to weigh more than candidate preference; kept out of v1 unless
       preview data shows it helps.
3. Combine answers in code (never let Jev do budget arithmetic):
   - validate answer types and that `route.choice` is one of the candidate ids;
   - validate probabilities are finite in `[0,1]` and sum to ~1 (tolerance
     `1e-3`), as omp's prewalk does for its calibrated distribution;
   - use `top_probability = probabilities[choice]` as the action threshold
     (TypeSafe's recommended number for a `Choice`); also store `confidence` as
     reported;
   - if `fits.noul < 0.7`, treat the candidate fit as uncertain: fall back to
     rules and record the noul (a middle band 0.3–0.7 has its own outcome in
     code; below 0.3 means none fit — leave to engine default / rules);
   - if `top_probability < min_probability` (default 0.65–0.70, one constant):
     fall back to the rules decision, record `JevLowConfidence` with the Jev
     suggested choice and probability as context (not as the route);
   - otherwise accept the Jev choice as the decision (`backend: Jev`,
     `confidence: Some(top_probability)`, reason names the Jev answer; the Jev
     model id and snapshot versions are recorded).

**Failure and degradation matrix** (never fabricate a Jev response):

| Condition | Decision used | Recorded `degraded` |
| --- | --- | --- |
| backend is `rules` | rules | none |
| backend is `jev`, no key file / insecure key / empty key | rules | `JevNotConfigured` / `JevKeyRejected` |
| DNS/TLS/timeout/connection error | rules | `JevUnreachable` |
| HTTP 401/403 | rules | `JevAuthRejected` |
| HTTP 400/413/415/422 | rules | `JevRequestRejected` |
| HTTP 429 | rules | `JevRateLimited` |
| HTTP 529 or 5xx | rules | `JevOverloaded` / `JevUpstreamError` |
| malformed JSON / missing answer / wrong answer type / choice not in criteria / probabilities invalid | rules | `JevInvalidResponse` |
| `top_probability < min_probability` or `fits` uncertain | rules | `JevLowConfidence` |
| Jev answered validly above threshold | Jev choice | none; `backend: Jev`, confidence recorded |

- Timeouts are bounded (default 2000 ms; routing must never make a dispatch or
  turn wait on a slow optimization). No retries by default for routing latency
  unless a single `retry-after`-honoring retry fits the budget; 4xx are never
  retried. Request/response bodies and keys are never logged.
- Jev state is minimal and opt-in: enabling the Jev backend is an explicit
  configuration action and sends only the bounded excerpt and routing features to
  the user-configured TypeSafe endpoint. The daemon sends nothing when rules are
  the backend. Jev usage tokens can be recorded in the route record for
  visibility (no billing/accounting integration in v1).
- There is no `crates/monkey` dependency: the window only displays the recorded
  decision later.

### 3.5 Budget / Quota provider port

```rust
pub enum BudgetMode { Subscription, Priced }

pub struct QuotaSnapshot {
    pub provider: String,            // "synthetic" first
    pub limit: Option<f64>,
    pub used: Option<f64>,
    pub usage_pct: Option<f32>,      // computed or supplied; None = unknown
    pub remaining_pct: Option<f32>,
    pub renews_at: Option<Timestamp>,
    pub fetched_at: Option<Timestamp>,
    pub stale: bool,
    pub last_error: Option<String>,  // sanitized error class, never a key/body
}

pub struct BudgetState {
    pub mode: BudgetMode,
    pub quota: Option<QuotaSnapshot>,
    pub prices: Arc<PriceTable>,
    pub abilities: Arc<AbilityTable>,
    pub versions: SnapshotVersions,
}

pub trait Budget: Send + Sync {
    fn snapshot(&self) -> BudgetState;
    fn refresh_quota(&self) -> Result<QuotaSnapshot, BudgetError>;
}
```

- **One mode active**, configured in `[route] mode = "subscription" | "priced"`.
  Subscription mode uses the configured provider (Synthetic first) and its price
  table for included-model burn; priced mode ignores quota and uses per-model,
  per-harness price rows.
- **Subscription adapter (Synthetic first)**: `GET https://api.synthetic.new/v2/quotas`
  with `Authorization: Bearer <engine key>`; reuses the existing 0600 key loader;
  cache TTL default 60 s; refresh on demand and on a daemon background tick when
  enabled; quota calls do not count against subscription limits; tolerant parser
  per §2.4 (documented `subscription` shape and newer weekly-limit fields; keep
  unknown fields; `usage_pct` only when derivable). On failure keep last good
  snapshot with `stale: true` and a sanitized error class; if none exists quota
  is `None` → rules record `QuotaUnknown` and do not invent a percentage.
- **Priced table**: rows keyed by `(model_id, engine_kind)` with optional base
  `(model_id, "*")` row; fields include input/cached-input/output prices,
  currency, context limit, billing route (`usage` vs
  `subscription_discounted`), source/provenance. Provider-harness discounts are
  explicit rows (e.g. `claude-sonnet-*` × `claude-code`), not inferred. A model
  without a row for the chosen harness has unknown price.
- **In-repo snapshots**: abilities and base Synthetic prices live as checked-in
  JSON with provenance (§2.3/§2.4); the daemon never fetches AA at runtime. User
  overrides in config/state extend or replace rows for priced harness discounts
  (e.g. Anthropic via Claude harness) without editing embedded data.

### 3.6 Where routing runs, engine targets and recording

**Dispatch path**

1. The dispatch use case has the assignment, bot, project and rules; it asks
   `Budget::snapshot()` (non-blocking cached state) and builds `RouteRequest`
   with `WorkClass::Dispatch`, the assignment, estimated context size, engine
   candidates and budget state.
2. `Router::route` returns `RouteDecision`. The daemon persists the resulting
   `RouteRecord` on the `Dispatch` before spawning (so failures show the
   attempted route and reason).
3. The dispatcher receives the target engine kind and model override; the engine
   adapter spawns with that model (for omp: `--model <model>` on the harness
   process and the dispatch agent definition’s model field; for Claude Code /
   Codex / Grok Build: their existing `--model` flag). If the decision is
   `LeaveToEngineDefault`, the adapter uses the configured engine/model as
   today.
4. The typed result/settlement does not change routing; the record is readable
   on the dispatch API (`dispatch_json`) and later in the window/Home.

**Session (re)open path**

1. When a thread is first opened or a parked session is resumed, the thread use
   case routes with `WorkClass::ConversationTurn`, the latest user instruction,
   estimated context size (from the thread transcript/prompt), engine candidates
   and budget; `previous` is the thread’s last recorded route for stickiness.
2. The chosen engine kind/model is passed in `SessionRequest` (a new optional
   route target/model override) to the selected engine adapter. Existing live
   sessions are not rerouted mid-session; the decision applies to the next
   open/resume. A session that stays alive keeps its model.
3. The decision is stored on the turn/thread metadata (part of the thread state,
   not rendered as transcript prose), alongside the dispatch-record shape, and
   exposed in thread reads so Home/the window can show why later.

**Engine-kind handling**

- Today the daemon binds one `Started` engine chosen by `[engine] kind`
  (`crates/monkeyd/src/engine.rs`). The routing design generalizes this to an
  engine registry keyed by `EngineKind` (each kind probed independently; a kind
  is a candidate only when its probe is `ok`). The configured kind remains the
  default for `LeaveToEngineDefault`.
- Port evolution: `SessionRequest` and `DispatchRequest` gain an optional route
  target (`engine: Option<EngineKind>, model: Option<String>`) or a
  `RouteDecision` reference; adapters honor it. This is an additive,
  capability-honest change; existing fakes/tests remain valid when the field is
  absent.
- Caveat: session resume is engine-native (omp session id, Claude `--resume`,
  Codex thread id, Grok session id). Changing engine kind when reopening a
  parked thread cannot resume the old engine’s internal history and may require
  fresh prompt replay/new session semantics. The design therefore keeps
  model-only routing within the configured engine unambiguous; engine-kind
  switching is a later slice (§4 slice 4) and should be restricted to new
  sessions/dispatches or explicitly documented as no-engine-resume until replay
  is designed.

**Never rewrite omp internals**

Monkey passes the chosen engine/model into the spawn (`--model`, agent
definition). omp's own `judge`, `auto-thinking`, `auto-prewalk`, subagent model
roles, retry chains and account router keep running as configured inside the
engine. Monkey does not change omp's `modelRoles`, fallback chains, judge
settings, or per-turn internal routing; those remain omp's settings surface.

**RouteRecord shape** (persisted on dispatch and turn)

```rust
pub struct RouteRecord {
    pub at: Timestamp,
    pub work: WorkClass,
    pub chosen_engine: Option<EngineKind>, // None = configured engine / engine default
    pub chosen_model: Option<String>,      // None = left to engine default
    pub source: RouteSource,               // Rules | Jev | EngineDefault
    pub reason_code: String,               // e.g. prefer_subscription, priced_lowest_cost, sticky_kept, jev_low_confidence, quota_unknown
    pub reason: String,                    // short human-readable explanation
    pub confidence: Option<f32>,           // Jev top probability/confidence when Jev answered
    pub degraded: Option<DegradeReason>,
    pub abilities_version: String,
    pub prices_version: String,
    pub budget_mode: BudgetMode,
    pub quota_usage_pct: Option<f32>,
    pub quota_renews_at: Option<Timestamp>,
    pub quota_stale: bool,
}
```

The API exposes it as a typed `route` field on dispatches and thread turns; old
records without one deserialize as absent. The window/Home can render the reason
later without recomputing any rule.

### 3.7 Config and wire sketch (post-#88 settings shape)

The existing settings surface (#88) stores `[engine]` settings in
`<state>/config.toml`, exposes a typed `GET /config` (`config_version: 1`,
per-engine entries with typed status, key present/missing views, capabilities)
and a `POST /config/engine/settings` save endpoint that refuses while a turn or
dispatch is active (`409 {"reason":"active_turn"}`). Routing follows the same
shape.

`config.toml` addition:

```toml
[route]
enabled = false                 # opt-in initial default; when false, configured engine/model unchanged
mode = "subscription"           # "subscription" | "priced"
backend = "rules"               # "rules" | "jev"
reserve_pct = 10                # subscription mode tail reserve
spend_down_hours = 24           # subscription spend-down horizon before renewsAt
allow_overage = false           # never drift to API-priced/overage automatically

[route.jev]
base_url = "https://api.typesafe.ai"
model = "jev-1.16.0"            # pinned; record response model
key_file = "jev.key"            # 0600 under state root, same machinery as model.key
min_probability = 0.65
timeout_ms = 2000
max_instruction_chars = 2000

[route.subscription]
provider = "synthetic"
quota_base_url = "https://api.synthetic.new"
key_file = "model.key"          # defaults to the engine key; 0600 enforced
refresh_secs = 60

# Slice 1: user-supplied model preferences for the rules backend. No ability or
# price defaults are invented; a model without both strength and burn is ignored.
[[route.models]]
model = "synthetic/hf:zai-org/GLM-5.3"
strength = 10.0                 # higher = stronger; spend-down preference
burn = 0.40                     # lower = cheaper draw on the weekly allowance
subscription_eligible = true
context_tokens = 512000
```

- Keys are never written through settings JSON or echoed back; the config wire
  reports only `present`/`missing` (and the existing `key_file` view), with key
  writes through the same dedicated key command/endpoint machinery that writes
  0600 files (e.g. existing key save route or `monkeyd config route jev set
  --key-file`), refusing insecure permissions.
- `GET /config` gains a `route` object:

```json
"route": {
  "enabled": false,
  "mode": "subscription",
  "backend": "rules",
  "modes": ["subscription", "priced"],
  "backends": ["rules", "jev"],
  "reserve_pct": 10,
  "spend_down_hours": 24,
  "allow_overage": false,
  "jev": {
    "base_url": "https://api.typesafe.ai",
    "model": "jev-1.16.0",
    "key_file": "/home/you/.local/share/monkey/jev.key",
    "key": "missing",
    "min_probability": 0.65,
    "timeout_ms": 2000
  },
  "subscription": {
    "provider": "synthetic",
    "quota_base_url": "https://api.synthetic.new",
    "key": "present",
    "refresh_secs": 60,
    "quota": {
      "limit": 135,
      "used": 16,
      "usage_pct": 11.85,
      "renews_at": "2026-12-20T14:36:14.288Z",
      "fetched_at": "2026-12-18T09:00:00Z",
      "stale": false,
      "last_error": null
    }
  },
  "abilities": {
    "snapshot_version": "aa-coding-agents-2026-12-18",
    "source": "https://artificialanalysis.ai/agents/coding-agents",
    "fetched_at": "2026-12-18T08:54:00Z"
  },
  "prices": {
    "snapshot_version": "synthetic-prices-2026-12-18",
    "source": "https://synthetic.new/pricing/models",
    "fetched_at": "2026-12-18T08:54:00Z"
  }
}
```

- In slice 1 `GET /config` reads the `[route]` section; there is no write route yet, so the person enables routing by editing `config.toml`.
- Saving routing settings follows #88 semantics:
  `POST /config/route/settings` (and `/bootstrap/route/settings` if onboarding
  ever needs it) accepts fields with the same `None = keep`, `Some(None) = clear`,
  `Some(Some(v)) = set` rules, validates enum values and ranges, and returns the
  updated route view; `409 active_turn` while a turn/dispatch runs, matching
  existing endpoint behavior. Any validation failure is a typed 400 naming the
  field, matching existing config errors.
- `POST /route/preview` is the typed route-preview endpoint. Request:

```json
{
  "work": "dispatch",
  "instruction": "Fix the failing pagination test",
  "context_tokens": 18000,
  "engine_kind": "omp"
}
```

  Response: the current decision (target, reason, backend, confidence, degraded,
  snapshot/budget versions), the candidate list with eligibility and scores
  (ability, effective price, subscription burn, chosen flag), and the budget
  state used. It is read-only (never starts an engine or turn); when the backend
  is `rules` it calls no network; when `jev`, it performs the same real Jev call
  as routing and reports degradation honestly, never a fabricated answer. Optional
  `"dry_run": true` with `"backend": "rules"` lets a client preview rules offline.

### 3.8 Abilities and price snapshots in-repo

- `plans/jev-routing.reference.json` in this PR is the design reference: exact
  fetched rows with provenance, status marked reference-only. It is not loaded by
  the daemon.
- Runtime snapshots are checked-in JSON at
  `crates/monkey-app/data/abilities.json` and
  `crates/monkey-app/data/synthetic-prices.json` (embedded with `include_str!`
  in `monkey-app`, pure parse in `data.rs`). Each has `schema`,
  `snapshot_version`, `provenance {source_url, index_version, fetched_at,
  extraction, caveats}`, and rows where every row carries its own
  `source_url` and `fetched_at`; tests assert required provenance, reference
  parity (no invented numeric values), and that no numeric value is hand-added
  without source. The versions appear in `/config` (`route.abilities` and
  `route.prices`) and every `RouteRecord`.
- Refresh procedure: documented manual script
  `scripts/refresh-abilities.py` works offline from files a person saves:
  `abilities --from-page saved.html`, `prices --from-json saved.json`, and
  `check` for provenance validation. It extracts AA entries from the embedded
  Flight payload deterministically, stamps provenance, writes sorted JSON with
  updated `fetched_at`/version; a person reviews the diff and commits. If
  extraction fails or yields unexpected structure, it stops and leaves the
  snapshot unchanged. No runtime scraping, no auto-update, no network in tests,
  no telemetry.
- Lookup rules: exact `(harness, model, effort?)` match first; harness map only
  for exact known equivalences (`claude-code` → ClaudeCode, `codex` → Codex,
  `grok-build` → GrokBuild); `Pi` is not mapped to `omp`; unmapped/missing models
  have `ability: None` and are not optimized on assumed numbers.

---

## 4. Ordered implementation slices

Each slice is a small draft PR (stacked when dependent per `$gh-stack`), with
tests and `cargo test --workspace` + `cargo clippy --all-targets --workspace -- -D
warnings` green. No merge/ready without Charlie.

| Slice | Scope (rough) | Crates / surfaces | Exit criteria |
| --- | --- | --- | --- |
| **1. Quota + subscription rules on dispatch (small)** — **built** | `Budget`/quota port and `SyntheticQuota` adapter (GET `/v2/quotas`, engine key 0600, tolerant documented-shape parser, cache/stale/unknown); deterministic rules module for `subscription` mode within configured engine; apply model override to the dispatch spawn (`--model`/agent model); `RouteRecord` on `Dispatch` (domain, DTO, API JSON); minimal `[route]` config (`enabled`, `mode`, subscription settings) and key reuse; tests with local HTTP fixture (no live key) for quota normalization, rules policy, failure → `LeaveToEngineDefault` with reason | `monkey-domain`, `monkey-app`, `monkey-fs`, `monkey-omp`, `monkeyd` | A dispatch in subscription mode chooses and records a subscription-aware model and reason; exhausted/unknown quota degrades safely; no secrets in logs/argv; dispatch route visible in API JSON |
| **2. Session routing, config wire, preview** — **built** | Route on thread session (re)open with sticky previous route; per-turn `RouteRecord` on thread entries; `GET /config` route section; `POST /config/route/settings`; `POST /route/preview` typed request/response; Jev key storage endpoint/CLI if config declares it; refresh/quota view | `monkey-app`, `monkey-fs`, `monkeyd` (+ tests) | Preview explains rules decisions and shows candidates/budget; config saves/rejects like #88; reopened sessions stick to their model while eligible |
| **3. Priced mode + snapshots** — **built** | Deterministic priced scorer; price table keyed `(model, engine kind)` with harness rows and config overrides; embed abilities + Synthetic prices snapshots with provenance tests; snapshot version on `/config` and `RouteRecord`; refresh script documented/committed | `monkey-app` (data module), `monkeyd`, `scripts/` | Priced mode picks lowest expected cost above ability floor, including harness-discount rows; missing ability/price never invents values; provenance test passes |
| **4. Engine-kind selection** — **built** | Engine registry keyed by `EngineKind` with independent probes; candidates across kinds with capability/context filtering; per-dispatch and new-session engine kind routing; document/handle resume constraints; stickiness within kind | `monkeyd` (`engine.rs`), `monkey-app`, engine adapters (route target in requests) | Router can choose among available engines; missing/logged-out kinds never chosen; `LeaveToEngineDefault` preserves current behavior |
| **5. Jev backend** — **built** | `JevClient` adapter over `/v1/systemone` with pinned model, timeout, error mapping; typed question builder over rules shortlist (Choice + companion Noul); probability/confidence thresholds and degradation matrix; minimal opt-in state; `backend = "jev"` config/key handling; route record Jev metadata; tests against local HTTP fixture (success, low confidence, invalid JSON, 401/429/529, timeout) — never live network | `monkeyd` (`jev.rs`), `monkey-app`, `monkey-fs` | Jev answers refine valid candidates only; every failure/low-confidence path returns rules result with reason recorded; no fabricated Jev data; preview shows degradation |
| **6. Window/Home reason display (separate Frontend handoff)** | Read `route` from dispatch/thread/config/preview; show “why this model” in dispatch detail/Home and route settings controls if Frontend picks it up | `crates/monkey` (window owner, not this slice) | No product rule in the window; renders daemon-provided route fields |


Slice 1 status (2026-12-18): the quota port (`QuotaProvider`, `Budget
{usage_pct, renews_at, limit, source}`, typed `BudgetError`), `SyntheticQuota`
adapter with 0600 engine-key auth, tolerant parser and `refresh_secs` cache
(default 60 s), deterministic subscription rules over user-supplied
`[[route.models]]` (strength, burn, subscription eligibility, context), opt-in
`[route]` config read, `RouteRecord` on `Dispatch`/DTO/dispatch JSON and model
override on dispatch spawns are built. Slice 1 degrades failures to no-budget
rather than keeping a stale snapshot; stale snapshots, `POST
/config/route/settings`, `POST /route/preview`, priced mode, snapshots, engine
kind selection and Jev remain for later slices. `[route]` is edited in
`config.toml` in slice 1 (no write route yet); its default mode is
`subscription`.

Slice 2 status (2026-12-18): thread session (re)opens route with
`WorkClass::ConversationTurn`, carry the last recorded entry `RouteRecord` as the
sticky previous target (`sticky_kept` while it remains eligible; a reroute when
it is no longer eligible records `reroute_previous_ineligible`), pass the chosen
model through `SessionRequest` to new engine sessions, and attach the decision
to the turn's answer/interrupted entry (`EntryDto.route`, backward-compatible,
exposed as `"route"` on thread entries). `POST /config/route/settings` saves the
subscription rules settings with #88 semantics (`None` keeps, `null` clears) and
typed refusals (`unknown_mode`, `unknown_backend`, `invalid_reserve_pct`,
`invalid_spend_down_hours`, `invalid_model_entry`, `jev_backend_not_available`,
`priced_without_models`, `backend_not_implemented`); enabling `backend = "jev"`
stays refused until slice 5. `GET /config/route` is the explicit quota view
(`{ usage_pct, renews_at, limit, source, fetched_at }` with typed
`ok`/`unreachable`/`refused`/`malformed`/`key_unavailable`/`config` states);
`GET /config` never calls the quota endpoint. `POST /route/preview` returns the
rules decision (`target`/`model`/`reason`/`backend`/`degraded`), every configured
candidate with eligibility, chosen flag and notes, and the budget read or typed
budget error. Config does not declare `[route.jev]` settings or key storage yet;
that lands with the Jev backend in slice 5, alongside engine-kind selection.

Slice 3 status (2026-12-18): priced mode is built in `monkey-app` (`route.rs`,
`data.rs`). The runtime snapshots are embedded from
`crates/monkey-app/data/abilities.json` (`aa-coding-agents-2026-12-18`, 14 AA
rows with explicit reviewed model map and harness map where `omp` is unmeasured)
and `crates/monkey-app/data/synthetic-prices.json` (`synthetic-prices-2026-12-18`,
9 Synthetic price rows with base `(model, "*")` rows plus the `syn:`/`infinite:`
aliases). Every row carries `source_url` and `fetched_at`; provenance tests
reject missing provenance and assert parity with the reviewed reference values.
The priced scorer keys effective price rows by `(model, engine kind)`: user
overrides in `[[route.price_overrides]]` win over snapshot rows (exact engine
kind then base), snapshot harness rows win over base rows, and a model missing
ability or price data is excluded with a preview note unless `[[route.models]]
ability` or a price override supplies the number. Expected cost is input tokens
+ output reserve (cached fraction 0; unknown context compares normalized per-Mtok
input + output and records `context_unknown`); the scorer picks the lowest
expected cost meeting the ability floor (`[route] ability_floor`, else 0.35
dispatch / 0.45 conversation turn), ties by higher ability, lower wall time,
then model id. `POST /route/preview` exposes priced candidate columns
(`ability`, `ability_source`, `wall_time_sec`, `expected_cost_usd`,
`input_usd_per_mtok`, `cached_input_usd_per_mtok`, `output_usd_per_mtok`,
`price_source`) and `abilities_version`/`prices_version`; priced preview and
dispatch ignore quota and make no HTTP request. `GET /config` reports
`route.abilities`/`route.prices` snapshot metadata, `ability_floor`,
`price_overrides`, and per-model `ability`; `POST /config/route/settings` saves
`ability_floor` and `price_overrides` with typed refusals
(`invalid_ability_floor`, `invalid_price_entry`) and keeps `priced_without_models`.
`RouteRecord` (domain, DTO, dispatch/thread JSON) carries
`abilities_version` and `prices_version`. `scripts/refresh-abilities.py` is the
offline manual refresh tool (`abilities`, `prices`, `check`) and makes no
network calls. Engine-kind selection and Jev remain for later slices.

Slice 4 status (2026-12-18): engine-kind selection is built in
`monkey-app` (`route.rs`, `use_cases.rs`), `monkeyd` (`engine.rs`,
`dispatch.rs`, `server.rs`, `config.rs`, `onboarding.rs`), `monkey-domain` and
`monkey-fs`. A `[[route.models]]` row accepts an optional `engine_kind`; an
untagged row belongs to the configured engine kind and a tagged row can only be
used on that kind. `build_engines` spreads the policy's models over
`EngineKind::ALL`; a kind with no configured models is not a candidate. The
daemon's `EngineRegistry` probes every kind independently through the existing
probe machinery (binary presence, sign-in, omp version pin) with a 60 s cache;
a missing, logged-out, incompatible or unchecked kind is never a candidate.
Capability filtering checks the work-class baseline (`tool_events` for a
dispatch, `persistent_session` or `tool_events` for a turn) plus `WorkNeeds`
(`host_tools`, `subagents`, `worktree_fan_out`), and context fit is checked per
model. Subscription and priced scorers compare eligible candidates across kinds
deterministically (`EngineKind::ALL` order then model id); stickiness compares
both engine kind and model. Dispatches and new (empty) thread sessions may
choose any eligible kind; an existing thread is locked to its recorded engine
kind (or the configured kind when legacy entries carry none), and the chosen
kind rides on `SessionRequest` and `RouteRecord.engine` (domain, DTO and
`/dispatches` / thread-entry JSON). The daemon passes the kind to `Binding`,
which lazily starts a non-configured kind through the same `start_section`
switch the engine picker uses (`start_kind`) and delegates dispatch spawns to
that kind's dispatcher; the model override reaches the adapter as before.
`/route/preview` reports the chosen `engine`, every `kind_candidates` entry
with status/eligibility/notes, and `engine_kind` on each model candidate. A
decision with no eligible candidate, no models, unknown/exhausted quota or an
unavailable backend stays `LeaveToEngineDefault` (`engine: null`, `model:
null`) and keeps today's configured behaviour; an existing thread's session
still reopens on its prior kind. `[route] enabled = false` remains the default
and kind selection is inactive while routing is disabled. Resume constraint:
engine-native history (omp session id, Claude `--resume`, Codex thread id, Grok
session id) is bound to the kind that created it, so a parked thread never
switches kind; only new threads and dispatches can.

Slice 5 status (2026-12-18): the Jev backend is built in `monkey-app`
(`jev.rs`) and `monkeyd` (`jev.rs`), with `monkey-domain` and `monkey-fs` route
metadata and `monkeyd` config/wire/preview. The pure `JevPolicy` defaults are
`jev-1.16.0`, `min_probability = 0.65`, `min_margin = 0.10`,
`min_fits_noul = 0.70`, `timeout_ms = 2000`, `max_instruction_chars = 2000` and
at most 8 eligible candidates. `evaluate_with_jev` runs the deterministic rules
first and asks Jev only when the rules chose a model from at least two eligible
candidates; it builds one typed System One request containing a `Choice`
(`route`) over the rules' ranked shortlist (rules choice first; criteria
descriptions carry engine kind, model, ability + source, subscription burn or
expected price, subscription eligibility, context limit and quota headroom) and
a companion `Noul` (`fits`) guard, with a bounded instruction excerpt and
routing features as state (work class, context tokens, mode, normalized quota
and candidate features; never whole source, transcript or secrets). Answers are
validated as typed `Choice`/`Noul`: the choice must be one of the shortlisted
candidate ids, probabilities must cover the criteria, be finite in `[0, 1]` and
sum to 1 within `1e-3`, and confidence and noul must be finite in `[0, 1]`.
Jev only ever refines that shortlist; a choice outside it is
`jev_invalid_response`. The degradation matrix maps absent `[route.jev]` or a
missing key to `jev_not_configured`, an insecure/empty/unreadable key to
`jev_key_rejected`, DNS/TLS/timeout/connection failures to `jev_unreachable`,
HTTP 401/403 to `jev_auth_rejected`, 400/413/415/422 to `jev_request_rejected`,
429 to `jev_rate_limited`, 529 to `jev_overloaded`, other 5xx to
`jev_upstream_error`, malformed JSON or invalid/missing answers to
`jev_invalid_response`, and low top probability, low top-two margin or uncertain
`fits` noul to `jev_low_confidence`. Every degradation returns the rules
decision with the typed reason recorded and the Jev suggestion (choice,
probability, margin, noul) kept as context, never as the route; when rules leave
the engine default or only one candidate is eligible Jev is not called. The
`JevClient` HTTP adapter in `monkeyd/jev.rs` posts JSON to
`<base_url>/v1/systemone` with the pinned model, the `timeout_ms` request
timeout and the Jev key from its 0600 file (`jev.key` under the state root) in
an `Authorization: Bearer` header only; key bytes, bodies and URLs never enter
logs or error values. `[route.jev]` (`base_url`/`endpoint`, `model`, `key_file`,
`min_probability`, `timeout_ms`, `max_instruction_chars`) is parsed from
`config.toml` and persisted through `POST /config/route/settings` (`jev`
object with #88 merge rules; `invalid_jev_entry` refusals); an absent
`[route.jev]` table leaves the backend unavailable (`jev_not_configured`).
`backend = "jev"` is now selectable in settings (the old
`jev_backend_not_available` / `backend_not_implemented` refusals are gone), and
`GET /config` reports `route.jev { base_url, model, key_file, key, configured,
min_probability, timeout_ms, max_instruction_chars }`. `RouteRecord` and route
JSON carry `confidence` and a `jev` metadata object (`model`, `choice`,
`top_probability`, `margin`, `fits_noul`, `reported_confidence`,
`probabilities`, token usage) alongside `degraded`; `POST /route/preview`
returns the final decision plus `rules` (the rules decision), `confidence` and
`jev` (`status` `refined`/`degraded`/`skipped`, asked/answered model, choice,
probabilities, token usage, `degraded` and `notes`). Tests cover the adapter
against a local HTTP fixture (success refinement, low confidence/margin/noul,
invalid JSON and choice outside the shortlist, 401/403/400/422/429/529/500,
timeout, unreachable, missing/insecure/empty key, absent section) and the
settings/config/preview wire; no test touches the live network.
---

## 5. Out of scope for v1

- **No cloud / hosted service / accounts / billing / upsell / telemetry**: Monkey
  remains local. Jev and quota calls are direct user-configured HTTP calls with
  user-owned keys; nothing is sent when `backend = "rules"` or routing is off.
- **Abilities data**: a checked-in snapshot with provenance only; no runtime
  scraping of Artificial Analysis, no crawler, no benchmark generation, and no
  invented ability numbers. Missing data stays `null`/unknown.
- **No omp fork or rewrite**: no second runtime, no changes to omp's internal
  judge/auto-thinking/prewalk/account-router behavior, no per-turn steering of
  omp's internal routing.
- **No automatic overage spending** without explicit config; no silent switch to
  API-priced models when subscription credits are gone.
- **No Jev chat use**, no image/box routing, no TypeSafe account/billing
  integration or quota tracking in v1.
- **No mid-turn model switching**; routing happens at dispatch start and session
  (re)open. Engine-kind switching across resumes is constrained as in §3.6.
- **No window changes** in this design/PR; `crates/monkey` consumes route records
  later.
- **No auto-refresh of snapshots** or sync of price tables from provider APIs at
  runtime; Synthetic quota fetch is the only runtime external budget call and is
  optional/cached.

---

## 6. Open forks for Charlie

1. **Model-only early vs engine-kind routing.** Should slices 1–2 route only the
   model within the configured engine, with engine-kind selection added in slice
   4, or should engine switching be in the first routing slice? Recommendation:
   model-only first because changing engine on a parked thread cannot resume the
   old engine's native history, and different engines have different capability
   surfaces/auth.
2. **Routing default on/off and initial mode.** Should routing be opt-in
   (`enabled = false` by default, preserving today's fixed `[engine]` model) or
   enabled immediately with a default mode? Recommendation: opt-in initially;
   `backend = "rules"` default, mode set explicitly to `subscription` or
   `priced` rather than auto-detected.
3. **Subscription exhausted behavior.** When Synthetic credits hit the reserve or
   limit, should Monkey leave the configured default, refund to a cheapest
   subscription-eligible model, or automatically use priced/overage? Recommendation:
   never auto-pay overage in v1 (`allow_overage = false`); record
   `QuotaExhausted` and leave default or downgrade to the lowest-burn eligible
   model; the person can opt into overage.
4. **Spend-down interpretation.** Confirm “maximize spend before the next reset”
   means: while allowance remains, route to subscription-eligible models rather
   than priced routes, and near `renewsAt` prefer the strongest eligible
   subscription model for the work so allowance is used instead of saved.
   Synthetic actually regenerates +2% of weekly credits every 202 min rather than
   a hard reset (no burst penalty), so confirm whether the desired policy is
   “use allowance generously, protect a small tail reserve” or a stricter
   budget-pacing rule.
5. **Synthetic quota payload shape.** Our research fetched the docs
   (`subscription.limit/requests/renewsAt`) but not the live endpoint with a key;
   CodexBar's notes describe newer `planWeeklyLimit`/`percentRemaining` fields and
   a retired legacy counter. Confirm the current live response shape (or accept a
   tolerant parser supporting both from slice 1); also whether `renewsAt` is next
   regen or cycle end.
6. **Jev pin, threshold and data sent.** Confirm pinning `jev-1.16.0` (LTSafe;
   `jev-latest` currently points to 1.14.0) and default threshold ~0.65, and
   confirm that opt-in Jev mode sending a bounded instruction excerpt (2000 chars)
   plus candidate/quota features to TypeSafe is acceptable under Monkey's local
   rules. Also where priced harness-discount rows for Anthropic (Claude Code vs
   omp) should come from: user config overrides in v1, or a curated snapshot the
   crew maintains. Recommendation (implemented in slice 3): user overrides in
   `[[route.price_overrides]]` + only Synthetic rows snapshotted, never invented.

---

## 7. Reference snapshot

`plans/jev-routing.reference.json` (beside this file) contains:

- `provenance.abilities`: Artificial Analysis source URL, index version
  (`v2.1`), benchmark components, `fetched_at`, “No publicly available API”
  note, extraction method (embedded Flight payload), harness map (`omp` has no
  AA row; `Pi` is not mapped), cost-basis and caveats.
- `abilities`: 14 actual rows across `claude-code`, `codex`, `grok-build`,
  `deepseek-harness`, `opencode`, `kimi-code-cli` (including harness and effort
  comparisons), with exact `coding_agent_index`, per-eval rewards, and aggregate
  mean metrics.
- `synthetic_prices`: 9 real model rows from `synthetic.new/pricing/models` with
  usage and subscription-discounted input/cached/output USD/Mtok, context from
  `docs/api/models`, and the `syn:`/`infinite:` alias table.

It is a design reference only, not runtime data, and every number came from the
fetched pages (missing values would be `null`, not estimated).

---

## 8. Sources

Fetched 2026-12-18:

- TypeSafe / Jev documentation:
  - https://docs.typesafe.ai/introduction
  - https://docs.typesafe.ai/introduction/quickstart
  - https://docs.typesafe.ai/api
  - https://api.typesafe.ai/openapi.json (OpenAPI 0.2.0 schemas)
  - https://docs.typesafe.ai/primitives (Choice, Score, Noul, Box)
  - https://docs.typesafe.ai/primitives/choice
  - https://docs.typesafe.ai/primitives/score
  - https://docs.typesafe.ai/primitives/noul
  - https://docs.typesafe.ai/confidence
  - https://docs.typesafe.ai/patterns
  - https://docs.typesafe.ai/models
  - https://docs.typesafe.ai/api/errors (request rules and error table; in `llms-full.txt`)
  - https://docs.typesafe.ai/api/regional-endpoints
- omp pinned source: https://github.com/can1357/oh-my-pi tag `v19.6.1`, commit
  `5ab17fa19e9128932c8cf8a923704e82870fd913`:
  - `packages/ai/src/judgment/native.ts`, `packages/ai/src/judgment/systemone.ts`,
    `packages/ai/src/judgment/native.ts`
  - `packages/coding-agent/src/judgment/index.ts`,
    `packages/coding-agent/src/prompts/judge/*.json`
  - `packages/coding-agent/src/auto-thinking/classifier.ts`,
    `auto-prewalk/classifier.ts`, `auto-parallel/planner.ts`,
    `auto-graph/planner.ts`, `session/unexpected-stop-classifier.ts`,
    `session/precise-stop-classifier.ts`, `session/title-drift-classifier.ts`,
    `tools/act/decide.ts`, `tools/jfind/*`, `tools/tool-interceptor.ts`,
    `edit/*`, `cli/git-tui/ai-stage.ts`; `packages/metaharness/src/compaction/jev.ts`
  - `docs/models.md`, `docs/settings.md`, `docs/auth-broker-gateway.md`
  - Related upstream discussion (not in pinned source):
    https://github.com/can1357/oh-my-pi/issues/12374,
    https://github.com/can1357/oh-my-pi/issues/12604,
    https://github.com/can1357/oh-my-pi/pull/12763
- Artificial Analysis:
  - https://artificialanalysis.ai/agents/coding-agents (Coding Agent Index v2.1;
    values from embedded Next.js Flight payload; charts say “No publicly
    available API”)
- Synthetic:
  - https://synthetic.new/pricing
  - https://synthetic.new/pricing/models
  - https://synthetic.new/rate-limits
  - https://dev.synthetic.new/docs/api/models
  - https://dev.synthetic.new/docs/synthetic/quotas
  - Secondary quota-shape observation:
    https://github.com/steipete/CodexBar/blob/main/docs/synthetic.md
- Monkey repository (local `main` `1dbd3611`): `docs/architecture.md`,
  `plans/engines.md`, `crates/monkey-app/src/ports.rs`, `crates/monkeyd/src/config.rs`,
  `crates/monkeyd/src/onboarding.rs`, `crates/monkeyd/src/engine.rs`,
  `crates/monkey-omp/src/lib.rs`, `crates/monkey-omp/src/dispatch.rs`,
  `crates/monkey-domain/src/dispatch.rs`, `crates/monkey-domain/src/thread.rs`,
  `crates/monkey-fs/src/dto.rs`.
