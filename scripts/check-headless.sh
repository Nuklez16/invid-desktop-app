#!/usr/bin/env bash
# Builds the core without its desktop feature, as invid-bot has it, and checks
# that the program needs none of the libraries a bare Linux server lacks.
set -euo pipefail
cd "$(dirname "$0")/../native"
cargo build --locked -p invid-core --no-default-features --example headless_probe
program="${CARGO_TARGET_DIR:-target}/debug/examples/headless_probe"
# What those libraries need in turn is listed too.
linked=$(ldd "$program")
desktop='pipewire|libspa|pulse|asound|libX|xcb|xkb|wayland|dbus|gtk|gdk|glib|gio|gobject|secret|openh264'
if grep -Ei "$desktop" <<<"$linked"; then
  echo 'The headless core links a desktop library.' >&2
  exit 1
fi
if grep -F 'not found' <<<"$linked"; then
  echo 'The headless core links a library that is missing here.' >&2
  exit 1
fi
# Some open their library only at run time, which ldd doesn't show.
crates='^(ashpd|zbus|secret-service|libpulse.*|pipewire.*|libspa.*|openh264.*|wasapi|windows-capture|x11.*|wayland.*|gtk.*)$'
for platform in x86_64-unknown-linux-gnu x86_64-pc-windows-msvc; do
  names=$(cargo tree --locked --target "$platform" -p invid-core --no-default-features --edges normal --prefix none | cut -d' ' -f1 | sort -u)
  if grep -Ex "$crates" <<<"$names"; then
    echo "The headless core depends on a desktop crate for $platform." >&2
    exit 1
  fi
done
echo 'Headless library check passed'
