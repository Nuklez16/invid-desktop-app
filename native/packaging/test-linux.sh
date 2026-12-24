#!/usr/bin/env bash
# Inspect packages without installing them or writing a system RPM database.
set -euo pipefail
if [[ $# != 2 ]]; then
    echo "Usage: $0 PATH_TO_INVID_SHELL PACKAGE_DIRECTORY" >&2
    exit 2
fi
binary=$(realpath -e "$1")
out=$(realpath -e "$2")
scratch=$(mktemp -d)
trap 'find "$scratch" -depth -delete' EXIT
cd "$scratch"
dpkg-deb -R "$out"/*_amd64.deb deb
version=$(dpkg-deb -f "$out"/*_amd64.deb Version)
[[ $(rpm -qp --qf '%{VERSION}' "$out"/*.x86_64.rpm) == "$version" ]]
(cd deb && md5sum -c DEBIAN/md5sums)
mkdir rpm app
rpm2cpio "$out"/*.x86_64.rpm | (cd rpm && cpio --quiet -id)
(cd app && "$out"/*_amd64.AppImage --appimage-extract >/dev/null)
for exe in deb/usr/bin/invid-desktop-app rpm/usr/bin/invid-desktop-app app/squashfs-root/AppRun; do
    test -x "$exe"
    cmp "$binary" "$exe"
done
player=$(dirname "$binary")/invid-watch
for exe in deb/usr/bin/invid-watch rpm/usr/bin/invid-watch app/squashfs-root/usr/bin/invid-watch; do
    test -x "$exe"
    cmp "$player" "$exe"
done
# WebKitGTK is only recommended: neither package requires it.
if dpkg-deb -f "$out"/*_amd64.deb Depends | grep -i webkit ||
    rpm -qpR "$out"/*.x86_64.rpm | grep -i webkit; then
    echo "WebKitGTK must stay optional" >&2
    exit 1
fi
cmp {deb,rpm}/usr/share/applications/au.invid.desktop.desktop
# Invite links open the app.
grep -qx 'MimeType=x-scheme-handler/invid;' deb/usr/share/applications/au.invid.desktop.desktop
grep -qx 'Exec=/usr/bin/invid-desktop-app %u' deb/usr/share/applications/au.invid.desktop.desktop
rpm -qp --qf '%{PREIN}\n' "$out"/*.x86_64.rpm >pre
# Supply only the installed version from a fixture. Compare using actual rpm.
export REAL_RPM
REAL_RPM=$(command -v rpm)
mkdir bin
cat > bin/rpm <<'MOCK'
#!/bin/sh
if [ "$1" = -q ]; then
    printf '%s\n' "$PREVIOUS"
else
    exec "$REAL_RPM" "$@"
fi
MOCK
chmod +x bin/rpm
export PATH="$scratch/bin:$PATH"
reject() {
    if "$@" 2>/dev/null; then
        echo "Unexpectedly accepted $*" >&2
        exit 1
    fi
}
deb/DEBIAN/preinst install
sh pre 1
for previous in 1.0.0 "$version"; do
    deb/DEBIAN/preinst upgrade "$previous"
    PREVIOUS="0:$previous-1" sh pre 2
done
for previous in 0.9.9 '1.0.0~rc1' 999.0.0 ''; do
    reject deb/DEBIAN/preinst upgrade "$previous"
    reject env PREVIOUS="$previous" sh pre 2
done
reject deb/DEBIAN/prerm upgrade 1.0.0
reject deb/DEBIAN/prerm failed-upgrade 999.0.0
echo 'All three installed payloads match. Package upgrade guard fixtures passed.'
