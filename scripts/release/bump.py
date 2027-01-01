"""Bump the desktop release, or check tracked release metadata without network access."""
import argparse
import ast
import json
from pathlib import Path
import re
import subprocess

from fixture import ORIGIN, PACKAGES

ROOT = Path(__file__).resolve().parents[2]
# The crates that carry the release version.
CRATES = ("shell", "setup", "bot")
LOCKED = {"invid-" + crate for crate in CRATES}


def version(value):
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", value):
        raise ValueError("Expected a stable X.Y.Z version")
    numbers = tuple(map(int, value.split(".")))
    if max(numbers) > 65535:
        raise ValueError("Windows version components must fit u16")
    return numbers


def fixture_values(text):
    return {node.targets[0].id: ast.literal_eval(node.value)
            for node in ast.parse(text).body if isinstance(node, ast.Assign)
            and isinstance(node.targets[0], ast.Name)
            and node.targets[0].id in {"VERSION", "PREVIOUS", "PREVIOUS_DIGESTS"}}


def live_previous(fetch=None):
    if fetch is None:
        def fetch(url):
            return json.loads(subprocess.check_output([
                "curl", "--proto", "=https", "--fail", "--silent", "--show-error",
                "--max-time", "30", "--retry", "2", url]))
    feeds = {prefix: fetch(f"{ORIGIN}/{prefix}/stable-v1.json")
             for prefix in ("windows-x64", "linux-x64")}
    previous = feeds["windows-x64"]["version"]
    version(previous)
    if previous != feeds["linux-x64"]["version"]:
        raise ValueError("Stable feeds disagree")
    digests = {}
    for kind, (_, platform, suffix, _) in PACKAGES.items():
        prefix = "windows-x64" if kind == "windows" else "linux-x64"
        url = feeds[prefix]["platforms"][platform]["url"]
        match = re.fullmatch(re.escape(f"{ORIGIN}/{prefix}/{previous}/InvidDesktop-") +
                             r"([0-9a-f]{64})-" + re.escape(suffix), url)
        if not match:
            raise ValueError("Unexpected stable package URL: " + kind)
        digests[kind] = match[1]
    return previous, digests


def crate_version(text, value=None):
    pattern = r'(?m)^(version\s*=\s*")[^"]+("\s*)$'
    if len(re.findall(pattern, text)) != 1:
        raise ValueError("Expected exactly one crate version")
    return re.sub(pattern, lambda m: m[1] + value + m[2], text) if value else re.search(
        r'(?m)^version\s*=\s*"([^"]+)"', text)[1]


def lock_versions(text, value=None):
    found = {}
    def replace(match):
        block = match[0]
        name = re.search(r'(?m)^name = "([^"]+)"', block)
        if name and name[1] in LOCKED:
            found[name[1]] = crate_version(block)
            return crate_version(block, value) if value else block
        return block
    result = re.sub(r'\[\[package\]\][\s\S]*?(?=\[\[package\]\]|\Z)', replace, text)
    if set(found) != LOCKED:
        raise ValueError("Missing native release crates in Cargo.lock")
    return result if value else found


def check(root, expected=None):
    package = json.loads((root / "package.json").read_text())
    expected = expected or package["version"]
    version(expected)
    lock = json.loads((root / "package-lock.json").read_text())
    values = {"package.json": package["version"], "package-lock.json": lock["version"],
              "package-lock.json packages root": lock["packages"][""]["version"]}
    for crate in CRATES:
        values[f"native/{crate}/Cargo.toml"] = crate_version((root / f"native/{crate}/Cargo.toml").read_text())
    values.update({"Cargo.lock " + k: v for k, v in lock_versions((root / "native/Cargo.lock").read_text()).items()})
    fixture = fixture_values((root / "scripts/release/fixture.py").read_text())
    values["fixture VERSION"] = fixture["VERSION"]
    errors = [f"{name}: {actual} != {expected}" for name, actual in values.items() if actual != expected]
    if version(fixture["PREVIOUS"]) >= version(expected):
        errors.append("PREVIOUS must be older than VERSION")
    if set(fixture["PREVIOUS_DIGESTS"]) != set(PACKAGES) or any(
            not re.fullmatch(r"[0-9a-f]{64}", sha) for sha in fixture["PREVIOUS_DIGESTS"].values()):
        errors.append("Invalid PREVIOUS_DIGESTS")
    if not (root / f"docs/native/{expected}-notes.md").is_file():
        errors.append("Missing release notes")
    if errors:
        raise ValueError("\n".join(errors))


def bump(root, new, fetch=None):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, text=True).strip()
    if git("status", "--porcelain"):
        raise ValueError("Refusing a dirty tree")
    current = json.loads((root / "package.json").read_text())["version"]
    check(root, current)
    if version(new) <= version(current):
        raise ValueError("Version must be newer")
    previous, digests = live_previous(fetch)
    if version(new) <= version(previous):
        raise ValueError("Version must be newer than the live feeds")
    updates = {}
    for name in ("package.json", "package-lock.json"):
        path = root / name
        data = json.loads(path.read_text())
        data["version"] = new
        if name == "package-lock.json":
            data["packages"][""]["version"] = new
        updates[path] = json.dumps(data, indent=2, ensure_ascii=False) + "\n"
    for crate in CRATES:
        path = root / f"native/{crate}/Cargo.toml"
        updates[path] = crate_version(path.read_text(), new)
    path = root / "native/Cargo.lock"
    updates[path] = lock_versions(path.read_text(), new)
    path = root / "scripts/release/fixture.py"
    text = path.read_text()
    replacements = {"VERSION": repr(new), "PREVIOUS": repr(previous),
                    "PREVIOUS_DIGESTS": json.dumps(digests, indent=4)}
    lines = text.splitlines(keepends=True)
    for node in reversed(ast.parse(text).body):
        if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name):
            name = node.targets[0].id
            if name in replacements:
                lines[node.lineno - 1:node.end_lineno] = [f"{name} = {replacements[name]}\n"]
    updates[path] = "".join(lines)
    notes = root / f"docs/native/{new}-notes.md"
    if not notes.exists():
        last = git("describe", "--tags", "--abbrev=0")
        commits = git("log", "--format=- %s (%h)", f"{last}..HEAD")
        updates[notes] = f"# Invid Desktop {new}\n\n{commits}\n\n## Validation\n\nRecord validation and any untested behavior before release.\n"
    # Resolve and validate all inputs before making any changes.
    for path, content in updates.items():
        path.write_text(content)
    check(root, new)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?")
    parser.add_argument("--check", action="store_true", help="Offline consistency check; never writes")
    args = parser.parse_args()
    try:
        if args.check:
            check(ROOT, args.version)
        else:
            if not args.version:
                parser.error("provide X.Y.Z, or --check")
            bump(ROOT, args.version)
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, str(error) + "\n")


if __name__ == "__main__":
    main()
