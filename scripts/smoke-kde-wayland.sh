#!/usr/bin/env bash
# Screen sharing and the Watch together player in a private headless KDE
# Plasma Wayland session (KWin, xdg-desktop-portal-kde, PipeWire):
#
#   cargo build --locked -p invid-capture --example portal_probe   # in native/
#   cargo build --locked -p invid-watch-player                     # optional
#   scripts/smoke-kde-wayland.sh native/target/debug/examples/portal_probe [native/target/debug/invid-watch]
#
# 1. The capture probe shares the screen through KDE's portal and needs a
#    white and a black picture from KWin. KDE's screen picker is a dialog
#    nobody can answer here, so the choice (the screen at 0,0) is stored
#    beforehand as a restore token, which the capture reads from
#    INVID_SCREENCAST_RESTORE_TOKEN.
# 2. With invid-watch given, the player plays a YouTube video and the
#    check needs its window mapped and its picture not black (network).
#
# Exits 77 when this machine has no KDE Wayland session to give: no
# kwin_wayland, no xdg-desktop-portal-kde, no Qt Wayland platform plugin
# (qt6-wayland) or no KWin screencast plugin (kwin-common). Packages
# unpacked elsewhere can stand in: KDE_EXTRA=<dir>/usr/lib/x86_64-linux-gnu.
# SMOKE_SHOTS=<dir> keeps the screenshots; SMOKE_LOGS=<dir> the logs.
#
# Needs: kwin_wayland, xdg-desktop-portal, xdg-desktop-portal-kde, pipewire,
# wireplumber, foot, busctl, gdbus, python3 with PIL; a GPU render node.
set -euo pipefail

probe=${1:?usage: smoke-kde-wayland.sh <portal_probe> [invid-watch]}
player=${2:-}
libdir=/usr/lib/x86_64-linux-gnu
portal_kde=$libdir/libexec/xdg-desktop-portal-kde

skip() { echo "No KDE Wayland session here: $1"; exit 77; }
if [ -z "${SMOKE_IN_SESSION:-}" ]; then
  command -v kwin_wayland >/dev/null || skip "kwin_wayland is missing"
  [ -x "$portal_kde" ] || skip "xdg-desktop-portal-kde is missing"
  plugins=("$libdir/qt6/plugins" ${KDE_EXTRA:+"$KDE_EXTRA/qt6/plugins"})
  found() { for dir in "${plugins[@]}"; do [ -e "$dir/$1" ] && return; done; return 1; }
  found platforms/libqwayland-generic.so || skip "Qt's Wayland platform plugin (qt6-wayland) is missing"
  found kwin/plugins/screencast.so || skip "KWin's screencast plugin (kwin-common) is missing"
  for tool in foot busctl gdbus pipewire wireplumber; do command -v $tool >/dev/null || skip "$tool is missing"; done
  python3 -c 'import PIL' 2>/dev/null || skip "python3's PIL is missing"
  export XDG_RUNTIME_DIR HOME XDG_CONFIG_HOME
  XDG_RUNTIME_DIR=$(mktemp -d)
  chmod 700 "$XDG_RUNTIME_DIR"
  HOME="$XDG_RUNTIME_DIR/home"
  XDG_CONFIG_HOME="$HOME/.config"
  mkdir -p "$XDG_CONFIG_HOME/xdg-desktop-portal"
  printf '[preferred]\ndefault=kde\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal/kde-portals.conf"
  # Before the bus starts, so the portal it starts sees a KDE session.
  export XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland KDE_FULL_SESSION=true WAYLAND_DISPLAY=smoke-kde
  [ -n "${KDE_EXTRA:-}" ] && export QT_PLUGIN_PATH="$KDE_EXTRA/qt6/plugins:$libdir/qt6/plugins"
  trap 'fusermount3 -u "$XDG_RUNTIME_DIR/doc" 2>/dev/null || true; rm -rf "$XDG_RUNTIME_DIR" 2>/dev/null || true' EXIT
  SMOKE_IN_SESSION=1 dbus-run-session -- "$0" "$@"
  exit
fi

pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; [ -n "${SMOKE_LOGS:-}" ] && cp "$XDG_RUNTIME_DIR"/*.log "$SMOKE_LOGS"/ 2>/dev/null || true' EXIT
pipewire >"$XDG_RUNTIME_DIR/pipewire.log" 2>&1 & pids+=($!)
for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/pipewire-0" ] && break; sleep 0.1; done
[ -S "$XDG_RUNTIME_DIR/pipewire-0" ] || { echo "No private PipeWire socket." >&2; exit 1; }
wireplumber >"$XDG_RUNTIME_DIR/wireplumber.log" 2>&1 & pids+=($!)

# Screenshots without asking (ScreenShot2), and the fake input and
# scripting a check needs, are allowed only in this private KWin.
KWIN_SCREENSHOT_NO_PERMISSION_CHECKS=1 KWIN_WAYLAND_NO_PERMISSION_CHECKS=1 \
  kwin_wayland --virtual --width 1920 --height 1080 --socket "$WAYLAND_DISPLAY" --no-lockscreen --no-global-shortcuts \
  >"$XDG_RUNTIME_DIR/kwin.log" 2>&1 & pids+=($!)
for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ] && break; sleep 0.1; done
[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ] || { tail -20 "$XDG_RUNTIME_DIR/kwin.log"; exit 77; }
dbus-update-activation-environment WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_CONFIG_HOME KDE_FULL_SESSION ${QT_PLUGIN_PATH:+QT_PLUGIN_PATH} 2>/dev/null || true
QT_QPA_PLATFORM=wayland LD_LIBRARY_PATH=${KDE_EXTRA:-} QT_LOGGING_RULES='xdp-kde*=true' "$portal_kde" \
  >"$XDG_RUNTIME_DIR/portal-kde.log" 2>&1 & pids+=($!)
gdbus wait --session --timeout 20 org.freedesktop.impl.portal.desktop.kde

# The screen chosen in KDE's picker, as the portal would have saved it:
# (session "KDE", version 1, the payload {"outputs": ["0x0"]} in Qt's
# QDataStream form) for the app ID a host program has ("").
token=$(python3 - <<'PY'
import struct, subprocess, uuid
def qstring(s):
    b = s.encode("utf-16-be"); return struct.pack(">I", len(b)) + b
def qvariant(kind, body): return struct.pack(">IB", kind, 0) + body
payload = struct.pack(">I", 1) + qstring("outputs") + qvariant(9, struct.pack(">I", 1) + qvariant(10, qstring("0x0")))
token = str(uuid.uuid4())
data = "<('KDE', uint32 1, <@ay [%s]>)>" % ", ".join("byte 0x%02x" % b for b in payload)
subprocess.run(["gdbus", "call", "--session", "-d", "org.freedesktop.impl.portal.PermissionStore",
    "-o", "/org/freedesktop/impl/portal/PermissionStore", "-m", "org.freedesktop.impl.portal.PermissionStore.Set",
    "screencast", "true", token, "{'': ['yes'], 'au.invid.desktop': ['yes']}", data], check=True, stdout=subprocess.DEVNULL)
print(token)
PY
)

echo "--- screen share through KDE's portal"
INVID_SCREENCAST_RESTORE_TOKEN=$token timeout 90 "$probe" || {
  status=$?
  echo "--- kwin"; tail -20 "$XDG_RUNTIME_DIR/kwin.log"
  echo "--- xdg-desktop-portal-kde"; tail -30 "$XDG_RUNTIME_DIR/portal-kde.log"
  exit $status
}

[ -n "$player" ] || exit 0
echo "--- Watch together player"
shots=${SMOKE_SHOTS:-$XDG_RUNTIME_DIR}
fifo=$XDG_RUNTIME_DIR/player.in
mkfifo "$fifo"
# As the app starts it in a Wayland session (invid_watch::linux).
WEBKIT_DISABLE_DMABUF_RENDERER=1 "$player" --title "Watch together" <"$fifo" >"$XDG_RUNTIME_DIR/player.out" 2>"$XDG_RUNTIME_DIR/player.log" & pids+=($!)
exec 7>"$fifo"
sleep 3
echo '{"load":{"provider":"youtube","mediaId":"M7lc1UVf-VE","url":"https://www.youtube.com/watch?v=M7lc1UVf-VE","startMs":0,"playing":true}}' >&7
sleep 20
python3 - "$shots/kde-player.png" <<'PY'
import os, re, subprocess, sys, tempfile
from PIL import Image, ImageStat
with tempfile.TemporaryFile(dir=os.environ["XDG_RUNTIME_DIR"]) as raw:
    reply = subprocess.run(["busctl", "--address=" + os.environ["DBUS_SESSION_BUS_ADDRESS"], "call", "org.kde.KWin",
        "/org/kde/KWin/ScreenShot2", "org.kde.KWin.ScreenShot2", "CaptureWorkspace", "a{sv}h", "0", "3"],
        pass_fds=(3,), preexec_fn=lambda: os.dup2(raw.fileno(), 3), stdout=subprocess.PIPE, text=True, check=True).stdout
    import time; time.sleep(0.5)
    meta = dict(re.findall(r'"(\w+)" \w+ "?([^" ]+)"?', reply))
    raw.seek(0)
    image = Image.frombytes("RGBA", (int(meta["width"]), int(meta["height"])), raw.read(), "raw", "BGRA", int(meta["stride"])).convert("RGB")
image.save(sys.argv[1])
# The player's 960x540 window, centred on the 1920x1080 screen.
spread = ImageStat.Stat(image.convert("L").crop((480, 270, 1440, 810))).stddev[0]
print(f"Screenshot {sys.argv[1]}: the player's picture varies by {spread:.0f}.")
sys.exit(0 if spread > 20 else 1)
PY
grep -q '"playing":true,"time":[1-9]' "$XDG_RUNTIME_DIR/player.out" || { echo "The player didn't play."; tail -5 "$XDG_RUNTIME_DIR/player.out"; exit 1; }
echo "The player plays, and its window shows a picture."
