#!/usr/bin/env bash
# Build a .deb from an existing native Linux binary.
# Run on a Debian-family build host matching the binary's target userspace.
set -euo pipefail
export LC_ALL=C

if [[ $# != 2 && $# != 3 ]]; then
    echo "Usage: $0 PATH_TO_INVID_SHELL OUTPUT_DIRECTORY [VERSION]" >&2
    exit 2
fi

package=invid-desktop
version=${3:-1.1.0~dev1}
if ! [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(~dev[0-9]+)?$ ]]; then
    echo "Invalid Invid package version: $version" >&2
    exit 2
fi
packaging=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repository=$(cd -- "$packaging/../../.." && pwd)
binary=$1
output=$2
if [[ ! -f "$binary" || ! -x "$binary" ]]; then
    echo "Expected an executable invid-shell at $binary" >&2
    exit 2
fi
# Watch together's player (native/watch-player), built beside the app.
player=$(dirname -- "$binary")/invid-watch
if [[ ! -f "$player" || ! -x "$player" ]]; then
    echo "Expected the invid-watch player beside $binary" >&2
    exit 2
fi
machine=$(readelf -hW -- "$binary" | sed -n 's/^[[:space:]]*Machine:[[:space:]]*//p')
case "$machine" in
    "Advanced Micro Devices X86-64") architecture=amd64 ;;
    AArch64) architecture=arm64 ;;
    *)
        echo "Unsupported Linux binary architecture: $machine" >&2
        exit 2
        ;;
esac
if [[ $(dpkg --print-architecture) != "$architecture" ]]; then
    echo "Run on a $architecture Debian build host so dependency versions match the binary." >&2
    exit 2
fi

mkdir -p -- "$output"
output=$(cd -- "$output" && pwd)
scratch=$(mktemp -d -- "$output/.invid-package.XXXXXXXX")
trap 'find "$scratch" -depth -delete' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

stage="$scratch/debian/$package"
mkdir -p -- "$stage/DEBIAN"
install -Dm755 -- "$binary" "$stage/usr/bin/invid-desktop-app"
install -Dm755 -- "$player" "$stage/usr/bin/invid-watch"
install -Dm644 -- "$packaging/au.invid.desktop.desktop" \
    "$stage/usr/share/applications/au.invid.desktop.desktop"
icons="$stage/usr/share/icons/hicolor"
install -Dm644 -- "$repository/native/icons/32x32.png" "$icons/32x32/apps/invid-desktop-app.png"
install -Dm644 -- "$repository/native/icons/128x128.png" "$icons/128x128/apps/invid-desktop-app.png"
install -Dm644 -- "$repository/native/icons/128x128@2x.png" "$icons/256x256@2/apps/invid-desktop-app.png"

# Derive linked library names and ABI floors from the binary on this host.
cat > "$scratch/debian/control" <<CONTROL
Source: $package

Package: $package
Architecture: any
Description: Invid Desktop
CONTROL
shlibs=$(cd -- "$scratch" && dpkg-shlibdeps -O -e"debian/$package/usr/bin/invid-desktop-app")
case "$shlibs" in
    shlibs:Depends=?*) depends=${shlibs#shlibs:Depends=} ;;
    *)
        echo "Could not determine the linked library dependencies." >&2
        exit 1
        ;;
esac

installed_size=$(du -sk -- "$stage/usr" | cut -f1)
cat > "$stage/DEBIAN/control" <<CONTROL
Package: $package
Version: $version
Architecture: $architecture
Maintainer: invid
Priority: optional
Section: net
Installed-Size: $installed_size
Depends: $depends, libfontconfig1, libvulkan1, libwayland-client0, libx11-6
Recommends: gnome-keyring | kwalletmanager | keepassxc, xdg-desktop-portal, pipewire, mesa-vulkan-drivers | vulkan-icd, fonts-dejavu-core, libwebkit2gtk-4.1-0, desktop-file-utils
Homepage: https://invid.au
Description: Native desktop client for Invid.au
CONTROL
for hook in preinst prerm; do
    sed "s/@VERSION@/$version/g" "$packaging/$hook" > "$stage/DEBIAN/$hook"
    chmod 755 "$stage/DEBIAN/$hook"
done
(
    cd -- "$stage"
    find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums
)

file="${package}_${version}_${architecture}.deb"
dpkg-deb --root-owner-group -Zgzip -z1 --build "$stage" "$scratch/$file" >/dev/null
ln -T -- "$scratch/$file" "$output/$file"
printf '%s\n' "$output/$file"
