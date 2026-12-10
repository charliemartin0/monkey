# Monkey

An open-source development ADE for the [Otter](https://github.com/charliemartin0/otter)
distribution: one persistent captain per project, and every thread belongs to that
captain. No account, no plan, no cloud to rent. If the model endpoint is missing,
that is an error the window shows, not an upsell.

This repository is being built in slices. The first slice proves the loop on one
machine, before the `otter-monkey` package and the tailnet exist:

1. `monkeyd` creates a project from a folder, and its captain with it.
2. A message reaches an OpenAI-compatible model and the reply survives a restart.
3. `captain.md` and an `AGENTS.md` in the project folder are in the prompt, read
   fresh on every turn.
4. A routine wakes the captain on an interval and leaves a transcript entry, with
   no model call.
5. The model URL and name come from a config file; the key from a file only its
   owner can read.
6. A plan document is stored as versioned markdown, and an annotation record
   carries an anchor, a kind, a body and an optional replacement. The window shows
   the plan; it does not edit annotations yet.
7. The Rune window lists the project, shows the transcript, renders the plan and
   sends what the person types.

A transcript entry is a sequence of parts — text, table, graph, report. The first
slice stores all four; the window draws text, a report's body, and names a table
or a graph until the slice that draws them.

Out of the first slice, in order: the annotation gestures and the diff viewer,
crew threads, git and draft pull requests from the captain, then the tailnet and
the package.

## Two binaries

- `monkeyd` is the agent: projects, captains, threads, routines, and the model
  client. It has no window. It speaks HTTP JSON over `<state>/monkey.sock`.
- `monkey` is the Rune window. It is a view of one project on a local `monkeyd`;
  it stores nothing that would be a second source of truth.

## Run it

```sh
cargo build

# 1. the agent
./target/debug/monkeyd --state ~/.local/share/monkey serve &

# 2. a project, with its captain
./target/debug/monkeyd project new ~/code/some-folder

# 3. the model endpoint and its key
./target/debug/monkeyd config set --base-url http://127.0.0.1:8080/v1 --model some-model
./target/debug/monkeyd config key          # reads the key from stdin, mode 0600

# 4. talk to it
./target/debug/monkeyd say "what should I do next?"

# 5. a routine, an interval
./target/debug/monkeyd routine new --name morning --every 3600 \
    --prompt "read the notes and report what changed"

# 6. a plan
./target/debug/monkeyd plan new --title "Ship the loop" --file plan.md

# 7. the window
./target/debug/monkey
```

`monkey` takes the same `--state`, plus `--project ID` when more than one project
exists. The window is a client: start `monkeyd` first.

State lives in `~/.local/share/monkey` unless `--state DIR` (or `$MONKEY_STATE`)
says otherwise. A server install uses `/var/lib/otter/monkey`; nothing here needs
root.

## Model configuration

`<state>/config.toml`:

```toml
[model]
base_url = "http://127.0.0.1:8080/v1"
model = "some-model"
# key_file = "model.key"   # relative to the state root
```

The key lives in `<state>/model.key`, mode 0600. A key file other users can read
is refused rather than used. The key is never in argv, never in a log, never in
the window and never in a request body: it travels as `Authorization: Bearer`.

## State

```text
<state>/
  config.toml              the endpoint and the model id, never the key
  model.key                the key, mode 0600
  monkey.sock              the daemon's socket
  projects/<id>/
    project.toml           id, name, roots, created, thread
    captain.md             the captain's own rules
    notes.md               the captain's notes, editable
    crew.md                rules every crew thread reads
    routines/<name>.toml   name, prompt, every_secs, last_run_ms, enabled
    threads/<id>/transcript.jsonl
    plans/<id>/plan.toml, v1.md, v2.md, ..., annotations.jsonl
```

`AGENTS.md` is never copied here. It stays in the project folder it belongs to and
is injected into every turn from there.

## Crates

- `monkey-domain`: `Project`, `Captain`, `Thread`, `Routine`, `Plan`, `Annotation`,
  `Gate`, `Part`, and the invariants. No serde, no files, no clock, no HTTP.
- `monkey-app`: the use cases and the ports they need — `ProjectStore`, `Model`,
  `Clock`. No filesystem, no HTTP client.
- `monkey-fs`: `ProjectStore` over a state root; the TOML and JSON shapes live here.
- `monkeyd`: the composition root. The socket, the chat-completions client, the
  scheduler, the wiring.
- `monkey`: the Rune window, a driving adapter.

## Licence

GPL-3.0-or-later, the same as Otter. Rune itself is MIT.
