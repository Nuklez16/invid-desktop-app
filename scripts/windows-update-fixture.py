"""Local HTTPS fixture for the released Windows updater on disposable CI guests."""
import json
import ssl
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

package = Path(sys.argv[1])
manifest = json.dumps({"version": "1.0.0", "platforms": {"windows-x86_64": {
    "signature": Path(str(package) + ".sig").read_text().strip(),
    "url": "https://updates.invid.au/bridge.exe"
}}}).encode()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/windows-x64/latest.json":
            marker, data = "legacy", manifest
        elif path == "/windows-x64/stable-v1.json":
            marker, data = "restarted", manifest
        elif path == "/bridge.exe":
            data = bytearray(package.read_bytes())
            marker = "valid"
            if not (Path("resume").exists() or Path("client/resume").exists()):
                marker = "interrupted"
            elif not (Path("retry").exists() or Path("client/retry").exists()):
                data[-1] ^= 1
                marker = "corrupt"
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json" if path.endswith(".json") else "application/octet-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        # Advertise the actual length but disconnect mid-download on first run.
        self.wfile.write(data[:len(data) // 2] if marker == "interrupted" else data)
        Path(marker).touch()


ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain("leaf.pem", "leaf.key")
with ThreadingHTTPServer(("127.0.0.1", 443), Handler) as server:
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    Path("ready").touch()
    server.serve_forever()
