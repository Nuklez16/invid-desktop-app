#!/usr/bin/env bash
# Offline RPM. Use a build host with RPM ELF dependency generation.
set -euo pipefail
export LC_ALL=C
if [[ $# != 2 && $# != 3 ]]; then
    echo "Usage: $0 PATH_TO_INVID_SHELL OUTPUT_DIRECTORY [VERSION]" >&2
    exit 2
fi
here=$(cd "$(dirname "$0")" && pwd)
version=${3:-1.1.0~dev1}
if ! [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(~dev[0-9]+)?$ ]]; then
    echo "Invalid Invid package version: $version" >&2
    exit 2
fi
[[ -x $1 && -f $1 ]]
readelf -h "$1" | grep -q 'Machine:.*X86-64'
mkdir -p -- "$2"
out=$(realpath "$2")
scratch=$(mktemp -d)
trap 'find "$scratch" -depth -delete' EXIT
install -Dm755 "$1" "$scratch/SOURCES/invid-shell"
# Watch together's player (native/watch-player), built beside the app.
install -Dm755 "$(dirname "$1")/invid-watch" "$scratch/SOURCES/invid-watch"
install -m644 "$here/../linux/au.invid.desktop.desktop" "$scratch/SOURCES/"
install -m644 "$here/../../icons/128x128@2x.png" "$scratch/SOURCES/invid-desktop-app.png"
rpmbuild -bb --define "_topdir $scratch" --define "invid_version $version" "$here/invid.spec" >&2
packages=("$scratch"/RPMS/x86_64/*.rpm)
[[ ${#packages[@]} == 1 && -f ${packages[0]} ]]
requires=$(rpm -qpR "${packages[0]}")
grep -q 'libc.so.6(GLIBC_' <<<"$requires"
stage=$(mktemp -d -p "$out" .invid-rpm.XXXXXXXX)
trap 'find "$scratch" "$stage" -depth -delete' EXIT
file=$(basename "${packages[0]}")
install -m644 "${packages[0]}" "$stage/$file"
ln -T "$stage/$file" "$out/$file"
printf '%s\n' "$out/$file"
