#!/usr/bin/env bash
# Package the same x86-64 GPUI build for all three Linux delivery formats.
set -euo pipefail
if [[ $# != 2 ]]; then
    echo "Usage: $0 PATH_TO_INVID_SHELL OUTPUT_DIRECTORY" >&2
    exit 2
fi
binary=$(realpath -e "$1")
out=$(realpath -m "$2")
root=$(cd "$(dirname "$0")/../../.." && pwd)
version=$(cd "$root" && node -p "require('./package.json').version")
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
grep -Fx "version = \"$version\"" "$root/native/shell/Cargo.toml" >/dev/null

mkdir -- "$out"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
download() {
    curl --fail --silent --show-error --location --retry 3 --max-time 120 "$1" --output "$2"
    printf '%s  %s\n' "$3" "$2" | sha256sum --strict --check
}
bridge=https://github.com/Nuklez16/invid-desktop-app/releases/download/v1.0.0
export INVID_BRIDGE_IMAGE="$scratch/bridge.AppImage"
export INVID_APPIMAGE_PLUGIN="$scratch/plugin.AppImage"
download "$bridge/Invid.Desktop_1.0.0_amd64.AppImage" "$INVID_BRIDGE_IMAGE" \
    a7b81a04bd2ffc8b1ab90177c11d8b2de15a0b555e1f925c931ac85144662139
curl --fail --silent --show-error --location --retry 3 --max-time 120 \
    --header 'Accept: application/octet-stream' \
    'https://api.github.com/repos/linuxdeploy/linuxdeploy-plugin-appimage/releases/assets/817812036' \
    --output "$INVID_APPIMAGE_PLUGIN"

debian="$root/native/packaging/linux"
rpm="$root/native/packaging/rpm"
deb_name="Invid.Desktop_${version}_amd64.deb"
rpm_name="Invid.Desktop-${version}-1.x86_64.rpm"
image_name="Invid.Desktop_${version}_amd64.AppImage"
built_deb=$("$debian/build-deb.sh" "$binary" "$scratch" "$version")
built_rpm=$("$rpm/build.sh" "$binary" "$scratch" "$version")
mv -- "$built_deb" "$out/$deb_name"
mv -- "$built_rpm" "$out/$rpm_name"
"$root/native/packaging/appimage/build.sh" "$binary" "$out/$image_name"
(
    cd "$out"
    for file in "$deb_name" "$rpm_name" "$image_name"; do
        sha256sum "$file" > "$file.sha256"
    done
)
