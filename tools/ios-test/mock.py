#!/usr/bin/env python3
"""A loopback model server: transcription answers with the audio's own length."""
import json, re, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOG = open(sys.argv[1], "a", buffering=1)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, body):
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.reply({"object": "list", "data": [{"id": "mock-chat", "object": "model"}]})

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0))
        entry = {"t": round(time.time(), 3), "path": self.path, "bytes": len(body)}
        if self.path.endswith("/audio/transcriptions"):
            at = body.find(b"RIFF")
            samples = int.from_bytes(body[at + 40:at + 44], "little") // 2 if at >= 0 else 0
            pcm = body[at + 44:at + 44 + samples * 2]
            entry.update(samples=samples, rate=int.from_bytes(body[at + 24:at + 28], "little"),
                         silent=not any(pcm))
            LOG.write(json.dumps(entry) + "\n")
            return self.reply({"text": f"mock heard {samples} samples"})
        LOG.write(json.dumps(entry) + "\n")
        self.reply({"id": "x", "object": "chat.completion", "choices": [
            {"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": "mock"}}]})


ThreadingHTTPServer(("127.0.0.1", 18080), Handler).serve_forever()
