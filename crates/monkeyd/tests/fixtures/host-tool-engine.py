#!/usr/bin/python3
import json
import sys

def send(value):
    print(json.dumps(value), flush=True)

send({"type": "ready", "protocolVersion": 1})
arguments = None
for line in sys.stdin:
    command = json.loads(line)
    kind = command["type"]
    if kind == "set_host_tools":
        tools = command["tools"]
        ok = len(tools) == 1 and tools[0]["name"] == "monkey.dispatch" and tools[0]["loadMode"] == "essential"
        send({"type": "response", "id": command["id"], "command": kind, "success": ok, "data": {}})
    elif kind == "prompt":
        arguments = json.loads(command["message"])
        send({"type": "response", "id": command["id"], "command": kind, "success": True, "data": {}})
        send({"type": "agent_start"})
        send({"type": "tool_execution_start", "toolName": "monkey.dispatch", "toolCallId": "call1", "args": arguments})
        send({"type": "host_tool_call", "id": "host1", "toolCallId": "call1", "toolName": "monkey.dispatch", "arguments": arguments})
    elif kind == "host_tool_result":
        send({"type": "tool_execution_end", "toolName": "monkey.dispatch", "toolCallId": "call1", "result": command["result"], "isError": command.get("isError", False)})
        send({"type": "message_end", "messageId": "msg1", "message": {"role": "assistant", "content": [{"type": "text", "text": "Dispatch requested."}]}})
        send({"type": "session_settled"})
    elif kind in ("get_state", "get_session_stats"):
        send({"type": "response", "id": command["id"], "command": kind, "success": True, "data": {}})
