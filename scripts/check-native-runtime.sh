#!/usr/bin/env bash
# Check runtime Cargo edges for the native shell and setup separately from the 1.0 bridge.
# The interface is GPUI, never a browser. The one web view is Watch together's
# player (native/watch): on Windows, invid-watch embeds WebView2 through wry and
# nothing else; on Linux the player is its own program (invid-watch-player).
set -euo pipefail
cd "$(dirname "$0")/../native"
browser='^(tauri|wry|webview2|webkit2gtk|javascriptcore|webkit6|web-kit|deno_core|v8|libnode)([-_].*)?$'
tree() {
  cargo tree --locked --target "$2" -p "$1" --edges normal --prefix none "${@:3}" | cut -d' ' -f1 | sort -u
}
for package in invid-shell invid-setup; do
  for platform in x86_64-unknown-linux-gnu x86_64-pc-windows-msvc; do
    names=$(tree "$package" "$platform" --prune invid-watch)
    grep -Fxq gpui <<<"$names" || { echo "Missing GPUI in $package for $platform" >&2; exit 1; }
    if grep -Ei "$browser" <<<"$names"; then
      echo "Unexpected browser runtime dependency in $package for $platform" >&2
      exit 1
    fi
    echo "GPUI runtime dependency check passed for $package on $platform"
  done
done
# Watch together's player: WebView2 through wry on Windows, no web view on Linux.
linux=$(tree invid-watch x86_64-unknown-linux-gnu)
if grep -Ei "$browser" <<<"$linux"; then
  echo "Unexpected browser runtime dependency in invid-watch for Linux" >&2
  exit 1
fi
windows=$(tree invid-watch x86_64-pc-windows-msvc)
if grep -Ei "$browser" <<<"$windows" | grep -Evx 'wry|webview2-com|webview2-com-macros|webview2-com-sys'; then
  echo "Unexpected browser runtime dependency in invid-watch for Windows" >&2
  exit 1
fi
grep -Fxq webview2-com <<<"$windows" || { echo "invid-watch lacks WebView2 on Windows" >&2; exit 1; }
echo "Watch together player dependency check passed"
