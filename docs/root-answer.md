# Optional typed root answer (v1)

An optional, versioned, source-linked annotation for one settled root person
turn. It does not replace normal streamed prose, adds no model call of its own,
and parses no model prose. The default-off gate is the `[root_answer]` section
in `config.toml`:

```toml
[root_answer]
enabled = false
```

`RootAnswerConfig::load` in `monkeyd::config` treats a missing file or section
as disabled and rejects a non-table section or a non-boolean `enabled`. The
section survives other config writers. The annotation is only attempted for a
root person turn on a host-tool-capable engine when the gate is enabled.

## Per-turn briefing and registry

`crate::briefing::root_briefing_for_turn` reads the fresh `Briefing` once and
returns `RootBriefingRender { prompt, registry, read_at, coverage }`.
`root_briefing_render` appends `refs=[...]` tokens to the rendered rows that
carry a source:

- `bot:<id>`, `project:<id>`, `ask:<bot>:<thread>:<ask>`,
  `thread:<bot>:<thread>`, `issue:<project>:<issue>`,
  `dispatch:<bot>:<dispatch>`, `pull:<canonical_url>`, `proposal:<id>`.

The registry holds one source per ref with the presented label, `observed_at`,
typed target and selected validation-only fields. A ref is eligible only when
its complete rendered line survived the total character cap; rows omitted by a
list cap, clipped/truncated out, or with an unparseable pull URL never enter the
registry. `coverage` records known omissions, clipped fields, omitted details
and total truncation; a failed local read returns no registry and marks the
snapshot unavailable. `prompt_snapshot` (and therefore digest input) renders
without ref tokens and is unchanged; turns that cannot stage a root answer use
`root_snapshot_for_turn`, which also renders without refs.

## Host tool and validation

Host-tool-capable sessions register `monkey.submit_root_answer` (an essential
omp host tool). The model supplies only `summary`, `sections` and optional
`actions`:

- `sections`: at most 4 `{ kind, title, items }`; kind is `summary`, `status`,
  `evidence` or `next_steps`; title <= 80 characters; at most 4 items per
  section; each item has plain text <= 400 characters and 1–4 exact presented
  refs.
- `actions`: at most 3 navigation-only proposals (`open_issue`, `open_thread`,
  `read_result`, `check_pull`) with 1–4 refs and an optional matching target.
  `read_result` requires a dispatch source with a recorded result;
  `check_pull` requires a valid recorded GitHub pull URL. The host resolves the
  typed target from the presented source and rejects arbitrary URLs, unknown
  fields, incompatible source/target pairs and unmatched supplied targets.
- The host owns ids, `version`, `person_entry_id`, `status`, `observed_at`,
  `coverage`, source labels/metadata and targets. Plain fields reject control
  characters, backticks, HTML/markup, URLs and template/markup syntax. The whole
  candidate is rejected if malformed or over the 16 KiB serialized cap; an
  invalid section/item/action is dropped and counted, unresolved refs are
  counted, sources are capped at 8 in model ref order, and all-dropped content
  yields no annotation. Any drop or incomplete briefing coverage makes `status`
  `partial`; clean coverage with no drops is `complete`. Validation checks
  presented references and action compatibility; it does not claim semantic
  entailment for generated text. Briefing-only citations are eligible; tool-read
  citations and mutating actions are not part of v1.

The host returns a small JSON acceptance object or a validation error. One
corrected call after a validation error is allowed; a second accepted candidate
and further attempts are refused.

## Staging and settlement

`RootAnswerStaging` binds one active root turn to `(root bot, thread, accepted
person entry id, generation)`. A second active turn on the same thread is
refused staging. The omp session binds the generation via `begin_host_turn`
before the prompt and snapshots it when a `host_tool_call` frame arrives;
`end_host_turn` clears it, and settlement/error frames clear it in the reader.
Stale, missing, duplicate, cross-turn and late callbacks are rejected. The
handler only validates and stages a candidate; it never persists.

On successful `Settled`, the app atomically closes staging, derives one
deterministic entry id, and appends one final captain entry with the candidate
summary as its `Part::Text` fallback and the validated `root_answer` top-level
field. The append uses `append_entry_once`; if it fails, the store error
surfaces and previously appended prose remains. Failure, interruption,
cancellation, timeout, malformed candidates and daemon restart discard staging
and leave prose untouched; the session is parked on non-settlement exits so a
delayed tool callback cannot land in the next turn. If a turn has a valid
candidate but no assistant prose, this fallback entry is its answer.

## Storage, wire and compatibility

`Entry` carries `root_answer: Option<RootAnswer>`; `EntryDto` writes it as an
optional top-level `root_answer` field on the append-only JSONL row. Old
top-level readers ignore the unknown field and still see the plain-text
fallback; the annotation is deliberately not a `Part` variant, so old tagged
`PartDto` decoders never reject an unknown variant. Unknown versions and
malformed/legacy missing fields read back as no annotation while keeping the
text fallback. The annotation is immutable history: reload shows the same text,
targets and `observed_at`; state may have changed since.

The sync message response, thread GET and `/projects/...` thread routes include
`root_answer` only on that entry (omitted when absent). Live routes expose no
structured candidate. The current Rune window ignores the unknown field and
shows the fallback text; the CLI `say` paths print text parts and ignore
`root_answer`. No GitHub/`gh`, digest or extra model call is made by the v1
path.

## Tests

- `crates/monkey-app/src/root_answer.rs`: validation, bounds, refs/targets,
  drops/partial/coverage and staging races.
- `crates/monkey-app/src/briefing.rs`: exact render/registry parity under caps,
  omissions, clipping, truncation, colliding ids and failure.
- `crates/monkey-app/tests/use_cases.rs`: fake host-capable engine lifecycle:
  candidate/settlement, prose, no candidate, correction/duplicate, timeout/
  failure/interruption, stale generation, concurrent turn, store failure and
  idempotent append.
- `crates/monkey-fs/tests/state.rs`: round-trip/restart, legacy line and
  unknown-version fallback, old reader fixture and `append_entry_once` retry.
- `crates/monkeyd/tests/root_answer.rs`: omp fixture end-to-end, config gate,
  sync/GET/live, invalid ref error and no extra gh/digest calls.
- `crates/monkey-omp/tests/host_tools.rs`: registration and bound generation
  result contract.
- `crates/monkey/src/client.rs` and `crates/monkeyd/src/main.rs`: old window
  and CLI fallback behavior.
