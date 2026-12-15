#!/usr/bin/env bash
# Use only an extracted, verified 1.0.0 Linux package. Its default client
# listener is public, so fail closed unless we have a private network.
set -euo pipefail
package=$(realpath "${1:?provide the directory containing invid-voice}")
[[ $(cat "$package/VERSION") == 1.0.0 ]]
cd "$(dirname "$0")/../native"
cargo build --locked -p invid-core --example probe
unshare --net bash -eu -o pipefail -s "$package" <<'TEST'
ip link set lo up
umask 077
export INVID_VOICE_DATA=$(mktemp -d)
"$1/invid-voice" >"$INVID_VOICE_DATA/test.log" 2>&1 &
pid=$!
cleanup() {
  kill "$pid" 2>/dev/null || true
  wait "$pid" || true
  rm -rf "$INVID_VOICE_DATA"
}
trap cleanup EXIT
for i in {1..100}; do
  kill -0 "$pid"
  if (echo >/dev/tcp/127.0.0.1/9987) 2>/dev/null; then break; fi
  sleep 0.1
done
cert=$(find "$INVID_VOICE_DATA" -name self-signed.crt -print -quit)
pin=$(openssl x509 -in "$cert" -noout -fingerprint -sha256 | cut -d= -f2)
result=$(printf '[{"host":"127.0.0.1","port":9987,"pin":"%s","name":"Test"}]' "$pin" | target/debug/examples/probe)
echo "1.0.0 server discovery result $result"
[[ $result == "0 64 false" ]]
if [[ ${INVID_TEST_GPUI:-0} == 1 ]]; then
  INVID_TEST_LOOPBACK_PIN="$pin" bash ../scripts/test-native-profile.sh
fi
TEST
