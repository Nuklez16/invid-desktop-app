#!/usr/bin/env bash
# Linux x86-64 desktop checks against a sibling Rust voice server checkout.
set -euo pipefail
desktop=$(cd "$(dirname "$0")/.." && pwd)
server=$(cd "${INVID_VOICE_SERVER_DIR:-$desktop/../invid-voice-server}" && pwd)
export INVID_VOICE_SERVER_DIR="$server"
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export PATH="$CARGO_HOME/bin:$PATH"
export desktop server
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

# Match native/core/src/video_codec.rs. Only run the pinned Cisco library.
codec="$scratch/libopenh264-2.7.0-linux64.8.so"
if [[ -n ${INVID_OPENH264:-} ]]; then
  cp -- "$INVID_OPENH264" "$codec"
else
  curl --fail --silent --show-error --max-time 60 --max-filesize 4194304 \
    https://ciscobinary.openh264.org/libopenh264-2.7.0-linux64.8.so.bz2 -o "$codec.bz2"
  echo "44ad0dd2c5af2bac84d26f89f2eb4e268708b8739323d15d33837f7221ce4980  $codec.bz2" | sha256sum --check
  bzip2 -d "$codec.bz2"
fi
echo "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3  $codec" | sha256sum --check
export INVID_OPENH264="$codec"

(cd "$server/native" && cargo build --workspace --all-targets --locked)
cd "$desktop/native"
export RUSTFLAGS="-L $PWD/target/local-lib" LD_LIBRARY_PATH="$PWD/target/local-lib"
cargo fmt -p invid-core -p invid-shell -p invid-bot --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --locked -p invid-core --examples
node ../scripts/test-direct-discovery.mjs
node watch/tests/player.mjs
cargo build --locked -p invid-core --example share_probe --features test-source
# With tones for a microphone; the other probes keep the engine the app has.
cargo build --locked -p invid-core --example whisper_probe --features test-audio

# The core without a desktop, last: its probe replaces the one built above.
cargo clippy --locked -p invid-core --no-default-features --lib --tests --example headless_probe --example bot_probe --example helper_probe -- -D warnings
cargo test --locked -p invid-core --no-default-features --lib
cargo test --locked --manifest-path engine/devices/Cargo.toml --no-default-features --lib
bash ../scripts/check-headless.sh
env -u DBUS_SESSION_BUS_ADDRESS node core/tests/headless.mjs \
  "$server/native/target/debug/invid-control" "${CARGO_TARGET_DIR:-target}/debug/examples/headless_probe"

# On its own: built with the shell, it would get the libraries the shell needs.
cargo clippy --locked -p invid-bot --all-targets -- -D warnings
cargo test --locked -p invid-bot
cargo build --locked -p invid-bot

# Keep secrets and test identities out of the running desktop session.
umask 077
unset GNOME_KEYRING_CONTROL DBUS_SESSION_BUS_ADDRESS
mkdir "$scratch"/{home,run,data,config,cache}
export HOME="$scratch/home" XDG_RUNTIME_DIR="$scratch/run" XDG_DATA_HOME="$scratch/data"
export XDG_CONFIG_HOME="$scratch/config" XDG_CACHE_HOME="$scratch/cache" INVID_TEST_PROTECTED=1
dbus-run-session -- bash -eu -o pipefail <<'TEST'
# Keep the daemon attached to this test session. If D-Bus replaces it,
# fail at the fixture boundary instead of prompting for a keyring password.
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --foreground --unlock --components=secrets >/dev/null &
keyring=$!
trap 'kill "$keyring" 2>/dev/null || true; wait "$keyring" || true' EXIT
check_keyring() {
  kill -0 "$keyring"
  local owner
  owner=$(gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.GetConnectionUnixProcessID org.freedesktop.secrets)
  [[ $owner == "(uint32 $keyring,)" ]] || { echo 'Disposable keyring changed.' >&2; exit 1; }
}
gdbus wait --session --timeout 10 org.freedesktop.secrets
check_keyring
cargo test -p invid-core --locked -- --ignored --test-threads=1
# The Server log panel over a real profile.
cargo test -p invid-shell --locked --lib kept_log -- --ignored
probes="$desktop/native/target/debug/examples"
control="$server/native/target/debug/invid-control"
peer="$server/native/target/debug/examples/peer"
cd "$server"
check_keyring
node native/control/tests/session.mjs "$probes/session_probe" --native "$control" "$peer"
check_keyring
node native/control/tests/voice.mjs "$control" "$peer" "$probes/voice_probe"
cd "$desktop"
check_keyring
node native/core/tests/text.mjs "$control" "$peer" "$probes/text_probe"
check_keyring
node native/core/tests/moderation.mjs "$control" "$probes/moderation_probe"
check_keyring
node native/core/tests/community.mjs "$control" "$probes/community_probe"
check_keyring
node native/core/tests/share.mjs "$control" "$probes/share_probe"
check_keyring
node native/core/tests/two_clients.mjs "$control" "$probes/two_clients"
check_keyring
# Watch together needs Voice Server 1.4.0 or later.
if grep -q '"watch.start"' "$server/native/control/src/permissions.rs"; then
  # Twitch links need Voice Server 1.8.0 or later: a server that has them
  # must have them checked.
  if grep -rq '"watch.twitch"' "$server/native/control/src"; then
    INVID_WATCH_ALL=1 node native/core/tests/watch.mjs "$control" "$probes/watch_probe" "$peer"
  else
    node native/core/tests/watch.mjs "$control" "$probes/watch_probe" "$peer"
    echo 'SKIPPED Watch together with Twitch links: the server checkout predates them.'
  fi
  check_keyring
else
  echo 'Skipping Watch together: the server checkout predates it.'
fi
# Nicknames and custom statuses need Voice Server 1.7.0 or later.
if grep -q '"nickname.manage"' "$server/native/control/src/permissions.rs"; then
  node native/core/tests/nickname.mjs "$control" "$probes/nickname_probe"
  check_keyring
else
  echo 'Skipping nicknames: the server checkout predates them.'
fi
# As do invite links.
if grep -q '"invite.create"' "$server/native/control/src/permissions.rs"; then
  node native/core/tests/invite.mjs "$control" "$probes/invite_probe"
  check_keyring
else
  echo 'Skipping invite links: the server checkout predates them.'
fi
# Recording and priority speakers, too.
if grep -q '"voice.record"' "$server/native/control/src/permissions.rs"; then
  node native/core/tests/record.mjs "$control" "$peer" "$probes/record_probe"
  check_keyring
  node native/core/tests/priority.mjs "$control" "$probes/priority_probe"
  check_keyring
else
  echo 'Skipping recording and priority speakers: the server checkout predates them.'
fi
# The server's own icon needs Voice Server 1.10.0 or later.
if grep -q '"server.icon"' "$server/native/control/src/discovery.rs"; then
  node native/core/tests/icon.mjs "$control" "$probes/icon_probe"
  check_keyring
else
  echo 'Skipping the server icon: the server checkout predates it.'
fi
# Its name and default name colour need a later one.
if grep -q '"server.update"' "$server/native/control/src/discovery.rs"; then
  node native/core/tests/server_update.mjs "$control" "$probes/server_update_probe"
  check_keyring
else
  echo 'Skipping the server name: the server checkout predates changing it.'
fi
# Webhooks need Voice Server 1.13.0 or later.
if grep -q '"webhook"' "$server/native/control/src/discovery.rs"; then
  node native/core/tests/webhook.mjs "$server/native/target/debug/invid-voice" "$probes/webhook_probe"
  check_keyring
else
  echo 'Skipping webhooks: the server checkout predates them.'
fi
# Bots and their commands need Voice Server 1.14.0 or later.
if grep -q '"command"' "$server/native/control/src/discovery.rs"; then
  node native/core/tests/bot.mjs "$server/native/target/debug/invid-voice" "$probes/bot_probe"
  check_keyring
  node native/bot/tests/helper.mjs "$server/native/target/debug/invid-voice" "$probes/helper_probe" "$desktop/native/target/debug/invid-bot"
  check_keyring
else
  echo 'Skipping bots: the server checkout predates them.'
fi
# And whispers, judged by the sound each engine plays.
if grep -q '"voice.whisper"' "$server/native/control/src/permissions.rs"; then
  node native/core/tests/whisper.mjs "$control" "$probes/whisper_probe"
  check_keyring
else
  echo 'Skipping whispers: the server checkout predates them.'
fi
TEST
