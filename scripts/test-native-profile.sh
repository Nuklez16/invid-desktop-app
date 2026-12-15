#!/usr/bin/env bash
# Run the native development shell with a private keyring and virtual display.
set -euo pipefail
cd "$(dirname "$0")/../native"
cargo build --locked -p invid-core --example seed_profile
if [[ -n ${INVID_TEST_SHELL:-} ]]; then
  [[ $INVID_TEST_SHELL == /* && -x $INVID_TEST_SHELL ]]
else
  cargo build --locked -p invid-shell --bin invid-shell
fi
umask 077
root=$(mktemp -d)
cleanup() {
  # The D-Bus document portal may still be releasing its FUSE mount.
  for _ in {1..100}; do
    if ! mountpoint -q "$root/run/doc" && ! grep -Fq " $root/run/doc " /proc/self/mountinfo; then
      find "$root" -xdev -depth -delete 2>/dev/null || continue
      return
    fi
    sleep 0.1
  done
  echo "Portal still mounted under $root. Preserving the temporary directory." >&2
  exit 1
}
trap cleanup EXIT
mkdir -m 700 "$root/home" "$root/run"
unset WAYLAND_DISPLAY GNOME_KEYRING_CONTROL
export HOME="$root/home" XDG_RUNTIME_DIR="$root/run" XDG_DATA_HOME="$root/home/data"
export XDG_CONFIG_HOME="$root/home/config" XDG_CACHE_HOME="$root/home/cache"
export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json
xvfb-run -a dbus-run-session -- bash -eu -o pipefail <<'TEST'
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets >/dev/null
profile="$HOME/profile"
app=${INVID_TEST_SHELL:-${CARGO_TARGET_DIR:-target}/debug/invid-shell}
mkdir -m 700 "$HOME/empty"
if timeout 10 "$app" "$HOME/empty" 2>"$HOME/missing"; then exit 1; fi
grep -q 'Cannot open the protected profile' "$HOME/missing"
"${CARGO_TARGET_DIR:-target}/debug/examples/seed_profile" "$profile"
start() {
  local label="$1"
  shift
  "$app" "$@" &
  pid=$!
  id=$(timeout 30 xdotool search --all --sync --onlyvisible --pid "$pid" --name '^Invid$' | head -1)
  # A mapped window may still be blank while Vulkan starts. Require two
  # consecutive non-blank, identical paints before comparing across launches.
  local image="target/profile-$label.png" previous="$HOME/$label.png" painted=0
  for _ in {1..80}; do
    sleep 0.25
    kill -0 "$pid"
    import -window "$id" "$image"
    if (( $(identify -format '%k' "$image") > 2 )); then
      if (( painted )) && compare -metric AE "$previous" "$image" null: 2>/dev/null; then
        return 0
      fi
      cp "$image" "$previous"
      painted=1
    else
      painted=0
    fi
  done
  echo "Timed out waiting for stable content in $label" >&2
  return 1
}
stop_shell() {
  if [[ -n ${pid:-} ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
}
trap stop_shell EXIT
# A new user must request profile creation explicitly.
"$app" &
pid=$!
id=$(timeout 30 xdotool search --all --sync --onlyvisible --pid "$pid" --name '^Set up Invid$' | head -1)
sleep 0.5
xdotool windowfocus "$id" key Return
sleep 0.3
test ! -e "$XDG_DATA_HOME/au.invid.desktop"
xdotool key ctrl+Return
timeout 30 xdotool search --all --sync --onlyvisible --pid "$pid" --name '^Invid$' >/dev/null
stop_shell
unset pid
start fresh
fresh="$XDG_DATA_HOME/au.invid.desktop"
test -s "$fresh/native-first-run-v1.sealed"
test ! -e "$fresh/handoff-v1.sealed"
stop_shell
unset pid
if timeout 10 "$app" --first-install 2>"$HOME/refused"; then exit 1; fi
grep -q 'Existing data detected' "$HOME/refused"
start returning
compare -metric AE target/profile-fresh.png target/profile-returning.png null:
width=$(xdotool getwindowgeometry --shell "$id" | sed -n 's/^WIDTH=//p')
# Signed out, the window shows the sign-in card; Ctrl+2 opens the legacy
# voice panel. Its Settings sit under the 64px title bar.
xdotool windowfocus "$id" key ctrl+2
sleep 0.4
xdotool mousemove --window "$id" "$((width - 42))" 92 click 1
sleep 0.4
xdotool key End Return
entry="$XDG_CONFIG_HOME/autostart/Invid Desktop.desktop"
for _ in {1..20}; do
  [[ ! -f "$entry" ]] || break
  sleep 0.1
done
grep -q '^Exec=.* --hidden$' "$entry"
xdotool key Return
for _ in {1..20}; do
  [[ -f "$entry" ]] || break
  sleep 0.1
done
test ! -e "$entry"
# Exercise every settings section, then verify the two Away controls.
for section in appearance sound shortcuts security away diagnostics; do
  xdotool key Tab
  sleep 0.35
  import -window "$id" "target/profile-$section.png"
  if [[ $section == away ]]; then
    xdotool key Return m
    sleep 0.3
    grep -q '"autoAwayMinutes":15' "$fresh/native-away-v1.json"
    grep -q '"awayMutes":true' "$fresh/native-away-v1.json"
  fi
done
xdotool key shift+Tab m
sleep 0.3
grep -q '"awayMutes":false' "$fresh/native-away-v1.json"
# Move among controls in both directions and activate the focused section.
xdotool key F6
sleep 0.3
import -window "$id" target/profile-control-back.png
xdotool key Tab
sleep 0.3
import -window "$id" target/profile-control-audio.png
if compare -metric AE target/profile-control-back.png target/profile-control-audio.png null:; then exit 1; fi
xdotool key shift+Tab
sleep 0.3
import -window "$id" target/profile-control-back-again.png
compare -metric AE target/profile-control-back.png target/profile-control-back-again.png null:
xdotool key Tab
sleep 0.3
xdotool key space
sleep 0.3
# Escape returns to the panel. Reverse traversal from it reaches the final
# audio row and must scroll it into view, even if it began below the fold.
xdotool key Escape
sleep 0.3
xdotool key shift+F6
sleep 0.3
xdotool key Return
for _ in {1..20}; do
  [[ ! -f "$entry" ]] || break
  sleep 0.1
done
grep -q '^Exec=.* --hidden$' "$entry"
xdotool key space
for _ in {1..20}; do
  [[ -f "$entry" ]] || break
  sleep 0.1
done
test ! -e "$entry"
# Ctrl+1 returns to the sign-in card with the keyboard in its username.
# Tab must give the keyboard to the password; nothing is submitted.
xdotool key Escape Escape ctrl+1
sleep 0.3
xdotool type fixture
xdotool key Tab
sleep 0.3
import -window "$id" target/profile-focus-password-empty.png
xdotool type example-password
sleep 0.3
import -window "$id" target/profile-focus-password-typed.png
if compare -metric AE target/profile-focus-password-empty.png target/profile-focus-password-typed.png null:; then exit 1; fi
stop_shell
unset pid
"$app" --hidden &
pid=$!
sleep 1
kill -0 "$pid"
timeout 10 "$app" --hidden
if xdotool search --all --onlyvisible --pid "$pid" --name '^Invid$'; then exit 1; fi
timeout 10 "$app"
timeout 30 xdotool search --all --sync --onlyvisible --pid "$pid" --name '^Invid$' >/dev/null
kill -0 "$pid"
test ! -e "$fresh/native-activate-v1.request"
stop_shell
unset pid
# Emulate another OS account with a legacy profile in the standard location.
export XDG_DATA_HOME="$HOME/legacy-data"
mkdir -m 700 "$XDG_DATA_HOME"
# An existing legacy root must only offer recovery, even without the handoff.
mkdir -m 700 "$XDG_CONFIG_HOME/au.invid.desktop"
"$app" 2>"$HOME/no-handoff" &
pid=$!
id=$(timeout 30 xdotool search --all --sync --onlyvisible --pid "$pid" --name '^Reopen Invid$' | head -1)
sleep 0.5
xdotool windowfocus "$id" key Return
sleep 0.5
kill -0 "$pid"
grep -q 'Cannot open the protected profile' "$HOME/no-handoff"
test ! -e "$XDG_DATA_HOME/au.invid.desktop"
mv "$profile" "$XDG_DATA_HOME/au.invid.desktop"
profile="$XDG_DATA_HOME/au.invid.desktop"
xdotool key Return
timeout 30 xdotool search --all --sync --onlyvisible --pid "$pid" --name '^Invid$' >/dev/null
cmp "$profile/handoff-v1.sealed" "$profile/native-profile-v1.sealed"
stop_shell
unset pid
start first
cmp "$profile/handoff-v1.sealed" "$profile/native-profile-v1.sealed"
timeout 10 "$app" "$profile"
kill -0 "$pid"
test ! -e "$profile/native-activate-v1.request"
test "$(xdotool search --all --onlyvisible --pid "$pid" --name '^Invid$')" = "$id"
kill -KILL "$pid"
wait "$pid" 2>/dev/null || [[ $? == 137 ]]
unset pid
mv "$profile/handoff-v1.sealed" "$HOME/original"
start reopened
cmp "$HOME/original" "$profile/native-profile-v1.sealed"
compare -metric AE target/profile-first.png target/profile-reopened.png null:
if [[ -n ${INVID_TEST_LOOPBACK_PIN:-} ]]; then
  xdotool windowfocus "$id" key Tab
  sleep 0.4
  import -window "$id" target/profile-focus.png
  if compare -metric AE target/profile-focus.png target/profile-reopened.png null:; then exit 1; fi
  xdotool key Return
  sleep 2
  kill -0 "$pid"
  import -window "$id" target/profile-keyboard.png
  if compare -metric AE target/profile-focus.png target/profile-keyboard.png null:; then exit 1; fi
  # This handoff has no account. Both registration actions must report
  # the missing sign-in without creating a new device or session.
  xdotool key ctrl+Return
  sleep 1
  import -window "$id" target/profile-no-account.png
  if compare -metric AE target/profile-no-account.png target/profile-keyboard.png null:; then exit 1; fi
  test ! -e "$profile/native-session-v1.sealed"
  stop_shell
  unset pid
  start pointer
  xdotool windowfocus "$id" mousemove --window "$id" 65 212 click 1
  xdotool mousemove --window "$id" 240 444
  sleep 2
  kill -0 "$pid"
  import -window "$id" target/profile-pointer-result.png
  compare -metric AE target/profile-keyboard.png target/profile-pointer-result.png null:
  xdotool mousemove --window "$id" 85 556 click 1
  xdotool mousemove --window "$id" 240 444
  sleep 1
  import -window "$id" target/profile-no-account-click.png
  compare -metric AE target/profile-no-account.png target/profile-no-account-click.png null:
  test ! -e "$profile/native-session-v1.sealed"
  xdotool key ctrl+l
  sleep 0.4
  xdotool type --delay 50 fixture
  sleep 0.3
  import -window "$id" target/profile-username.png
  xdotool key Return
  sleep 0.4
  import -window "$id" target/profile-empty-secret.png
  xdotool type --delay 50 banana
  sleep 0.3
  import -window "$id" target/profile-masked.png
  if compare -metric AE target/profile-empty-secret.png target/profile-masked.png null:; then exit 1; fi
  xdotool key ctrl+a
  xdotool type --delay 50 cherry
  sleep 0.3
  import -window "$id" target/profile-masked-other.png
  compare -metric AE target/profile-masked.png target/profile-masked-other.png null:
  xdotool key Escape
  test ! -e "$profile/native-session-v1.sealed"
fi
echo "Explicit setup, protected recovery, native import, activation, hidden launch, keyboard traversal, autostart setting and restart after process termination passed."
TEST
