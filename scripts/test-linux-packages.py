"""Exercise detached Tauri signatures on local Linux builds using a disposable key."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

root = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--native-dir", type=Path, help="directory with the three native development builds")
native = parser.parse_args().native_dir
version = "1.1.0-dev.1" if native else json.loads((root / "package.json").read_text())["version"]
bundles = root / "src-tauri/target/release/bundle"
env = {k: v for k, v in os.environ.items() if not k.startswith("TAURI_SIGNING")}


def signer(*args):
    subprocess.run([root / "node_modules/.bin/tauri", "signer", *args],
                   cwd=root, env=env, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, check=True)


with tempfile.TemporaryDirectory(dir=None if native else bundles) as tmp:
    key = Path(tmp) / "key"
    signer("generate", "--ci", "-p", "", "-w", key)
    for kind, suffix in (("deb", "_amd64.deb"), ("rpm", ".x86_64.rpm"),
                         ("appimage", "_amd64.AppImage")):
        if native:
            source, = native.glob(f"*{suffix}")
        else:
            source, = (bundles / kind).glob(f"*{version}*{suffix}")
        dest = Path(tmp) / ("fixture" + suffix)
        shutil.copyfile(source, dest)
        signer("sign", "-f", key, "-p", "", "--app-version", version, dest)
    env.update(INVID_TEST_BUNDLES=tmp, INVID_TEST_VERSION=version)
    subprocess.run(["cargo", "test", "--locked", "-p", "invid-update", "--lib",
                    "packages::detached_signatures", "--", "--ignored", "--exact"],
                   env=env, cwd=root / "native", check=True)
