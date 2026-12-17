#!/usr/bin/env python3
"""A deterministic fake `claude` CLI for monkey-claude's tests.

Reads behavior.json beside this script and speaks Claude Code's documented
headless stream-json protocol over stdio. No network, no model, no vendor
install.
"""

import json
import os
import sys
import time

BASE = os.path.dirname(os.path.realpath(__file__))
with open(os.path.join(BASE, "behavior.json"), "r", encoding="utf-8") as handle:
    BEHAVIOR = json.load(handle)


def record(entry):
    path = BEHAVIOR.get("record")
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(entry) + "\n")


def emit(event):
    if isinstance(event, str):
        sys.stdout.write(event if event.endswith("\n") else event + "\n")
    else:
        sys.stdout.write(json.dumps(event) + "\n")
    sys.stdout.flush()


args = sys.argv[1:]

if "--version" in args:
    version = BEHAVIOR.get("version")
    if version is None:
        sys.exit(1)
    print(version)
    sys.exit(0)

if args == ["auth", "status"]:
    record({"argv": args})
    if BEHAVIOR.get("auth") == "ok":
        print(json.dumps({"authMethod": "claude.ai", "configDirectory": "/tmp/claude"}))
        sys.exit(0)
    sys.exit(1)

record({"argv": args, "pid": os.getpid(), "cwd": os.getcwd()})
turns = BEHAVIOR.get("turns", [])
if not turns:
    sys.exit(2)

for index, turn in enumerate(turns):
    line = sys.stdin.readline()
    if not line:
        break
    try:
        message = json.loads(line)
    except Exception:
        message = {"raw": line.strip()}
    record({"stdin": message, "argv": args, "turn": index})
    if turn.get("sleep"):
        time.sleep(turn["sleep"])
    if turn.get("touch"):
        target = turn["touch"]
        parent = os.path.dirname(target)
        if parent:
            os.makedirs(parent, exist_ok=True)
        with open(target, "w", encoding="utf-8") as handle:
            handle.write(turn.get("touch_content", "changed\n"))
    if turn.get("remove"):
        try:
            os.remove(turn["remove"])
        except FileNotFoundError:
            pass
    for event in turn.get("events", []):
        emit(event)
    if turn.get("wait_steer"):
        extra = sys.stdin.readline()
        if extra:
            try:
                parsed = json.loads(extra)
            except Exception:
                parsed = {"raw": extra.strip()}
            record({"stdin": parsed, "argv": args, "turn": index, "steer": True})
        for event in turn.get("after_steer", []):
            emit(event)
    if BEHAVIOR.get("exit_after_turn"):
        sys.exit(0)

while True:
    line = sys.stdin.readline()
    if not line:
        break
    record({"stdin": line.strip(), "extra": True})
