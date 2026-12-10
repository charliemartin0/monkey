# Monkey

An open-source development ADE for the [Otter](https://github.com/charliemartin0/otter)
distribution: one persistent captain per project, and every thread belongs to that
captain. No account, no plan, no cloud to rent. If the model endpoint is missing,
that is an error the window shows, not an upsell.

This repository is being built in slices. The first slice proves the loop on one
machine, before the `otter-monkey` package and the tailnet exist:

1. `monkeyd` creates a project from a folder, and its captain with it.
2. A message reaches an OpenAI-compatible model and the reply survives a restart.
3. `captain.md` and an `AGENTS.md` in the project folder are in the prompt.
4. A routine wakes the captain on an interval and leaves a transcript entry.
5. The model URL and name come from a config file; the key from a file only that
   file's owner can read.
6. A plan document is stored, with versioned markdown and annotation records.
7. The Rune window lists the project, shows the transcript, and sends.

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
./target/debug/monkeyd serve &
./target/debug/monkeyd project new ~/code/some-folder
```

State lives in `~/.local/share/monkey` unless `--state DIR` (or `$MONKEY_STATE`)
says otherwise. A server install uses `/var/lib/otter/monkey`; nothing here needs
root.

## State

```text
<state>/
  projects/<id>/
    project.toml        id, name, roots, created, thread, model
    captain.md          the captain's own rules
    notes.md            the captain's notes, editable
    crew.md             rules every crew thread reads
    routines/<name>.toml
    threads/<id>/transcript.jsonl
    plans/<id>/plan.toml, v1.md, v2.md, ..., annotations.jsonl
```

`AGENTS.md` is never copied here. It stays in the project folder it belongs to and
is injected into every turn from there.

## Licence

GPL-3.0-or-later, the same as Otter. Rune itself is MIT.
