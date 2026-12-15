#!/usr/bin/env bash
# Publishes a build to the update feeds from this machine, not from GitHub
# Actions. GitHub still builds and signs the packages, which needs Windows and
# the Tauri signing key; this downloads that build and publishes it with the
# R2 keys from the release env file:
#
#   scripts/publish-local.sh <run id> <verified directory>
#
# A "Windows x64 installer" run goes to windows-x64/stable-v1.json
# (publish-windows-update.sh), a "Linux x64 packages" run to
# linux-x64/stable-v1.json (publish-linux-update.sh).
#
# The env file (INVID_RELEASE_ENV, by default /root/.config/invid/release.env)
# must be readable only by its owner and set R2_ACCOUNT_ID, R2_ACCESS_KEY_ID
# and R2_SECRET_ACCESS_KEY (or the GitHub secrets' names, UPDATE_R2_*). It is read, never sourced, so it runs nothing.
set -euo pipefail

run_id=${1:?Give the run id of a Windows x64 installer or Linux x64 packages run on master}
env_file=${INVID_RELEASE_ENV:-/root/.config/invid/release.env}
repo=Nuklez16/invid-desktop-app
here=$(cd "$(dirname "$0")/.." && pwd)

[[ -f $env_file ]] || { printf 'No release env file at %s.\n' "$env_file" >&2; exit 1; }
if [[ $(stat -c '%a' "$env_file") != 600 && $(stat -c '%a' "$env_file") != 400 ]]; then
  printf '%s can be read by other users; chmod 600 it first.\n' "$env_file" >&2
  exit 1
fi
value() { sed -n "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*//p" "$env_file" | tail -n1 | sed -e 's/[[:space:]]*$//' -e "s/^\(['\"]\)\(.*\)\1$/\2/"; }
# The keys are an R2 API token's. R2 takes the S3 protocol, so the uploads go
# through the AWS CLI, pointed at R2, which reads them as AWS_*. Nothing goes
# to Amazon. The GitHub secrets' names (UPDATE_R2_*) and AWS_* work too.
first() { local name found; for name; do found=$(value "$name"); if [[ -n $found ]]; then printf '%s' "$found"; return 0; fi; done; return 0; }
R2_ACCOUNT_ID=$(first R2_ACCOUNT_ID UPDATE_R2_ACCOUNT_ID)
AWS_ACCESS_KEY_ID=$(first R2_ACCESS_KEY_ID UPDATE_R2_ACCESS_KEY_ID AWS_ACCESS_KEY_ID)
AWS_SECRET_ACCESS_KEY=$(first R2_SECRET_ACCESS_KEY UPDATE_R2_SECRET_ACCESS_KEY AWS_SECRET_ACCESS_KEY)
[[ -n $R2_ACCOUNT_ID ]] || { printf 'R2_ACCOUNT_ID is empty in %s.\n' "$env_file" >&2; exit 1; }
[[ -n $AWS_ACCESS_KEY_ID ]] || { printf 'R2_ACCESS_KEY_ID is empty in %s.\n' "$env_file" >&2; exit 1; }
[[ -n $AWS_SECRET_ACCESS_KEY ]] || { printf 'R2_SECRET_ACCESS_KEY is empty in %s.\n' "$env_file" >&2; exit 1; }
export R2_ACCOUNT_ID AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY
export AWS_DEFAULT_REGION=auto AWS_REQUEST_CHECKSUM_CALCULATION=WHEN_REQUIRED AWS_RESPONSE_CHECKSUM_VALIDATION=WHEN_REQUIRED

# Only a finished, successful build of master's current commit.
read -r branch conclusion sha workflow < <(gh run view "$run_id" --repo "$repo" --json headBranch,conclusion,headSha,workflowName \
  -q '"\(.headBranch) \(.conclusion) \(.headSha) \(.workflowName | gsub(" "; "_"))"')
case $workflow in
  Windows_x64_installer | Windows_x64_update) artifact=invid-desktop-windows-x64 publish=scripts/publish-windows-update.sh ;;
  Linux_x64_packages) artifact=invid-desktop-linux-x64 publish=scripts/publish-linux-update.sh ;;
  *) printf 'Run %s is "%s", not a Windows or Linux build.\n' "$run_id" "${workflow//_/ }" >&2; exit 1 ;;
esac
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
gh run download "$run_id" --repo "$repo" --name "$artifact" --dir "$scratch/artifact"
rehearsed=${2:?Provide the directory of verified candidates}
for file in "$scratch/artifact"/*; do
  [[ -f $file && ! -L $file ]]
  cmp "$file" "$rehearsed/${file##*/}"
done
cd "$scratch/source"
[[ -f $publish ]] || { printf '%s built %s, which has no %s.\n' "$run_id" "${sha:0:7}" "$publish" >&2; exit 1; }
bash "$publish" "$scratch/artifact"
