# Contributing to Monkey

Read [docs/direction.md](docs/direction.md) before changing product behavior.
[AGENTS.md](AGENTS.md) has the short rules for coding agents, and
docs/architecture.md explains the layers, the wire and the engine adapter.

## Install in one command

To run Monkey rather than work on it,
[scripts/install.sh](scripts/install.sh) is the whole bootstrap: Cargo (with a
rustup prompt when missing), clone, `--release` build, atomic install of
`monkey` and `monkeyd` into `~/.local/bin`, and the default state root with the
right permissions. It refuses to touch anything that is not one of those two
binaries, uses no sudo, and prints typed failures at every step. Afterwards
`monkeyd doctor` reports what the machine has; see the README's
"Install in one command" for the full list of what the script does.

## Set up and build

You need Linux with Rust and Cargo. `Cargo.toml` states `rust-version = "1.85"`,
but the pinned Rune revision builds with **Rust 1.99.1**; the Actions workflow pins
1.99.1.

```sh
cargo build
```

This builds two binaries:

- `monkeyd` — the daemon (store, use cases, socket, engine/tool supervision);
- `monkey` — the Rune window, a client of `monkeyd` over `<state>/monkey.sock`.

For real agent turns you also need `omp` 19.6.1 (see [The engine pin](#the-engine-pin))
and a model endpoint with a credential. Neither is needed to build or run the test
suite.

## Test and lint

Before opening a pull request, run both:

```sh
cargo test --workspace
cargo clippy --all-targets --workspace
```

- `cargo test --workspace` must be green. The tests use in-process fakes and a
  mock OpenAI-compatible server on `127.0.0.1`; they need no network, no key and
  no `omp`.
- `cargo clippy --all-targets --workspace` must be clean. Clippy is not run in CI,
  so your local run is the evidence; include it in the PR's verification section.

The live scripts in `scripts/` (`smoke-engine.sh`, `smoke-home.sh`,
`smoke-live.sh`, `smoke-live-ids.sh`, `smoke-dispatch.sh`) exercise the real daemon
and `omp` against a real model. They cost a few cents, need `omp` 19.6.1 and a
credential, and are **not** part of `cargo test`. Run the one relevant to your
change when you have an endpoint, and say so in the PR.

## The Actions workflow

There is one workflow, [`.github/workflows/release.yml`](.github/workflows/release.yml):

- **`test` job** — runs on every `pull_request` on `ubuntu-latest` with Rust
  1.99.1 and runs `cargo test --workspace` (it does not run clippy). In-progress
  runs on the same PR ref are cancelled when a new push arrives.
- **`release` job** — runs on a pushed tag `vMAJOR.MINOR.PATCH` or on
  `workflow_dispatch` with the `tag` input. It checks that the tag matches
  `workspace.package.version` in `Cargo.toml`, builds `cargo build --release -p
  monkey -p monkeyd`, writes `SHA256SUMS`, and attaches `monkey`, `monkeyd` and
  `SHA256SUMS` to a GitHub release. Nothing is published to a package registry and
  there is no Otter package. A pull-request failure does not block a tag release.

## Branches and pull requests

- **Branch names carry a conventional-commit prefix**, for example `feat/...`,
  `fix/...`, `docs/...`, `refactor/...`, `test/...` or `chore/...`. Name the branch
  after the change, not a person or a ticket number.
- **Open pull requests as drafts first.** Keep the PR a draft until it is ready
  for review at the maintainer's request; do not mark it ready on your own.
- **Do not merge your own pull request, and do not enable auto-merge.** Open a
  draft, get CI green and review addressed, and leave the merge to the maintainer.
  Do not force-push or amend a branch that has review comments unless you were
  asked to.
- Keep a pull request to one coherent change. If work splits into dependent
  changes, use stacked branches and retarget the upper PRs onto the branch below
  until the lower one lands. Keep scratch files and generated artifacts out of
  commits.
- Do not commit keys, tokens or private data. `*.key` and `model.key` are ignored
  by git; never paste a credential into a test, log, PR body or screenshot. A
  model key belongs in a 0600 file, travels as `Authorization: Bearer`, and is
  never passed in argv or shown in the window.

## The engine pin

The engine is [`omp`](https://github.com/can1357/oh-my-pi), pinned to **19.6.1**.
The daemon checks `omp --version` and treats anything other than `omp/19.6.1` as
incompatible; the live smoke scripts check the same string. The pin also appears in
[`NOTICES`](NOTICES) and this repository's docs.

- Never fork `omp` or add a second agent runtime beside it. Monkey spawns and
  supervises `omp` over its RPC (`omp --mode rpc`, newline-delimited JSON over
  stdio) and speaks its protocol.
- Never vendor `omp` code into this tree. The adapter in `crates/monkey-omp`
  translates frames.
- The daemon starts `omp` with the pinned model, a 0600 key file exported under
  the environment variable `models.yml` names, `--no-extensions`, telemetry and
  memory off, and built-in providers disabled. See
  [docs/architecture.md](docs/architecture.md#the-engine-port-and-its-adapters).
- Moving the pin is a deliberate change: update the checked version string in the
  code and live scripts together, replay the recorded frame fixtures in
  `crates/monkey-omp/tests`, and run the live smoke scripts against the new
  version. Do not bump it as a drive-by.
- Claude Code (`monkey-claude`), Codex CLI (`monkey-codex`) and Grok Build
  (`monkey-grok`) are built adapters behind the same engine port. Do not add an
  engine-specific branch to the domain, use cases, store or window.

`scripts/omp-models.yml` is a sample `models.yml` for the engine's agent directory.
The provider id and model id there must match `[engine] model` in `config.toml`.
Copy it into `<state>/engine/omp/models.yml` and edit the provider/base URL/model
for your endpoint; never put a literal key in `models.yml` — `apiKey` names the
environment variable the daemon exports the 0600 key file under.

## Working without a model endpoint

You can do most development with no endpoint at all:

1. **Tests.** `cargo test --workspace` and `cargo clippy --all-targets --workspace`
   need neither a key nor `omp`. The test fixtures cover the store, use cases,
   daemon routes, dispatch landing with a fake `gh`/git setup, and window scenes.
2. **Window scenes.** Render any named scene from fixtures with no daemon and no
   model:

   ```sh
   ./target/debug/monkey --scene home --snap /tmp/monkey-home.png
   ./target/debug/monkey --scene thread --snap /tmp/monkey-thread.png
   ./target/debug/monkey --scene issue --snap /tmp/monkey-issue.png
   ./target/debug/monkey --scene NAME --script CASE.json --at 3.5 --snap /tmp/out.png
   ```

   `--scene` names a built-in state (see the `monkey --help` usage and the `SCENES`
   list in `crates/monkey/src/main.rs`); `--tree` prints the element tree. A
   `--script` scene drives a hand-built engine on the clock.
3. **Daemon without config.** `monkeyd --state /tmp/monkey-dev serve` starts with
   no `config.toml`. `/health` answers, `/bootstrap` reports `unconfigured` and
   `step: engine`, project creation and store reads work, and the window opens
   onboarding. A turn returns an `Unconfigured` error rather than inventing a
   reply. You can point `[model]` at a local OpenAI-compatible stub (the tests'
   `MockModel` is one) if you want a turn without a real provider.

Real model turns through `omp` need `omp` 19.6.1 and a credential. Never fake a
test result by pointing a committed test at a live endpoint.

## What a pull request must state

Every PR description must include what you verified, honestly:

- the commands you ran and their outcomes, at minimum
  `cargo test --workspace` and `cargo clippy --all-targets --workspace` (state the
  pass counts or "green");
- any live smoke script or manual flow you ran, and what it proved;
- for window changes, the scene or screenshot you checked (and the viewport if
  layout matters);
- anything you did **not** verify, with the reason (for example: "live dispatch
  against a real model not run; no endpoint available").

Also state what the change does and does not change. If it touches product
behavior, check that it matches [docs/direction.md](docs/direction.md); if it
changes behavior or architecture, update the relevant doc (`README.md`,
`docs/architecture.md`, `docs/direction.md`) in the same PR. Do not describe
planned work as built: say "planned" or "not yet" and keep the line between the
two accurate.
