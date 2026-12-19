#!/usr/bin/env python3
"""Render only the allowlisted test outcomes into a reviewable report."""
import json
import os
from pathlib import Path
import re
import sys

directory = Path(sys.argv[1])


def read(name, default):
    path = directory / name
    return json.loads(path.read_text()) if path.exists() else default


def cell(value):
    return str(value).replace("|", "\\|").replace("\n", " ")


provenance = read("provenance.json", {})
features = read("features.json", {})
protocol = read("protocol-results.json", [])
environment = features.get("environment", {})
lines = ["# Fedora GNOME Wayland test report", "",
         f"Release: **{provenance.get('release', 'unknown')}**. Accelerator: **{provenance.get('accelerator', 'unknown')}**.", ""]
if os.environ.get("GITHUB_RUN_ID"):
    lines += [f"[Workflow run](https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['GITHUB_RUN_ID']})", ""]
if environment:
    lines += [f"{environment.get('os', '')}; kernel {environment.get('kernel', '')}; SELinux {environment.get('selinux', '')}.", "",
              "```text", environment.get("versions", ""), "```", ""]
lines += [f"R2 RPM download: **{'PASS' if provenance.get('r2_download_passed') else 'NOT PASSED'}**.",
          f"RPM source: {provenance.get('rpm_source', 'unavailable')}", ""]
reachability = features.get("account_api_reachability")
if reachability:
    lines += ["Unauthenticated account API reachability:", "", "```json",
              json.dumps(reachability, indent=2), "```", ""]
lines += ["## Installed app", "", "| Check | Result | Detail |", "| --- | --- | --- |"]
checks = features.get("checks", [])
for check in checks:
    lines.append(f"| {cell(check['feature'])} | {cell(check['status'])} | {cell(check.get('detail', ''))} |")
expected = [
    "Create a protected profile and show login",
    "Wayland Unicode clipboard, cut, copy and undo",
    "Keyboard switches Messages and Voice modes",
    "Second launch activates the existing process",
    "GNOME screen-sharing consent and changing PipeWire frames",
    "GNOME global shortcut consent and background press/release",
    "Live account login and inbox controls",
    "All eight settings panels open",
    "Remembered login, appearance persistence and diagnostics",
    "Autostart preference creates and removes desktop entry",
    "App test sound reaches PipeWire speakers",
    "App microphone test loops virtual input to output",
    "Installed app checks the live update feed",
    "Live friends screen opens",
    "New message composer opens and cancels",
    "Sign out returns to login",
    "Signed-out state persists after restart",
]
observed = {check["feature"] for check in checks}
for name in expected:
    if name not in observed:
        lines.append(f"| {name} | NOT RUN | An earlier prerequisite did not complete |")
if not features:
    lines.append("| VM/bootstrap | INCOMPLETE | App checks were not reached |")
lines += ["", "## Native functional fixtures", "", "| Suite | Result | Seconds |", "| --- | --- | --- |"]
for check in protocol:
    lines.append(f"| {cell(check['feature'])} | {cell(check['status'])} | {cell(check.get('seconds', ''))} |")
if not protocol:
    lines.append("| Native fixtures | NOT RUN | |")
log = directory / "isolated-functional-tests.log"
if log.exists():
    totals = re.findall(r"test result: ok\. (\d+) passed;", log.read_text(errors="replace"))
    lines += ["", f"Rust tests reported passing: **{sum(map(int, totals))}**."]
lines += ["", "Protocol fixture results are separate from installed-app UI results. Physical audio, Bluetooth, hardware GPU capture and real suspend/resume require hardware testing.", ""]
report = "\n".join(lines)
(directory / "report.md").write_text(report)
if os.environ.get("GITHUB_STEP_SUMMARY"):
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
        summary.write(report)
