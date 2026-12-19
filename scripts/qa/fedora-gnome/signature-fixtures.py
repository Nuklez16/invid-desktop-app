#!/usr/bin/env python3
"""Create ordinary disposable signatures for the existing verifier integration test."""
import base64
import os
from pathlib import Path
import subprocess
import time

os.umask(0o077)
directory = Path(os.environ["INVID_TEST_BUNDLES"])
directory.mkdir(mode=0o700)
private = directory / "disposable.key"
public = directory / "disposable.pub"
subprocess.run(["minisign", "-G", "-W", "-s", str(private), "-p", str(public)],
               stdout=subprocess.DEVNULL, check=True)
(directory / "key.pub").write_bytes(base64.b64encode(public.read_bytes()))
for suffix in ["_amd64.deb", ".x86_64.rpm", "_amd64.AppImage"]:
    payload = directory / ("fixture" + suffix)
    payload.write_bytes(b"Disposable Fedora updater verifier fixture\n")
    signature = directory / (payload.name + ".sig")
    comment = f"timestamp:{int(time.time())}\tfile:{payload.name}\tversion:{os.environ['INVID_TEST_VERSION']}"
    subprocess.run(["minisign", "-S", "-s", str(private), "-m", str(payload), "-x", str(signature), "-t", comment],
                   stdout=subprocess.DEVNULL, check=True)
    signature.write_bytes(base64.b64encode(signature.read_bytes()))
private.unlink()
