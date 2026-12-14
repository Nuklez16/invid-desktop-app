#!/usr/bin/env bash
# Starts Invid Desktop with --smoke-test (src-tauri/src/smoke.rs) under Xvfb,
# and exits with its result: 0 when it drew text and emoji, otherwise not.
#
#   scripts/smoke-linux.sh /usr/bin/invid-desktop-app
#   scripts/smoke-linux.sh ./Invid.Desktop_0.6.8_amd64.AppImage
#
# For the test to mean something, the system's emoji font should be a COLRv1
# one (scripts/install-colrv1-emoji.sh), as on the systems where 0.6.5
# crashed. INVID_SYSTEM_COLOUR_FONTS=1 turns the app's guard off (fonts.rs),
# to see the crash it prevents.
set -euo pipefail

app=${1:?usage: smoke-linux.sh <binary or AppImage>}

# A display of its own, unless one is given.
if [ -z "${DISPLAY:-}" ] && [ -z "${SMOKE_IN_XVFB:-}" ]; then
  SMOKE_IN_XVFB=1 exec xvfb-run -a -s "-screen 0 1280x800x24" "$0" "$@"
fi

echo "Emoji font fontconfig offers: $(fc-match 'emoji:charset=1f600' family file color)"
case "$app" in
  # No FUSE needed: the AppImage unpacks itself to a temporary folder.
  *.AppImage) [ -x "$app" ] || chmod +x "$app"
    # Its own place to unpack: another user's run may have left /tmp's.
    export APPIMAGE_EXTRACT_AND_RUN=1 TMPDIR; TMPDIR=$(mktemp -d) ;;
esac
# The app quits on its own (60 s at most); this catches a hang before it starts.
timeout 120 dbus-run-session -- "$app" --smoke-test
