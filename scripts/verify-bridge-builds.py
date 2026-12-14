"""Read-only review of both 1.0.0 workflow runs. No feed or signing credentials."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REPO = "Nuklez16/invid-desktop-app"
WINDOWS = "invid-desktop-windows-x64"
LINUX = "invid-desktop-linux-x64"
PACKAGES = (
    (WINDOWS, "Invid Desktop_1.0.0_x64-setup.exe", "windows"),
    (WINDOWS + "-setup", "Invid.au-Setup-1.0.0.exe", None),
    (WINDOWS + "-zip", "Invid.Desktop_1.0.0_x64.zip", None),
    (LINUX, "Invid.Desktop_1.0.0_amd64.AppImage", "appimage"),
    (LINUX, "Invid.Desktop_1.0.0_amd64.deb", "deb"),
    (LINUX, "Invid.Desktop-1.0.0-1.x86_64.rpm", "rpm"),
)


def check_run(run, workflow, commit):
    fields = dict(headSha=commit, headBranch="develop", workflowName=workflow,
                  event="workflow_dispatch", status="completed", conclusion="success")
    actual = json.loads(subprocess.check_output([
        "gh", "run", "view", str(run), "--repo", REPO, "--json", ",".join(fields)
    ]))
    if actual != fields:
        raise SystemExit(f"Run {run} did not pass on the requested develop commit")


def verify(directory, verifier):
    for folder, name, kind in PACKAGES:
        path = directory / folder / name
        checksum = path.with_name(name + ".sha256")
        required = [path, checksum]
        if kind:
            required.append(path.with_name(name + ".sig"))
        if path.parent.is_symlink() or any(f.is_symlink() or not f.is_file() for f in required):
            raise SystemExit(f"Missing or linked file for {name}")
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
        if checksum.read_text(encoding="utf-8").splitlines() != [f"{digest.hexdigest()}  {name}"]:
            raise SystemExit(f"Checksum mismatch for {name}")
        if kind:
            subprocess.run([verifier, kind, "1.0.0", path], check=True)
        print(name, digest.hexdigest(), "signature verified" if kind else "checksum only")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("commit")
    parser.add_argument("windows", type=int)
    parser.add_argument("linux", type=int)
    args = parser.parse_args()
    if not re.fullmatch("[0-9a-f]{40}", args.commit):
        parser.error("Use the full reviewed commit hash")
    check_run(args.windows, "Windows x64 installer", args.commit)
    check_run(args.linux, "Linux x64 packages", args.commit)
    subprocess.run(["cargo", "build", "--locked", "--release", "-p", "invid-update",
                    "--target-dir", "target"],
                   cwd=ROOT / "native", check=True)
    with tempfile.TemporaryDirectory() as directory:
        for run in (args.windows, args.linux):
            subprocess.run(["gh", "run", "download", str(run), "--repo", REPO,
                            "--dir", directory], check=True)
        verify(Path(directory), ROOT / "native/target/release/invid-update")


if __name__ == "__main__":
    main()
