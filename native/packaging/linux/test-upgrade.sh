#!/usr/bin/env bash
# Exercise dpkg's actual maintainer hooks and unpack rollback in a disposable root.
set -euo pipefail
export LC_ALL=C
if [[ ( $# != 2 && $# != 3 ) || $EUID != 0 ]]; then
    echo "Usage (root for chroot): $0 BRIDGE_1.0.0.deb NATIVE.deb [VERSION]" >&2
    exit 2
fi
bridge=$(realpath -e "$1")
native=$(realpath -e "$2")
version=${3:-1.1.0~dev1}
for file in "$bridge" "$native"; do
    [[ $(dpkg-deb -f "$file" Package) == invid-desktop ]]
done
[[ $(dpkg-deb -f "$bridge" Version) == 1.0.0 ]]
[[ $(dpkg-deb -f "$native" Version) == "$version" ]]
scratch=$(mktemp -d)
trap 'find "$scratch" -depth -delete' EXIT
root=$scratch/root
mkdir -p "$root"/{bin,usr/bin,var/lib/dpkg/{updates,info,triggers},home/test,dev}
touch "$root/var/lib/dpkg/status" "$root/dev/null"
# Run the scripts inside the target root, with no bind mounts or host hooks.
for exe in /bin/dash /usr/bin/dpkg; do
    cp --parents "$exe" "$root"
    while read -r lib; do
        cp -L --parents "$lib" "$root"
    done < <(ldd "$exe" | awk '$2=="=>" {print $3} $1 ~ /^\// {print $1}')
done
ln -s dash "$root/bin/sh"
package() {
    dpkg --root="$root" --force-depends --no-triggers "$@"
}
status() {
    dpkg-query --admindir="$root/var/lib/dpkg" -W -f='${Version} ${db:Status-Status}' invid-desktop
}
package --install "$bridge"
[[ $(status) == '1.0.0 installed' ]]
app=$root/usr/bin/invid-desktop-app
cp "$app" "$scratch/bridge"
head -c 128 /dev/urandom >"$root/home/test/handoff-v1.sealed"
cp "$root/home/test/handoff-v1.sealed" "$scratch/before"
# Cut off the compressed payload after dpkg has begun replacing files.
head -c "$(( $(stat -c%s "$native") * 3 / 4 ))" "$native" > "$scratch/interrupted.deb"
if package --unpack "$scratch/interrupted.deb" > "$scratch/log" 2>&1; then
    echo 'Unexpected success unpacking a truncated archive.' >&2
    exit 1
fi
grep -q 'Unpacking invid-desktop' "$scratch/log"
cmp "$app" "$scratch/bridge"
[[ $(status) == '1.0.0 installed' ]]
cmp "$scratch/before" "$root/home/test/handoff-v1.sealed"
package --unpack "$native"
[[ $(status) == "$version unpacked" ]]
package --configure -a
[[ $(status) == "$version installed" ]]
sha256sum "$app" >"$scratch/native.sha"
package --install "$native"
if package --install "$bridge" >"$scratch/downgrade" 2>&1; then
    echo 'Unexpected success downgrading the native package.' >&2
    exit 1
fi
grep -q 'Downgrading Invid Desktop' "$scratch/downgrade"
sha256sum -c "$scratch/native.sha"
[[ $(status) == '1.1.0~dev1 installed' ]]
if [[ -n ${INVID_TEST_SHELL_RUNNER:-} ]]; then
    INVID_TEST_SHELL="$app" bash "$INVID_TEST_SHELL_RUNNER"
fi
package --remove invid-desktop
[[ ! -e $app ]]
cmp "$scratch/before" "$root/home/test/handoff-v1.sealed"
echo 'Debian rollback, recovery, reinstall, downgrade refusal and removal passed.'
