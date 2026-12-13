#!/usr/bin/env bash
# Publishes a Windows build to the update feed from this machine, not from
# GitHub Actions. GitHub still builds and signs the installer, which needs
# Windows and the Tauri signing key; this downloads that build and runs
# publish-windows-update.sh with the R2 keys from the release env file.
#
#   scripts/publish-local.sh <run id of a "Windows x64 installer" run on master>
#
# The env file (INVID_RELEASE_ENV, by default /root/.config/invid/release.env)
# must be readable only by its owner and set R2_ACCOUNT_ID, AWS_ACCESS_KEY_ID
# and AWS_SECRET_ACCESS_KEY. It is read, never sourced, so it runs nothing.
set -euo pipefail

run_id=${1:?Give the run id of a Windows x64 installer run on master}
env_file=${INVID_RELEASE_ENV:-/root/.config/invid/release.env}
repo=Nuklez16/invid-desktop-app
here=$(cd "$(dirname "$0")/.." && pwd)

[[ -f $env_file ]] || { printf 'No release env file at %s.\n' "$env_file" >&2; exit 1; }
if [[ $(stat -c '%a' "$env_file") != 600 && $(stat -c '%a' "$env_file") != 400 ]]; then
  printf '%s can be read by other users; chmod 600 it first.\n' "$env_file" >&2
  exit 1
fi
value() { sed -n "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*//p" "$env_file" | tail -n1 | sed -e 's/[[:space:]]*$//' -e "s/^\(['\"]\)\(.*\)\1$/\2/"; }
R2_ACCOUNT_ID=$(value R2_ACCOUNT_ID)
AWS_ACCESS_KEY_ID=$(value AWS_ACCESS_KEY_ID)
AWS_SECRET_ACCESS_KEY=$(value AWS_SECRET_ACCESS_KEY)
for name in R2_ACCOUNT_ID AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY; do
  [[ -n ${!name} ]] || { printf '%s is empty in %s.\n' "$name" "$env_file" >&2; exit 1; }
done
export R2_ACCOUNT_ID AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY
export AWS_DEFAULT_REGION=auto AWS_REQUEST_CHECKSUM_CALCULATION=WHEN_REQUIRED AWS_RESPONSE_CHECKSUM_VALIDATION=WHEN_REQUIRED

# Only a finished, successful build of master's current commit.
read -r branch conclusion sha workflow < <(gh run view "$run_id" --repo "$repo" --json headBranch,conclusion,headSha,workflowName \
  -q '"\(.headBranch) \(.conclusion) \(.headSha) \(.workflowName | gsub(" "; "_"))"')
[[ $workflow == Windows_x64_installer || $workflow == Windows_x64_update ]] || { printf 'Run %s is "%s", not a Windows build.\n' "$run_id" "${workflow//_/ }" >&2; exit 1; }
[[ $branch == master && $conclusion == success ]] || { printf 'Run %s is on %s and ended %s; publish only a successful master build.\n' "$run_id" "$branch" "$conclusion" >&2; exit 1; }
git -C "$here" fetch -q origin master
master=$(git -C "$here" rev-parse origin/master)
[[ $sha == "$master" ]] || { printf 'Run %s built %s, but master is now %s.\n' "$run_id" "${sha:0:7}" "${master:0:7}" >&2; exit 1; }

# The build's own commit, in a scratch worktree: the publish script reads the
# version from its package.json, and your checkout stays as it is.
scratch=$(mktemp -d -p "${TMPDIR:-/var/tmp}")
cleanup() { git -C "$here" worktree remove --force "$scratch/source" 2>/dev/null || true; rm -rf "$scratch"; }
trap cleanup EXIT
git -C "$here" worktree add -q --detach "$scratch/source" "$sha"
gh run download "$run_id" --repo "$repo" --name invid-desktop-windows-x64 --dir "$scratch/artifact"
cd "$scratch/source"
bash scripts/publish-windows-update.sh "$scratch/artifact"
