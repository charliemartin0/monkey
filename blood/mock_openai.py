#!/usr/bin/env python3
"""Loopback OpenAI-compatible chat-completions endpoint for live Blood probes.

Prints the bound 127.0.0.1 port on stdout, then answers POST
/v1/chat/completions. Streaming requests get SSE chunks (what omp expects);
non-streaming requests get one JSON completion. No credential is read or logged.
"""

import argparse
import http.server
import json
import pathlib
import socketserver


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--reply",
        default="Live composer reply from mock model",
        help="assistant text returned for every chat completion",
    )
    parser.add_argument(
        "--log",
        default="",
        help="optional path for one JSON line per request (no headers or keys)",
    )
    return parser.parse_args()


ARGS = parse_args()
LOG = pathlib.Path(ARGS.log) if ARGS.log else None


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        try:
            request = json.loads(self.rfile.read(length) or b"{}")
        except ValueError:
            self.send_error(400, "invalid json")
            return
        messages = request.get("messages", [])
        last_user = ""
        for message in reversed(messages):
            if message.get("role") != "user":
                continue
            content = message.get("content", "")
            if isinstance(content, list):
                content = " ".join(
                    part.get("text", "")
                    for part in content
                    if isinstance(part, dict)
                )
            last_user = str(content)[-160:]
            break
        tools = [
            tool.get("function", {}).get("name", "")
            for tool in request.get("tools", [])
        ]
        if LOG is not None:
            with LOG.open("a", encoding="utf-8") as handle:
                handle.write(
                    json.dumps(
                        {
                            "path": self.path,
                            "model": request.get("model"),
                            "stream": bool(request.get("stream", False)),
                            "tools": tools,
                            "last_user": last_user,
                            "reply": ARGS.reply,
                        }
                    )
                    + "\n"
                )
        model = request.get("model", "test")
        if request.get("stream", False):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            chunk = {
                "id": "mock",
                "object": "chat.completion.chunk",
                "created": 1,
                "model": model,
                "choices": [
                    {
                        "index": 0,
                        "delta": {"role": "assistant", "content": ARGS.reply},
                        "finish_reason": "stop",
                    }
                ],
            }
            try:
                self.wfile.write(
                    ("data: " + json.dumps(chunk) + "\n\ndata: [DONE]\n\n").encode()
                )
                self.wfile.flush()
            except BrokenPipeError:
                pass
            return
        payload = json.dumps(
            {
                "id": "mock",
                "object": "chat.completion",
                "choices": [
                    {
                        "index": 0,
                        "message": {"role": "assistant", "content": ARGS.reply},
                        "finish_reason": "stop",
                    }
                ],
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


def main():
    with Server(("127.0.0.1", 0), Handler) as server:
        print(server.server_address[1], flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
