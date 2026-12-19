#!/usr/bin/env bash
set -euo pipefail
root=$PWD
export RUSTUP_TOOLCHAIN=1.100.1
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal
bundle="$RUNNER_TEMP/fedora-fixtures"
mkdir -p "$bundle/bin" "$bundle/server/native/control" "$bundle/desktop/native/core" "$bundle/tests"
cargo build --locked --manifest-path native/Cargo.toml -p invid-core --examples --features test-source
cargo build --locked --manifest-path native/Cargo.toml -p invid-capture --example gnome_portal_probe
cargo build --locked --manifest-path native/Cargo.toml -p invid-shell --example gnome_hotkey_probe
cargo test --locked --manifest-path native/Cargo.toml --workspace --no-run --message-format=json > "$bundle/test-build.json"
cargo build --locked --manifest-path qa-server/native/Cargo.toml --workspace --all-targets
for probe in session_probe voice_probe text_probe moderation_probe community_probe share_probe two_clients; do
  install -m755 "native/target/debug/examples/$probe" "$bundle/bin/"
done
install -m755 native/target/debug/examples/gnome_portal_probe "$bundle/bin/"
install -m755 native/target/debug/examples/gnome_hotkey_probe "$bundle/bin/"
install -m755 qa-server/native/target/debug/invid-control qa-server/native/target/debug/examples/peer "$bundle/bin/"
python3 - "$bundle" <<'PY'
import json, pathlib, shutil, sys
bundle = pathlib.Path(sys.argv[1])
for line in (bundle / 'test-build.json').read_text().splitlines():
    item = json.loads(line)
    if item.get('executable') and item.get('profile', {}).get('test'):
        shutil.copy2(item['executable'], bundle / 'tests' / pathlib.Path(item['executable']).name)
(bundle / 'test-build.json').unlink()
PY
strip "$bundle"/bin/* "$bundle"/tests/*
install -m755 "$(command -v node)" "$bundle/bin/"
(cd qa-server && npm ci --no-audit --no-fund)
cp -a qa-server/src qa-server/test qa-server/package.json qa-server/node_modules "$bundle/server/"
cp -a qa-server/native/control/tests "$bundle/server/native/control/"
cp -a native/core/tests "$bundle/desktop/native/core/"
cp scripts/qa/fedora-gnome/protocol.sh scripts/qa/fedora-gnome/protocol.py scripts/qa/fedora-gnome/signature-fixtures.py "$bundle/"
cp -a scripts/qa/fedora-gnome/fixtures "$bundle/"
curl --fail --silent --show-error --retry 3 https://ciscobinary.openh264.org/libopenh264-2.7.0-linux64.8.so.bz2 -o "$bundle/codec.bz2"
printf '44ad0dd2c5af2bac84d26f89f2eb4e268708b8739323d15d33837f7221ce4980  %s\n' "$bundle/codec.bz2" | sha256sum --check
bzip2 -d "$bundle/codec.bz2"
tar -C "$RUNNER_TEMP" -czf "$root/fedora-fixtures.tar.gz" fedora-fixtures
