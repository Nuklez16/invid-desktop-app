"""Isolated HTTPS origin for installed releases and their signed successor.

Normally 1.0.0 is offered the candidate. With a directory holding the published
PREVIOUS package, 1.0.0 is offered that first, and the candidate once the
"advance" marker exists: the path of everyone who already runs PREVIOUS.
"""
import hashlib
import json
import ssl
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

VERSION = '1.20.0'
PREVIOUS = '1.19.0'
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

# The packages the stable feeds offered as PREVIOUS.
PREVIOUS_DIGESTS = {
    "windows": "cfdd541e51fed97b3d67b0ebc3a4a91cc642d69aadebb6bc1ea6c8e88b4303fa",
    "appimage": "c9281a5394799bf1b64428f93a5d4d55cfb9db61bc1ac5e9d8aefde5b3462741",
    "deb": "cd382f4a5945ae2c2a30909bde92ec56e8d499fcc6ba2f96bd6c8af081a42e7b",
    "rpm": "b7d3282e9cdd7e4b1c26c002a864040cf44243ce93f81796f0bf5672065c0272"
}


def digest(path):
    with path.open("rb") as stream:
        h = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
        return h.hexdigest()


def candidate(directory, kind, version=VERSION):
    name, platform, suffix, _ = PACKAGES[kind]
    package = directory / name.format(version)
    sha = digest(package)
    if Path(str(package) + ".sha256").read_text().split()[0] != sha:
        raise ValueError("Package checksum mismatch")
    signature = Path(str(package) + ".sig").read_text().strip()
    if not signature:
        raise ValueError("Missing signature")
    prefix = "windows-x64" if kind == "windows" else "linux-x64"
    path = f"/{prefix}/{version}/InvidDesktop-{sha}-{suffix}"
    return package, platform, {"url": ORIGIN + path, "signature": signature}


class Stage:
    """One offered release. Its markers record what the client fetched; the
    first download is corrupt unless the "retry" marker exists."""

    def __init__(self, directory, kind, version, mark):
        self.package, platform, entry = candidate(directory, kind, version)
        self.path = entry["url"][len(ORIGIN):]
        self.feed = "/" + self.path.split("/")[1] + "/stable-v1.json"
        self.manifest = json.dumps({"version": version, "platforms": {platform: entry}}).encode()
        self.mark = mark

    def answer(self, resource):
        if resource == self.feed:
            marker = "restarted" if Path(self.mark + "valid").exists() else "checking"
            return self.manifest, self.mark + marker
        if resource == self.path:
            body = bytearray(self.package.read_bytes())
            marker = "valid" if Path(self.mark + "retry").exists() else "corrupt"
            if marker == "corrupt":
                body[-1] ^= 1
            return body, self.mark + marker
        return None


def serve(directory, kind, previous=None):
    stages = [Stage(directory, kind, VERSION, "")]
    if previous:
        first = Stage(previous, kind, PREVIOUS, "first-")
        if digest(first.package) != PREVIOUS_DIGESTS[kind]:
            raise ValueError("Unexpected published package")
        stages.insert(0, first)
    identity = Path(PACKAGES[kind][0].format("1.0.0"))
    if digest(identity) != PACKAGES[kind][3]:
        raise ValueError("Unexpected bridge installer")

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            stage = stages[-1] if Path("advance").exists() else stages[0]
            answer = stage.answer(self.path.split("?")[0])
            if not answer:
                self.send_error(404)
                return
            body, marker = answer
            self.send_response(200)
            self.send_header("Content-Type", "application/json" if marker.endswith(("checking", "restarted"))
                             else "application/octet-stream")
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
    serve(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]) if len(sys.argv) > 3 else None)
