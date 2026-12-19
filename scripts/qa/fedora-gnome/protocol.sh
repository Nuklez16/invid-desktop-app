#!/usr/bin/env bash
# Every server and peer here is ephemeral and loopback-only.
set -euo pipefail
root=$(cd "$(dirname "$0")" && pwd)
export PATH="$root/bin:$PATH" INVID_VOICE_SERVER_DIR="$root/server"
export INVID_TEST_PROTECTED=1 INVID_OPENH264="$root/codec"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir -m700 "$scratch/data" "$scratch/config"
export XDG_DATA_HOME="$scratch/data" XDG_CONFIG_HOME="$scratch/config"
unset DBUS_SESSION_BUS_ADDRESS GNOME_KEYRING_CONTROL
export root
dbus-run-session -- bash -euo pipefail <<'TEST'
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --foreground --unlock --components=secrets >/dev/null &
keyring=$!
trap 'kill "$keyring" 2>/dev/null || true' EXIT
gdbus wait --session --timeout 15 org.freedesktop.secrets
for binary in "$root"/tests/*; do
  "$binary" --test-threads=2
  "$binary" --ignored --test-threads=1
done
control="$root/bin/invid-control"
peer="$root/bin/peer"
node "$root/server/native/control/tests/session.mjs" "$root/bin/session_probe" --native "$control" "$peer"
node "$root/server/native/control/tests/voice.mjs" "$control" "$peer" "$root/bin/voice_probe"
node "$root/desktop/native/core/tests/text.mjs" "$control" "$peer" "$root/bin/text_probe"
node "$root/desktop/native/core/tests/moderation.mjs" "$control" "$root/bin/moderation_probe"
node "$root/desktop/native/core/tests/community.mjs" "$control" "$root/bin/community_probe"
node "$root/desktop/native/core/tests/share.mjs" "$control" "$root/bin/share_probe"
node "$root/desktop/native/core/tests/two_clients.mjs" "$control" "$root/bin/two_clients"
TEST
