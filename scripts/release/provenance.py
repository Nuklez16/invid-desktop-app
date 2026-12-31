"""Unsigned candidate manifests and tree-based CI evidence. No signing credentials."""
import argparse
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile

from bot import BOTS

OWNER = "Nuklez16"
REPO = OWNER + "/invid-desktop-app"
CI = {"release-tooling", "native", "native-linux", "session-policy"}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def api(path):
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{REPO}/{path}"], text=True))


def digest(path):
    with path.open("rb") as stream:
        h = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
        return h.hexdigest()


def download(number, name, target):
    subprocess.run(["gh", "run", "download", str(number), "--repo", REPO,
                    "--name", name, "--dir", str(target)], check=True)


def check_run(run, platform, external=True):
    require(run["repository"]["full_name"] == REPO and
            run["path"] == f".github/workflows/{platform}-release.yml" and
            run["event"] == "workflow_dispatch" and
            run["actor"]["login"] == OWNER and run["triggering_actor"]["login"] == OWNER,
            "Incorrect candidate run provenance")
    if external:
        require(run["head_branch"] == "develop" and run["status"] == "completed" and
                run["conclusion"] == "success", "Candidate must be a successful develop dispatch")
        jobs = api(f"actions/runs/{run['id']}/jobs?per_page=100")["jobs"]
        required = {platform + "-x64", "provenance"}
        if platform == "linux":
            required |= {"ubuntu", "fedora"}
        require(required <= {j["name"] for j in jobs if j["conclusion"] == "success"},
                "Candidate checks did not pass")


def inventory(root):
    result = {}
    for path in root.rglob("*"):
        require(not path.is_symlink(), "Symlink in candidate")
        if path.is_file() and path != root / "candidate.json":
            require(path.suffix != ".sig", "Candidate must be unsigned")
            result[path.relative_to(root).as_posix()] = digest(path)
    return result


def expected_files(platform, version):
    # The bot helper travels with the packages, but is never one of them.
    if platform == "windows":
        packages = [f"Invid.Desktop_{version}_x64-setup.exe"]
        extras = {"fixture/seed_profile.exe", f"zip/Invid.Desktop_{version}_x64.zip",
                  f"zip/Invid.Desktop_{version}_x64.zip.sha256"}
    else:
        packages = [f"Invid.Desktop_{version}_amd64.deb", f"Invid.Desktop-{version}-1.x86_64.rpm",
                    f"Invid.Desktop_{version}_amd64.AppImage"]
        extras = {"fixture/seed_profile"}
    packages.append(BOTS[platform].format(version))
    return extras | {"packages/" + name + suffix for name in packages for suffix in ("", ".sha256")}


def validate(root, platform, version, head, tree):
    manifest = json.loads((root / "candidate.json").read_text())
    require(manifest["version"] == version and manifest["head_sha"] == head and
            manifest["tree_sha"] == tree, "Candidate source/version mismatch")
    files = inventory(root)
    require(set(files) == expected_files(platform, version), "Unexpected candidate file set")
    require(files == manifest["sha256"], "Candidate checksum mismatch")


def create(platform):
    root = Path("candidate")
    root.mkdir()
    shutil.copytree(platform + "-artifact", root / "packages")
    (root / "fixture").mkdir()
    target = "x86_64-pc-windows-msvc" if platform == "windows" else "x86_64-unknown-linux-gnu"
    seed = "seed_profile.exe" if platform == "windows" else "seed_profile"
    shutil.copyfile(Path("native/target") / target / "debug/examples" / seed, root / "fixture" / seed)
    if platform == "windows":
        shutil.copytree("zip-artifact", root / "zip")
    version = json.loads(Path("package.json").read_text())["version"]
    manifest = dict(version=version, head_sha=git("rev-parse", "HEAD"),
                    tree_sha=git("rev-parse", "HEAD^{tree}"), sha256=inventory(root))
    (root / "candidate.json").write_text(json.dumps(manifest, sort_keys=True))
    validate(root, platform, version, manifest["head_sha"], manifest["tree_sha"])


def promote(platform, number):
    require(re.fullmatch(r"[1-9][0-9]*", str(number)), "Invalid candidate run ID")
    current = os.environ["GITHUB_RUN_ID"]
    external = str(number) != current
    run = api(f"actions/runs/{number}")
    check_run(run, platform, external)
    source_tree = api(f"git/commits/{run['head_sha']}")["tree"]["sha"]
    require(source_tree == git("rev-parse", "HEAD^{tree}"), "Candidate and signing trees differ")
    root = Path("candidate")
    download(number, "invid-candidate-" + platform, root)
    validate(root, platform, json.loads(Path("package.json").read_text())["version"],
             run["head_sha"], source_tree)
    shutil.copytree(root / "packages", platform + "-artifact")
    shutil.copytree(root / "fixture", "profile-fixture")
    if platform == "windows":
        shutil.copytree(root / "zip", "zip-artifact")


def matching_ci(sha, tree):
    runs = api(f"actions/workflows/ci.yml/runs?head_sha={sha}&per_page=100")["workflow_runs"]
    for run in runs:
        if (run["path"] != ".github/workflows/ci.yml" or run["head_sha"] != sha or
                run["event"] not in {"pull_request", "push"} or run["conclusion"] != "success"):
            continue
        jobs = api(f"actions/runs/{run['id']}/jobs?per_page=100")["jobs"]
        if not CI <= {j["name"] for j in jobs if j["conclusion"] == "success"}:
            continue
        if ci_tree_matches(run["id"], tree):
            return run["id"]
    return None


def ci_tree_matches(number, tree):
    try:
        with tempfile.TemporaryDirectory() as temp:
            download(number, "ci-tree", temp)
            evidence = json.loads((Path(temp) / "tree.json").read_text())
            return evidence["tree_sha"] == tree
    except (subprocess.CalledProcessError, OSError, ValueError, KeyError):
        return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["create", "promote", "ci"])
    parser.add_argument("platform", nargs="?", choices=["windows", "linux"])
    parser.add_argument("number", nargs="?")
    args = parser.parse_args()
    if args.operation == "ci":
        try:
            found = matching_ci(git("rev-parse", "HEAD"), git("rev-parse", "HEAD^{tree}"))
        except (subprocess.CalledProcessError, OSError, ValueError, KeyError):
            found = None  # Missing evidence means running the tests, never skipping them.
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print("matched=" + str(bool(found)).lower(), file=output)
    elif args.operation == "create":
        create(args.platform)
    else:
        promote(args.platform, args.number)


if __name__ == "__main__":
    main()
