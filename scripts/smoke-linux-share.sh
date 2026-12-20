#!/usr/bin/env bash
# Screen sharing on Linux in a private headless Wayland desktop (sway) with its
# ScreenCast portal (xdg-desktop-portal-wlr) and PipeWire, with a tone playing
# from another app. Runs the given program (passing --smoke-test=share, which
# the native probe ignores) and fails if it does. Used for the native capture
# probe:
#
#   cargo build --locked -p invid-capture --example portal_probe   # in native/
#   scripts/smoke-linux-share.sh "$PWD/native/target/debug/examples/portal_probe"
#
# Exits 77 when sway can't start here (it needs a GPU render node).
#
# Needs: sway, xdg-desktop-portal, xdg-desktop-portal-wlr, pipewire,
# pipewire-pulse, wireplumber, pactl, paplay, python3; network to Cisco.
set -euo pipefail

app=${1:?usage: smoke-linux-share.sh <binary or AppImage>}

if [ -z "${SMOKE_IN_SESSION:-}" ]; then
  export XDG_RUNTIME_DIR HOME XDG_CONFIG_HOME
  XDG_RUNTIME_DIR=$(mktemp -d)
  chmod 700 "$XDG_RUNTIME_DIR"
  HOME="$XDG_RUNTIME_DIR/home"
  XDG_CONFIG_HOME="$HOME/.config"
  mkdir -p "$XDG_CONFIG_HOME/xdg-desktop-portal-wlr" "$XDG_CONFIG_HOME/xdg-desktop-portal"
  # Share the one headless screen without asking.
  printf '[screencast]\nchooser_type=none\noutput_name=HEADLESS-1\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal-wlr/config"
  printf '[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.ScreenCast=wlr\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal/sway-portals.conf"
  trap 'fusermount3 -u "$XDG_RUNTIME_DIR/doc" 2>/dev/null || true; rm -rf "$XDG_RUNTIME_DIR" 2>/dev/null || true' EXIT
  SMOKE_IN_SESSION=1 dbus-run-session -- "$0" "$@"
  exit
fi

pids=()
# SMOKE_LOGS=<dir> keeps the desktop's and portal's logs.
trap 'kill "${pids[@]}" 2>/dev/null || true; [ -n "${SMOKE_LOGS:-}" ] && cp "$XDG_RUNTIME_DIR"/*.log "$SMOKE_LOGS"/ 2>/dev/null || true' EXIT
pipewire & pids+=($!)
# On a cold start the session manager may exit before PipeWire binds.
for _ in $(seq 100); do
  [ -S "$XDG_RUNTIME_DIR/pipewire-0" ] && break
  sleep 0.1
done
[ -S "$XDG_RUNTIME_DIR/pipewire-0" ] || { echo "No private PipeWire socket." >&2; exit 1; }
wireplumber & pids+=($!)
pipewire-pulse & pids+=($!)
# The sound server answers before PipeWire is ready for new sinks: retry.
for _ in $(seq 50); do
  pactl list short sinks 2>/dev/null | grep -q smoke_speakers ||
    pactl load-module module-null-sink sink_name=smoke_speakers >/dev/null 2>&1 || true
  pactl set-default-sink smoke_speakers 2>/dev/null && break
  sleep 0.2
done

pactl set-default-sink smoke_speakers

# A headless Wayland desktop, one 1280×720 screen, a clock that changes.
export XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland
printf 'output HEADLESS-1 resolution 1280x720\n' > "$XDG_RUNTIME_DIR/sway.conf"
# GL, on the GPU's render node (or Mesa's software rendering through it):
# with wlroots' pixman renderer the portal's screen copy gets no format.
started=
for renderer in ${SMOKE_RENDERER:-gles2}; do
  WLR_BACKENDS=headless WLR_RENDERER=$renderer WLR_LIBINPUT_NO_DEVICES=1 sway -c "$XDG_RUNTIME_DIR/sway.conf" >"$XDG_RUNTIME_DIR/sway.log" 2>&1 & sway=$!
  for _ in $(seq 50); do ls "$XDG_RUNTIME_DIR"/wayland-* >/dev/null 2>&1 && { started=$renderer; break; }; kill -0 $sway 2>/dev/null || break; sleep 0.2; done
  [ -n "$started" ] && { pids+=($sway); break; }
  kill $sway 2>/dev/null || true
  echo "sway didn't start with the $renderer renderer:"; tail -20 "$XDG_RUNTIME_DIR/sway.log"
done
# 77: this machine can't run the desktop the check needs (no usable GPU
# render node), which says nothing about the app.
[ -n "$started" ] || { echo "No Wayland desktop for the share check."; exit 77; }
echo "sway started with the $started renderer"
export WAYLAND_DISPLAY
WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -1)")
dbus-update-activation-environment WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_CONFIG_HOME 2>/dev/null || true
/usr/libexec/xdg-desktop-portal-wlr -l DEBUG >"$XDG_RUNTIME_DIR/portal-wlr.log" 2>&1 & pids+=($!)
sleep 1

# Another app's sound: a 440 Hz tone from paplay, looped.
python3 - "$XDG_RUNTIME_DIR/tone.wav" <<'PY'
import math, struct, sys, wave
with wave.open(sys.argv[1], "wb") as out:
    out.setnchannels(2); out.setsampwidth(2); out.setframerate(48000)
    out.writeframes(b"".join(struct.pack("<hh", s, s) for s in (int(12000 * math.sin(2 * math.pi * 440 * i / 48000)) for i in range(48000 * 2))))
PY
(while true; do paplay "$XDG_RUNTIME_DIR/tone.wav"; done) & pids+=($!)
sleep 1

case "$app" in
  *.AppImage) [ -x "$app" ] || chmod +x "$app"
    # Its own place to unpack: another user's run may have left /tmp's.
    export APPIMAGE_EXTRACT_AND_RUN=1 TMPDIR; TMPDIR=$(mktemp -d) ;;
esac
GDK_BACKEND=wayland timeout 150 "$app" --smoke-test=share || {
  status=$?
  echo "--- sway"; tail -20 "$XDG_RUNTIME_DIR/sway.log"
  echo "--- xdg-desktop-portal-wlr"; tail -30 "$XDG_RUNTIME_DIR/portal-wlr.log"
  exit $status
}
