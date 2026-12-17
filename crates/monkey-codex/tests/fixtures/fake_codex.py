#!/usr/bin/env python3
"""A deterministic fake `codex` CLI for monkey-codex's tests.

Reads behavior.json beside this script and speaks Codex CLI's documented
`exec --json` stream over stdio, one process per turn. No network, no model,
no vendor install.
"""

import json
import os
import sys
import time

BASE = os.path.dirname(os.path.realpath(__file__))
BEHAVIOR_PATH = os.path.join(BASE, "behavior.json")
with open(BEHAVIOR_PATH, "r", encoding="utf-8") as handle:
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
    record({"argv": args, "probe": "version"})
    if BEHAVIOR.get("version_sleep"):
        time.sleep(BEHAVIOR["version_sleep"])
    if BEHAVIOR.get("version_exit"):
        sys.exit(BEHAVIOR["version_exit"])
    version = BEHAVIOR.get("version")
    if version is None:
        sys.exit(1)
    print(version)
    sys.exit(0)

if args[:2] == ["login", "status"]:
    record({"argv": args, "probe": "login"})
    if BEHAVIOR.get("login_sleep"):
        time.sleep(BEHAVIOR["login_sleep"])
    auth = BEHAVIOR.get("auth")
    if auth == "ok":
        print("Logged in using ChatGPT")
        sys.exit(0)
    if auth == "error":
        sys.exit(2)
    print("Not logged in")
    sys.exit(1)

counter_path = BEHAVIOR_PATH + ".runs"
try:
    with open(counter_path, "r", encoding="utf-8") as handle:
        run_index = int(handle.read().strip() or "0")
except (FileNotFoundError, ValueError):
    run_index = 0
with open(counter_path, "w", encoding="utf-8") as handle:
    handle.write(str(run_index + 1))

runs = BEHAVIOR.get("runs")
if not runs:
    runs = [BEHAVIOR]
if run_index >= len(runs):
    sys.stderr.write(f"fake codex: no run {run_index} configured\n")
    sys.exit(2)
run = runs[run_index]

prompt = sys.stdin.read()
entry = {
    "argv": args,
    "pid": os.getpid(),
    "cwd": os.getcwd(),
    "stdin": prompt,
    "forbidden_env": [
        name
        for name in ("OPENAI_API_KEY", "CODEX_API_KEY")
        if name in os.environ
    ],
}
if "--output-schema" in args:
    try:
        schema_path = args[args.index("--output-schema") + 1]
        with open(schema_path, "r", encoding="utf-8") as handle:
            entry["schema"] = handle.read()
    except Exception as error:
        entry["schema_error"] = str(error)
record(entry)

if run.get("sleep"):
    time.sleep(run["sleep"])
if run.get("stderr"):
    sys.stderr.write(run["stderr"])
    sys.stderr.flush()
if run.get("touch"):
    target = run["touch"]
    parent = os.path.dirname(target)
    if parent:
        os.makedirs(parent, exist_ok=True)
    with open(target, "w", encoding="utf-8") as handle:
        handle.write(run.get("touch_content", "changed\n"))
if run.get("remove"):
    try:
        os.remove(run["remove"])
    except FileNotFoundError:
        pass
for event in run.get("events", []):
    emit(event)
sys.exit(run.get("exit_code", 0))
