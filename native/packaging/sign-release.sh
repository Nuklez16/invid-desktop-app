#!/usr/bin/env bash
# Sign already-tested candidate bytes with the existing updater format.
set -euo pipefail
if [[ $# != 2 ]]; then
    echo "Usage: $0 {windows|linux} ARTIFACT_DIRECTORY" >&2
    exit 2
fi
cd "$(dirname "$0")/../.."
: "${TAURI_SIGNING_PRIVATE_KEY:?The production signing environment must provide its updater key}"
version=$(node -p "require('./package.json').version")
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
artifact=$(realpath -e "$2")
signer=$PWD/node_modules/.bin/tauri
verifier=$PWD/native/target/release/invid-update
case "$1" in
    windows) types=(windows bot-windows) ;;
    linux) types=(deb rpm appimage bot-linux) ;;
    *) exit 2 ;;
esac

for kind in "${types[@]}"; do
    case "$kind" in
        windows) file="Invid.Desktop_${version}_x64-setup.exe" ;;
        deb) file="Invid.Desktop_${version}_amd64.deb" ;;
        rpm) file="Invid.Desktop-${version}-1.x86_64.rpm" ;;
        appimage) file="Invid.Desktop_${version}_amd64.AppImage" ;;
        # The bot helper: a release download, never an update package.
        bot-windows) file="invid-bot_${version}_windows-x64.exe" ;;
        bot-linux) file="invid-bot_${version}_linux-x64" ;;
    esac
    (
        cd "$artifact"
        [[ -s $file && -s $file.sha256 && ! -e $file.sig ]]
        [[ $(tr -d '\r' < "$file.sha256") == "$(sha256sum "$file")" ]]
        sha256sum --strict --check "$file.sha256"
        # The signer prints an example manifest. Keep the signing output out of the logs.
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD=${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-} \
            "$signer" signer sign --app-version "$version" "$file" >/dev/null
        "$verifier" "$kind" "$version" "$file"
        sha256sum --strict --check "$file.sha256"
    )
done
