#!/usr/bin/env bash
# Compare protected identities and read back encrypted media with the v1.0.0 client.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
candidate=$(realpath -e "${1:?Provide the verified native Linux archive}")
work=$(mktemp -d)
trap 'find "$work" -xdev -depth -delete' EXIT
cd "$root"
mkdir "$work"/{old,new,desktop}
if [[ -n ${INVID_BRIDGE_ARCHIVE:-} ]]; then
    cp -- "$INVID_BRIDGE_ARCHIVE" "$work/server.tar.gz"
else
    curl --proto '=https' --fail --silent --show-error --max-time 180 --retry 3 \
        https://updates.invid.au/voice-server/1.0.0/invid-voice-server-1.0.0-linux-x64.tar.gz -o "$work/server.tar.gz"
fi
echo "ded7f775a901a2473b352cd34e23292e6a57454c1a5fdff595e116f7bbdc9596  $work/server.tar.gz" | sha256sum --check
tar -xzf "$work/server.tar.gz" --strip-components=1 --no-same-owner -C "$work/old"
tar -xzf "$candidate" --strip-components=1 --no-same-owner -C "$work/new"
test "$("$work/new/invid-voice" --version)" = 1.1.0
git archive 931538788a5c14c9b9af12c3beba48eb8abeee18 | tar xf - -C "$work/desktop"
cp tests/e2e/{voice-upgrade.spec.ts,voiceServer.ts} "$work/desktop/tests/e2e/"
ln -s "$root/node_modules" "$work/desktop/node_modules"
# The preview embeds its build directory to locate the codec. Keep all
# 1.0.0 compilation outputs private, even when the checkout has a warm cache.
unset CARGO_TARGET_DIR CARGO_BUILD_BUILD_DIR
mkdir "$work/desktop/src-tauri/engine/target"
if [[ -f "$root/src-tauri/engine/target/codec.so" ]]; then
    cp "$root/src-tauri/engine/target/codec.so" "$work/desktop/src-tauri/engine/target/"
fi
export INVID_VOICE_SERVER_DIR="$work/old/app" INVID_NATIVE_CANDIDATE="$work/new/invid-voice"
unset INVID_LEGACY_PACKAGE
export PATH="$work/old/node/bin:$PATH"
cd "$work/desktop"
npm run build
npm run build:setup
CI=1 bash scripts/test-voice-preview.sh --grep 'returning device decrypts' --reporter=list
