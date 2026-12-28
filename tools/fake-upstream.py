"""Loopback stand-in for an Anthropic-format Messages API, used by gateway-wire.test.sh.

Usage: fake-upstream.py <port-file> <log-file>
       fake-upstream.py --dump-stream <model>
Binds a free 127.0.0.1 port, writes it to <port-file>, and appends every request
(method, path, headers, body) as one JSON line to <log-file>. --dump-stream prints
the SSE stream it answers a streaming request for <model> with. While <log-file>.fail
exists, every request is answered with 429 and a retry delay of an hour in Antigravity's form.
An Antigravity stream whose request says "Wait" pauses after its first event while
<log-file>.hold exists, and one that says "Odd" reports a token total that its parts do not add up to.
"""

import json
import sys
import time
from pathlib import Path
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

USAGE = {
    "input_tokens": 11,
    "output_tokens": 1,
    "cache_creation_input_tokens": 7,
    "cache_read_input_tokens": 5,
}


def events(model):
    message = {
        "id": "msg_fake",
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [],
        "stop_reason": None,
        "stop_sequence": None,
        "usage": USAGE,
    }
    return [
        ("message_start", {"type": "message_start", "message": message}),
        ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        ("ping", {"type": "ping"}),
        ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hello"}}),
        ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": " world"}}),
        ("content_block_stop", {"type": "content_block_stop", "index": 0}),
        ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None}, "usage": {"output_tokens": 13}}),
        ("message_stop", {"type": "message_stop"}),
    ]


def sse(model):
    return "".join(f"event: {name}\ndata: {json.dumps(data)}\n\n" for name, data in events(model))


FAILURE = {
    "type": "error",
    "error": {
        "type": "rate_limit_error",
        "message": "limit",
        "details": [{"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "3600s"}],
    },
}


def antigravity_event(text, total=26, **candidate):
    response = {
        "candidates": [{"content": {"role": "model", "parts": [{"text": text}]}} | candidate],
        "usageMetadata": {
            "promptTokenCount": 11,
            "cachedContentTokenCount": 4,
            "candidatesTokenCount": 13,
            "thoughtsTokenCount": 2,
            "totalTokenCount": total,
        },
    }
    return f"data: {json.dumps({'response': response})}\n\n".encode()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format, *args):
        pass

    def send(self, status, content_type, body):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def send_antigravity_stream(self, slow, total):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(antigravity_event("Hello"))

        while slow and Path(f"{LOG}.hold").exists():
            time.sleep(0.05)
        self.wfile.write(antigravity_event(" world", total, finishReason="STOP"))

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        with LOG.open("a", encoding="utf-8") as f:
            f.write(json.dumps({
                "method": self.command,
                "path": self.path,
                "headers": {k.lower(): v for k, v in self.headers.items()},
                "body": raw.decode(),
            }) + "\n")
        route = self.path.split("?")[0]
        body = json.loads(raw or b"{}")
        if Path(f"{LOG}.fail").exists():
            self.send(429, "application/json", json.dumps(FAILURE).encode())
        elif route == "/v1internal:streamGenerateContent":
            self.send_antigravity_stream(slow=b'"Wait"' in raw, total=30 if b'"Odd"' in raw else 26)
        elif route == "/v1/messages/count_tokens":
            self.send(200, "application/json", json.dumps({"input_tokens": 42}).encode())
        elif route == "/v1/messages" and body.get("stream"):
            self.send(200, "text/event-stream", sse(body["model"]).encode())
        elif route == "/v1/messages":
            message = events(body["model"])[0][1]["message"] | {
                "content": [{"type": "text", "text": "Hello world"}],
                "stop_reason": "end_turn",
                "usage": USAGE | {"output_tokens": 13},
            }
            self.send(200, "application/json", json.dumps(message).encode())
        else:
            self.send(404, "application/json", b'{"type":"error","error":{"type":"not_found_error","message":"no route"}}')


LOG = Path(sys.argv[2])


def main() -> None:
    if sys.argv[1] == "--dump-stream":
        print(sse(sys.argv[2]), end="")
        return

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port_file = Path(sys.argv[1])
    tmp = port_file.with_suffix(".tmp")

    tmp.write_text(str(server.server_address[1]), encoding="utf-8")
    tmp.rename(port_file)
    server.serve_forever()


if __name__ == "__main__":
    main()
