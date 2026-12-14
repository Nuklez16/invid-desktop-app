"""Exercise detached Tauri signatures on local Linux builds using a disposable key."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

root = Path(__file__).resolve().parent.parent
version = json.loads((root / "package.json").read_text())["version"]
bundles = root / "src-tauri/target/release/bundle"
env = {k: v for k, v in os.environ.items() if not k.startswith("TAURI_SIGNING")}


def signer(*args):
    subprocess.run([root / "node_modules/.bin/tauri", "signer", *args],
                   cwd=root, env=env, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, check=True)


with tempfile.TemporaryDirectory(dir=bundles) as tmp:
    key = Path(tmp) / "key"
    signer("generate", "--ci", "-p", "", "-w", key)
    for kind, suffix in (("deb", "_amd64.deb"), ("rpm", ".x86_64.rpm"),
                         ("appimage", "_amd64.AppImage")):
        source, = (bundles / kind).glob(f"*{version}*{suffix}")
        dest = Path(tmp) / ("fixture" + suffix)
        shutil.copyfile(source, dest)
        signer("sign", "-f", key, "-p", "", "--app-version", version, dest)
    env.update(INVID_TEST_BUNDLES=tmp, INVID_TEST_VERSION=version)
    subprocess.run(["cargo", "test", "--locked", "-p", "invid-update", "--lib",
                    "packages::detached_signatures", "--", "--ignored", "--exact"],
                   env=env, cwd=root / "native", check=True)
