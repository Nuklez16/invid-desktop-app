#!/usr/bin/env python3
"""Owner-requested, authenticated and time-limited access to the QA guest."""
import datetime
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
import urllib.request
import urllib.error
import base64

BASE = Path(os.environ["RUNNER_TEMP"])
PID = BASE / "fedora-remote-driver.pid"
FINISHED = BASE / "fedora-remote-finished"
READY = BASE / "fedora-gnome-report/remote-desktop.json"


def serve(ssh, scp, vm):
    from host import TMP, ROOT, download, run
    password = os.environ.get("INVID_QA_REMOTE_PASSWORD", "")
    if len(password) < 32 or not password.isascii() or not password.isalnum():
        raise RuntimeError("Configure a random alphanumeric remote password of at least 32 characters")
    run(ssh + ["sudo dnf -y install firefox"], stdout=subprocess.DEVNULL)
    run(scp + [ROOT / "remote-guest.sh", "qa@127.0.0.1:"])
    run(ssh + ["bash /home/qa/remote-guest.sh"])
    executable = TMP / "cloudflared"
    download("https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-linux-amd64",
             executable, "758796d8fdea3c095a6899865e50a7a80b99d12d63a6e0e881ac14dcb1da51c2")
    executable.chmod(0o700)
    services = []
    try:
        configuration = TMP / "remote-auth.json"
        configuration.write_text(json.dumps({"password": password, "origin": "http://127.0.0.1:6080"}))
        log = (TMP / "websockify-private.log").open("w")
        services.append(subprocess.Popen([
            "websockify", "--web", "/usr/share/novnc", "--web-auth",
            "--auth-plugin", "remote_auth.RemoteAuth", "--auth-source", str(configuration),
            "127.0.0.1:6080", "127.0.0.1:5901"], stdout=log, stderr=subprocess.STDOUT,
            env={**os.environ, "PYTHONPATH": str(ROOT)}))
        local = "http://127.0.0.1:6080/vnc.html"
        for _ in range(30):
            try:
                urllib.request.urlopen(local, timeout=2).close()
                raise RuntimeError("Remote desktop unexpectedly allowed unauthenticated access")
            except urllib.error.HTTPError as error:
                if error.code != 401:
                    raise
                break
            except urllib.error.URLError:
                time.sleep(1)
        else:
            raise RuntimeError("Authenticated remote desktop did not start")
        header = base64.b64encode(("qa:" + password).encode()).decode()
        with urllib.request.urlopen(urllib.request.Request(local, headers={"Authorization": "Basic " + header}), timeout=10) as response:
            if response.status != 200:
                raise RuntimeError("Remote desktop authentication failed")
        for extra, expected_status in [({"Authorization": "Basic " + base64.b64encode(b"qa:incorrect").decode()}, 401),
            ({"Authorization": "Basic " + header, "Upgrade": "websocket", "Connection": "Upgrade",
              "Sec-WebSocket-Version": "13", "Sec-WebSocket-Key": base64.b64encode(b"fedora-qa-probe!").decode(),
              "Origin": "https://example.invalid"}, 403)]:
            try:
                urllib.request.urlopen(urllib.request.Request(local, headers=extra), timeout=10).close()
            except urllib.error.HTTPError as error:
                if error.code != expected_status:
                    raise RuntimeError("Remote desktop access-control check returned an unexpected status")
            else:
                raise RuntimeError("Remote desktop access-control check did not reject the request")
        tunnel_log = TMP / "tunnel-private.log"
        services.append(subprocess.Popen([str(executable), "tunnel", "--url", "http://127.0.0.1:6080",
                                         "--no-autoupdate", "--protocol", "http2"],
                                        stdout=tunnel_log.open("w"), stderr=subprocess.STDOUT))
        for _ in range(90):
            match = re.search(r"https://[a-z0-9-]+\.trycloudflare\.com", tunnel_log.read_text(errors="replace"))
            if match:
                break
            if services[-1].poll() is not None:
                raise RuntimeError("Remote desktop tunnel stopped before readiness")
            time.sleep(1)
        else:
            raise RuntimeError("Remote desktop tunnel did not become ready")
        expires = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=35)
        replacement = configuration.with_suffix(".new")
        replacement.write_text(json.dumps({"password": password, "origin": match.group()}))
        replacement.replace(configuration)
        READY.write_text(json.dumps({"url": match.group() + "/vnc.html?autoconnect=1&resize=scale",
                                    "username": "qa", "expires_utc": expires.isoformat(),
                                    "authentication": "HTTP Basic over HTTPS; password delivered privately"}, indent=2))
        print("Authenticated Fedora remote desktop ready for 35 minutes", flush=True)
        deadline = time.monotonic() + 35 * 60
        while time.monotonic() < deadline:
            if vm.poll() is not None or any(process.poll() is not None for process in services):
                raise RuntimeError("A remote desktop service exited")
            time.sleep(5)
    finally:
        for process in reversed(services):
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def main():
    action = sys.argv[1]
    if action == "start":
        os.umask(0o077)
        output = (BASE / "fedora-interactive-private.log").open("w")
        process = subprocess.Popen([sys.executable, str(Path(__file__).with_name("host.py"))],
                                   stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
                                   start_new_session=True)
        PID.write_text(str(process.pid))
        for _ in range(900):
            if READY.exists():
                print("Remote desktop ready; connection artifact contains no password")
                return
            if process.poll() is not None:
                raise RuntimeError("Remote desktop preparation failed; private logs retained on the disposable runner")
            time.sleep(1)
        raise RuntimeError("Remote desktop preparation timed out")
    elif action == "wait":
        deadline = time.monotonic() + 36 * 60
        while time.monotonic() < deadline and not FINISHED.exists():
            time.sleep(5)
    elif action == "stop" and PID.exists():
        try:
            os.kill(int(PID.read_text()), signal.SIGTERM)
        except ProcessLookupError:
            pass
        for _ in range(30):
            if FINISHED.exists():
                return
            time.sleep(1)
    else:
        raise RuntimeError("Unknown remote desktop operation")


if __name__ == "__main__":
    main()
