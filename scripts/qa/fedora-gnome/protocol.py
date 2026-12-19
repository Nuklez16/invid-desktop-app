#!/usr/bin/env python3
"""Run all isolated functional suites even if one fails, with bounded lifetimes."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

root = Path(__file__).resolve().parent
control, peer = root / "bin/invid-control", root / "bin/peer"
server = root / "server/native/control/tests"
desktop = root / "desktop/native/core/tests"
suites = []
for binary in sorted((root / "tests").iterdir()):
    listed = subprocess.check_output([str(binary), "--list"], text=True)
    if any(line.endswith(": test") for line in listed.splitlines()):
        suites.append((f"{binary.name}: unit tests", [binary, "--test-threads=2"]))
    ignored = subprocess.check_output([str(binary), "--list", "--ignored"], text=True)
    if any(line.endswith(": test") for line in ignored.splitlines()):
        suites.append((f"{binary.name}: integration tests", [binary, "--ignored", "--test-threads=1"]))
suites.extend([
    ("Admission, saved servers and session lifecycle", ["node", server / "session.mjs", root / "bin/session_probe", "--native", control, peer]),
    ("Voice transport, devices and peer state", ["node", server / "voice.mjs", control, peer, root / "bin/voice_probe"]),
    ("Channel messages, files, history and search", ["node", desktop / "text.mjs", control, peer, root / "bin/text_probe"]),
    ("Roles, permissions, bans and moderation", ["node", desktop / "moderation.mjs", control, root / "bin/moderation_probe"]),
    ("Community channels and server management", ["node", desktop / "community.mjs", control, root / "bin/community_probe"]),
    ("Share transport, codecs and synthetic frames", ["node", desktop / "share.mjs", control, root / "bin/share_probe"]),
    ("Two peers, mute state, reconnection and restart", ["node", desktop / "two_clients.mjs", control, root / "bin/two_clients"]),
])
results = []
for name, args in suites:
    print(f"\nRUN: {name}", flush=True)
    started = time.monotonic()
    process = subprocess.Popen([str(a) for a in args], start_new_session=True)
    try:
        code = process.wait(timeout=420)
        status = "PASS" if code == 0 else "FAIL"
    except subprocess.TimeoutExpired:
        code, status = None, "TIMEOUT"
    finally:
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()
    results.append({"feature": name, "status": status, "exit_code": code,
                    "seconds": round(time.monotonic() - started, 2)})
    Path("protocol-results.json").write_text(json.dumps(results, indent=2))
    print(f"{status}: {name}", flush=True)
sys.exit(1 if any(result["status"] != "PASS" for result in results) else 0)
