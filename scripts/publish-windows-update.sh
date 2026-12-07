#!/usr/bin/env bash
set -euo pipefail

: "${R2_ACCOUNT_ID:?Set UPDATE_R2_ACCOUNT_ID in GitHub Actions variables or secrets}"
: "${AWS_ACCESS_KEY_ID:?Set UPDATE_R2_ACCESS_KEY_ID in GitHub Actions secrets}"
: "${AWS_SECRET_ACCESS_KEY:?Set UPDATE_R2_SECRET_ACCESS_KEY in GitHub Actions secrets}"

bucket=invid-desktop-updates
prefix=windows-x64
origin=https://updates.invid.au
endpoint="https://${R2_ACCOUNT_ID}.r2.cloudflarestorage.com"
version=$(node -p "require('./package.json').version")
artifact_dir=${1:?Provide the downloaded Windows artifact directory}

shopt -s nullglob
installers=("$artifact_dir"/*_x64-setup.exe)
if [[ ${#installers[@]} -ne 1 || ${installers[0]##*/} != *"_${version}_x64-setup.exe" ]]; then
  printf 'Expected one x64 installer for version %s.\n' "$version" >&2
  exit 1
fi
installer=${installers[0]}
signature="${installer}.sig"
(
  cd "$artifact_dir"
  sha256sum --check "${installer##*/}.sha256"
)

scratch=$(mktemp -d)
sha=$(sha256sum "$installer" | cut -d ' ' -f 1)
installer_key="$prefix/${version}/InvidDesktop-${sha}-setup.exe"
installer_url="$origin/$installer_key"
feed_key="$prefix/latest.json"

status=$(curl --silent --show-error --max-time 20 --output "$scratch/current.json" \
  --write-out '%{http_code}' "$origin/$feed_key?check=$(date +%s)")
case "$status" in
  200|404) ;;
  *) printf 'Unexpected response %s from the update domain.\n' "$status" >&2; exit 1 ;;
esac

node --input-type=module - "$version" "$installer_url" "$signature" "$status" "$scratch" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";

const [version, url, sigPath, status, directory] = process.argv.slice(2);
const stableVersion = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
if (!stableVersion.test(version)) throw new Error("Expected a stable X.Y.Z version.");

const signature = readFileSync(sigPath, "utf8").trim();
if (!signature) throw new Error("Missing Tauri updater signature.");

if (status === "200") {
  const current = JSON.parse(readFileSync(`${directory}/current.json`, "utf8"));
  if (!stableVersion.test(current.version)) throw new Error("The feed contains an invalid version.");

  const installed = current.version.split(".").map(BigInt);
  const candidate = version.split(".").map(BigInt);
  const changedPart = candidate.findIndex((part, i) => part !== installed[i]);
  const sameArtifact = current.platforms?.["windows-x86_64"]?.url === url;
  if (changedPart < 0 ? !sameArtifact : candidate[changedPart] < installed[changedPart]) {
    throw new Error("The update feed already has this version or a newer version.");
  }
}

writeFileSync(`${directory}/latest.json`, JSON.stringify({
  version,
  platforms: { "windows-x86_64": { url, signature } },
}, null, 2) + "\n");
JS

aws --endpoint-url "$endpoint" s3 cp "$installer" "s3://$bucket/$installer_key" \
  --content-type application/octet-stream --cache-control 'public,max-age=31536000,immutable' --only-show-errors
curl --fail --silent --show-error --retry 3 --retry-all-errors --max-time 60 "$installer_url" \
  --output "$scratch/remote.exe"
printf '%s  %s\n' "$sha" "$scratch/remote.exe" | sha256sum --check

aws --endpoint-url "$endpoint" s3 cp "$scratch/latest.json" "s3://$bucket/$feed_key" \
  --content-type application/json --cache-control 'no-store' --only-show-errors
curl --fail --silent --show-error --retry 3 --retry-all-errors --max-time 20 \
  "$origin/$feed_key?published=$(date +%s)" --output "$scratch/published.json"
cmp "$scratch/latest.json" "$scratch/published.json"
printf 'Published Windows x64 update %s at %s/%s\n' "$version" "$origin" "$feed_key"
