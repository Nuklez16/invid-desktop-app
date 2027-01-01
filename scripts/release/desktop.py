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
import shutil
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from bot import BOTS
from matrix import combinations
from provenance import ci_tree_matches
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
CI = {"release-tooling", "native", "native-linux", "session-policy"}
REHEARSALS = {"provenance"} | {
    f"installed ({c['target']['os']}, {c['target']['kind']}, from {c['from']})" for c in combinations()}



def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def cmd(repo, *args, capture=True, data=None):
    p = subprocess.run(args, cwd=repo, input=data, stdout=subprocess.PIPE if capture else None,
                       text=True, check=True)
    if capture:
        return p.stdout.strip()


def api(repo, path, body=None, method="POST"):
    args = ["gh", "api", f"repos/{OWNER}/{repo.name}/{path}"]
    if body is not None:
        args += ["--method", method, "--input", "-"]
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


def wait_until(check, timeout=7200, interval=15):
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


def verify_run(repo, sha, workflow, number, event, names=(), branch="master"):
    run = api(repo, f"actions/runs/{number}")
    require(run["head_sha"] == sha and run["head_branch"] == branch and
            run["event"] == event and run["path"] == f".github/workflows/{workflow}.yml",
            f"Incorrect build provenance for {number}")
    if event == "workflow_dispatch":
        require(run["actor"]["login"] == OWNER and run["triggering_actor"]["login"] == OWNER,
                "Owner must start and trigger the run")
    if run["status"] != "completed":
        return None
    require(run["conclusion"] == "success", f"Failed run {run['html_url']}")
    jobs = api(repo, f"actions/runs/{number}/jobs?per_page=100")["jobs"]
    verify_job_set(jobs, set(names))
    require(any(j["conclusion"] == "success" for j in jobs), "Workflow was skipped")
    return number


def protected(repo):
    protection = api(repo, "branches/master/protection")
    checks = protection["required_status_checks"]
    require(checks and checks["strict"] and CI <= set(checks["contexts"]),
            "Master must require all CI checks and up-to-date branches")


def owner():
    require(cmd(DESKTOP, "gh", "api", "user", "--jq", ".login") == OWNER, "Owner credentials required")


def signing_gate(repo):
    environment = api(repo, "environments/production-signing")
    require(not environment.get("can_admins_bypass", True), "Signing approval must not allow admin bypass")
    require(any(rule["type"] == "required_reviewers" and
                [(r["type"], r["reviewer"].get("login")) for r in rule["reviewers"]] == [("User", OWNER)]
                for rule in environment["protection_rules"]),
            "production-signing must require only the owner's approval")
    policy = environment["deployment_branch_policy"]
    require(policy and policy["custom_branch_policies"] and not policy["protected_branches"],
            "Signing environment must restrict deployments to master")
    branches = api(repo, "environments/production-signing/deployment-branch-policies")["branch_policies"]
    require([(b["name"], b["type"]) for b in branches] == [("master", "branch")],
            "Signing environment must permit only the master branch")


def contains(repo, head, base):
    comparison = api(repo, f"compare/{base}...{head}")
    require(comparison["status"] in {"ahead", "identical"}, "PR head must contain master's previous commit")


def pr_ci(repo, number, expected):
    runs = api(repo, f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={expected}&per_page=100")["workflow_runs"]
    for run in runs:
        if (run["head_branch"] == "develop" and
                run["conclusion"] == "success"):
            result = verify_run(repo, expected, "ci", run["id"], "pull_request", CI, "develop")
            if ci_tree_matches(result, cmd(repo, "git", "rev-parse", expected + "^{tree}")):
                return result
    return None


def ready(repo, number, expected, wait):
    def check():
        sha = check_pr(repo, api(repo, f"pulls/{number}"), expected)
        if not sha:
            return None
        require(api(repo, "git/ref/heads/master")["object"]["sha"] == sha, "Master changed")
        commit = api(repo, f"git/commits/{sha}")
        require(commit["tree"]["sha"] == cmd(repo, "git", "rev-parse", expected + "^{tree}"),
                "Unreviewed merge changes")
        require(len(commit["parents"]) == 2, "A merge commit is required")
        contains(repo, expected, commit["parents"][0]["sha"])
        protected(repo)
        wait_until(lambda: pr_ci(repo, number, expected), timeout=7200 if wait else 0)
        return sha
    return wait_until(check, timeout=86400 if wait else 0, interval=60)


def dispatch(repo, sha, workflow, inputs, names, state, key, branch="master"):
    def runs():
        return api(repo, f"actions/workflows/{workflow}.yml/runs?head_sha={sha}&branch={branch}&event=workflow_dispatch")["workflow_runs"]
    receipt = state / key
    if receipt.exists():
        number = int(receipt.read_text())
    else:
        require(api(repo, "git/ref/heads/" + branch)["object"]["sha"] == sha, "Dispatch branch changed")
        previous = {r["id"] for r in runs()}
        api(repo, f"actions/workflows/{workflow}.yml/dispatches", {"ref": branch, "inputs": inputs})
        def new_run():
            found = [r["id"] for r in runs() if r["id"] not in previous and r["actor"]["login"] == OWNER]
            require(len(found) < 2, "Concurrent release dispatches")
            return found[0] if found else None
        number = wait_until(new_run, timeout=180, interval=5)
        atomic(receipt, str(number))
    print(key, number, flush=True)
    return wait_until(lambda: verify_run(repo, sha, workflow, number, "workflow_dispatch", names, branch))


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
        atomic(receipt, json.dumps(hashes, sort_keys=True))


def validate_desktop(files):
    feeds = {}
    assets = []
    for kind in PACKAGES:
        path, platform, entry = candidate(files, kind)
        cmd(DESKTOP, "native/target/release/invid-update", kind, VERSION, str(path), capture=False)
        prefix = entry["url"].split("/")[3]
        feeds.setdefault(prefix, {"version": VERSION, "platforms": {}})["platforms"][platform] = entry
        assets.extend([path, Path(str(path) + ".sig"), Path(str(path) + ".sha256")])
    assets.extend(validate_bots(files))
    require({p.name for p in files.iterdir()} == {p.name for p in assets}, "Unexpected release file set")
    return feeds, assets


def validate_bots(files):
    """The bot helpers are release downloads only: they return no feed entry."""
    assets = []
    for platform, name in BOTS.items():
        path = files / name.format(VERSION)
        signature, checksum = (Path(str(path) + suffix) for suffix in (".sig", ".sha256"))
        for file in (path, signature, checksum):
            require(file.is_file() and file.stat().st_size, "Missing bot helper file " + file.name)
        require(checksum.read_text().split() == [digest(path), path.name],
                "Bot helper checksum mismatch: " + path.name)
        cmd(DESKTOP, "native/target/release/invid-update", "bot-" + platform, VERSION, str(path), capture=False)
        assets.extend([path, signature, checksum])
    return assets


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


def atomic(path, text):
    temp = path.with_suffix(path.suffix + ".tmp")
    temp.write_text(text)
    temp.replace(path)


def local_check(state, revision, name):
    receipt = state / (name + ".json")
    saved_binary = state / "invid-update"
    binary = DESKTOP / "native/target/release/invid-update"
    if receipt.exists():
        saved = json.loads(receipt.read_text())
        require(saved["revision"] == revision, "Local receipt revision mismatch")
        if name == "invid-update":
            require(saved_binary.is_file() and digest(saved_binary) == saved["sha256"],
                    "Saved verifier changed or disappeared")
            binary.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(saved_binary, binary)
        return
    command = (["cargo", "build", "--manifest-path", "native/Cargo.toml", "--locked", "--release",
                "-p", "invid-update"] if name == "invid-update" else ["bash", "scripts/" + name])
    log = state / (name + ".log")
    env = dict(os.environ)
    env["RUSTFLAGS"] = "-L " + str(DESKTOP / "native/target/local-lib")
    env["LD_LIBRARY_PATH"] = str(DESKTOP / "native/target/local-lib")
    with log.open("w") as output:
        result = subprocess.run(command, cwd=DESKTOP, stdout=output, stderr=subprocess.STDOUT, env=env)
    if result.returncode != 0:
        print(f"{name} failed; see {log}", flush=True)
        raise RuntimeError(f"{name} failed; see {log}")
    saved = {"revision": revision}
    if name == "invid-update":
        shutil.copy2(binary, saved_binary)
        saved["sha256"] = digest(saved_binary)
    atomic(receipt, json.dumps(saved))


def merge_pr(number, expected):
    owner()
    protected(DESKTOP)
    pr = api(DESKTOP, f"pulls/{number}")
    require(check_pr(DESKTOP, pr, expected) is None, "PR is already merged")
    master = api(DESKTOP, "git/ref/heads/master")["object"]["sha"]
    contains(DESKTOP, expected, master)
    require(pr_ci(DESKTOP, number, expected), "Release PR CI must pass")
    print(pr["html_url"], "head", expected, flush=True)
    cmd(DESKTOP, "gh", "pr", "checks", str(number), capture=False)
    require(input("Type the PR number to merge: ").strip() == str(number), "Merge cancelled")
    require(check_pr(DESKTOP, api(DESKTOP, f"pulls/{number}"), expected) is None, "PR changed")
    require(api(DESKTOP, "git/ref/heads/master")["object"]["sha"] == master, "Master changed")
    require(pr_ci(DESKTOP, number, expected), "Release PR CI changed")
    result = api(DESKTOP, f"pulls/{number}/merge", {"merge_method": "merge", "sha": expected}, method="PUT")
    require(result["merged"], "GitHub refused the merge")


def approve_signing(number, expected, state):
    owner()
    revision = ready(DESKTOP, number, expected, False)
    signing_gate(DESKTOP)
    pending = {}
    for platform in ("windows", "linux"):
        receipt = state / platform
        if not receipt.exists():
            continue
        run_id = int(receipt.read_text())
        verify_run(DESKTOP, revision, platform + "-release", run_id, "workflow_dispatch")
        deployments = api(DESKTOP, f"actions/runs/{run_id}/pending_deployments")
        ids = [d["environment"]["id"] for d in deployments
               if d["environment"]["name"] == "production-signing" and d["current_user_can_approve"]]
        if ids:
            pending[run_id] = (platform, ids)
            print(f"https://github.com/{OWNER}/{DESKTOP.name}/actions/runs/{run_id}")
    require(pending, "No signing runs await owner approval")
    confirmation = " ".join(map(str, sorted(pending)))
    require(input(f"Type these run IDs to approve signing ({confirmation}): ").strip() == confirmation,
            "Signing approval cancelled")
    require(ready(DESKTOP, number, expected, False) == revision, "Release changed")
    for run_id, (platform, ids) in pending.items():
        verify_run(DESKTOP, revision, platform + "-release", run_id, "workflow_dispatch")
        deployments = api(DESKTOP, f"actions/runs/{run_id}/pending_deployments")
        require(ids == [d["environment"]["id"] for d in deployments
                       if d["environment"]["name"] == "production-signing" and d["current_user_can_approve"]],
                "Pending deployment changed")
        api(DESKTOP, f"actions/runs/{run_id}/pending_deployments",
            {"environment_ids": ids, "state": "approved", "comment": "Owner confirmed signing of reviewed release"})


def promote(args, state, scratch, expected):
    def approval(wait=False):
        require(baseline(DESKTOP) == expected, "Local revision changed")
        return ready(DESKTOP, args.pr, expected, wait)

    owner()
    signing_gate(DESKTOP)
    require(NOTES.is_file(), "Write the release notes first")
    pr = api(DESKTOP, f"pulls/{args.pr}")
    merged = check_pr(DESKTOP, pr, expected)
    require(merged or args.watch, "PR is not merged; use --watch to prepare candidates")
    protected(DESKTOP)
    bridges()
    with ThreadPoolExecutor(max_workers=6) as pool:
        local = {script: pool.submit(local_check, state, expected, script)
                 for script in ("invid-update", "test-native-desktop.sh", "test-native-profile.sh",
                                "test-native-accessibility.sh")}
        candidates = {p: pool.submit(dispatch, DESKTOP, expected, p + "-release",
                      {"signed_candidate": False}, {p + "-x64", "provenance"} |
                      ({"ubuntu", "fedora"} if p == "linux" else set()), state,
                      p + "-candidate", "develop") for p in ("windows", "linux")}
        candidate_runs = {p: job.result() for p, job in candidates.items()}
        revision = approval(args.watch)
        jobs = {p: pool.submit(dispatch, DESKTOP, revision, p + "-release",
                {"signed_candidate": True, "candidate_run": str(candidate_runs[p])},
                {"provenance", "sign"} | ({"ubuntu", "fedora"} if p == "linux" else set()),
                state, p) for p in ("windows", "linux")}
        runs = {p: job.result() for p, job in jobs.items()}
        files = scratch / "desktop"
        for p, number in runs.items():
            download(DESKTOP, number, f"invid-desktop-{p}-x64", files)
        bind_artifacts(state, [files])
        local["invid-update"].result()
        feeds, assets = validate_desktop(files)
        for prefix, feed in feeds.items():
            if json.loads(public(prefix + "/stable-v1.json")) != feed:
                previous_feed(prefix)
        dispatch(DESKTOP, revision, "native-upgrade", {k + "_run": str(v) for k, v in runs.items()},
                 REHEARSALS, state, "installed")
        for job in local.values():
            job.result()
    bind_artifacts(state, [files])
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
    parser.add_argument("--watch", action="store_true", help="Prepare unsigned candidates and wait up to 24h for the owner merge")
    parser.add_argument("--publish", action="store_true", help="Publish once every check has passed")
    controls = parser.add_mutually_exclusive_group()
    controls.add_argument("--merge", action="store_true", help="Interactively merge with owner credentials")
    controls.add_argument("--approve-signing", action="store_true", help="Interactively approve pending signing runs")
    args = parser.parse_args()
    require(not ((args.merge or args.approve_signing) and (args.watch or args.publish)),
            "Run merge/approval separately from watch/publish")
    if not args.pr:
        require(not (args.publish or args.merge or args.approve_signing), "Name the release PR")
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
    if args.merge:
        merge_pr(args.pr, expected)
        return
    if args.approve_signing:
        approve_signing(args.pr, expected, state)
        return
    state.mkdir(parents=True, exist_ok=True)
    with (state.parent / "lock").open("a") as lock, tempfile.TemporaryDirectory() as tmp:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        promote(args, state, Path(tmp), expected)


if __name__ == "__main__":
    main()
