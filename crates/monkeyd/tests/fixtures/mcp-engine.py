#!/usr/bin/python3
"""A stand-in for omp, enough to drive both a root turn and a dispatch.

- A conversation prompt that is JSON with a "__tool" key — optionally after the
  root turn's local-state snapshot prelude and blank line — runs that host tool,
  as a real harness would when the model asks for one.
- A dispatch harness prompt (one that carries the task batch) emits the task
  spawn, some progress, and settles only when it is steered, so a test can read
  the dispatch while it is genuinely running.
- Any other command is answered success with no data.
"""
import json
import sys


def send(value):
    print(json.dumps(value), flush=True)


def respond(command, data=None):
    send({
        "type": "response",
        "id": command.get("id"),
        "command": command.get("type"),
        "success": True,
        "data": data if data is not None else {},
    })


def tool_directive(message):
    """The host-tool directive sent as the person's current message, if any."""
    candidates = [message]
    if "\n\n" in message:
        candidates.append(message.rsplit("\n\n", 1)[-1])
    for candidate in candidates:
        try:
            parsed = json.loads(candidate)
        except ValueError:
            continue
        if isinstance(parsed, dict) and "__tool" in parsed:
            return parsed
    return None


def task_item(message):
    """The batch the harness prompt carries, or None."""
    if '"tasks"' not in message or '"outputSchema"' not in message:
        return None
    start = message.find("{")
    if start < 0:
        return None
    try:
        item, _ = json.JSONDecoder().raw_decode(message[start:])
    except ValueError:
        return None
    tasks = item.get("tasks")
    if not isinstance(tasks, list) or not tasks:
        return None
    return item


def settle(item):
    task = item["tasks"][0]
    typed = {
        "summary": "Read the notes and found the retry loop.",
        "changed": ["notes.txt"],
        "findings": ["retry backoff is unbounded"],
        "questions": [],
        "evidence": [
            {"kind": "image_before", "label": "Before screenshot", "path": "monkey-evidence/before.png"},
            {"kind": "diagram_before", "label": "Before", "content": "flowchart LR\n  a --> b"},
            {"kind": "proof_after", "label": "After proof", "content": "input -> ok"},
        ],
    }
    result = {
        "branchName": "omp/task/" + task["name"],
        "outputPath": None,
        "extractedToolData": {"yield": [{"data": typed}]},
    }
    send({
        "type": "subagent_event",
        "payload": {
            "id": "sub-1",
            "event": {
                "type": "tool_execution_end",
                "toolName": "read",
                "toolCallId": "call-read",
            },
        },
    })
    send({
        "type": "tool_execution_end",
        "toolName": "task",
        "toolCallId": "call-task",
        "result": {"details": {"results": [result]}},
    })


send({"type": "ready", "protocolVersion": 1})

pending_dispatch = None
host_tool = "monkey.dispatch"

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    command = json.loads(line)
    kind = command.get("type")
    if kind == "steer_subagent":
        respond(command)
        if pending_dispatch is not None:
            settle(pending_dispatch)
            pending_dispatch = None
    elif kind == "prompt":
        message = command.get("message", "")
        parsed = tool_directive(message)
        item = task_item(message)
        if parsed is not None:
            arguments = dict(parsed)
            host_tool = arguments.pop("__tool", "monkey.dispatch")
            respond(command)
            send({"type": "agent_start"})
            send({
                "type": "tool_execution_start",
                "toolName": host_tool,
                "toolCallId": "call1",
                "args": arguments,
            })
            send({
                "type": "host_tool_call",
                "id": "host1",
                "toolCallId": "call1",
                "toolName": host_tool,
                "arguments": arguments,
            })
        elif item is not None:
            respond(command)
            pending_dispatch = item
            task = item["tasks"][0]
            send({
                "type": "tool_execution_start",
                "toolName": "task",
                "toolCallId": "call-task",
                "args": {"tasks": [{"agent": task["agent"], "name": task["name"]}]},
            })
            send({"type": "subagent_lifecycle", "payload": {"id": "sub-1"}})
            send({
                "type": "subagent_event",
                "payload": {
                    "id": "sub-1",
                    "event": {
                        "type": "message_update",
                        "messageId": "m1",
                        "assistantMessageEvent": {
                            "type": "text_delta",
                            "delta": "reading the notes",
                        },
                    },
                },
            })
            send({
                "type": "subagent_event",
                "payload": {
                    "id": "sub-1",
                    "event": {
                        "type": "tool_execution_start",
                        "toolName": "read",
                        "toolCallId": "call-read",
                    },
                },
            })
        else:
            respond(command)
            send({"type": "agent_start"})
            send({
                "type": "message_end",
                "messageId": "msg-reply",
                "message": {
                    "role": "assistant",
                    "content": [{"type": "text", "text": "Received."}],
                },
            })
            send({"type": "session_settled"})
    elif kind == "host_tool_result":
        send({
            "type": "tool_execution_end",
            "toolName": host_tool,
            "toolCallId": "call1",
            "result": command.get("result"),
            "isError": command.get("isError", False),
        })
        send({
            "type": "message_end",
            "messageId": "msg1",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "Done."}],
            },
        })
        send({"type": "session_settled"})
    else:
        respond(command)
