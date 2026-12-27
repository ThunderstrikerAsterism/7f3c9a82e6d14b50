"""Synthetic loopback fault proxy. Never print or persist request secrets."""
import http.client
import http.server
import json
import socket
import sys
import time
import urllib.parse

target = urllib.parse.urlsplit(sys.argv[1])
mode, inject_stage = sys.argv[2:4]
assert target.hostname == "127.0.0.1"
assert mode in {
    "positive", "always", "legacy", "poisoned", "unknown", "wrong_code",
    "duplicate", "extra", "html", "malformed", "empty", "oversize",
    "wrong_status", "unauthorized", "limit", "network", "cancel",
    "charset", "json_patch", "exact1024", "exact1025", "release_delay", "release_hold",
}
seen = {}
keys = {}
nonces = {}


class Proxy(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def send_bytes(self, status, data, content_type="application/json"):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_POST(self):
        assert self.path in ("/v1/challenge", "/v1/prove")
        n = int(self.headers["Content-Length"])
        assert 0 < n <= 4096
        payload = self.rfile.read(n)
        request = json.loads(payload)
        operation = request["operation"]
        stage = self.path.rsplit("/", 1)[-1]
        assert operation in ("register_customer", "renew", "release")
        assert keys.setdefault(operation, request["public_key"]) == request["public_key"]
        print(f"{operation} {stage}", flush=True)
        count = seen.get((operation, stage), 0)
        seen[(operation, stage)] = count + 1
        if stage == "prove":
            assert request["nonce"] == nonces[operation]
        if (mode == "positive" and count == 0) or (mode not in {"positive", "release_delay", "release_hold"} and stage == inject_stage):
            busy = b'{"error":"server_busy_retryable"}'
            status, data, content_type = {
                "positive": (503, busy, "application/json"),
                "always": (503, busy, "application/json"),
                "legacy": (503, b'{"error":"server_busy"}', "application/json"),
                "poisoned": (503, b'{"error":"server_store_poisoned"}', "application/json"),
                "unknown": (503, b'{"error":"server_worker_outcome_unknown"}', "application/json"),
                "wrong_code": (503, b'{"error":"database_error"}', "application/json"),
                "duplicate": (503, b'{"error":"server_busy_retryable","error":"server_busy_retryable"}', "application/json"),
                "extra": (503, b'{"error":"server_busy_retryable","extra":true}', "application/json"),
                "html": (503, busy, "text/html"),
                "malformed": (503, b'{"error":"server_busy_retryable"', "application/json"),
                "empty": (503, b'', "application/json"),
                "oversize": (503, busy + b" " * 2048, "application/json"),
                "wrong_status": (500, busy, "application/json"),
                "unauthorized": (401, busy, "application/json"),
                "limit": (429, b'{"error":"pc_limit"}', "application/json"),
                "network": (503, busy, "application/json"),
                "cancel": (503, busy, "application/json"),
                "charset": (503, busy, "application/json; charset=utf-8"),
                "json_patch": (503, busy, "application/json-patch+json"),
                "exact1024": (503, busy + b" " * (1024-len(busy)), "application/json"),
                "exact1025": (503, busy + b" " * (1025-len(busy)), "application/json"),
            }[mode]
            if mode == "network":
                self.close_connection = True
                self.connection.shutdown(socket.SHUT_RDWR)
                return
            if mode == "cancel":
                time.sleep(0.2)
            self.send_bytes(status, data, content_type)
            return
        conn = http.client.HTTPConnection("127.0.0.1", target.port, timeout=5)
        try:
            conn.request("POST", self.path, payload, {"Content-Type": "application/json"})
            response = conn.getresponse()
            data = response.read(65537)
            assert len(data) <= 65536
            if stage == "challenge" and response.status == 200:
                nonce = json.loads(data)["nonce"]
                assert nonce != nonces.get(operation)
                nonces[operation] = nonce
            if mode == "release_delay" and operation == "release" and stage == "prove" and response.status == 200:
                print("release committed", flush=True)
                time.sleep(0.5)
            if mode == "release_hold" and operation == "release" and stage == "prove" and response.status == 200:
                print("release committed", flush=True)
                self.connection.settimeout(8)
                try:
                    assert self.connection.recv(1) == b""
                except ConnectionResetError:
                    pass
                print("release client disconnected", flush=True)
                self.close_connection = True
                return
            self.send_bytes(response.status, data)
        finally:
            conn.close()


server = http.server.HTTPServer(("127.0.0.1", 0), Proxy)
print(server.server_port, flush=True)
server.serve_forever()
