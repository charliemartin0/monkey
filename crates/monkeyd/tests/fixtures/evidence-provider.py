import http.server
import json
import pathlib
import re
import shlex
import socketserver
import sys

marker = pathlib.Path(sys.argv[1])
staging = None


def strings(value):
    if isinstance(value, str):
        yield value
    elif isinstance(value, list):
        for item in value:
            yield from strings(item)
    elif isinstance(value, dict):
        for item in value.values():
            yield from strings(item)


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        global staging
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        tools = [tool.get("function", {}).get("name") for tool in request.get("tools", [])]
        messages = request.get("messages", [])
        if "task" in tools:
            if any(message.get("role") == "tool" for message in messages):
                call = None
            else:
                text = next(text for text in strings(messages) if "Call the `task` tool exactly once" in text)
                batch, _ = json.JSONDecoder().raw_decode(text[text.index("{"):])
                task = batch["tasks"][0]["task"]
                staging = json.loads(re.search(r'private evidence directory ("(?:[^"\\]|\\.)*") before yielding', task).group(1))
                marker.write_text(staging)
                call = ("task", batch)
        elif "yield" in tools:
            if any(message.get("role") == "tool" for message in messages):
                call = ("yield", {"data": {"summary": "staged evidence", "evidence": [
                    {"kind": "image_after", "label": "After", "path": "monkey-evidence/after.png"},
                    {"kind": "image_before", "label": "Missing", "path": "monkey-evidence/missing.png"}
                ]}})
            else:
                dest = shlex.quote(staging + "/monkey-evidence")
                command = (
                    "printf '%s' 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=' | base64 -d > ignored.png; "
                    "printf 'changed\\n' > tracked.txt; "
                    f"mkdir -p {dest}; cp ignored.png {dest}/after.png"
                )
                call = ("bash", {"command": command})
        else:
            call = None
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        base = {"id": "fixture", "object": "chat.completion.chunk", "created": 1, "model": "test"}
        if call:
            name, arguments = call
            delta = {"role": "assistant", "tool_calls": [{"index": 0, "id": "call_" + name, "type": "function", "function": {"name": name, "arguments": json.dumps(arguments)}}]}
            finish = "tool_calls"
        else:
            delta, finish = {"role": "assistant", "content": "done"}, "stop"
        chunk = {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
        self.wfile.write(("data: " + json.dumps(chunk) + "\n\ndata: [DONE]\n\n").encode())
        self.wfile.flush()


with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Handler) as server:
    print(server.server_address[1], flush=True)
    server.serve_forever()
