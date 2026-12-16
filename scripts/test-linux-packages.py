"""Exercise detached Tauri signatures on local builds using a disposable key."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

root = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser(description=__doc__)
inputs = parser.add_mutually_exclusive_group()
inputs.add_argument("--native-dir", type=Path, help="directory with the three native development builds")
inputs.add_argument("--windows-setup", type=Path, help="native development Windows installer")
args = parser.parse_args()
native = args.native_dir
setup = args.windows_setup
version = json.loads((root / "package.json").read_text())["version"]
if native:
    version = "1.1.0-dev.1"
if setup:
    version = "1.1.0-dev"
bundles = root / "src-tauri/target/release/bundle"
env = {k: v for k, v in os.environ.items() if not k.startswith("TAURI_SIGNING")}


def signer(*args):
    subprocess.run([root / "node_modules/.bin/tauri", "signer", *args],
                   cwd=root, env=env, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, check=True)


env.pop("INVID_TEST_WINDOWS_SETUP", None)
packages = [("deb", "_amd64.deb"), ("rpm", ".x86_64.rpm"), ("appimage", "_amd64.AppImage")]
if setup:
    env["INVID_TEST_WINDOWS_SETUP"] = "1"
    packages = [("windows", "_x64-setup.exe")]

with tempfile.TemporaryDirectory(dir=None if native or setup else bundles) as tmp:
    key = Path(tmp) / "key"
    signer("generate", "--ci", "-p", "", "-w", key)
    for kind, suffix in packages:
        if setup:
            if not setup.name.endswith(suffix):
                parser.error(f"expected a file ending with {suffix}")
            source = setup
        elif native:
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
