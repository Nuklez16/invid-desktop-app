"""Isolated HTTPS origin for the installed bridge and its signed GPUI successor."""
import hashlib
import json
import ssl
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

VERSION = "1.1.0"
ORIGIN = "https://updates.invid.au"
# File name, feed platform, public object suffix, published 1.0.0 digest.
PACKAGES = {
    "windows": ("Invid.Desktop_{}_x64-setup.exe", "windows-x86_64", "setup.exe",
                "f99c8145d9a6e736cd8f8e023ba29188b7348ec7566384da2bae01a266df891b"),
    "appimage": ("Invid.Desktop_{}_amd64.AppImage", "linux-x86_64-appimage", "x86_64.AppImage",
                 "a7b81a04bd2ffc8b1ab90177c11d8b2de15a0b555e1f925c931ac85144662139"),
    "deb": ("Invid.Desktop_{}_amd64.deb", "linux-x86_64-deb", "amd64.deb",
            "69b38983dc243b7938805ffb9ff3f2ffdebbfaa3bf26537ee78b070a53b3d0c6"),
    "rpm": ("Invid.Desktop-{}-1.x86_64.rpm", "linux-x86_64-rpm", "x86_64.rpm",
            "96ba9acbc2556b3db27495428561d235189e4b876fc6033c586dee88a3436003"),
}


def digest(path):
    with path.open("rb") as stream:
        h = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
        return h.hexdigest()


def candidate(directory, kind):
    name, platform, suffix, _ = PACKAGES[kind]
    package = directory / name.format(VERSION)
    sha = digest(package)
    if Path(str(package) + ".sha256").read_text().split()[0] != sha:
        raise ValueError("Package checksum mismatch")
    signature = Path(str(package) + ".sig").read_text().strip()
    if not signature:
        raise ValueError("Missing signature")
    prefix = "windows-x64" if kind == "windows" else "linux-x64"
    path = f"/{prefix}/{VERSION}/InvidDesktop-{sha}-{suffix}"
    return package, platform, {"url": ORIGIN + path, "signature": signature}


def serve(directory, kind):
    package, platform, entry = candidate(directory, kind)
    path = entry["url"][len(ORIGIN):]
    feed = "/" + path.split("/")[1] + "/stable-v1.json"
    manifest = json.dumps({"version": VERSION, "platforms": {platform: entry}}).encode()
    identity = Path(PACKAGES[kind][0].format("1.0.0"))
    if digest(identity) != PACKAGES[kind][3]:
        raise ValueError("Unexpected bridge installer")

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            resource = self.path.split("?")[0]
            if resource == feed:
                marker = "restarted" if Path("valid").exists() else "checking"
                body = manifest
            elif resource == path:
                body = bytearray(package.read_bytes())
                marker = "valid" if Path("retry").exists() else "corrupt"
                if marker == "corrupt":
                    body[-1] ^= 1
            else:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", "application/json" if resource == feed else "application/octet-stream")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            Path(marker).touch()

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain("leaf.pem", "leaf.key")
    with ThreadingHTTPServer(("127.0.0.1", 443), Handler) as server:
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        Path("ready").touch()
        server.serve_forever()


if __name__ == "__main__":
    serve(Path(sys.argv[1]), sys.argv[2])
