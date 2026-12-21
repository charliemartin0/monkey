#!/usr/bin/python3
import json
import sys

def send(value):
    print(json.dumps(value), flush=True)

send({"type": "ready", "protocolVersion": 1})
arguments = None
tool = "monkey.dispatch"
for line in sys.stdin:
    command = json.loads(line)
    kind = command["type"]
    if kind == "set_host_tools":
        tools = command["tools"]
        expected = {
            "monkey.dispatch", "monkey.propose_bot", "monkey.file_issue", "monkey.comment_issue",
            "monkey.report_parent", "monkey.status_snapshot", "monkey.pr_list",
            "monkey.pr_get", "monkey.pr_checks", "monkey.pr_comments",
            "monkey.pr_create", "monkey.pr_comment", "monkey.pr_edit",
            "monkey.submit_root_answer",
        }
        ok = {tool["name"] for tool in tools} == expected and all(tool["loadMode"] == "essential" for tool in tools)
        send({"type": "response", "id": command["id"], "command": kind, "success": ok, "data": {}})
    elif kind == "prompt":
        message = command["message"]
        try:
            arguments = json.loads(message)
        except ValueError:
            # Monkey prepends new parent reports ahead of the person's text.
            arguments = json.loads(message.rsplit("\n\n", 1)[-1])
        tool = arguments.pop("__tool", "monkey.dispatch")
        reply = arguments.pop("__text", "Dispatch requested.")
        fail = arguments.pop("__fail", False)
        send({"type": "response", "id": command["id"], "command": kind, "success": True, "data": {}})
        send({"type": "agent_start"})
        send({"type": "tool_execution_start", "toolName": tool, "toolCallId": "call1", "args": arguments})
        send({"type": "host_tool_call", "id": "host1", "toolCallId": "call1", "toolName": tool, "arguments": arguments})
        arguments = {"__reply": reply, "__fail": fail}
    elif kind == "host_tool_result":
        send({"type": "tool_execution_end", "toolName": tool, "toolCallId": "call1", "result": command["result"], "isError": command.get("isError", False)})
        if arguments.get("__fail"):
            send({"type": "prompt_result", "status": "error", "error": {"message": "simulated engine failure"}})
        else:
            send({"type": "message_end", "messageId": "msg1", "message": {"role": "assistant", "content": [{"type": "text", "text": arguments.get("__reply", "Dispatch requested.")}]}})
            send({"type": "session_settled"})
    elif kind in ("get_state", "get_session_stats"):
        send({"type": "response", "id": command["id"], "command": kind, "success": True, "data": {}})
