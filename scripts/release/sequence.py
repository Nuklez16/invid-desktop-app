"""Version-pinned rehearsals for the owner-requested 1.2.8 then 1.2.9 release."""
import argparse
import json
import os
from pathlib import Path
import subprocess

REPO = "Nuklez16/invid-desktop-app"
BRANCH = "release-sequence-1.2.8-1.2.9"
RELEASES = {
    "1.2.8": (95, "0e14fb35eece4350263f77dab828c6b7d2d27e89", "fba67a88b0ba7a71daa911eb01a5f16b46fa5575"),
    "1.2.9": (96, "776d9d33fd4c0630ddb6d2b780a4aa4114489984", "3e04516899632db44af2b34cc1ddb7a77fc69795"),
}
WINDOWS_128 = "9092db524af5273cec26968a13f0cdb4f088c5eec1b6edaff33049403f744f99"
ROOT = Path(__file__).resolve().parents[2]


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def api(path):
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{REPO}/{path}"], text=True))


def check_release(version, windows, linux):
    require(os.environ.get("GITHUB_REPOSITORY") == REPO and
            os.environ.get("GITHUB_REF") == "refs/heads/" + BRANCH and
            os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
            os.environ.get("GITHUB_ACTOR") == "Nuklez16" and
            os.environ.get("GITHUB_TRIGGERING_ACTOR") == "Nuklez16", "Unexpected rehearsal invocation")
    number, head, revision = RELEASES[version]
    pr = api(f"pulls/{number}")
    require(pr["merged"] and pr["merged_by"]["login"] == "Nuklez16" and
            pr["merge_commit_sha"] == revision and pr["head"]["sha"] == head and
            pr["head"]["ref"] == "develop" and pr["base"]["ref"] == "master" and
            all(pr[side]["repo"]["full_name"] == REPO for side in ("head", "base")), "Reviewed release changed")
    master = api("git/ref/heads/master")["object"]["sha"]
    require(api(f"compare/{revision}...{master}")["status"] in ("ahead", "identical"), "Release is not on master history")
    commit = api("git/commits/" + revision)
    require(commit["tree"]["sha"] == api("git/commits/" + head)["tree"]["sha"], "Merge changed reviewed contents")
    for platform, run_id in (("windows", windows), ("linux", linux)):
        run = api(f"actions/runs/{run_id}")
        require(run["head_sha"] == revision and run["head_branch"] == "master" and
                run["path"] == f".github/workflows/{platform}-release.yml" and
                run["event"] == "workflow_dispatch" and run["conclusion"] == "success" and
                run["actor"]["login"] == "Nuklez16" and run["triggering_actor"]["login"] == "Nuklez16",
                "Incorrect signed build provenance")
        jobs = api(f"actions/runs/{run_id}/jobs?per_page=100")["jobs"]
        required = {"provenance", "sign"} | ({"ubuntu", "fedora"} if platform == "linux" else set())
        require(required <= {j["name"] for j in jobs if j["conclusion"] == "success"}, "Missing release checks")


def prepare(version, source=""):
    require(source in ("", "1.0.0", "1.2.7") or (version == "1.2.9" and source == "1.2.8"), "Unexpected upgrade source")
    revision = RELEASES[version][2]
    for name in ("fixture.py", "rehearsal.py", "matrix.py"):
        content = subprocess.check_output(["git", "show", f"{revision}:scripts/release/{name}"], cwd=ROOT, text=True)
        if name == "fixture.py" and source == "1.2.8":
            require(content.count("PREVIOUS = '1.2.7'") == 1, "Previous metadata changed")
            content = content.replace("PREVIOUS = '1.2.7'", "PREVIOUS = '1.2.8'")
            old = '"windows": "5bb2c81bc83b3f2c193eba0581a6237b28a67d2a18829d449f6f6b6bd931bde5"'
            require(content.count(old) == 1, "Previous installer digest changed")
            content = content.replace(old, f'"windows": "{WINDOWS_128}"')
        (ROOT / "scripts/release" / name).write_text(content, encoding="utf-8")


def matrix(version):
    cells = [{"from": source, "target": {"os": host, "kind": kind}}
             for source in ("1.0.0", "1.2.7")
             for host, kind in (("windows-2025", "windows"), ("windows-2022", "windows"),
                                ("ubuntu-24.04", "deb"), ("ubuntu-24.04", "appimage"), ("ubuntu-24.04", "rpm"))
             if (source, host) != ("1.0.0", "windows-2025")]
    if version == "1.2.9":
        cells += [{"from": "1.2.8", "target": {"os": host, "kind": "windows"}}
                  for host in ("windows-2022", "windows-2025")]
    return {"include": cells}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("verify", "prepare"))
    parser.add_argument("version", choices=RELEASES)
    parser.add_argument("--source", default="")
    parser.add_argument("--windows", type=int)
    parser.add_argument("--linux", type=int)
    args = parser.parse_args()
    if args.action == "verify":
        check_release(args.version, args.windows, args.linux)
        Path("sequence-proof.json").write_text(json.dumps({
            "version": args.version, "release_sha": RELEASES[args.version][2],
            "windows_run": args.windows, "linux_run": args.linux,
            "workflow_sha": os.environ["GITHUB_SHA"],
        }, sort_keys=True) + "\n", encoding="utf-8")
        print("matrix=" + json.dumps(matrix(args.version)))
    else:
        prepare(args.version, args.source)
