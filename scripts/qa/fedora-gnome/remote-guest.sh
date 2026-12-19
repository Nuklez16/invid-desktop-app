#!/usr/bin/env bash
set -euo pipefail
export XDG_RUNTIME_DIR=/run/user/1000
export DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus
export WAYLAND_DISPLAY=wayland-0 XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=GNOME MOZ_ENABLE_WAYLAND=1
unset DISPLAY WAYLAND_DEBUG
nohup /usr/bin/invid-desktop-app > /home/qa/interactive-app-private.log 2>&1 < /dev/null &
nohup firefox --new-window 'https://invid.au/mobile/auth/login' 'https://updates.invid.au/linux-x64/latest.json' > /home/qa/interactive-browser-private.log 2>&1 < /dev/null &
