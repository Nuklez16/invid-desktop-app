# Sourced by both release scripts. Legacy clients cannot interpret minimumVersion.
# Initialise the bridge's own stable URL before exposing it to legacy clients.
select_feed() {
  if [[ $version == 1.0.0 ]]; then
    feed_key="$prefix/latest.json"
  elif [[ $version =~ ^1\.([1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    feed_key="$prefix/stable-v1.json"
    r2 s3 cp "s3://$bucket/$prefix/latest.json" "$scratch/bridge.json" --only-show-errors
    node -e 'if (JSON.parse(require("node:fs").readFileSync(process.argv[1])).version !== "1.0.0") throw Error("Publish the signed 1.0.0 bridge first")' "$scratch/bridge.json"
  else
    printf 'Expected 1.0.0 or a stable 1.1+ release.\n' >&2
    return 1
  fi
}

seed_bridge_feed() {
  [[ $version == 1.0.0 ]] || return 0
  local key="$prefix/stable-v1.json"
  if r2 s3api head-object --bucket "$bucket" --key "$key" >/dev/null 2>"$scratch/seed.err"; then
    r2 s3 cp "s3://$bucket/$key" "$scratch/seed.json" --only-show-errors
    cmp "$scratch/latest.json" "$scratch/seed.json" || return 1
  elif grep -Eq '\(404\)|Not Found' "$scratch/seed.err"; then
    r2 s3api put-object --bucket "$bucket" --key "$key" --if-none-match '*' \
      --body "$scratch/latest.json" --content-type application/json --cache-control no-store >/dev/null
    r2 s3 cp "s3://$bucket/$key" "$scratch/seed.json" --only-show-errors
    cmp "$scratch/latest.json" "$scratch/seed.json" || return 1
  else
    cat "$scratch/seed.err" >&2
    return 1
  fi
  curl --fail --silent --show-error --max-time 20 "$origin/$key" -o "$scratch/public.json"
  cmp "$scratch/latest.json" "$scratch/public.json"
}
