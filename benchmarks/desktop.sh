#!/bin/bash
# Run from the repository root inside an isolated loopback network namespace.
set -eu
export HOME="$(mktemp -d)"
export XDG_RUNTIME_DIR="$HOME"
echo "Disposable profile and visual check in $HOME" >&2
xvfb-run -a -s '-screen 0 1280x1024x24' dbus-run-session -- python3 benchmarks/legacy.py "$1"
