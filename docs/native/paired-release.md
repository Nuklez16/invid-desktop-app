# Publishing the 1.1.0 developer release

[Desktop PR 71](https://github.com/Nuklez16/invid-desktop-app/pull/71) and [voice PR 27](https://github.com/Nuklez16/invid-voice-server/pull/27) are a pair. The release host checks both clean develop checkouts. The owner must review and merge both PRs on GitHub. Use a merge commit. Branch protection requires passing checks and an up-to-date branch. GitHub cannot accept a self-review from the account that authored the PRs. The coordinator uses the owner's recorded merge of each PR as authorization.

The 1.1.0 release completed on 16 December 2026. The commands below document the release at the reviewed revisions. Do not rerun promotion for an already published version. The coordinator, `scripts/release/pair.py`, is kept in the `v1.1.0` tag; desktop releases now use [release.md](release.md).

## Release host

Use the existing Linux host, its GitHub login and private release environment. Keep both sibling checkouts at the reviewed develop commits. Use the installed Rust, Node, Playwright, GNOME Keyring, AWS CLI and GitHub CLI tools. Run from the desktop checkout. The first command only reads the public bridge feeds.

```sh
python3 -B scripts/release/pair.py
python3 -B -m unittest discover -s scripts/release
python3 -B scripts/release/pair.py --desktop-pr 71 --server-pr 27 --watch --promote
```

The last command waits up to 24 hours per PR for an owner merge and the required push CI jobs on master. Omit `--watch` for an immediate check. A changed PR head, unexpected merge tree, different master commit, missing job or failed workflow blocks promotion. The master-only signing jobs use the existing desktop keys. The server envelope is signed on the release host. Only public signed metadata goes to guest tests.

## Gates and order

1. Verify the exact 1.0.0 legacy feed bytes. Build the Windows installer, Linux packages and server packages on the accepted master commits. Verify package signatures, SHA-256 hashes and the server build commit.
2. Drive the actual installed desktop updater through a corrupt download and a signed upgrade on disposable Windows and Linux guests. Verify that GPUI reopens the protected handoff. Rehearse server upgrades on Debian 12 and 13 and in Windows service and tray modes. Require recovery, security and data integrity checks. No production feed is changed during these rehearsals.
3. Run the protected two-client suites and recover an encrypted message and image with the returning 1.0.0 client. Recheck owner merges, both master builds and legacy feeds.
4. Tag the reviewed server commit, verify the GitHub assets and publish the rehearsed server envelope. Check the public package hashes and repeat the history test before releasing the desktop. Verify the desktop GitHub assets and both R2 downloads before advancing each platform's stable feed. Check all three legacy feeds again.

## Interrupted releases

Run IDs, package digests and the signed public envelope are kept in `~/.local/state/invid-release/1.1.0/` under the two develop SHAs. A lock prevents concurrent runs. On a transient failure inspect the run ID, retry the failed GitHub jobs if appropriate and rerun the command with the same revisions. Changed bytes require fresh review. Never replace an already published version with a different build.

Publication across GitHub and R2 is sequential. On failure stop promotion, identify which assets and stable feeds became visible and compare public bytes against the receipts. Preserve the 1.0.0 legacy feeds, installed profiles and server backups. If data or security checks fail, investigate before any retry. Do not force a downgrade. A corrective release needs a new reviewed version.
