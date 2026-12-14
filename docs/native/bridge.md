# Desktop upgrade path

The owner requires Desktop 1.0.0 before Desktop 1.1.0. Both releases are pending. The 1.0.0 bridge keeps the current Tauri runtime, WebView origin, application identifier, updater keys and native engine. Desktop 1.1.0 is the GPUI migration target. Do not ship either from develop.

## How each client advances

| Installed client | Stable resource under its existing platform prefix | Next install |
|---|---|---|
| 0.x | latest.json | Signed 1.0.0 only |
| 1.0.0 | stable-v1.json | Signed 1.1.0 once approved and validated |
| Native | stable-v1.json | Future compatible stable updates |

An old client cannot interpret a new minimum-version field. Retain the bridge packages, initial installer and legacy feed indefinitely. For each platform publish verified immutable packages first, seed and verify the bridge-aware stable URL, then switch the legacy URL to 1.0.0. For the native release check the legacy URL still offers 1.0.0 and update only the second URL. No beta feed is involved. Keep direct downloads and package-manager upgrades on the bridge until native installer guards have been tested. The URL distinction alone does not stop manual sideloads.

The publisher builds the Rust verifier from the locked native workspace. It checks the configured public key, Minisign signature, signed version and platform suffix before upload. Publication requires explicit approval and manual master workflows. Configure required reviewers and branch restrictions for production-signing and production-publishing in GitHub before use. Naming an environment in YAML alone does not enforce reviewer approval. The workflow definitions do not provision runners.

## Handoff and recovery

1. Run the bridge in the original profile. A manual check asks the user to reopen the app. Startup checks precede session restoration to avoid competing writers.
2. Download and verify the update. Read Invid preferences, saved session, bookmarks, custom sounds and the existing encrypted device, epoch and pin stores. Decrypt in the original browser using its non-exportable wrapping key. Check device signatures, convert legacy secrets through native credential protection and preserve every original storage slot.
3. Seal the schema 1 payload with the current user's DPAPI or Secret Service protection. The Rust command writes a temporary file, syncs, decrypts and compares it, then atomically replaces `handoff-v1.sealed` in app data. A missing key, invalid record, size over 64 MiB or storage failure blocks installation. Unlock the original keyring and retry. Do not clear WebView data or regenerate device identities.
4. The native core's `migration::load_or_import` validates source version, protected contents and server trust before committing `native-profile-v1.sealed` without overwriting another import. It refuses a missing handoff on first start and never recovers over an unreadable native profile. Keep originals for recovery. Never replace a current profile with a stale snapshot.

The import function still needs integration with the production GPUI startup path, live session services and installer rollback. Test relaunch after failed installation, revoked refresh tokens, missing browser origins, stale handoffs, multi-account devices, empty profiles, large archives, KWallet and Windows DPAPI. Verify device IDs, key access, history, bookmarks and every supported preference on installed copies before retiring legacy storage. No automated deletion of source data is enabled.

## Reproduction on Debian 13 x64

- Run `npm run build`, `npm run build:setup`, `npm run test:unit` and `bash scripts/test-upgrade-feed.sh`. Run desktop.spec.ts and setup.spec.ts with Playwright. The Windows updater mock covers keyring refusal and installer ordering.
- From native run `cargo fmt --check`, `cargo test --locked -p invid-core -p invid-update` and Clippy for those packages. The CI job exercises protected import separately under a disposable Secret Service. The engine's protected round trip also needs an isolated keyring.
- Build the bridge with `cargo build --release --locked --manifest-path src-tauri/Cargo.toml --features tauri/custom-protocol`. After the build exits, bundle DEB, RPM and AppImage with the Tauri CLI. Do not smoke-test the raw executable during bundling because Tauri patches its package type.
- For local unsigned test packages run `python3 scripts/test-linux-packages.py`. It signs temporary copies with a disposable key and checks that the production verifier rejects them. It never produces distributable signatures. Verify production signatures separately in an approved release environment.
- From src-tauri/engine run the e2e_server, e2e_rotation and e2e_text Cargo integration tests with the testing feature and INVID_VOICE_SERVER_DIR pointing at the selected server. Ensure the server and bin/invid-relay exist, and inspect output for skipped tests. The packaged fixtures used the checkout's test/helpers.ts alongside the extracted server app.

## Open acceptance gates

See the [parity matrix](README.md) and [voice harness issue](https://github.com/Nuklez16/invid-desktop-app/issues/64). Passing engine tests does not resolve missing Tauri IPC in browser-only voice tests. Require signed 0.7.0 → 1.0.0 → 1.1.0 installations on Windows, Ubuntu and Fedora KDE, including interruption, rollback, package ownership and proof that skipping 1.0.0 fails safely. Windows packaging, hardware audio and video tests, native GPUI parity and performance acceptance remain outstanding.

## Development evidence on 15 December 2026

Desktop develop a32089d. Node 24.22.1 and Rust on Debian 13.7 x64. Built the locked release binary and unsigned DEB, RPM and AppImage under `src-tauri/target/release/bundle`. The three checksums verified locally. The temporary signing test verified all three packages with a disposable key and rejected that key in production mode. No production signatures were created.

- 219 frontend unit tests and 33 Playwright desktop and setup tests passed. The separate voice browser suite remains blocked under #64.
- 10 native core tests and one updater fixture passed. The protected import and engine round trip ran separately against disposable Linux keyrings. Tested refusal of bad trust data, wrong source version, missing keys, modified sealed data and re-import over corrupt native data.
- 16 engine library and communications tests passed. Twelve more integration tests passed against each of Voice Server 0.5.4 and 1.0.0 on isolated loopback. They cover encrypted voice, text, roster changes, revocation, kick and mute. The separate timing experiment was excluded from these counts.
- The extracted DEB passed display and emoji, virtual microphone and output, keyring signing, H.264 tile and click-through, and screen sharing with application sound. The AppImage passed the display and emoji test. These were smoke checks on an isolated user profile. No system package was installed.
- Headless Sway needed GLES2 on a render node. Pixman provided no capture format. Starting the session manager before PipeWire was listening also produced an empty capture. After waiting for the socket, the portal supplied 92 frames at 1280 by 720, all 92 encoded, including two keyframes. This validates the bridge path on that fixture only.
