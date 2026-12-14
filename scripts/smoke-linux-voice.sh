#!/usr/bin/env bash
# Linux voice from inside the app (`--smoke-test=voice`, src-tauri/src/smoke.rs):
# starts a private D-Bus session with an unlocked GNOME Keyring and PipeWire
# (with its PulseAudio server) on virtual devices, then the app under Xvfb.
#
#   scripts/smoke-linux-voice.sh /usr/bin/invid-desktop-app
#   scripts/smoke-linux-voice.sh ./Invid.Desktop_0.7.0_amd64.AppImage
#
# Needs: xvfb-run, dbus-run-session, gnome-keyring, pipewire, pipewire-pulse,
# wireplumber, pactl.
set -euo pipefail

app=${1:?usage: smoke-linux-voice.sh <binary or AppImage>}
here=$(cd "$(dirname "$0")" && pwd)

if [ -z "${SMOKE_IN_SESSION:-}" ]; then
  export XDG_RUNTIME_DIR
  XDG_RUNTIME_DIR=$(mktemp -d)
  chmod 700 "$XDG_RUNTIME_DIR"
  # A home of its own too: a fresh keyring and app data, nothing of yours.
  export HOME="$XDG_RUNTIME_DIR/home"
  mkdir -p "$HOME"
  trap 'fusermount3 -u "$XDG_RUNTIME_DIR/doc" 2>/dev/null || true; rm -rf "$XDG_RUNTIME_DIR" 2>/dev/null || true' EXIT
  SMOKE_IN_SESSION=1 dbus-run-session -- "$0" "$@"
  exit
fi

# The keyring, unlocked with a throwaway password, as a desktop sign-in does.
echo -n smoke | gnome-keyring-daemon --unlock --components=secrets >/dev/null
pipewire & wireplumber & pipewire-pulse &
trap 'kill $(jobs -p) 2>/dev/null || true' EXIT
for _ in $(seq 50); do pactl info >/dev/null 2>&1 && break; sleep 0.2; done
pactl info | grep -E "^Server Name"
pactl load-module module-null-sink sink_name=smoke_speakers sink_properties=device.description=Smoke-Speakers >/dev/null
pactl load-module module-null-sink media.class=Audio/Source/Virtual sink_name=smoke_mic channel_map=mono sink_properties=device.description=Smoke-Mic >/dev/null
pactl set-default-sink smoke_speakers
pactl set-default-source smoke_mic

case "$app" in
  *.AppImage) [ -x "$app" ] || chmod +x "$app"
    # Its own place to unpack: another user's run may have left /tmp's.
    export APPIMAGE_EXTRACT_AND_RUN=1 TMPDIR; TMPDIR=$(mktemp -d) ;;
esac
timeout 150 xvfb-run -a -s "-screen 0 1280x800x24" "$app" --smoke-test=voice
