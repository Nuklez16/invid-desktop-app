#!/usr/bin/env bash
# Inspect a real AccessKit tree, including controls that have no visible text nodes.
set -euo pipefail
cd "$(dirname "$0")/../native"
# Keep RUSTFLAGS and LD_LIBRARY_PATH when already set (a worktree building
# into a shared target folder), so the build is not redone with other flags.
export LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-$PWD/target/local-lib}"
export RUSTFLAGS="${RUSTFLAGS:--L $PWD/target/local-lib}"
cargo build --locked -p invid-shell --bin invid-shell
export INVID_TEST_APP="${CARGO_TARGET_DIR:-$PWD/target}/debug/invid-shell"
scratch=$(mktemp -d)
cleanup() {
  # Allow the private document portal to finish unmounting its FUSE filesystem.
  for _ in {1..100}; do
    if ! grep -Fq " $scratch/run/doc " /proc/self/mountinfo && find "$scratch" -xdev -depth -delete 2>/dev/null; then
      return
    fi
    sleep 0.1
  done
  echo "Could not clean the isolated accessibility test at $scratch." >&2
  exit 1
}
trap cleanup EXIT
export HOME="$scratch/home" XDG_RUNTIME_DIR="$scratch/run"
export XDG_CONFIG_HOME="$HOME/config" XDG_DATA_HOME="$HOME/data" XDG_CACHE_HOME="$HOME/cache"
mkdir -m700 "$HOME" "$XDG_RUNTIME_DIR"
unset WAYLAND_DISPLAY GNOME_KEYRING_CONTROL
export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json
export INVID_ATSPI_LIBEXEC="${INVID_ATSPI_LIBEXEC:-/usr/libexec}"
xvfb-run -a dbus-run-session -- bash -eu -o pipefail <<'TEST'
export AT_SPI_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets >/dev/null
"$INVID_ATSPI_LIBEXEC/at-spi-bus-launcher" --a11y=1 --screen-reader=1 &
launcher=$!
"$INVID_ATSPI_LIBEXEC/at-spi2-registryd" &
registry=$!
trap 'kill "${app:-}" "$launcher" "$registry" 2>/dev/null || true; wait || true' EXIT
gdbus wait --session --timeout 10 org.a11y.Bus
gdbus wait --session --timeout 10 org.a11y.atspi.Registry
# Exercise XKB compose in the real display-name field.
xmodmap -e 'keycode 135 = Multi_key'
"$INVID_TEST_APP" &
app=$!
window() {
  timeout 30 xdotool search --all --sync --onlyvisible --pid "$app" --name "$1" | head -1
}
setup=$(window '^Set up Invid$')
for _ in {1..50}; do
  tree=$(gdbus call --session --dest org.a11y.atspi.Registry --object-path /org/a11y/atspi/accessible/root --method org.a11y.atspi.Accessible.GetChildren)
  for dest in $(grep -oE ':[0-9]+\.[0-9]+' <<<"$tree"); do
    owner=$(gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.GetConnectionUnixProcessID "$dest") || continue
    [[ "$owner" == "(uint32 $app,)" ]] || continue
    items=$(gdbus call --session --dest "$dest" --object-path /org/a11y/atspi/cache --method org.a11y.atspi.Cache.GetItems) || continue
    # AT-SPI role 43 is a push button. Require a name on each action.
    if [[ $items == *"'Create profile', 43,"* && $items == *"'Quit', 43,"* && $items != *"'', 43,"* ]]; then
      echo "AT-SPI exposes both named setup buttons."
      break 2
    fi
  done
  sleep 0.1
done
[[ ${items:-} == *"'Create profile', 43,"* && $items == *"'Quit', 43,"* && $items != *"'', 43,"* ]]
read_tree() {
  items=$(gdbus call --session --dest "$dest" --object-path /org/a11y/atspi/cache --method org.a11y.atspi.Cache.GetItems)
}
wait_for_name() {
  for _ in {1..60}; do
    read_tree
    if [[ $items == *"'$1',"* ]]; then return 0; fi
    sleep 0.1
  done
  echo "Missing accessible name: $1" >&2
  return 1
}
xdotool windowfocus "$setup" key ctrl+Return
main=$(window '^Invid$')
# Signed out: the sign-in card, with named fields and buttons.
wait_for_name 'Username or email'
wait_for_name 'Password'
wait_for_name 'Log in'
# The legacy voice panel, until the new voice screens replace it.
xdotool windowfocus "$main" key ctrl+2
wait_for_name 'Add server'
xdotool windowfocus "$main" key ctrl+n
wait_for_name 'Server address · example.com, example.com:9000 or [::1]:9987'
xdotool type --delay 25 'voice.invalid:9987'
xdotool key Return
wait_for_name 'Display name · optional, Enter to skip'
xdotool type --delay 25 'Caf'
xdotool key --delay 70 Multi_key apostrophe e
# Clear a second composed character as one grapheme.
xdotool key --delay 70 Multi_key asciitilde n BackSpace
xdotool type --delay 25 ' bookmark'
xdotool key Return
wait_for_name 'Café bookmark'
saved="$XDG_DATA_HOME/au.invid.desktop/native-servers-v1.sealed"
test -s "$saved"
if grep -aEq 'voice[.]invalid|Café bookmark' "$saved"; then exit 1; fi
xdotool key Delete
sleep 0.4
xdotool key Return
for _ in {1..60}; do
  read_tree
  if [[ $items != *"'Café bookmark',"* && $items == *"'Add server',"* ]]; then break; fi
  sleep 0.1
done
[[ $items != *"'Café bookmark',"* && $items == *"'Add server',"* ]]
xdotool key ctrl+1
wait_for_name 'Username or email'
xdotool type --delay 25 'fixture'
xdotool key Tab
xdotool type --delay 25 'private-fixture-2486'
sleep 0.4
read_tree
[[ $items == *"'Password',"* && $items != *private-fixture-2486* ]]
echo "XKB composition, saved-server actions and protected sign-in accessibility passed."
TEST
