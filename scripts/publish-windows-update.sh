#!/usr/bin/env bash
set -euo pipefail

# Run by scripts/publish-local.sh with the release env file, or by the
# Windows workflows with their secrets.
: "${R2_ACCOUNT_ID:?Set R2_ACCOUNT_ID in the release env file, or UPDATE_R2_ACCOUNT_ID in GitHub Actions}"
: "${AWS_ACCESS_KEY_ID:?Set AWS_ACCESS_KEY_ID in the release env file, or UPDATE_R2_ACCESS_KEY_ID in GitHub Actions}"
: "${AWS_SECRET_ACCESS_KEY:?Set AWS_SECRET_ACCESS_KEY in the release env file, or UPDATE_R2_SECRET_ACCESS_KEY in GitHub Actions}"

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

# Read and verify through the R2 API. The public hostname can refuse a CI
# runner (bot protection answers 403), and that says nothing about the bucket.
r2() { aws --endpoint-url "$endpoint" "$@"; }

source scripts/upgrade-feed.sh
select_feed
if r2 s3api head-object --bucket "$bucket" --key "$feed_key" >/dev/null 2>"$scratch/head.err"; then
  r2 s3 cp "s3://$bucket/$feed_key" "$scratch/current.json" --only-show-errors
  status=200
elif grep -Eq '\(404\)|Not Found' "$scratch/head.err"; then
  status=404
else
  cat "$scratch/head.err" >&2
  printf 'Could not read the current update feed from R2.\n' >&2
  exit 1
fi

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

r2 s3 cp "$installer" "s3://$bucket/$installer_key" \
  --content-type application/octet-stream --cache-control 'public,max-age=31536000,immutable' --only-show-errors
r2 s3 cp "s3://$bucket/$installer_key" "$scratch/remote.exe" --only-show-errors
printf '%s  %s\n' "$sha" "$scratch/remote.exe" | sha256sum --check

seed_bridge_feed
r2 s3 cp "$scratch/latest.json" "s3://$bucket/$feed_key" \
  --content-type application/json --cache-control 'no-store' --only-show-errors
r2 s3 cp "s3://$bucket/$feed_key" "$scratch/published.json" --only-show-errors
cmp "$scratch/latest.json" "$scratch/published.json"
printf 'Published Windows x64 update %s to %s/%s\n' "$version" "$bucket" "$feed_key"

# Installed apps fetch the feed from the public hostname. Report what this
# runner sees there without failing a publish that is already in the bucket.
public=$(curl --silent --max-time 20 --output /dev/null --write-out '%{http_code}' \
  "$origin/$feed_key?published=$(date +%s)" || true)
if [[ $public == 200 ]]; then
  printf 'The feed is public at %s/%s\n' "$origin" "$feed_key"
else
  printf '::warning::%s/%s answered %s to this runner. Check it from a normal network before relying on the update.\n' \
    "$origin" "$feed_key" "$public"
fi
