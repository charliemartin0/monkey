import http.server
import json
import socketserver
import sys
import time

mode = sys.argv[1]


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        tools = [tool.get("function", {}).get("name") for tool in request.get("tools", [])]
        messages = request.get("messages", [])
        if "task" in tools and not any(message.get("role") == "tool" for message in messages):
            call = ("task", {
                "context": "isolated timeout fixture",
                "tasks": [{
                    "name": "d1",
                    "agent": "bot1",
                    "task": "Write partial.txt and finish.",
                    "solutionSpace": "one repository",
                    "outputSchema": {
                        "type": "object",
                        "properties": {"summary": {"type": "string"}},
                        "required": ["summary"],
                        "additionalProperties": False,
                    },
                    "schemaMode": "strict",
                    "isolated": True,
                }],
            })
        elif "bash" in tools and mode == "partial" and not any(
            message.get("role") == "tool" for message in messages
        ):
            call = ("bash", {"command": "printf 'partial-work\\n' > partial.txt"})
        elif "bash" in tools:
            time.sleep(60)
            return
        else:
            call = None
        if call:
            name, args = call
            delta = {
                "role": "assistant",
                "tool_calls": [{
                    "index": 0,
                    "id": "call_" + name,
                    "type": "function",
                    "function": {"name": name, "arguments": json.dumps(args)},
                }],
            }
            finish = "tool_calls"
        else:
            delta, finish = {"role": "assistant", "content": "done"}, "stop"
        chunk = {
            "id": "fixture",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "test",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        }
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            self.wfile.write(("data: " + json.dumps(chunk) + "\n\ndata: [DONE]\n\n").encode())
            self.wfile.flush()
        except BrokenPipeError:
            pass


with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Handler) as server:
    print(server.server_address[1], flush=True)
    server.serve_forever()
