"""A made-up model on 127.0.0.1 that talks as Anthropic's API does, as far as Claude Code needs it.

The person's last message picks what it does:
  tool <name> <input as JSON>   calls a tool, such as: tool Bash {"command": "echo hi"}
  slow ...                      waits two seconds first
  anything else                 is answered with "Answer: " and how it began
"""
import json
import re
import secrets
import sys
import threading
import time
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Model(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server_port}"
        # Claude Code knows an approved key by its last 20 characters, and this has 20.
        self.key = "made-up-" + secrets.token_hex(6)
        self.requests = []  # the body of each one to /v1/messages, in order
        self.refused = 0  # how many came without the key
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def handle_error(self, *about):
        # Claude Code hangs up when it is interrupted or ended.
        if not isinstance(sys.exception(), ConnectionError):
            super().handle_error(*about)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_GET(self):
        self.reply(404, error("not_found_error"))

    do_HEAD = do_GET

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0))
        if self.headers.get("x-api-key") != self.server.key:
            # Whatever key it has instead is not written down.
            self.server.refused += 1
            return self.reply(401, error("authentication_error"))
        path = self.path.split("?")[0]
        if path == "/v1/messages/count_tokens":
            return self.reply(200, {"input_tokens": 1000})
        if path != "/v1/messages":
            return self.reply(404, error("not_found_error"))
        asked = json.loads(body)
        self.server.requests.append(asked)
        try:
            block = answer(asked)
        except Exception:
            # Claude Code would try again for minutes if the connection was only dropped.
            traceback.print_exc()
            return self.reply(400, error("invalid_request_error"))
        message = {
            "id": f"msg_{time.time_ns()}", "type": "message", "role": "assistant", "model": asked["model"],
            "content": [block], "stop_reason": "tool_use" if block["type"] == "tool_use" else "end_turn",
            "stop_sequence": None,
            "usage": {"input_tokens": 1000, "output_tokens": 10, "cache_creation_input_tokens": 0,
                      "cache_read_input_tokens": 0},
        }
        if asked.get("stream"):
            self.stream(message, block)
        else:
            self.reply(200, message)

    def reply(self, code, value):
        body = json.dumps(value).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def stream(self, message, block):
        if block["type"] == "text":
            start, delta = {**block, "text": ""}, {"type": "text_delta", "text": block["text"]}
        else:
            start = {**block, "input": {}}
            delta = {"type": "input_json_delta", "partial_json": json.dumps(block["input"])}
        end = {"stop_reason": message["stop_reason"], "stop_sequence": None}
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("connection", "close")
        self.end_headers()
        for kind, value in [
            ("message_start", {"message": {**message, "content": [], "stop_reason": None}}),
            ("content_block_start", {"index": 0, "content_block": start}),
            ("content_block_delta", {"index": 0, "delta": delta}),
            ("content_block_stop", {"index": 0}),
            ("message_delta", {"delta": end, "usage": {"output_tokens": 10}}),
            ("message_stop", {}),
        ]:
            self.wfile.write(f"event: {kind}\ndata: {json.dumps({'type': kind, **value})}\n\n".encode())
            self.wfile.flush()


def error(kind):
    return {"type": "error", "error": {"type": kind, "message": "The made-up model doesn't do this."}}


def texts(content):
    """What a message says, without what Claude Code adds of its own."""
    if isinstance(content, str):
        content = [{"type": "text", "text": content}]
    found = [b["text"] for b in content if b["type"] == "text"]
    return [t for t in found if not t.lstrip().startswith("<system-reminder>")]


def answer(asked):
    content = [m for m in asked["messages"] if m["role"] == "user"][-1]["content"]
    # An older message that got no answer can come before it. After a tool's result there is often none.
    said = (texts(content) or [""])[-1].strip()
    if "create a detailed summary" in json.dumps(content).lower():
        return {"type": "text", "text": "<summary>A made-up summary.</summary>"}
    if re.search("^slow", said, re.M):
        time.sleep(2)
    call = re.search(r"^tool (\S+) (?=\{)", said, re.M)
    if call:
        given, _ = json.JSONDecoder(strict=False).raw_decode(said[call.end():])
        return {"type": "tool_use", "id": f"toolu_{time.time_ns()}", "name": call[1], "input": given}
    return {"type": "text", "text": "Answer: " + said[:60]}
