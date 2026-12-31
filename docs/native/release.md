# Releasing the desktop

The Linux release host orchestrates a desktop release. The voice server has its own release; it is not published here.

## Prepare and run

1. On clean `develop`, run `python3 -B scripts/release/bump.py X.Y.Z`. It updates the native and npm versions, reads both live stable feeds for `PREVIOUS` and package digests, and creates missing notes from commits since the last reachable tag. Review the notes, record validation and untested behavior, then commit and push.
2. Open the release PR from `develop` to `master`. Master must require `release-tooling`, `native`, `native-linux`, and `session-policy`, with **Require branches to be up to date** enabled. Bring master into develop before the final candidate if necessary.
3. Run `python3 -B scripts/release/desktop.py --pr N --watch`. It starts the unsigned Windows/Linux builds for the PR head and local host checks concurrently. It publishes nothing.
4. In another terminal run `python3 -B scripts/release/desktop.py --pr N --merge`. Inspect the PR, head SHA and checks; type the PR number. Only the owner's token is accepted. The owner's merge commit remains the release authorization.
5. The watcher dispatches signing on master with the unsigned `candidate_run` receipts. Run `python3 -B scripts/release/desktop.py --pr N --approve-signing` when signing is waiting. Inspect and type the displayed run IDs. This approves only those runs' `production-signing` deployments.
6. Wait for rehearsals and host checks, then run `python3 -B scripts/release/desktop.py --pr N --publish`.

`python3 -B scripts/release/bump.py --check` validates all tracked version fields, previous-release metadata and release notes offline without writing. Bumping reads live feeds; CI deliberately does not depend on a feed that changes after release.

Without `--pr`, `desktop.py` only reads the public bridge and previous stable feeds.

## What must pass before anything is published

- The PR is from this repository's develop to master, the owner's merge is current master, and its git tree is exactly the reviewed head's tree. The head must contain master's previous commit. Strict branch protection and all successful PR CI jobs are required. Master push CI continues but is not a second release gate for identical contents.
- Both unsigned candidate workflows were dispatched on develop by the owner, triggered by the owner, and succeeded. Each manifest records version, head SHA, tree SHA, and hashes of packages and fixtures. Provenance checks compare full git tree SHAs, with no excluded paths, and verify every carried file.
- Signing runs are owner-started and owner-triggered dispatches on master. They use hosted runners and the `production-signing` environment, with Nuklez16 as its only required reviewer, owner self-review enabled and administrator bypass disabled. The environment permits only master. The signing key exists only there. The owner must explicitly approve; no script approves automatically.
- Windows package/installer checks, Linux payload/upgrade checks, and Ubuntu/Fedora install checks pass. Reusing a candidate skips its build job, not the checks it already passed. Linux install checks run again on the promoted artifact. Workspace tests are skipped only with successful CI evidence of the actual identical checkout tree; missing evidence runs them.
- Signed updates are rehearsed from PREVIOUS on all five targets, and from 1.0.0 on Windows 2022 plus all three Linux package kinds: nine installed jobs. Only the redundant 1.0.0/Windows 2025 cell is removed; PREVIOUS still covers Windows 2025. Every cell refuses a damaged download before installing valid bytes and reopening the same protected profile.
- `test-native-desktop.sh`, `test-native-profile.sh`, and `test-native-accessibility.sh` pass on the release host. They run concurrently with GitHub work, each with isolated test profiles and a log.
- The package signatures and checksums match; the three legacy 1.0.0 `latest.json` feeds remain unchanged; stable feeds still offer the rehearsed previous release (or this exact release on a retry).

All host futures must succeed. Immediately before publication the bridge checks and owner-merge approval checks run again. GitHub release assets are read back before publishing the release, then Linux and Windows feeds are published and every public file is downloaded and compared.

## The bot helper

Each release also carries `invid-bot`, the program that connects a bot to a voice server (`native/bot`). Its version is the desktop version; `bump.py` moves both. There are two programs, each with a `.sha256` and a `.sig` beside it:

- `invid-bot_<version>_linux-x64`
- `invid-bot_<version>_windows-x64.exe`

They are bare programs, not archives, like the AppImage: the checksum and signature cover the very file that runs. On Linux, `chmod +x` it after downloading.

`invid-bot` is a release download only and never enters an update feed. It is not one of `PACKAGES` in `scripts/release/fixture.py`, which names everything the feeds and the installed-upgrade rehearsals use. `test_bot.py` runs both feed publishing scripts against a stand-in bucket and fails if a bot file reaches a feed or the bucket. The names are in `scripts/release/bot.py`.

How the files are checked:

1. The `linux-x64` and `windows-x64` jobs build the helper on its own, so no other package's features reach it. `bot.py` then checks the program and what it says about itself (below), and adds it to the release files with its checksum. The Linux program may need only the C library and `libgcc_s`, no private glibc symbols, and no glibc newer than Debian 12's 2.36 (the job builds on Ubuntu 22.04, 2.35); the job also runs it in a bare Debian 12 container. The Windows program must be a 64-bit console program with the C runtime linked in, not named in its import or delay-load tables.
2. The candidate manifest records it. `provenance.py` refuses a candidate whose files are not exactly the expected set, so one without the helper can't be created, promoted or signed. The `ubuntu` job runs the promoted Linux file again.
3. `sign-release.sh` signs it in the same `production-signing` step, with the same key and format as the packages, and verifies it with `invid-update bot-linux` or `bot-windows`. The signature binds the version and the file name; the native app (1.1.0 and later) never accepts it as an update package. 1.0.0 has a different updater, which checks the signature over the bytes and the signed version but not the file name; what keeps the helper from those clients is that no feed offers it. Like the installer, the Windows program has no Authenticode signature, so SmartScreen may warn about it.
4. `desktop.py` checks the checksum and signature again and refuses a missing or unexpected file. The files are then uploaded to the GitHub release and read back with the rest.

The helper must answer two flags without configuration, network access or a state folder. `invid-bot --version` prints exactly `invid-bot X.Y.Z`. `invid-bot --about` succeeds, and its first line is exactly `invid-bot X.Y.Z helper`. The placeholder that stood in `native/bot` before the working helper doesn't answer `--about`, so `bot.py` refuses it and the candidate run fails, before anything is merged or signed.

A candidate run does everything except step 3's signing and step 4. Signing the bot files with the production key is first exercised in the next real release after 1.19.0. If that step fails, nothing is published, but the fix needs a new pull request and new candidates.

## Windows crash symbols

The unsigned Windows candidate run keeps `invid_shell.pdb` as its own artifact, `invid-desktop-windows-x64-pdb`. It is not in the installer or the ZIP. Signing signs that run's exe unchanged, so this PDB matches the released app. Keep it: without it, a Windows crash backtrace shows only addresses, not functions and lines. GitHub deletes run artifacts after the repository's retention period, so download it for each release.

## Receipts and recovery

State is private to the owner at `~/.local/state/invid-release/<version>/<head-sha>/`. It contains candidate/signing/rehearsal run IDs, bound artifact hashes, local-check success receipts and logs, and a checksum-bound copy of the verifier. Successful builds and local checks are reused. A changed revision uses separate state. Run status is polled every 15 seconds; merge status every 60 seconds.

A failed script prints its log path and receives no success receipt. Fix the cause and rerun the command. For a failed workflow, rerun only failed jobs through GitHub, preserving successful builds and the existing run ID. Changed or expired artifacts stop promotion; do not silently rebuild a passing candidate or replace its receipt. A changed source tree needs a newly reviewed candidate. Never change a published version's bytes.

The orchestration lock prevents simultaneous promotions. Merge and signing approval commands are independent control operations, so they work while another terminal watches. They revalidate provenance after typed confirmation. If publication stops part-way, inspect the GitHub release and both feeds before retrying the same command; every retry must use the same files.

## Performance and audit

The source audit found no explicit git SHA, branch, or build-time injection in tracked build.rs files, Rust env!/option_env! uses, or packaging scripts. Versions come from tracked manifests. This is not a claim of reproducible package archives: the optimization signs the same stored package bytes, rather than rebuilding them.

Rust caches are separate per CI/signing job. Linux workflow builds use mold; local linker configuration is unchanged. Windows rust-lld must pass the existing GPUI and installer checks. Session-policy stays together because the measured Windows job dominates elapsed CI time.
