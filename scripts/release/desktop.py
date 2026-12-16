"""Publish a reviewed desktop release from the Linux release host.

The voice server has its own releases; nothing here builds or changes it.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from fixture import ORIGIN, PACKAGES, PREVIOUS, PREVIOUS_DIGESTS, VERSION, candidate, digest

DESKTOP = Path(__file__).resolve().parents[2]
OWNER = "Nuklez16"
TAG = "v" + VERSION
NOTES = DESKTOP / f"docs/native/{VERSION}-notes.md"
LEGACY = {
    "linux-x64": "664f89a52bd22128a60071cf17ae19abc0615d95d99ef7500335efadbfcbc02e",
    "windows-x64": "4dba7b644e9f471d11b98ccfdec089275edcd58c8959ce90df7efc2420974316",
    "voice-server": "ffd9ae21244ccfc4da9bad9af66d1bb3d9facab1c051c226994145153207b309",
}
CI = {"frontend", "native", "native-linux", "session-policy"}
REHEARSALS = {"provenance"} | {f"installed ({target}, from {old})" for old in ("1.0.0", PREVIOUS) for target in (
    "windows-2025, windows", "windows-2022, windows", "ubuntu-24.04, deb", "ubuntu-24.04, rpm", "ubuntu-24.04, appimage")}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def cmd(repo, *args, capture=True, data=None):
    p = subprocess.run(args, cwd=repo, input=data, stdout=subprocess.PIPE if capture else None,
                       text=True, check=True)
    if capture:
        return p.stdout.strip()


def api(repo, path, body=None):
    args = ["gh", "api", f"repos/{OWNER}/{repo.name}/{path}"]
    if body is not None:
        args += ["--method", "POST", "--input", "-"]
    return json.loads(cmd(repo, *args, data=None if body is None else json.dumps(body)) or "null")


def public(path):
    return subprocess.check_output(["curl", "--proto", "=https", "--fail", "--silent", "--show-error",
                                    "--max-time", "30", "--retry", "2", ORIGIN + "/" + path])


def bridges():
    for prefix, sha in LEGACY.items():
        data = public(prefix + "/latest.json")
        require(hashlib.sha256(data).hexdigest() == sha, f"{prefix} legacy feed changed")
        print(prefix, "legacy 1.0.0 intact", flush=True)


def check_pr(repo, pr, expected):
    require(pr["base"]["ref"] == "master" and pr["head"]["ref"] == "develop"
            and all(pr[side]["repo"]["full_name"] == f"{OWNER}/{repo.name}" for side in ("base", "head")),
            "Unexpected PR source or target")
    require(pr["head"]["sha"] == expected, f"{repo.name} PR changed since review")
    if not pr["merged"]:
        require(pr["state"] == "open", "PR closed without merge")
        return None
    require(pr["merged_by"]["login"] == OWNER, "Owner must merge the reviewed PR")
    return pr["merge_commit_sha"]


def wait_until(check, timeout=7200, interval=30):
    end = time.monotonic() + timeout
    while True:
        result = check()
        if result:
            return result
        require(time.monotonic() < end, "Timed out waiting for GitHub")
        time.sleep(interval)


def verify_job_set(jobs, names):
    passed = {job["name"] for job in jobs if job["conclusion"] == "success"}
    require(names.issubset(passed), "Missing successful jobs: " + str(names - passed))


def verify_run(repo, sha, workflow, number, event, names=()):
    run = api(repo, f"actions/runs/{number}")
    require(run["head_sha"] == sha and run["head_branch"] == "master" and
            run["event"] == event and run["path"] == f".github/workflows/{workflow}.yml",
            f"Incorrect build provenance for {number}")
    if run["status"] != "completed":
        return None
    require(run["conclusion"] == "success", f"Failed run {run['html_url']}")
    jobs = api(repo, f"actions/runs/{number}/jobs?per_page=100")["jobs"]
    verify_job_set(jobs, set(names))
    require(any(j["conclusion"] == "success" for j in jobs), "Workflow was skipped")
    return number


def ready(repo, number, expected, wait):
    def check():
        sha = check_pr(repo, api(repo, f"pulls/{number}"), expected)
        if not sha:
            return None
        require(api(repo, "git/ref/heads/master")["object"]["sha"] == sha, "Master changed")
        require(api(repo, f"git/commits/{sha}")["tree"]["sha"] ==
                cmd(repo, "git", "rev-parse", expected + "^{tree}"), "Unreviewed merge changes")
        runs = api(repo, f"actions/workflows/ci.yml/runs?branch=master&event=push&head_sha={sha}")["workflow_runs"]
        if runs and verify_run(repo, sha, "ci", runs[0]["id"], "push", CI):
            return sha
    return wait_until(check, timeout=86400 if wait else 0, interval=60)


def dispatch(repo, sha, workflow, inputs, names, state, key):
    def runs():
        return api(repo, f"actions/workflows/{workflow}.yml/runs?head_sha={sha}&branch=master&event=workflow_dispatch")["workflow_runs"]
    receipt = state / key
    if receipt.exists():
        number = int(receipt.read_text())
    else:
        previous = {r["id"] for r in runs()}
        api(repo, f"actions/workflows/{workflow}.yml/dispatches", {"ref": "master", "inputs": inputs})
        def new_run():
            found = [r["id"] for r in runs() if r["id"] not in previous and r["actor"]["login"] == OWNER]
            require(len(found) < 2, "Concurrent release dispatches")
            return found[0] if found else None
        number = wait_until(new_run, timeout=180, interval=5)
        receipt.write_text(str(number))
    print(key, number, flush=True)
    return wait_until(lambda: verify_run(repo, sha, workflow, number, "workflow_dispatch", names))


def download(repo, number, name, target):
    cmd(repo, "gh", "run", "download", str(number), "--repo", f"{OWNER}/{repo.name}",
        "--name", name, "--dir", str(target), capture=False)
    require(all(p.is_file() and not p.is_symlink() for p in target.iterdir()), "Unexpected artifact tree")


def bind_artifacts(state, directories):
    # A rerun may replace an artifact while keeping its workflow run ID.
    hashes = {f"{d.name}/{p.name}": digest(p) for d in directories for p in d.iterdir()}
    receipt = state / "artifacts.json"
    if receipt.exists():
        require(json.loads(receipt.read_text()) == hashes, "Candidate artifacts changed")
    else:
        receipt.write_text(json.dumps(hashes, sort_keys=True))


def validate_desktop(files):
    feeds = {}
    assets = []
    for kind in PACKAGES:
        path, platform, entry = candidate(files, kind)
        cmd(DESKTOP, "native/target/release/invid-update", kind, VERSION, str(path), capture=False)
        prefix = entry["url"].split("/")[3]
        feeds.setdefault(prefix, {"version": VERSION, "platforms": {}})["platforms"][platform] = entry
        assets.extend([path, Path(str(path) + ".sig"), Path(str(path) + ".sha256")])
    return feeds, assets


def tag(repo, sha):
    ref = f"refs/tags/{TAG}"
    refs = api(repo, "git/matching-refs/tags/" + TAG)
    if not any(r["ref"] == ref for r in refs):
        api(repo, "git/refs", {"ref": ref, "sha": sha})
    require(api(repo, "git/ref/tags/" + TAG)["object"]["sha"] == sha, "Tag mismatch")


def github_desktop(sha, assets, temp):
    tag(DESKTOP, sha)
    args = ("gh", "release", "--repo", f"{OWNER}/{DESKTOP.name}")
    releases = api(DESKTOP, "releases?per_page=100")
    existing = next((r for r in releases if r["tag_name"] == TAG), None)
    if not existing:
        cmd(DESKTOP, *args, "create", TAG, "--verify-tag", "--draft",
            "--title", f"Invid Desktop {VERSION}", "--notes-file", str(NOTES), *map(str, assets))
    release = next(r for r in api(DESKTOP, "releases?per_page=100") if r["tag_name"] == TAG)
    require(sorted(a["name"] for a in release["assets"]) == sorted(p.name for p in assets),
            "Unexpected GitHub asset list")
    back = temp / "readback"
    back.mkdir()
    for asset in release["assets"]:
        with (back / asset["name"]).open("xb") as output:
            subprocess.run(["gh", "api", "-H", "Accept: application/octet-stream",
                            f"repos/{OWNER}/{DESKTOP.name}/releases/assets/{asset['id']}"],
                           cwd=DESKTOP, stdout=output, check=True)
    require({p.name: digest(p) for p in back.iterdir()} == {p.name: digest(p) for p in assets},
            "GitHub desktop release asset mismatch")
    if not existing or existing["draft"]:
        cmd(DESKTOP, *args, "edit", TAG, "--draft=false", "--latest")
    require(not api(DESKTOP, "releases/tags/" + TAG)["draft"], "Desktop release is still a draft")


def baseline(repo):
    require(cmd(repo, "git", "branch", "--show-current") == "develop", "Run from develop")
    require(not cmd(repo, "git", "status", "--porcelain"), "Dirty checkout " + str(repo))
    require(json.loads((repo / "package.json").read_text())["version"] == VERSION, "Package version mismatch")
    require(cmd(repo, "gh", "repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner") ==
            OWNER + "/" + repo.name, "Wrong repository")
    return cmd(repo, "git", "rev-parse", "HEAD")


def remote_hash(url):
    require(url.startswith(ORIGIN + "/"), "Unexpected update origin")
    with tempfile.NamedTemporaryFile() as body:
        cmd(DESKTOP, "curl", "--proto", "=https", "-fsS", "--max-time", "180", "--retry", "2",
            "--max-filesize", str(512 * 1024 * 1024), url, "-o", body.name)
        return digest(Path(body.name))


def previous_feed(prefix):
    """The stable feed must still offer exactly what the rehearsals started from."""
    feed = json.loads(public(prefix + "/stable-v1.json"))
    require(feed["version"] == PREVIOUS, f"{prefix} does not offer {PREVIOUS}")
    for kind, (_, platform, suffix, _) in PACKAGES.items():
        if (prefix == "windows-x64") == (kind == "windows"):
            require(feed["platforms"][platform]["url"] ==
                    f"{ORIGIN}/{prefix}/{PREVIOUS}/InvidDesktop-{PREVIOUS_DIGESTS[kind]}-{suffix}",
                    f"Unexpected {PREVIOUS} package for {kind}")


def promote(args, state, scratch, expected):
    def approval(wait=False):
        require(baseline(DESKTOP) == expected, "Local revision changed")
        return ready(DESKTOP, args.pr, expected, wait)

    revision = approval(args.watch)
    require(cmd(DESKTOP, "gh", "api", "user", "--jq", ".login") == OWNER, "Owner credentials required")
    require(NOTES.is_file(), "Write the release notes first")
    bridges()
    with ThreadPoolExecutor(max_workers=2) as pool:
        jobs = {p: pool.submit(dispatch, DESKTOP, revision, p + "-release",
                {"signed_candidate": True}, {"sign"}, state, p) for p in ("windows", "linux")}
        runs = {p: job.result() for p, job in jobs.items()}
    files = scratch / "desktop"
    for p, number in runs.items():
        download(DESKTOP, number, f"invid-desktop-{p}-x64", files)
    bind_artifacts(state, [files])
    cmd(DESKTOP, "cargo", "build", "--manifest-path", "native/Cargo.toml", "--locked", "--release",
        "-p", "invid-update", capture=False)
    feeds, assets = validate_desktop(files)
    for prefix, feed in feeds.items():
        # A retry may find this release already in one of the feeds.
        if json.loads(public(prefix + "/stable-v1.json")) != feed:
            previous_feed(prefix)
    dispatch(DESKTOP, revision, "native-upgrade", {k + "_run": str(v) for k, v in runs.items()},
             REHEARSALS, state, "installed")
    bind_artifacts(state, [files])
    for script in ("test-native-desktop.sh", "test-native-profile.sh", "test-native-accessibility.sh"):
        cmd(DESKTOP, "bash", "scripts/" + script, capture=False)
    bridges()
    require(approval() == revision, "Release target changed")
    if not args.publish:
        print("Every check passed. Nothing was published; add --publish to release.")
        return
    github_desktop(revision, assets, scratch)
    for p in ("linux", "windows"):
        prefix = p + "-x64"
        if json.loads(public(prefix + "/stable-v1.json")) != feeds[prefix]:
            cmd(DESKTOP, "bash", "scripts/publish-local.sh", str(runs[p]), str(files), capture=False)
        require(json.loads(public(prefix + "/stable-v1.json")) == feeds[prefix], "Public feed mismatch")
        for kind in PACKAGES:
            file, _, entry = candidate(files, kind)
            if entry["url"].startswith(f"{ORIGIN}/{prefix}/"):
                require(remote_hash(entry["url"]) == digest(file), "Public desktop bytes differ")
        bridges()
    print(f"The GitHub release and both {VERSION} desktop feeds are verified.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pr", type=int, help="The merged develop to master pull request")
    parser.add_argument("--watch", action="store_true", help="Wait up to 24h for the merge and master's CI")
    parser.add_argument("--publish", action="store_true", help="Publish once every check has passed")
    args = parser.parse_args()
    if not args.pr:
        require(not args.publish, "Name the release PR")
        bridges()
        for prefix in ("linux-x64", "windows-x64"):
            previous_feed(prefix)
        print("Read-only check of the public feeds. Nothing was built or changed.")
        return
    os.umask(0o077)
    # The publishing scripts expect the signature checker in native/target.
    os.environ.pop("CARGO_TARGET_DIR", None)
    expected = baseline(DESKTOP)
    state = Path.home() / ".local/state/invid-release" / VERSION / expected
    state.mkdir(parents=True, exist_ok=True)
    with (state.parent / "lock").open("a") as lock, tempfile.TemporaryDirectory() as tmp:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        promote(args, state, Path(tmp), expected)


if __name__ == "__main__":
    main()
