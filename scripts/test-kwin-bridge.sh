#!/bin/bash
# Run as an unprivileged account in a disposable Fedora guest only.
# KWin uses a virtual display. No physical inputs or portal permissions needed.
set -euo pipefail
[[ $EUID != 0 && ${container:-} == systemd-nspawn ]]
app=$(realpath "${1:?Installed desktop binary or AppImage required}")
if [[ -z ${INVID_KWIN_GUEST:-} ]]; then
  export XDG_RUNTIME_DIR=$(mktemp -d)
  export HOME="$XDG_RUNTIME_DIR/home" INVID_KWIN_GUEST=1
  mkdir -m 700 "$HOME"
  exec dbus-run-session -- "$0" "$app"
fi
unset DISPLAY
export XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland GDK_BACKEND=wayland
export WAYLAND_DISPLAY=wayland-invid APPIMAGE_EXTRACT_AND_RUN=1
trap 'kill $(jobs -p) 2>/dev/null || true' EXIT
kwin_wayland --virtual --width 1280 --height 800 --socket "$WAYLAND_DISPLAY" &
for i in {1..100}; do [[ -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY ]] && break; sleep .1; done
test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
dbus-update-activation-environment WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets >/dev/null
pipewire &
for i in {1..100}; do [[ -S $XDG_RUNTIME_DIR/pipewire-0 ]] && break; sleep .1; done
wireplumber &
pipewire-pulse &
for i in {1..100}; do pactl info >/dev/null 2>&1 && break; sleep .1; done
pactl load-module module-null-sink sink_name=smoke_speakers sink_properties=device.description=Smoke-Speakers
pactl load-module module-null-sink media.class=Audio/Source/Virtual sink_name=smoke_mic channel_map=mono sink_properties=device.description=Smoke-Mic
pactl set-default-sink smoke_speakers
pactl set-default-source smoke_mic
timeout 120 "$app" --smoke-test
timeout 150 "$app" --smoke-test=voice
