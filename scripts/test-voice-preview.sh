#!/usr/bin/env bash
# Linux x64. Run after npm ci, npm run build, npm run build:setup and Playwright setup.
set -euo pipefail
cd "$(dirname "$0")/.."
engine=src-tauri/engine
server=${INVID_VOICE_SERVER_DIR:-../invid-voice-server}
[[ -x "$server/bin/invid-relay" && -f "$server/src/main.ts" ]] || { echo "Build the voice server relay first" >&2; exit 1; }
# Multiple MLS devices and real-time audio can saturate a debug build.
export INVID_PREVIEW_PROFILE=${INVID_PREVIEW_PROFILE:-release}
case "$INVID_PREVIEW_PROFILE" in
  debug) flags=() ;;
  release) flags=(--release) ;;
  *) echo 'Expected debug or release' >&2; exit 1 ;;
esac
(cd "$engine" && cargo build --locked "${flags[@]}" --features testing --example preview)
temp=$(mktemp -d)
cleanup() {
  for _ in {1..50}; do
    mountpoint -q "$temp/run/doc" || break
    sleep .1
  done
  if mountpoint -q "$temp/run/doc"; then fusermount3 -u "$temp/run/doc"; fi
  # The portal may leave its empty mount directory behind during teardown.
  # Wait for its filesystem to disappear before removing the private tree.
  for _ in {1..50}; do
    if ! mountpoint -q "$temp/run/doc" && rm -rf --one-file-system "$temp" 2>/dev/null; then return; fi
    sleep .1
  done
  echo "Failed to remove the temporary preview profile" >&2
  return 1
}
trap cleanup EXIT
codec=$engine/target/codec.so
check() { echo "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3  $1" | sha256sum --check --status; }
if ! check "$codec" 2>/dev/null; then
  curl --fail --silent --show-error --max-filesize 8388608 --max-time 90 \
    https://ciscobinary.openh264.org/libopenh264-2.7.0-linux64.8.so.bz2 -o "$temp/lib.bz2"
  echo "44ad0dd2c5af2bac84d26f89f2eb4e268708b8739323d15d33837f7221ce4980  $temp/lib.bz2" | sha256sum --check --status
  bzip2 -dc "$temp/lib.bz2" >"$temp/lib.so"
  check "$temp/lib.so"
  mv "$temp/lib.so" "$codec"
fi
export PLAYWRIGHT_BROWSERS_PATH=${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}
export HOME="$temp" XDG_RUNTIME_DIR="$temp/run" XDG_DATA_HOME="$temp/data" XDG_CONFIG_HOME="$temp/config"
mkdir -m 700 "$XDG_RUNTIME_DIR"
unset GNOME_KEYRING_CONTROL
dbus-run-session -- bash -euo pipefail -c '
  # Keep the original Secret Service alive for this profile. If it exits,
  # D-Bus activation would otherwise start a locked daemon without a display.
  gnome-keyring-daemon --foreground --unlock --components=secrets < <(head -c 32 /dev/urandom | base64) >/dev/null &
  keyring=$!
  ready() {
    gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
      --method org.freedesktop.DBus.NameHasOwner org.freedesktop.secrets | grep -q true
  }
  for _ in {1..100}; do
    kill -0 "$keyring" || exit 1
    if ready; then break; fi
    sleep .05
  done
  ready || { echo "Secret Service startup failed" >&2; exit 1; }
  ./node_modules/.bin/playwright test voice --workers=1 "$@" &
  tests=$!
  status=0
  wait -n -p finished "$keyring" "$tests" || status=$?
  if [[ $finished == "$keyring" ]]; then
    echo "Temporary keyring exited during the voice tests ($status)" >&2
    kill -INT "$tests" 2>/dev/null || true
    wait "$tests" || true
    exit 1
  fi
  kill "$keyring" 2>/dev/null || true
  wait "$keyring" || true
  exit "$status"
' _ "$@"
