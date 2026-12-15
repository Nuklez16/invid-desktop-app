"""Coordinate the reviewed 1.1.0 release from the existing Linux signing host."""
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
from fixture import ORIGIN, PACKAGES, VERSION, candidate, digest

DESKTOP = Path(__file__).resolve().parents[2]
SERVER = DESKTOP.parent / "invid-voice-server"
OWNER = "Nuklez16"
TAG = "v" + VERSION
LEGACY = {
    "linux-x64": "664f89a52bd22128a60071cf17ae19abc0615d95d99ef7500335efadbfcbc02e",
    "windows-x64": "4dba7b644e9f471d11b98ccfdec089275edcd58c8959ce90df7efc2420974316",
    "voice-server": "ffd9ae21244ccfc4da9bad9af66d1bb3d9facab1c051c226994145153207b309",
}
CI = {DESKTOP: {"frontend", "native", "native-linux", "session-policy"}, SERVER: {"test", "linux-package"}}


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
        if runs and verify_run(repo, sha, "ci", runs[0]["id"], "push", CI[repo]):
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
            "--title", f"Invid Desktop {VERSION}", "--notes-file", "docs/native/1.1.0-testing.md", *map(str, assets))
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


def verify_server(directory):
    data = public("voice-server/stable-v1.json").decode()
    manifest = json.loads(cmd(SERVER, "node", "--input-type=module", "-e",
        'import fs from "node:fs"; import { readFeed } from "./src/updater.ts";'
        'console.log(JSON.stringify(readFeed(fs.readFileSync(0,"utf8"))))', data=data))
    require(manifest["version"] == VERSION, "Server feed is not live")
    for platform, ext in [("linux-x64", "tar.gz"), ("win-x64", "zip")]:
        path = directory / f"invid-voice-server-{VERSION}-{platform}.{ext}"
        entry = manifest["packages"][platform]
        require(entry["sha256"] == digest(path) == remote_hash(entry["url"]), "Public server payload differs")
    require(not api(SERVER, "releases/tags/" + TAG)["draft"], "Server release is still a draft")


def promote(args, state, scratch, expected):
    prs = {DESKTOP: args.desktop_pr, SERVER: args.server_pr}

    def approval(repo, wait=False):
        require(baseline(repo) == expected[repo], "Local revision changed")
        return ready(repo, prs[repo], expected[repo], wait)

    revisions = {repo: approval(repo, args.watch) for repo in CI}
    require(cmd(DESKTOP, "gh", "api", "user", "--jq", ".login") == OWNER, "Owner credentials required")
    bridges()
    server_tool = SERVER / "packaging/publish.ts"
    require(all(flag in server_tool.read_text() for flag in ("--preflight", "--artifacts", "--fixture")),
            "Outdated server publisher")
    for repo in CI:
        require(approval(repo) == revisions[repo], "Review changed")
    with ThreadPoolExecutor(max_workers=3) as pool:
        package = pool.submit(dispatch, SERVER, revisions[SERVER], "release", {}, {"package"}, state, "server")
        desktops = {p: pool.submit(dispatch, DESKTOP, revisions[DESKTOP], p + "-release",
                     {"signed_candidate": True}, {"sign"}, state, p) for p in ("windows", "linux")}
        build = package.result()
        runs = {p: job.result() for p, job in desktops.items()}
    files = scratch / "desktop"
    server_files = scratch / "server"
    download(SERVER, build, "packages", server_files)
    require((server_files / "BUILD_COMMIT").read_text().strip() == revisions[SERVER], "Server package source mismatch")
    for p, number in runs.items():
        download(DESKTOP, number, f"invid-desktop-{p}-x64", files)
    bind_artifacts(state, [files, server_files])
    cmd(DESKTOP, "cargo", "build", "--manifest-path", "native/Cargo.toml", "--locked", "--release",
        "-p", "invid-update", capture=False)
    feeds, assets = validate_desktop(files)
    for prefix, expected_feed in feeds.items():
        old = public(prefix + "/stable-v1.json")
        require(hashlib.sha256(old).hexdigest() == LEGACY[prefix] or json.loads(old) == expected_feed,
                "Unexpected current desktop feed")
    # The server publisher must run at the approved merge commit. A temporary
    # worktree leaves local development files and dependencies untouched.
    cmd(SERVER, "git", "fetch", "origin", "master")
    release = scratch / "source"
    cmd(SERVER, "git", "worktree", "add", "--detach", str(release), revisions[SERVER])
    try:
        publisher = ["node", "packaging/publish.ts", "--artifacts", str(server_files)]
        cmd(release, *publisher, "--preflight", capture=False)
        fixture = state / "signed.json"
        if not fixture.exists():
            cmd(release, *publisher, "--fixture", str(fixture), capture=False)
        cmd(release, *publisher, "--signed", str(fixture), "--preflight", capture=False)
        with ThreadPoolExecutor(max_workers=2) as pool:
            service = pool.submit(dispatch, SERVER, revisions[SERVER], "release",
                    {"candidate_run": str(build), "signed_fixture": fixture.read_text()},
                    {"native-inputs"} | {f"native-upgrade ({os_name}, {mode})" for os_name, mode in [
                        ("ubuntu-24.04", "bookworm"), ("ubuntu-24.04", "trixie"),
                        ("windows-2022", "Service"), ("windows-2025", "Service"), ("windows-2025", "Tray")]},
                    state, "server-installed")
            client = pool.submit(dispatch, DESKTOP, revisions[DESKTOP], "native-upgrade",
                    {k + "_run": str(v) for k, v in runs.items()},
                    {"provenance", "installed (windows-2025, windows)", "installed (windows-2022, windows)",
                     "installed (ubuntu-24.04, deb)", "installed (ubuntu-24.04, rpm)",
                     "installed (ubuntu-24.04, appimage)"}, state, "desktop-installed")
            service.result()
            client.result()
        bind_artifacts(state, [files, server_files])
        cmd(DESKTOP, "bash", "scripts/test-native-desktop.sh", capture=False)
        cmd(DESKTOP, "bash", "scripts/release/returning.sh", str(server_files / f"invid-voice-server-{VERSION}-linux-x64.tar.gz"), capture=False)
        bridges()
        for repo in CI:
            require(approval(repo) == revisions[repo], "Release target changed")
        require(baseline(SERVER) == expected[SERVER], "Server source changed")
        tag(SERVER, revisions[SERVER])
        cmd(release, *publisher, "--signed", str(fixture), "--github", "--notes", str(DESKTOP / "docs/native/1.1.0-testing.md"), capture=False)
        verify_server(server_files)
        cmd(DESKTOP, "bash", "scripts/release/returning.sh",
            str(server_files / f"invid-voice-server-{VERSION}-linux-x64.tar.gz"), capture=False)
        bridges()
        require(approval(DESKTOP) == revisions[DESKTOP], "Desktop target changed")
        github_desktop(revisions[DESKTOP], assets, scratch)
        for p in ("linux", "windows"):
            cmd(DESKTOP, "bash", "scripts/publish-local.sh", str(runs[p]), str(files), capture=False)
            require(json.loads(public(p + "-x64/stable-v1.json")) == feeds[p + "-x64"], "Public feed mismatch")
            for kind in PACKAGES:
                file, _, entry = candidate(files, kind)
                if entry["url"].startswith(ORIGIN + "/" + p + "-x64/"):
                    require(remote_hash(entry["url"]) == digest(file), "Public desktop bytes differ")
            bridges()
    finally:
        cmd(SERVER, "git", "worktree", "remove", str(release))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop-pr", type=int)
    parser.add_argument("--server-pr", type=int)
    parser.add_argument("--promote", action="store_true", help="Publish the owner-merged pair after all gates")
    parser.add_argument("--watch", action="store_true", help="Wait up to 24h for each merge and master CI")
    args = parser.parse_args()
    if not args.promote:
        bridges()
        print("Read-only preflight. No dispatches, tags or updates.")
        return
    require(args.desktop_pr and args.server_pr, "Both release PRs are required")
    os.umask(0o077)
    os.environ.setdefault("TMPDIR", tempfile.gettempdir())
    expected = {repo: baseline(repo) for repo in CI}
    state = Path.home() / ".local/state/invid-release" / VERSION / "-".join(expected.values())
    state.mkdir(parents=True, exist_ok=True)
    with (state.parent / "lock").open("a") as lock, tempfile.TemporaryDirectory() as tmp:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        promote(args, state, Path(tmp), expected)
    print("Both GitHub releases and all three stable feeds verified.")


if __name__ == "__main__":
    main()
