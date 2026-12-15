#!/usr/bin/env bash
# Compile an unsigned installer against a synthetic local payload. Never run it.
set -euo pipefail

source_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
scratch=$(mktemp -d "${TMPDIR:-/tmp}/invid-nsis.XXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
fixture="$scratch/Synthetic payload.exe"
output="$scratch/Synthetic installer.exe"

if command -v x86_64-w64-mingw32-gcc >/dev/null; then
    printf 'int main(void) { return 0; }\n' |
        x86_64-w64-mingw32-gcc -x c - -o "$fixture"
else
    printf 'Compile-only Invid packaging fixture.\n' > "$fixture"
fi

makensis -V2 -WX \
    -DINVID_VERSION=1.1.0 \
    "-DINVID_EXE=$fixture" \
    "-DINVID_OUTPUT=$output" \
    "$source_dir/installer.nsi"

test -s "$output"
[[ $(od -An -tx1 -N2 "$output" | tr -d ' \n') == 4d5a ]]

if makensis -V1 "-DINVID_EXE=$fixture" "-DINVID_OUTPUT=$output" \
    "$source_dir/installer.nsi" > "$scratch/missing-version.log" 2>&1; then
    echo "Expected the installer compiler to require a package version." >&2
    exit 1
fi
grep -F 'Define INVID_VERSION' "$scratch/missing-version.log" >/dev/null
echo "The native NSIS source compiled against the synthetic payload."
