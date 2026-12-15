#!/usr/bin/env bash
set -euo pipefail

# Publishes the Linux packages from a "Linux x64 packages" build to the update
# feed. Run by scripts/publish-local.sh with the release env file.
: "${R2_ACCOUNT_ID:?Set R2_ACCOUNT_ID in the release env file}"
: "${AWS_ACCESS_KEY_ID:?Set AWS_ACCESS_KEY_ID in the release env file}"
: "${AWS_SECRET_ACCESS_KEY:?Set AWS_SECRET_ACCESS_KEY in the release env file}"

bucket=invid-desktop-updates
prefix=linux-x64
origin=https://updates.invid.au
endpoint="https://${R2_ACCOUNT_ID}.r2.cloudflarestorage.com"
version=$(node -p "require('./package.json').version")
artifact_dir=${1:?Provide the downloaded Linux artifact directory}

# The updater looks for linux-x86_64-<bundle type>, the way the app was
# installed. There is no plain linux-x86_64 entry: an app that can't tell how
# it was installed gets no update rather than the wrong kind.
declare -A files=(
  [appimage]="Invid.Desktop_${version}_amd64.AppImage"
  [deb]="Invid.Desktop_${version}_amd64.deb"
  [rpm]="Invid.Desktop-${version}-1.x86_64.rpm"
)
declare -A suffix=([appimage]=x86_64.AppImage [deb]=amd64.deb [rpm]=x86_64.rpm)

scratch=$(mktemp -d -p "${TMPDIR:-/var/tmp}")
trap 'rm -rf "$scratch"' EXIT
r2() { aws --endpoint-url "$endpoint" "$@"; }

declare -A keys shas
(cd native && cargo build --release --locked -p invid-update)
for kind in appimage deb rpm; do
  file="$artifact_dir/${files[$kind]}"
  [[ -s $file && -s $file.sig && -s $file.sha256 ]] || { printf 'Missing %s, its .sig or its .sha256 for version %s.\n' "${files[$kind]}" "$version" >&2; exit 1; }
  (cd "$artifact_dir" && sha256sum --check --quiet "${files[$kind]}.sha256")
  native/target/release/invid-update "$kind" "$version" "$file"
  shas[$kind]=$(sha256sum "$file" | cut -d ' ' -f 1)
  keys[$kind]="$prefix/${version}/InvidDesktop-${shas[$kind]}-${suffix[$kind]}"
done

source scripts/upgrade-feed.sh
select_feed
if r2 s3api head-object --bucket "$bucket" --key "$feed_key" >/dev/null 2>"$scratch/head.err"; then
  r2 s3 cp "s3://$bucket/$feed_key" "$scratch/current.json" --only-show-errors
  status=200
elif grep -Eq '\(404\)|Not Found' "$scratch/head.err"; then
  status=404
else
  cat "$scratch/head.err" >&2
  printf 'Could not read the current Linux update feed from R2.\n' >&2
  exit 1
fi

node --input-type=module - "$version" "$origin" "$status" "$scratch" \
  "${keys[appimage]}" "$artifact_dir/${files[appimage]}.sig" \
  "${keys[deb]}" "$artifact_dir/${files[deb]}.sig" \
  "${keys[rpm]}" "$artifact_dir/${files[rpm]}.sig" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";

const [version, origin, status, directory, ...pairs] = process.argv.slice(2);
const stableVersion = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
if (!stableVersion.test(version)) throw new Error("Expected a stable X.Y.Z version.");

const platforms = {};
for (const [i, kind] of ["appimage", "deb", "rpm"].entries()) {
  const signature = readFileSync(pairs[i * 2 + 1], "utf8").trim();
  if (!signature) throw new Error(`Missing the Tauri updater signature for the ${kind}.`);
  platforms[`linux-x86_64-${kind}`] = { url: `${origin}/${pairs[i * 2]}`, signature };
}

if (status === "200") {
  const current = JSON.parse(readFileSync(`${directory}/current.json`, "utf8"));
  if (!stableVersion.test(current.version)) throw new Error("The feed contains an invalid version.");
  const installed = current.version.split(".").map(BigInt);
  const candidate = version.split(".").map(BigInt);
  const changedPart = candidate.findIndex((part, i) => part !== installed[i]);
  const sameArtifacts = Object.entries(platforms).every(([key, { url }]) => current.platforms?.[key]?.url === url);
  if (changedPart < 0 ? !sameArtifacts : candidate[changedPart] < installed[changedPart]) {
    throw new Error("The Linux update feed already has this version or a newer version.");
  }
}

writeFileSync(`${directory}/latest.json`, JSON.stringify({ version, platforms }, null, 2) + "\n");
JS

for kind in appimage deb rpm; do
  r2 s3 cp "$artifact_dir/${files[$kind]}" "s3://$bucket/${keys[$kind]}" \
    --content-type application/octet-stream --cache-control 'public,max-age=31536000,immutable' --only-show-errors
  r2 s3 cp "s3://$bucket/${keys[$kind]}" "$scratch/remote" --only-show-errors
  printf '%s  %s\n' "${shas[$kind]}" "$scratch/remote" | sha256sum --check --quiet
  curl --proto '=https' -fsS --max-time 180 --max-filesize 536870912 --retry 3 "$origin/${keys[$kind]}" -o "$scratch/public.bin"
  cmp "$scratch/remote" "$scratch/public.bin"
  rm -f "$scratch/remote"
  printf 'Uploaded %s\n' "${files[$kind]}"
done

seed_bridge_feed
r2 s3 cp "$scratch/latest.json" "s3://$bucket/$feed_key" \
  --content-type application/json --cache-control 'no-store' --only-show-errors
r2 s3 cp "s3://$bucket/$feed_key" "$scratch/published.json" --only-show-errors
cmp "$scratch/latest.json" "$scratch/published.json"
# A successful bucket read alone does not establish public availability.
curl --fail --silent --show-error --max-time 20 \
  "$origin/$feed_key?published=$(date +%s)" -o "$scratch/public.json"
cmp "$scratch/latest.json" "$scratch/public.json"
printf 'Verified %s update %s at %s/%s\n' "$prefix" "$version" "$origin" "$feed_key"
