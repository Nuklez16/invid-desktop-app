#!/usr/bin/env bash
# Inspect a real AccessKit tree, including controls that have no visible text nodes.
set -euo pipefail
cd "$(dirname "$0")/../native"
export LD_LIBRARY_PATH="$PWD/target/local-lib" RUSTFLAGS="-L $PWD/target/local-lib"
cargo build --locked -p invid-shell --bin invid-shell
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
"$INVID_ATSPI_LIBEXEC/at-spi-bus-launcher" --a11y=1 --screen-reader=1 &
launcher=$!
"$INVID_ATSPI_LIBEXEC/at-spi2-registryd" &
registry=$!
trap 'kill "${app:-}" "$launcher" "$registry" 2>/dev/null || true; wait || true' EXIT
gdbus wait --session --timeout 10 org.a11y.Bus
gdbus wait --session --timeout 10 org.a11y.atspi.Registry
target/debug/invid-shell &
app=$!
timeout 30 xdotool search --sync --onlyvisible --pid "$app" --name '^Set up Invid$' >/dev/null
for _ in {1..50}; do
  tree=$(gdbus call --session --dest org.a11y.atspi.Registry --object-path /org/a11y/atspi/accessible/root --method org.a11y.atspi.Accessible.GetChildren)
  for dest in $(grep -oE ':[0-9]+\.[0-9]+' <<<"$tree"); do
    owner=$(gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.GetConnectionUnixProcessID "$dest") || continue
    [[ "$owner" == "(uint32 $app,)" ]] || continue
    items=$(gdbus call --session --dest "$dest" --object-path /org/a11y/atspi/cache --method org.a11y.atspi.Cache.GetItems) || continue
    # AT-SPI role 43 is a push button. Require a name on each action.
    if [[ $items == *"'Create profile', 43,"* && $items == *"'Quit', 43,"* && $items != *"'', 43,"* ]]; then
      echo "AT-SPI exposes both named setup buttons."
      exit 0
    fi
  done
  sleep 0.1
done
echo "Could not verify the names of the setup buttons through AT-SPI." >&2
exit 1
TEST
