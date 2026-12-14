#!/usr/bin/env bash
# Installs Google's COLRv1 Noto Color Emoji as a system font, so the smoke
# test (smoke-linux.sh) draws emoji the way current Fedora, Arch and newer
# Ubuntu do. WebKitGTK builds whose Skia can't draw COLRv1 stop at the first
# emoji; the 0.6.5 AppImage did. Pinned by release and checksum. Run as root.
set -euo pipefail

release=v2026-09-24-unicode18_0
sha256=b8e25ea68db82f9e4d0aee921f4420be2be39887bd5c893a2ad98710531f9d0c
url="https://raw.githubusercontent.com/googlefonts/noto-emoji/$release/2D/fonts/Noto-COLRv1.ttf"
target=/usr/local/share/fonts/noto-colrv1/Noto-COLRv1.ttf

download=$(mktemp)
trap 'rm -f "$download"' EXIT
curl -fsSL --retry 3 -o "$download" "$url"
echo "$sha256  $download" | sha256sum -c -
install -D -m 644 "$download" "$target"
fc-cache -f
fc-match 'emoji:charset=1f600' family file color
