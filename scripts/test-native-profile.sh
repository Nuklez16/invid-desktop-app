#!/usr/bin/env bash
# Run the native development shell with a private keyring and virtual display.
set -euo pipefail
cd "$(dirname "$0")/../native"
cargo build --locked -p invid-core --example seed_profile
cargo build --locked -p invid-shell --bin invid-shell
umask 077
root=$(mktemp -d)
cleanup() {
  # The D-Bus document portal may still be releasing its FUSE mount.
  for _ in {1..100}; do
    if ! mountpoint -q "$root/run/doc"; then
      find "$root" -xdev -depth -delete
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
app=target/debug/invid-shell
mkdir -m 700 "$HOME/empty"
if timeout 10 "$app" "$HOME/empty" 2>"$HOME/missing"; then exit 1; fi
grep -q 'Cannot open the protected profile' "$HOME/missing"
target/debug/examples/seed_profile "$profile"
start() {
  "$app" "${2:-$profile}" &
  pid=$!
  id=$(timeout 30 xdotool search --sync --onlyvisible --pid "$pid" --name '^Invid$' | head -1)
  sleep 1
  kill -0 "$pid"
  import -window "$id" "target/profile-$1.png"
}
stop_shell() {
  if [[ -n ${pid:-} ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
}
trap stop_shell EXIT
start fresh --first-install
fresh="$XDG_DATA_HOME/au.invid.desktop"
test -s "$fresh/native-first-run-v1.sealed"
test ! -e "$fresh/handoff-v1.sealed"
stop_shell
unset pid
if timeout 10 "$app" --first-install 2>"$HOME/refused"; then exit 1; fi
grep -q 'Existing data detected' "$HOME/refused"
start returning "$fresh"
compare -metric AE target/profile-fresh.png target/profile-returning.png null:
stop_shell
unset pid
start first
cmp "$profile/handoff-v1.sealed" "$profile/native-profile-v1.sealed"
if timeout 10 "$app" "$profile" 2>"$HOME/duplicate"; then exit 1; fi
grep -q 'Another instance' "$HOME/duplicate"
kill -KILL "$pid"
wait "$pid" 2>/dev/null || [[ $? == 137 ]]
unset pid
mv "$profile/handoff-v1.sealed" "$HOME/original"
start reopened
cmp "$HOME/original" "$profile/native-profile-v1.sealed"
compare -metric AE target/profile-first.png target/profile-reopened.png null:
echo "Native import, single-instance exclusion and restart after process termination passed."
TEST
