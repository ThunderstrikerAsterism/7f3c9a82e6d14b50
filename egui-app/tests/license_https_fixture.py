"""Synthetic loopback HTTPS fixture; never reads production configuration or credentials."""
import http.client
import http.server
from pathlib import Path
import ssl
import subprocess
import sys
import threading
import urllib.parse

openssl, folder, upstream = sys.argv[1:]
folder = Path(folder)
target = urllib.parse.urlparse(upstream)
assert target.scheme == "http" and target.hostname == "127.0.0.1" and target.port
assert not target.username and not target.password
def run(*args):
    subprocess.run([openssl, *args], cwd=folder, check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
# Generate a short-lived test CA and IP-SAN leaf; no OS trust-store changes.
run("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-sha256", "-days", "1",
    "-subj", "/CN=Asterism Synthetic Test CA", "-keyout", "ca-key.pem",
    "-out", "ca.pem", "-addext", "basicConstraints=critical,CA:TRUE",
    "-addext", "keyUsage=critical,keyCertSign,cRLSign")
run("req", "-new", "-newkey", "rsa:2048", "-nodes", "-sha256",
    "-subj", "/CN=127.0.0.1", "-keyout", "leaf-key.pem", "-out", "leaf.csr")
(folder / "leaf.ext").write_text(
    "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\n"
    "extendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n", encoding="ascii")
run("x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca-key.pem",
    "-CAcreateserial", "-days", "1", "-sha256", "-extfile", "leaf.ext", "-out", "leaf.pem")

class Proxy(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass  # No headers, credentials, requests, or bodies in logs.

    def do_POST(self):
        if self.path not in ("/v1/challenge", "/v1/prove", "/v1/customer-admin/devices",
                             "/v1/customer-admin/replace"):
            self.send_error(404)
            return
        if self.server.redirect_only:
            self.send_response(307)
            self.send_header("Location", upstream.rstrip("/") + self.path)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        size = int(self.headers.get("Content-Length", 0))
        if size < 0 or size > 65536:
            self.send_error(413)
            return
        body = self.rfile.read(size)
        headers = {k: self.headers[k] for k in ("Content-Type", "Authorization") if k in self.headers}
        conn = http.client.HTTPConnection("127.0.0.1", target.port, timeout=5)
        try:
            conn.request("POST", self.path, body, headers)
            response = conn.getresponse()
            data = response.read(65537)
            assert len(data) <= 65536
            self.send_response(response.status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        finally:
            conn.close()

context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.minimum_version = ssl.TLSVersion.TLSv1_2
context.load_cert_chain(folder / "leaf.pem", folder / "leaf-key.pem")
servers = []
for redirect in (False, True):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
    server.redirect_only = redirect
    server.socket = context.wrap_socket(server.socket, server_side=True)
    servers.append(server)
    threading.Thread(target=server.serve_forever, daemon=True).start()
print(*[server.server_port for server in servers], flush=True)
threading.Event().wait()
