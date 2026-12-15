# Desktop upgrade path

For 1.1.0 use the [paired release procedure](../native/paired-release.md). The historical bridge instructions below apply only to earlier releases.

Existing 0.x installations require Desktop 1.0.0 before Desktop 1.1.0. New users may install 1.1.0 directly once released. [Desktop 1.0.0](https://github.com/Nuklez16/invid-desktop-app/releases/tag/v1.0.0) was published on 15 December 2026 (Melbourne). The native successor remains in development. The 1.0.0 bridge keeps the current Tauri runtime, WebView origin, application identifier, updater keys and native engine. Desktop 1.1.0 is the GPUI migration target. Do not ship either from develop.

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
4. The native core's `migration::NativeProfile::open` validates source version, protected contents and server trust before committing `native-profile-v1.sealed` without overwriting another import. It refuses a missing handoff on first start and never recovers over an unreadable native profile. Keep originals for recovery. Never replace a current profile with a stale snapshot.

The GPUI development shell resolves the standard per-user data directory or accepts an explicit disposable directory. Installer detection, live sessions and installer rollback remain outstanding. Test relaunch after failed installation, revoked refresh tokens, missing browser origins, stale handoffs, multi-account devices, empty profiles, large archives, KWallet and Windows DPAPI. Verify device IDs, key access, history, bookmarks and every supported preference on installed copies before retiring legacy storage. No automated deletion of source data is enabled.

## Reproduction on Debian 13 x64

- Run `npm run build`, `npm run build:setup`, `npm run test:unit` and `bash scripts/test-upgrade-feed.sh`. Run desktop.spec.ts and setup.spec.ts with Playwright. The Windows updater mock covers keyring refusal and installer ordering.
- From native run `cargo fmt --check`, `cargo test --locked -p invid-core -p invid-update` and Clippy for those packages. The CI job exercises protected import separately under a disposable Secret Service. The engine's protected round trip also needs an isolated keyring.
- Build the bridge with `cargo build --release --locked --manifest-path src-tauri/Cargo.toml --features tauri/custom-protocol`. After the build exits, bundle DEB, RPM and AppImage with the Tauri CLI. Do not smoke-test the raw executable during bundling because Tauri patches its package type.
- For local unsigned test packages run `python3 scripts/test-linux-packages.py`. It signs temporary copies with a disposable key and checks that the production verifier rejects them. It never produces distributable signatures. Verify production signatures separately in an approved release environment.
- From src-tauri/engine run the e2e_server, e2e_rotation and e2e_text Cargo integration tests with the testing feature and INVID_VOICE_SERVER_DIR pointing at the selected server. Ensure the server and bin/invid-relay exist, and inspect output for skipped tests. The packaged fixtures used the checkout's test/helpers.ts alongside the extracted server app.

## Open acceptance gates

See the [parity matrix](README.md) and [voice harness issue](https://github.com/Nuklez16/invid-desktop-app/issues/64). The browser suite now connects to the engine over a test adapter. Browser tests and installed Tauri behaviour require separate validation. Require signed 0.7.0 → 1.0.0 → 1.1.0 installations on Windows, Ubuntu and Fedora KDE, including interruption, rollback, package ownership and proof that skipping 1.0.0 fails safely. Windows 10 and 11 installation, hardware audio and video tests, native GPUI parity and performance acceptance remain outstanding.

## Development evidence on 15 December 2026

Desktop develop a32089d. Node 24.22.1 and Rust on Debian 13.7 x64. Built the locked release binary and unsigned DEB, RPM and AppImage under `src-tauri/target/release/bundle`. The three checksums verified locally. The temporary signing test verified all three packages with a disposable key and rejected that key in production mode. No production signatures were created.

- 222 frontend unit tests and 34 Playwright desktop and setup tests passed. The separate voice browser suite is tracked under #64.
- 10 native core tests and one updater fixture passed. The protected import and engine round trip ran separately against disposable Linux keyrings. Tested refusal of bad trust data, wrong source version, missing keys, modified sealed data and re-import over corrupt native data.
- 16 engine library and communications tests passed. Twelve more integration tests passed against each of Voice Server 0.5.4 and 1.0.0 on isolated loopback. They cover encrypted voice, text, roster changes, revocation, kick and mute. The separate timing experiment was excluded from these counts.
- The extracted DEB passed display and emoji, virtual microphone and output, keyring signing, H.264 tile and click-through, and screen sharing with application sound. The AppImage passed the display and emoji test. These were smoke checks on an isolated user profile. No system package was installed.
- Headless Sway needed GLES2 on a render node. Pixman provided no capture format. Starting the session manager before PipeWire was listening also produced an empty capture. After waiting for the socket, the portal supplied 92 frames at 1280 by 720, all 92 encoded, including two keyframes. This validates the bridge path on that fixture only.

## Signed candidate and encrypted session checks

The [Windows build](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49337577992) at a5ec4a1 passed on Windows Server 2025, including ZIP extraction, installing the pinned 0.7.0 NSIS release, upgrading to 1.0.0 and reinstalling. The [Linux build](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49337585167) produced AppImage, DEB and RPM packages and passed Fedora smoke tests. The downloaded checksums and update signatures verified locally for all four installer formats. These packages predate the thread fix in 05bcf70. Do not promote them. The checks used the installer directly and did not exercise a running 0.7.0 client's updater.

### Browser voice checks on Linux x64

Install Node dependencies, Playwright Chromium, a D-Bus session launcher, gnome-keyring, bzip2, curl and the engine build dependencies. Build the app and setup frontend. Run `scripts/test-voice-preview.sh` from the desktop checkout with `INVID_VOICE_SERVER_DIR` set to the server checkout with a built relay or the extracted package's app directory. Use a trusted checkout on a disposable host with ports 4173 and 4174 free. The suite needs a network interface that Chromium considers online. A private network namespace with loopback and a dummy interface at 192.0.2.1/32 works without external routes after provisioning dependencies and the pinned Cisco codec.

Each page runs the testing-only Rust example over standard input and output. The adapter pins the test server certificate for QUIC, uses a temporary Secret Service, sends synthetic microphone blocks and routes synthetic video through the native encoder, encrypted relay and decoder. The Windows picker UI uses simulated sources in Chromium. Website requests are mocked. Browser HTTPS uses the local self-signed fixture. This does not validate the Tauri tunnel, actual device capture, Windows picker, compositor or hardware acceleration.

To exercise a populated upgrade, set `INVID_LEGACY_PACKAGE` to the root of a verified extracted 0.5.4 Debian package and `INVID_VOICE_SERVER_DIR` to the verified extracted 1.0.0 package's app directory. Run `scripts/test-voice-preview.sh -g 'a returning device'`. On Debian 13 the two packaged runtimes shared the same disposable data directory across a clean stop and start. After closing both pages and reopening only the recipient, the recipient decrypted the previous message and decoded the picture. The server ID, both public device bundles and certificate digest matched. This complements the signed installer and rollback rehearsal in the server repository.

With the rebuilt server package, 12 engine integration tests passed in isolation. The separate timing experiment was excluded. During concurrent browser and packaging work one rotation test recorded gaps of 254 and 218 ms against the debug limit of 250 ms. The isolated rerun passed. Repeat with controlled load before release. The thread count regression passed with two clients after the fix.

### Reviewed development builds

The [Windows](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49346783188) and [Linux](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49346790764) jobs passed on 7fc78a8, including Ubuntu and Fedora checks. Windows publication was skipped. Recheck the same workflow outputs from a trusted checkout with Python 3, Cargo and authenticated read access through the GitHub CLI.

```sh
python3 scripts/verify-bridge-builds.py 7fc78a8b2e2577f5114f1ff89ea6fa9344f7874a 49346783188 49346790764
```

The command checked the run identities, commit, branch, manual triggers, successful conclusions, six SHA-256 checksums and four update signatures. The standalone setup bootstrapper and ZIP had checksums only. The verifier also rejected a mismatched commit and a bad checksum in isolated negative checks. These are internal build results. They do not validate an installed client's complete signed upgrade path or a production publication.

A killed QUIC relay cannot deliver a close. The client now uses two-second keepalives and a seven-second idle timeout. This can increase idle traffic and trigger reconnection sooner during an outage. Both versions of the server passed the twelve isolated engine tests with the revised settings. Verify battery and traffic impact on real networks. The separate latency experiment was not part of those results.

### Browser voice regression and verification

On 15 December 2026 an earlier Linux x64 run used the optimised Rust preview, the rebuilt 1.0.0 server and the legacy package fixture. It finished in 9.7 minutes with 56 passes, one timeout and two dependent tests unexecuted. The sixth-device case reached the final count of one device and stalled closing Client info. The subsequent mention and poke cases are serial. They passed separately. Investigation is recorded under [#64](https://github.com/Nuklez16/invid-desktop-app/issues/64).

After explicitly foregrounding each device, three consecutive community runs with one worker yielded 24 passes, one timeout and two unexecuted cases in three minutes. The first and third passed the sixth-device case. The second stalled at the final context menu after closing the extra devices. An earlier run also stalled reconnecting the previously rejected device. The failure screenshot showed a restarting server, but teardown also stops the server. That screenshot cannot establish causality. No limit was relaxed. Reproduce with the environment above and the following command.

```sh
scripts/test-voice-preview.sh -g 'voice-community.spec.ts' --repeat-each=5
```

A subsequent run captured GNOME Keyring aborting while multiple test devices used a single Secret Service. This does not identify the cause of every earlier stall. Each browser context now owns a temporary home, session bus and supervised keyring across page reloads. A daemon exit closes the affected context. The preview adapter leaves the two packet-level probes to Rust rotation tests and still forwards production events. Use Bash 5.1 or later, gdbus, dbus-run-session and gnome-keyring-daemon. No production code, timeouts or limits changed in this fix.

On Debian 13 x64 with an isolated network and private 2 GiB /tmp, all 45 community cases passed in 2.4 minutes, including all five repetitions of device limit rejection and readmission. The full one-worker run with the 0.5.4 fixture passed 59 of 59 in 9.5 minutes with no skipped cases. No keyring daemons remained after exit. Strict TypeScript checks passed. Coverage included history pagination, archive decryption after server upgrade, changed security codes, optional history access, device removal and reconnect after SIGTERM and SIGKILL. Synthetic microphone tones do not measure hardware latency. These results cover the preview only.

### Installed Linux desktop upgrades

On 15 December 2026 (Melbourne) the signed [Linux build at d2627f7](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49361648133) passed the following isolated x64 checks. All guests used the Debian host kernel. The Ubuntu and Fedora environments were disposable systemd-nspawn filesystems. Each app ran unprivileged on Xvfb.

| Check from released 0.7.0 to 1.0.0 | Debian 13 | Ubuntu 24.04.5 | Fedora 44 |
|---|---|---|---|
| Modified AppImage rejected, original binary unchanged | Passed | Passed | Passed |
| Retry, signed AppImage installed byte for byte and restarted on stable-v1.json | Passed | Passed | Passed |
| Package manager upgrade and rendering smoke test on both versions | Untested | Passed with dpkg | Passed with RPM |

Build the verifier from a reviewed checkout with `cd native && cargo build --locked --release -p invid-update`. Place the binary at `native/target/release/invid-update` in the guest checkout. Keep both AppImages and the candidate's adjacent .sig outside /tmp. The candidate SHA-256 was `2e2ff22c9bcd70313b16909b1ece89ed0004674375f586c69cf571e272d9d769`. In a clean disposable guest with no production network access run as root from the checkout.

```sh
scripts/test-installed-appimage.sh /bridge/old.AppImage /bridge/new.AppImage
```

Install the regular application dependencies, util-linux, iproute2, diffutils, OpenSSL, Python 3, Xvfb, xauth, xdotool and dbus-run-session. The script needs private mount, PID and network namespaces and a writable tmpfs. It pins the released binary hash, serves a local HTTPS fixture, changes name resolution only inside the mount namespace and sets SSL_CERT_FILE only for the disposable app session. The installed updater receives a package with one changed byte before the test clicks Retry. No signing keys or live updates are involved. The legacy WebView profile starts empty. The test uses extract-and-run, without FUSE.

For package manager checks, verify the legacy release checksum and use `native/target/release/invid-update deb 1.0.0 PATH` or the equivalent `rpm` command with the adjacent signature. Install the legacy package with dependencies. Run `scripts/smoke-linux.sh /usr/bin/invid-desktop-app` as an unprivileged user, install the candidate over it with `dpkg -i` or `rpm -U`, check the installed version and rerun the smoke test with the same home. These runs used DejaVu Sans and software rendering. Ubuntu had no accessibility bus. Real desktop sessions, KDE Wayland, screen readers, populated credential stores, hardware acceleration and interrupted installation require separate tests.

### Installed Windows update rehearsal

The owner can manually dispatch Windows x64 installer on develop with `test_installed_bridge` enabled. This job has read-only access and runs on disposable GitHub-hosted Server 2022 and 2025 x64 guests. It skips signing and publication. It verifies the released 0.7.0 setup checksum and pins the hashes of the published 1.0.0 installer and its original detached signature. The public signature fixture comes from [build 49383463277](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49383463277). The installer was compared byte for byte with the signed build. Rehearsals use the published GitHub asset so Actions retention cannot remove this upgrade path. Do not run on an operator's workstation.

On 15 December 2026 (Melbourne) [both guests](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49371010948) installed 0.7.0, downloaded a modified installer and kept the old executable hash and registered version. After relaunch, the old updater installed the authentic package in the same location. The new client requested stable-v1.json on restart. The fixture temporarily resolves the update host to loopback on the guest, trusts a disposable test CA after discarding its signing key and removes the certificate and restores the hosts file on exit. The earlier per-user certificate enrolment stalled and that superseded run was cancelled.

[Server 2025 DPAPI validation](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49371558177) also passed the bridge requirement and protected import tests. Synthetic device, pin and epoch records retained their slots and bytes after reopening. Corruption of the destination blocked import even with an intact older source. Both tests also passed under Linux Secret Service. No live account or production tokens were used.

The populated profile test uses Playwright inside a fresh guest and only the local WebView2 of the installed application. It creates a disposable device through the native identity command and stores a random archive epoch, pinned bundle, preferences and a bookmark for an invalid test domain. The destination must load the existing identity, sign with it and match a digest of the original bundle, epoch and pins. No raw key leaves the profile. The updater restarts via the shell, so after observing the automatic restart the harness opens the upgraded program once more under automation. [Server 2022 passed](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49373249239) while Server 2025 refused the automation connection in that run. The later standard-user run below resolved the automation failure. These results cannot establish physical Windows 10 or 11 behaviour, live session resumption, installer interruption or real audio and video performance.

### Fedora 44 KWin validation

On 15 December 2026 KWin 6.8.4 ran a virtual 1280 × 800 Wayland output inside Fedora 44 x64 systemd-nspawn, with no X11 display and the Intel PCI 8086:1912 render node available. The installed RPM and AppImage each passed the text and emoji test and the virtual voice test. Each saw one virtual input and output, signed and verified a device operation, and delivered 73 and 74 level reports respectively. This does not establish GPU codec acceleration, real hardware latency, KDE portal selection, physical displays or global shortcut consent.

Use a disposable Fedora guest with kwin, Qt Wayland, xdg-desktop-portal-kde, gnome-keyring, D-Bus, PipeWire, pipewire-pulseaudio, WirePlumber and pulseaudio-utils. Install the verified RPM and copy the script and executable AppImage to /bridge. Expose just the render node to the guest. Run as an unprivileged user with render group access, once per fresh session.

```sh
/bridge/test-kwin-bridge.sh /usr/bin/invid-desktop-app
/bridge/test-kwin-bridge.sh /bridge/new.AppImage
```

With no render node exposed, the virtual compositor started but the RPM did not complete the first paint check in 60 seconds. Treat that environment as unvalidated.

### WebView2 automation and remaining Windows checks

The installed updater and populated profile jobs run independently on both guest images. All four are required. In [the original split run](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49375610482), Server 2025 with WebView2 158.0.4370.61 exposed no automation endpoint. A fresh profile, desktop-shell launch, retries, both loopback families and an [application-specific setting](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49376014544) did not resolve it.

[The standard-user run](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49377251971) passed on the same WebView2 version. On build 26100 and later, the privileged harness prepares the local fixture and creates a temporary standard account for the populated profile test. The worker checks its identity and runs the entire install, update and verification sequence under that one account. The account expires after an hour and the harness removes it on exit. Automation arguments are process-local. No runtime downgrade or change to the shipped application was needed.

[The repeat run](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49377630664) added a truncated download before the corrupt download and authentic retry. Both populated profiles passed signature, archive epoch, pin, bookmark and preference checks after restart. This covers a network interruption before installation. Track Windows 10 and 11 x64, replacement interruption and live account continuity separately in [#66](https://github.com/Nuklez16/invid-desktop-app/issues/66).

### Native 1.1.0 startup rehearsal

From the desktop repository run `bash scripts/test-native-profile.sh` on Linux with the native build dependencies, libxkbcommon-x11-dev, Mesa lavapipe, GNOME Keyring, D-Bus, Xvfb, xauth, xdotool and ImageMagick. The test uses a new synthetic profile, disposable keyring and virtual display. Keep production profiles out of this test.

With no arguments the development shell checks the OS data directory under `au.invid.desktop`. It accepts an absolute profile path for recovery tests. Both routes refuse an absent or unreadable profile. Clean setup is always explicit. The native core locks the directory's `native-profile.lock` for the session and only supplies saved display names to a virtualised GPUI list. The file stays in place after the OS releases the lock. This limits concurrent native instances using one profile. It does not coordinate with a running legacy client.

On Debian 13 x64 the test imported the sealed file, rejected a simultaneous second instance, terminated the original process and reopened the same native file after moving the handoff aside. The before and after window captures matched. The test now requires two identical non-blank frames at each launch and checks default path discovery using isolated data directories. This is an offline test of process recovery and rendering. It makes no claims about active voice, device hardware, account sign-in or installed upgrades. Windows and Wayland need their own GPUI startup validation.

### New desktop installations

The shell supports explicit `--first-install` for a new user. It checks the per-user data, local data, configuration and cache locations for `au.invid.desktop` and refuses even an empty pre-existing directory. Only a clean first run may create the new directory. The initial unconfigured state has a separate protection domain and creates neither a device identity nor a simulated 1.0.0 handoff. An unreadable profile, conflicting records or failed migration must never trigger this option. Resolve retained data before continuing. Installed package detection and installer rollback still require platform integration.

Run `bash scripts/test-native-profile.sh` for clean setup, repeat setup rejection, reopening and the imported profile checks. Run `bash scripts/check-native-runtime.sh` to check the Windows and Linux normal Cargo dependency graphs for GPUI and excluded WebView dependencies. The engine still lives under src-tauri/engine. The directory name does not add a Tauri dependency. The dependency test does not validate installed package contents.

### Production bridge verification

The v1.0.0 tag resolves to 931538788a5c14c9b9af12c3beba48eb8abeee18, the tested master revision from before the native preview merge. [Windows build](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49383463277), [installed upgrade](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49393379958) and [Linux packages](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49386959386) passed. The Ubuntu and Fedora jobs skipped screen sharing without a suitable render node. Actual Windows client editions, live accounts and physical hardware remain subject to test-user validation.

Both latest.json and stable-v1.json returned identical 1.0.0 manifests under each platform prefix. All four public updater packages matched their original build bytes and passed the pinned signature verifier. The public GitHub Windows installer also matched its checksum. Windows tags from 0.3.1 and Linux tags from 0.6.5 use these legacy URLs. Users without a compatible updater or with updates disabled should use the matching 1.0.0 installer over the existing installation and retain their original profile. Feed availability does not confirm client installation.

### Protocol 2 server checks

Select a saved server in the GPUI development shell to read its status. This is a direct HTTPS request with a ten-second deadline and a 64 KiB response limit. The code shares the 1.0.0 tunnel's TLS verifier without opening a tunnel. Credentials stay out of discovery. Untrusted and changed identities stop the check. There is no interface to accept a new pin yet. Switching rows cancels the previous request and invalidates its result.

From `native`, build with `cargo build --locked -p invid-core --example probe` and run `node ../scripts/test-direct-discovery.mjs` with Node 24 and OpenSSL. The fixture covers valid discovery, certificate and identity conflicts, a classical-only peer, invalid protocol, redirects, oversized and malformed replies, and timeout. For a verified extracted Linux server package, run `bash ../scripts/test-server-100.sh /absolute/path/to/package` on a Linux test host that permits a private network namespace. The Debian 13 x64 run against the published 1.0.0 package returned zero users online, capacity 64 and no password requirement. Both tests exercise the core directly. They do not establish a session or grant media access.

For the interactive Linux rehearsal, prefix the package test with `INVID_TEST_GPUI=1` on a host configured for `scripts/test-native-profile.sh`. The test seeds a synthetic protected loopback bookmark with the package's temporary certificate. It checks keyboard focus and compares Tab/Enter and pointer results across a restart. On Debian 13 with Xvfb and software Vulkan both captures were identical and displayed the expected 0/64 status. Inspect the captures as equal errors could also match. Arrow keys, Home, End and Tab navigate the list, Enter or Space requests status and Escape cancels an outstanding check.

On disposable Windows guests the manual bridge workflow also builds GPUI independently and checks direct TLS policy. The window test uses a synthetic DPAPI handoff and reopens the imported profile after removing the fixture. Hosted guest results cannot certify Windows 10 or 11 hardware.
