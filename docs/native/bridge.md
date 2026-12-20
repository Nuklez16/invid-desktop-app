# Desktop upgrade path

**The 1.0.0 bridge is retired (20 December 2026).** Every installation now runs 1.2.9, the native app, so the bridge's source was removed from this repository: the Tauri and WebView app (`src/`, `src-tauri/`), its setup app (`setup/`) and its browser tests (`tests/e2e/`). What the native app used from there moved into `native/`: the engine (`native/engine`), the screen capture files (`native/capture/src`), the voice TLS policy (`native/core/src/voice_tls.rs`), the icons (`native/icons`) and the updater's pinned public key (`invid-update`).

## How installations got here

| Installed client | Update feed under its platform prefix | Next install |
|---|---|---|
| 0.x | `latest.json` | Signed 1.0.0 only, the bridge |
| 1.0.0 | `stable-v1.json` | The native app, after handing off its protected profile |
| Native | `stable-v1.json` | Later native releases |

0.x clients cannot read a minimum-version field, so they went through 1.0.0. On its way out, 1.0.0 sealed the person's preferences, saved session, bookmarks, sounds and encryption devices into `handoff-v1.sealed` with DPAPI or Secret Service protection, and the native app imported that on first start into `native-profile-v1.sealed`.

## What stays, and why

- **The published v1.0.0 release on GitHub.** The Linux AppImage build takes its AppImage runtime from the published 1.0.0 AppImage, pinned by SHA-256 (`native/packaging/linux/build-release.sh`), and the release workflows install the published 1.0.0 packages to test upgrading over them. Do not delete that release or its files.
- **The legacy feed.** `latest.json` on `updates.invid.au` still offers 1.0.0, and the publish scripts advance only `stable-v1.json` (`scripts/upgrade-feed.sh`). With no 0.x installation left, nothing reads it; it can stay as it is.
- **The 1.0.0 handoff import.** `invid-core`'s `migration` module and `invid_engine::handoff` still import a 1.0.0 handoff on first start. No installation needs this any more. Removing it is a separate change.
- **The Tauri CLI.** It is the only npm dependency left (`package.json`). Release signing uses its signer (`native/packaging/sign-release.sh`), and the native updater checks those signatures against the same pinned key every release has used.

The bridge's release procedures, test evidence and acceptance runs are in git history: `git log -- docs/native/bridge.md`.
