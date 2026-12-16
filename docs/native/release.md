# Releasing the desktop

`scripts/release/desktop.py` builds, rehearses and publishes a desktop release from the Linux release host. It does not build or change the voice server. (1.1.0 was released together with the server; see [paired-release.md](paired-release.md).)

## Before

1. Set the version in `package.json`, `package-lock.json`, `native/shell/Cargo.toml`, `native/setup/Cargo.toml`, `native/Cargo.lock` and `VERSION` in `scripts/release/fixture.py`. Set `PREVIOUS` and `PREVIOUS_DIGESTS` there to the version and package hashes the stable feeds offer now.
2. Write `docs/native/<version>-notes.md`. It becomes the GitHub release text, so list what was not tested.
3. Open a pull request from `develop` to `master`. The owner merges it with a merge commit once its checks pass. The merge is the release authorisation.

## Commands

```sh
python3 -B -m unittest discover -s scripts/release
python3 -B scripts/release/desktop.py                       # reads the public feeds only
python3 -B scripts/release/desktop.py --pr N --watch        # builds, signs and rehearses; publishes nothing
python3 -B scripts/release/desktop.py --pr N --publish      # the same checks, then publishes
```

Builds and rehearsals that already passed for the same revision are not repeated. Their run IDs and package hashes are kept in `~/.local/state/invid-release/<version>/`.

## What must pass before anything is published

- The merge is the owner's, its contents are exactly the reviewed `develop`, and `master`'s own checks passed.
- The Windows and Linux packages are built and signed from that commit, and their signatures and hashes are right.
- The installed app updates itself on disposable Windows and Linux machines, from 1.0.0 and from the previous release. Each refuses a damaged download first, then installs the signed one and reopens the same protected profile.
- `test-native-desktop.sh`, `test-native-profile.sh` and `test-native-accessibility.sh` pass on the release host.
- The three 1.0.0 `latest.json` feeds have not changed, and each stable feed offers the expected previous release.

The GitHub release goes up first, then the Linux and Windows `stable-v1.json` feeds. Every public file is downloaded again and compared.

## If it stops part-way

Find out which of the GitHub release and the two feeds are public before doing anything else. Run the same command again for a passing fault such as a network error. Never replace a published version with different files; fix the fault and release a new version. Do not downgrade installed apps.
