#!/usr/bin/env bash
# Screen share tiles on Linux (`--smoke-test=video`, src-tauri/src/smoke.rs):
# the app fetches Cisco's codec, draws a magenta tile over a button, and this
# checks the screen shows magenta there, then clicks it: the app passes when
# the click reaches the page through the tile.
#
#   scripts/smoke-linux-video.sh /usr/bin/invid-desktop-app
#
# Needs: xvfb-run, xdotool, ImageMagick (import), network to Cisco.
# SMOKE_SCREENSHOT=file.png also keeps a picture of the window.
set -euo pipefail

app=${1:?usage: smoke-linux-video.sh <binary or AppImage>}

if [ -z "${SMOKE_IN_XVFB:-}" ]; then
  export HOME
  HOME=$(mktemp -d)
  trap 'rm -rf "$HOME"' EXIT
  SMOKE_IN_XVFB=1 xvfb-run -a -s "-screen 0 1280x800x24" dbus-run-session -- "$0" "$@"
  exit
fi

case "$app" in
  *.AppImage) [ -x "$app" ] || chmod +x "$app"
    # Its own place to unpack: another user's run may have left /tmp's.
    export APPIMAGE_EXTRACT_AND_RUN=1 TMPDIR; TMPDIR=$(mktemp -d) ;;
esac
"$app" --smoke-test=video &
pid=$!
window=""
for _ in $(seq 150); do
  window=$(xdotool search --name "Invid smoke: click the tile" 2>/dev/null | head -1) && [ -n "$window" ] && break
  kill -0 "$pid" 2>/dev/null || break
  sleep 0.2
done
if [ -z "$window" ]; then
  echo "the tile never came up"
  wait "$pid" || exit $?
  exit 1
fi
sleep 0.5
# The button is at 40,160 and 240×120 in the page; look at its middle.
eval "$(xdotool getwindowgeometry --shell "$window")"
colour=$(import -window root -crop "1x1+$((X + 160))+$((Y + 220))" -depth 8 txt:- | grep -oE '#[0-9A-F]{6}' | head -1)
echo "Middle of the tile: $colour"
# SMOKE_SCREENSHOT=file.png keeps a picture of the window, to look at.
if [ -n "${SMOKE_SCREENSHOT:-}" ]; then import -window "$window" "$SMOKE_SCREENSHOT"; fi
if [ "$colour" != "#FF00FF" ]; then
  echo "the tile isn't drawn over the page"
  kill "$pid"
  exit 1
fi
xdotool mousemove --window "$window" 160 220 click 1
wait "$pid"
