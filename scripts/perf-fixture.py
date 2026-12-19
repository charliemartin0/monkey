#!/usr/bin/env python3
"""A real Monkey state root for the window's perf budget, served by monkeyd.

The window measures its performance against a daemon over the real socket, never
against a mock inside the renderer. This writes a complete, valid state root that
`monkeyd --state DIR serve` and `monkey --state DIR` can open:

  make STATE [--entries 1000]      the fixture: one project, a root bot whose own
                                   thread holds 1000 entries (with markdown and tool
                                   output), and a project bot with a short thread.
                                   `fixture.key` is a 0600 placeholder, not a secret.
  append STATE COUNT [--gap-ms N]  appends COUNT more entries to the root bot's
                                   thread, one line each, for the streaming case.

The root bot's thread is what Home's "Open root conversation" and the palette's
"Talk to Monkey" open. Entry ids are lowercase alphanumeric, the ids Monkey's own
domain accepts.
"""

import argparse
import json
import os
import stat
import sys
import time
import uuid
from datetime import datetime, timedelta, timezone

PROJECT = "01m9x92h2y001"
PROJECT_BOT = "01m9x92h1r000"
PROJECT_THREAD = "01m9x92h31002"
ROOT_BOT = "47578ec678ad41abb362cc9648d64db6"
ROOT_THREAD = "4bb6151bbb6b457b83f9d02c5a1f7509"

PERSON_LINES = [
    "Can you check why the window's first frame takes longer on the laptop? The startup log says the view build is small, so I suspect the daemon read.",
    "The issues pane still looks right after the merge. Please look at the virtualized timeline next and make sure a long conversation scrolls smoothly.",
    "When a turn finishes while I am at the bottom of the thread, the new row should land without the view jumping.",
    "Could you confirm the 1000-entry thread still reads at sixty frames per second on the laptop? Software rendering on the server is only a proxy.",
    "I answered the ask in Home. Does the settled line stay in place after the next poll?",
    "The pull request list looks good. Keep the read-only behaviour and do not add a merge button.",
    "One more thing: the idle window should release whatever memory it no longer needs after ten seconds.",
    "Please keep the markdown table and the code block in this conversation so the long-thread case has real rich text in it.",
    "Home should stay a dashboard rather than a transcript. Only the root conversation door belongs there.",
    "That makes sense. Re-measure on the same build before you report the number.",
]

CAPTAIN_LINES = [
    "Checked. The window reads one snapshot per quiet second and draws only when the snapshot differs, so an idle conversation costs no frames at all.",
    "The change stays inside `crates/monkey`: no daemon edits, no new dependency, the Rune pin untouched. Behaviour is proved by the existing tests.",
    "Here is the plan for the measurement:\n\n- build a real 1000-entry thread in a fixture state root\n- launch the installed window under a fresh Xvfb display\n- log each presented frame from the window itself\n- report p50, p95, max and dropped frames against 16.7 ms",
    "```rust\npub fn open_thread(&mut self, id: &str) {\n    self.thread = id.to_string();\n    self.page = Page::Thread;\n}\n```\nThat is the whole state change behind opening a conversation.",
    "The markdown renderer handles headings, lists, tables and code fences on the stored text, and the timeline only builds the rows inside its viewport plus one viewport of overscan.",
    "I kept the budget honest: if a number is over, fix only what the number points at; if every number is under, ship the harness and the table without inventing work.",
    "The scroll glide lasts 150 ms on the frame clock, so a new entry landing at the bottom animates a handful of frames instead of one jump.",
    "There is no presentation timestamp on X11, so the trace uses Rune's own per-frame encoded time and the gap between frames as the frame cadence.",
    "The memory reading is the window process alone over `/proc`; the daemon and Xvfb are separate processes and are reported separately.",
    "Next I will run the same script on both machines with the same binary and put the whole table in the report.",
]

TABLE_LINES = [
    "| entry | kind | chars |\n| --- | --- | --- |\n| one | person | 118 |\n| two | captain | 246 |\n| three | tool | 312 |\n| four | captain | 189 |",
]


def write_file(path, text, mode=None):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(text)
    if mode is not None:
        os.chmod(path, mode)


def entry(entry_id, at, role, parts):
    return {
        "id": entry_id,
        "at": at,
        "role": role,
        "parts": parts,
    }


def stamp(base, index, step_seconds=20):
    moment = base + timedelta(seconds=index * step_seconds)
    return moment.strftime("%Y-%m-%dT%H:%M:%S.000Z")


def thread_entries(count, prefix, base):
    entries = []
    for index in range(count):
        at = stamp(base, index)
        if index % 2 == 0:
            text = PERSON_LINES[(index // 2) % len(PERSON_LINES)]
            if index % 10 == 8:
                text = f"{text}\n\n{index} entries remain in the long conversation fixture, so the timeline keeps several viewports of content."
            entries.append(entry(f"{prefix}p{index:04d}", at, "person", [{"kind": "text", "text": text}]))
            continue
        line = CAPTAIN_LINES[(index // 2) % len(CAPTAIN_LINES)]
        if index % 30 == 15:
            line = TABLE_LINES[0]
        parts = [{"kind": "text", "text": line}]
        if index % 25 == 5:
            parts.append({
                "kind": "tool",
                "call": f"call-{prefix}{index:04d}",
                "name": "bash",
                "command": f"cargo test -p monkey --test window case_{index:04d}",
                "output": [
                    f"running 1 test",
                    f"test case_{index:04d} ... ok",
                    f"test result: ok. 1 passed; 0 failed; 0 ignored",
                ],
                "duration_ms": 400 + (index % 7) * 110,
                "exit_code": 0,
                "status": "ok",
            })
        entries.append(entry(f"{prefix}c{index:04d}", at, "captain", parts))
    return entries


def write_thread(root, owner, thread_id, bot_id, entries):
    if owner == "bot":
        folder = os.path.join(root, "bots", bot_id, "threads", thread_id)
    else:
        folder = os.path.join(root, "projects", owner, "threads", thread_id)
    os.makedirs(folder, exist_ok=True)
    session = str(uuid.uuid5(uuid.NAMESPACE_OID, thread_id))
    write_file(
        os.path.join(folder, "thread.toml"),
        f'id = "{thread_id}"\nsession = "{session}"\nbot = "{bot_id}"\nseen = {len(entries)}\n',
    )
    lines = "".join(json.dumps(row, separators=(",", ":")) + "\n" for row in entries)
    write_file(os.path.join(folder, "transcript.jsonl"), lines)
    return folder


def make(state, entries_count, project_entries):
    os.makedirs(state, exist_ok=True)
    write_file(
        os.path.join(state, "config.toml"),
        '[engine]\n'
        'kind = "omp"\n'
        'model = "synthetic/hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"\n'
        'key_file = "fixture.key"\n'
        'agent_dir = "engine/omp"\n'
        'context_window = 128000\n'
        'max_output_tokens = 16384\n'
        '\n[image]\nskipped = true\n'
        '\n[model]\nbase_url = ""\nmodel = ""\n',
    )
    write_file(os.path.join(state, "fixture.key"), "fixture-placeholder-not-a-secret\n", 0o600)
    here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    models = os.path.join(here, "scripts", "omp-models.yml")
    if not os.path.exists(models):
        models = os.path.join(here, "omp-models.yml")
    with open(models, "r", encoding="utf-8") as handle:
        write_file(os.path.join(state, "engine", "omp", "models.yml"), handle.read())
    write_file(
        os.path.join(state, "bots", ROOT_BOT, "bot.toml"),
        f'id = "{ROOT_BOT}"\n'
        'name = "Monkey"\n'
        'kind = "root"\n'
        'charter = "You are Monkey, the root bot of this Monkey install."\n',
    )
    write_file(
        os.path.join(state, "bots", PROJECT_BOT, "bot.toml"),
        f'id = "{PROJECT_BOT}"\n'
        'name = "monkey"\n'
        'kind = "project"\n'
        'charter = "You are monkey, the bot for the monkey project."\n',
    )
    for bot in (ROOT_BOT, PROJECT_BOT):
        for name in ("notes.md", "rules.md", "AGENTS.md"):
            path = os.path.join(state, "bots", bot, name)
            if not os.path.exists(path):
                write_file(path, "")
        write_file(os.path.join(state, "bots", bot, "catch-up.md"), "Nothing new.\n")
    write_file(
        os.path.join(state, "projects", PROJECT, "project.toml"),
        'version = 2\n'
        f'id = "{PROJECT}"\n'
        'name = "monkey"\n'
        'roots = ["/home/example/Projects/monkey"]\n'
        'created = "2026-12-15T16:37:50.302Z"\n'
        f'bots = ["{PROJECT_BOT}"]\n',
    )
    write_file(os.path.join(state, "projects", PROJECT, "crew.md"), "The crew rules.\n")

    base = datetime(2026, 12, 15, 16, 0, tzinfo=timezone.utc)
    root_entries = thread_entries(entries_count, "r", base)
    write_thread(state, "bot", ROOT_THREAD, ROOT_BOT, root_entries)
    project_entries_list = thread_entries(project_entries, "q", base)
    write_thread(state, PROJECT, PROJECT_THREAD, PROJECT_BOT, project_entries_list)
    root_dir = os.path.join(state, "bots", ROOT_BOT, "threads", ROOT_THREAD)
    print(
        json.dumps({
            "state": state,
            "root_bot": ROOT_BOT,
            "root_thread": ROOT_THREAD,
            "root_entries": len(root_entries),
            "root_transcript": os.path.join(root_dir, "transcript.jsonl"),
            "project_thread": PROJECT_THREAD,
            "project_entries": len(project_entries_list),
        })
    )


def append(state, count, gap_ms):
    transcript = os.path.join(state, "bots", ROOT_BOT, "threads", ROOT_THREAD, "transcript.jsonl")
    with open(transcript, "r", encoding="utf-8") as handle:
        existing = sum(1 for line in handle if line.strip())
    base = datetime(2026, 12, 18, 0, 0, tzinfo=timezone.utc)
    for offset in range(count):
        index = existing + offset
        at = stamp(base, index, 15)
        if offset % 2 == 0:
            role = "person"
            parts = [{"kind": "text", "text": f"Streaming check {offset}: a new person message lands while the window is at the bottom of the thread."}]
        else:
            role = "captain"
            parts = [{"kind": "text", "text": f"Streaming reply {offset}: the bot answers as the conversation grows, and the timeline keeps the newest row in view.\n\n- item one\n- item two"}]
        row = entry(f"s{index:04d}", at, role, parts)
        with open(transcript, "a", encoding="utf-8") as handle:
            handle.write(json.dumps(row, separators=(",", ":")) + "\n")
        if gap_ms > 0:
            time.sleep(gap_ms / 1000.0)
    print(json.dumps({"appended": count, "total": existing + count, "transcript": transcript}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    make_cmd = sub.add_parser("make")
    make_cmd.add_argument("state")
    make_cmd.add_argument("--entries", type=int, default=1000)
    make_cmd.add_argument("--project-entries", type=int, default=20)
    append_cmd = sub.add_parser("append")
    append_cmd.add_argument("state")
    append_cmd.add_argument("count", type=int)
    append_cmd.add_argument("--gap-ms", type=int, default=0)
    args = parser.parse_args()
    if args.command == "make":
        make(args.state, args.entries, args.project_entries)
    else:
        append(args.state, args.count, args.gap_ms)


if __name__ == "__main__":
    main()
