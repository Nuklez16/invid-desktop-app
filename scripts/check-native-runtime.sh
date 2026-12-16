#!/usr/bin/env bash
# Check runtime Cargo edges for the native shell and setup separately from the 1.0 bridge.
set -euo pipefail
cd "$(dirname "$0")/../native"
for package in invid-shell invid-setup; do
  for platform in x86_64-unknown-linux-gnu x86_64-pc-windows-msvc; do
    names=$(cargo tree --locked --target "$platform" -p "$package" --edges normal --prefix none |
      cut -d' ' -f1 | sort -u)
    grep -Fxq gpui <<<"$names" || { echo "Missing GPUI in $package for $platform" >&2; exit 1; }
    if grep -Ei '^(tauri|wry|webview2|webkit2gtk|javascriptcore|webkit6|web-kit|deno_core|v8|libnode)([-_].*)?$' <<<"$names"; then
      echo "Unexpected browser runtime dependency in $package for $platform" >&2
      exit 1
    fi
    echo "GPUI runtime dependency check passed for $package on $platform"
  done
done
