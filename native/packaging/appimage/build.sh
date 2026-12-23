#!/usr/bin/env bash
# Offline native x86-64 AppImage. Takes a built Rust shell and an unused output path.
set -euo pipefail
if [[ $# != 2 ]]; then
  echo 'Usage: build.sh path/to/invid-shell path/to/Invid.Desktop-dev_amd64.AppImage' >&2
  exit 2
fi
root=$(cd "$(dirname "$0")/../../.." && pwd)
shell=$(realpath -e "$1")
dest=$(realpath -m -s "$2")
[[ $dest == *_amd64.AppImage && ! -e $dest && ! -L $dest && -x $shell ]]
export LC_ALL=C
readelf -h "$shell" | grep -q 'Machine:.*X86-64'
headers=$(readelf -d "$shell")
if grep -Ei 'NEEDED.*(webkit|javascriptcore|libnode|libgtk)' <<<"$headers"; then
  echo 'Refusing a browser-based shell' >&2
  exit 1
fi
# Use the checksum-pinned packaging tool and only the runtime prefix of the
# published 1.0.0 AppImage (build-release.sh downloads both).
tool=${INVID_APPIMAGE_PLUGIN:?set INVID_APPIMAGE_PLUGIN to linuxdeploy-plugin-appimage}
bridge=${INVID_BRIDGE_IMAGE:?set INVID_BRIDGE_IMAGE to the published 1.0.0 AppImage}
scratch=$(mktemp -d -p "$(dirname "$dest")" .invid-appimage.XXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
cp -- "$tool" "$scratch/plugin"
head -c 944632 "$bridge" >"$scratch/runtime"
cd "$scratch"
echo '31e9f25d8f6169cd27cf443facf36232f95a47dd890b007adcda375cacc1b098  plugin' | sha256sum --check
case $(sha256sum runtime | cut -d ' ' -f1) in
  f8e7556ae955800bf4b105b2ccc936ff9738e91db39ce94629e025373f66218e) ;; # Published bridge
  d1179ff9a9402d2e95bab93768391b6d4382516e7dff2d2b2aae441e05a895b4) ;; # Local bridge build
  *) echo 'Unrecognised AppImage runtime' >&2; exit 1 ;;
esac
chmod 700 plugin
./plugin --appimage-extract >/dev/null
id=au.invid.desktop
install -Dm755 "$shell" AppDir/usr/bin/invid-desktop-app
# Watch together's player, beside the app; it uses the system's WebKitGTK.
install -Dm755 "$(dirname "$shell")/invid-watch" AppDir/usr/bin/invid-watch
install -Dm644 "$root/native/icons/128x128@2x.png" "AppDir/usr/share/icons/hicolor/256x256/apps/$id.png"
ln -s usr/bin/invid-desktop-app AppDir/AppRun
ln -s "usr/share/icons/hicolor/256x256/apps/$id.png" "AppDir/$id.png"
mkdir -p AppDir/usr/share/applications
cat >"AppDir/usr/share/applications/$id.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Invid Desktop
Exec=invid-desktop-app %u
Icon=$id
StartupWMClass=$id
Terminal=false
Categories=Network;Chat;
MimeType=x-scheme-handler/invid;
DESKTOP
ln -s "usr/share/applications/$id.desktop" "AppDir/$id.desktop"
ARCH=x86_64 ./squashfs-root/usr/bin/appimagetool --runtime-file "$scratch/runtime" \
  --mksquashfs-opt=-processors --mksquashfs-opt=2 -n AppDir candidate.AppImage
chmod 755 candidate.AppImage
# No replacement of an existing package, including one created during the build.
ln -T candidate.AppImage "$dest"
sha256sum "$dest"
