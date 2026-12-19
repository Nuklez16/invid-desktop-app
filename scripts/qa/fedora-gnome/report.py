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
          f"RPM source: {provenance.get('rpm_source', 'unavailable')}", "",
          "## Installed app", "", "| Check | Result | Detail |", "| --- | --- | --- |"]
for check in features.get("checks", []):
    lines.append(f"| {cell(check['feature'])} | {cell(check['status'])} | {cell(check.get('detail', ''))} |")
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
