#!/usr/bin/env bash
# Every server and peer here is ephemeral and loopback-only.
set -euo pipefail
root=$(cd "$(dirname "$0")" && pwd)
export PATH="$root/bin:$PATH" INVID_VOICE_SERVER_DIR="$root/server"
export INVID_TEST_PROTECTED=1 INVID_OPENH264="$root/codec"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir -m700 "$scratch/data" "$scratch/config" "$scratch/run"
export XDG_DATA_HOME="$scratch/data" XDG_CONFIG_HOME="$scratch/config" XDG_RUNTIME_DIR="$scratch/run"
export INVID_TEST_BUNDLES="$scratch/bundles" INVID_TEST_VERSION=1.2.9
python3 "$root/signature-fixtures.py"
unset DBUS_SESSION_BUS_ADDRESS GNOME_KEYRING_CONTROL
export root
dbus-run-session -- bash -euo pipefail <<'TEST'
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --foreground --unlock --components=secrets >/dev/null &
keyring=$!
trap 'kill "$keyring" 2>/dev/null || true' EXIT
gdbus wait --session --timeout 15 org.freedesktop.secrets
python3 "$root/protocol.py"
TEST
