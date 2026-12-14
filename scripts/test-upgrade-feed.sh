#!/usr/bin/env bash
set -euo pipefail
source scripts/upgrade-feed.sh
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
bucket=fixture
origin=https://invalid.example
# An isolated mapping of S3 reads. No credentials or public network.
r2() {
  case "$1 $2" in
    's3 cp') cp "$scratch/${3##*/}.remote" "$4" ;;
    's3api head-object') [[ -e $scratch/stable-v1.json.remote ]] || { echo '(404)' >&2; return 1; } ;;
    's3api put-object') cp "$scratch/latest.json" "$scratch/stable-v1.json.remote" ;;
    *) return 1 ;;
  esac
}
curl() { cp "$scratch/stable-v1.json.remote" "$scratch/public.json"; }
for prefix in windows-x64 linux-x64; do
  rm -f "$scratch/stable-v1.json.remote"
  version=1.0.0
  select_feed
  [[ $feed_key == "$prefix/latest.json" ]]
  echo '{"version":"1.0.0"}' >"$scratch/latest.json"
  seed_bridge_feed
  seed_bridge_feed
  cp "$scratch/latest.json" "$scratch/latest.json.remote"
  version=1.1.0
  select_feed
  [[ $feed_key == "$prefix/stable-v1.json" ]]
  echo '{"version":"1.1.0"}' >"$scratch/stable-v1.json.remote"
  version=1.0.0
  if seed_bridge_feed >/dev/null 2>&1; then exit 1; fi
  version=1.0.1
  if select_feed 2>/dev/null; then exit 1; fi
  version=1.1.0
  echo '{"version":"0.7.0"}' >"$scratch/latest.json.remote"
  if select_feed 2>/dev/null; then exit 1; fi
done
