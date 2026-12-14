#!/usr/bin/env bash
# Called inside a private dbus-run-session for one Playwright browser context.
set -euo pipefail
[[ -n ${INVID_TEST_PROFILES:-} && $HOME == "$INVID_TEST_PROFILES"/client.* ]]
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
# Only disclose the private bus address on the pipe to the parent runner.
printf '%s\n' "$DBUS_SESSION_BUS_ADDRESS"
cat <&0 >/dev/null &
owner=$!
status=0
wait -n -p finished "$keyring" "$owner" || status=$?
if [[ $finished == "$keyring" ]]; then
  echo "Temporary keyring exited during the voice tests ($status)" >&2
  exit 1
fi
kill "$keyring" 2>/dev/null || true
wait "$keyring" || true
