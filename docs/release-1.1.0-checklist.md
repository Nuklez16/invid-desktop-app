# Invid 1.1.0 — development and release checklist

Moves Invid Desktop (Tauri + Preact → native Rust/GPUI, `native/`) and Invid Voice Server (Node.js → native Rust, `/srv/invid-voice-server/native/`) to 1.1.0. Published to developer testers on 16 December 2026 (Melbourne). Of 86 work items, 83 are implemented (97%), including 41 verified on Linux or Windows. Counts exclude standing rules and give each item equal weight. Both v1.1.0 tags identify the released master commits.

Evidence for each item lives in `docs/native/README.md` (desktop, including the feature parity matrix) and `docs/native-migration.md` in the server repository.

## Rules

- [ ] Work on `develop` and push each finished stage. The owner reviews and merges both PRs. Require passing master CI, signed upgrades, recovery, security and data integrity before publishing the developer release. Track hardware, real-domain and independent audit evidence separately. See the [paired release procedure](native/paired-release.md).
- [ ] Legacy `latest.json` stays at 1.0.0. Only `stable-v1.json` moves to 1.1.0, at release.
- [ ] Keep all current signing keys, the update public key and the Cloudflare R2 distribution.
- [ ] Protocol 2 only. No plaintext fallback anywhere.
- [ ] Security failures and data loss block the release.
- [ ] Nothing is deployed to the live website checkout (`/srv/invid`) without asking.
- [ ] The native server is reached only from 1.0.0 or a later native release (older installs and downgrades are refused).

Legend: `[x]` done and tested on Linux here · `[~]` done, needs validation on real hardware, Windows or a display · `[ ]` not done.

## Saved servers and certificate trust (done first)

- [x] A changed certificate can be trusted, and an explicit trust also accepts a changed server ID no other saved server holds.
- [x] Saved servers can be removed whether connected or not, including the only one.
- [x] Saved servers sync with the account (three-way merge, 20-server cap, pins never leave the device).
- [~] Add server (Ctrl+N): address and optional name, unpinned until the first connect's trust prompt. Added and removed a server under Xvfb with AT-SPI. Trust-time upload still needs live validation.

## M1 — Native encrypted voice

- [x] Server voice rooms: key packages, welcome, confirm, grants, rotation, strikes, seats and resumption.
- [x] Desktop voice session: join, leave, mute/deafen, roster pinning, recovery after a dropped connection or server restart.
- [x] Engine end-to-end suite runs against the Rust server with nothing skipped (voice, text, kick, leave).
- [~] Two GPUI clients in a real call with real microphones and speakers, Linux and Windows.

## M2 — Native server: runtime, database, permissions, packaging

- [x] Runtime, database schema 11, permissions, moderation, panel, discovery and TLS, Let's Encrypt (against a test ACME).
- [x] Signed updates from `stable-v1.json`, upgrade path rule, status in the panel.
- [x] History device carried over from 1.0.0, shared with new devices, removed and remade from the panel.
- [x] Limits event; devices unused for 90 days expire; five devices at once, a sixth told why.
- [x] Malformed and hostile input test (operations, frames, HTTP, connection flood).
- [x] Linux package without Node, built against a Debian 12 sysroot; installer rehearsal (install, reinstall, roll back, uninstall, upgrade 1.0.0 data).
- [~] Windows package without Node. [Native upgrades](https://github.com/Nuklez16/invid-voice-server/actions/runs/49522659541) passed Service on Server 2022 and 2025, Tray on 2025, switching, Setup.exe and recovery. [Signed bridge checks](https://github.com/Nuklez16/invid-voice-server/actions/runs/49521236013) passed. Signed native upgrades passed on the hosted guests. Separate Windows 11 checks remain.
- [x] Real systemd service installation and rollback passed in booted Debian [12](https://github.com/Nuklez16/invid-voice-server/actions/runs/49520879845/job/152460302827) and [13](https://github.com/Nuklez16/invid-voice-server/actions/runs/49520879845/job/152460302956) systemd-nspawn guests. Dedicated host validation remains separate. The final signed envelope passed both guests.
- [ ] Let's Encrypt against a real domain.

## M3 — Desktop services: account, bookmarks, trust, IPC

- [x] Website sign-in, two-factor, refresh rotation, sign-out; protected storage.
- [x] Import of the 1.0.0 profile; devices made on first connect when none exists (an existing device that fails is never replaced).
- [x] Device pins and confirmed security codes kept in protected files.

## M4 — GPUI interface screens and quality

- [~] Server list, channels and members, voice bar, Settings (audio profile and audio controls), text panel, member action menu, stage, inbox. Compiled and unit-tested. Xvfb covered welcome, setup, recovery and all seven Settings tabs. Check all screens on the target desktops.
- [~] Window position and size remembered; UI refresh paused while hidden.
- [~] Window title, account menu and presence. Activity uses input within Invid. Check signed-in behavior and Windows system idle detection.
- [~] Tray controls. Xvfb verified Open, Mute and Quit with early and late Linux tray hosts. Check Windows and desktop minimize behavior.
- [~] Single instance and autostart. Linux activation tested under Xvfb. Check desktop login and Windows.
- [~] Shortcuts, Security and Diagnostics tabs, keyboard navigation and redacted clipboard diagnostics.
- [~] Manual and automatic Away, idle timeout, temporary mute and deafen. Check on real calls.
- [~] Appearance settings for 80–150% scaling and reduced motion. Xvfb verified persistence. Check Windows and Wayland.
- [~] App-wide keyboard traversal and focus. Xvfb verified Tab, Shift+Tab, F6, Enter and Space. Review virtual lists and assistive technology on target desktops.
- [~] Local server log and filters. Protected fixture passed, desktop review pending.
- [~] Channel context actions and drag within the same category and channel type. Reordering tested through the Rust server. Check pointer behavior.
- [~] Create and edit channels and categories, including icons, descriptions and category moves. Protected multi-client fixture passed. Check GPUI dialogs.
- [~] Channel permissions, encrypted files, defaults, limits and confirmed deletion. Protected multi-client checks passed. Check dialogs on target desktops.
- [~] Explicit setup and startup retry screens. Xvfb verified fresh creation and a missing handoff restored before retry.
- [~] Interrupted upgrade and rollback on installed copies. Private dpkg root recovered the 1.0.0 binary and the upgraded app passed Xvfb profile checks. Test remaining installers and target OS images.
- [ ] Check accessibility and international IME on each platform. Linux AT-SPI verified setup labels, saved-server actions and password privacy. Linux XKB compose and Backspace passed in a real GPUI field under Xvfb. Composition, grapheme deletion and keyboard unit tests passed. Check screen readers and real input methods.

## M5 — Audio profiles and advanced voice

- [x] Profiles Competitive, Balanced, Studio, Unstable (bitrate, jitter target).
- [~] Input and output device choice with fallback, output volume, per-person volume and local mute, noise suppression, echo cancellation, auto gain, voice activation and release.
- [~] Push-to-talk global hotkeys (Wayland portal, X11 and Windows). Check consent, press, release, focus loss and conflicts on a desktop.
- [~] Input level meter and local mic test (virtual PipeWire input checked on Xvfb, physical calls pending).
- [~] Device hot-plug during a call. Xvfb with PipeWire verified fallback and restoration in Settings. Physical in-call unplug and replug pending.
- [~] Settings rows for sensitivity and quiet shares. Check playback with a live share on both platforms.
- [~] Studio stereo passed encrypted mono and stereo transitions and an isolated PipeWire channel test. Check hardware calls on Linux and Windows. The grant still limits frames to 5 or 10 ms.

## M6 — Messaging and encrypted storage

- [x] Voice-server text channels: history, live messages through the MLS group, send, answer `e2ee.need`, answer `e2ee.rekey`; epoch secrets protected; cross-checked with the 1.0.0 client.
- [x] Optional server history device (server side) and its use by the desktop.
- [x] Text history beyond 50 and explicit read markers (53-message Rust server fixture).
- [~] Local search across loaded messages, including older pages (Ctrl+F).
- [x] Signed channel mentions and verification against server metadata, including a newcomer reading the archive.
- [~] Channel mention suggestions for online members.
- [x] Encrypted edits, own-message deletes, reply IDs and reactions through the Rust server.
- [x] Verified reply previews and channel pin lists with live unpin updates through the Rust server.
- [~] GPUI message actions, including pin and unpin.
- [x] Thread creation, listing and encrypted exchange with separate epochs and inherited permissions. Registration restores read markers and channel overrides.
- [~] Thread creation, opening and listing open and archived threads in GPUI.
- [x] Live thread lock, unlock, archive and reopen events through the Rust server.
- [~] GPUI thread management and parent navigation.
- [x] Encrypted channel attachment upload, caption edit and download with signature, metadata and tag verification.
- [~] GPUI media chooser, drop and Save dialogs for channel attachments. Check on both platforms.
- [~] Invid.au messaging: inbox, threads, send/edit/delete/react, pin/mute/archive, friends and requests, block, compose from friends; polling with backoff.
- [~] Inbox replies, group participants, unblock and multiline composition.
- [~] New message recipient picker, including username search and group composition.
- [~] Inbox mention suggestions and emoji picker in new and existing conversations.
- [~] Offline Australian English spelling in channel and inbox drafts. Check corrections on desktop.
- [~] Inbox photos and GIFs in existing conversations, drag and drop, gallery and downloads. Check with signed-in accounts.
- [x] Closed or inaccessible conversation ends polling and shows a dedicated error (fixture tested).
- [x] Verified channel unread and mention counts, including a background thread and read clearance.
- [~] Private system notifications, unread badges and window attention. Check on both desktops.
- [~] Unread tray count and Linux launcher badge. D-Bus probe passed. Verify on installed desktops.
- [~] Windows taskbar overlay. MSVC Clippy passed for the adapter and Linux verified the bitmap. Check the running app on Windows.
- [~] Sound packs, protected imports, event controls and previews. Private PipeWire recording verified. Check physical devices, Windows and legacy packs.
- [~] Confirmed local pack removal and Windows spoken cues. Protected deletion passed and the isolated WinRT module type-checked for MSVC. Check UI and playback on Windows.

## M7 — Networking and security

- [x] Pinned TLS with hybrid post-quantum key exchange, QUIC with the pinned certificate, device proof.
- [x] Bounded responses and frames on both sides; hostile-input test on the server.
- [ ] Independent audit of the encryption (must be disclosed as pending if not done).

## M8 — Screen sharing and video

- [x] Share and watch through the engine's encrypted share pipeline; refused before capture where not allowed (tested with a synthetic source through real H.264 and SFrame).
- [~] Linux ScreenCast portal and PipeWire delivered changing frames from private Sway. Check interactive consent, Windows Graphics Capture, the visible stage and first codec download from Cisco.
- [x] Windows GNU desktop executable linked with capture, stage and 16 verified GPUI shaders. [MSVC on Windows Server 2025](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49500854593) passed build, discovery, GPUI launch, DPAPI import, accessible Account controls, shutdown and reopen.

## Packaging, migration and release

- [x] Set version 1.1.0 in both repositories (including `native/control/Cargo.toml`).
- [x] Native Debian, RPM and AppImage development packages. [Package checks](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49524537093) passed extraction, Debian rollback and Fedora installation. [Ubuntu 24.04 and Fedora 43](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49528324729) passed installed checks on the same artifacts. Ubuntu 22.04 Xvfb displayed a blank window and remains unverified for runtime use.
- [x] [Windows NSIS installer and ZIP](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49524538284) built with MSVC. Installed the optimized GPUI executable over 1.0.0, imported the DPAPI profile, checked recovery bytes and reinstalled. The [debug rehearsal](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49524537670) also passed.
- [x] Built and signed [Linux](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49597775437) and [Windows](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49597775412) installers from `8d44780` with the existing update keys. The [server packages](https://github.com/Nuklez16/invid-voice-server/actions/runs/49597775201) came from `92ccd67`.
- [x] [Server packages](https://github.com/Nuklez16/invid-voice-server/actions/runs/49519730300) built for Linux with the Debian 12 sysroot, Windows ZIP and Setup.exe. The five-guest installation and rollback matrix passed on this development build.
- [x] [Signed desktop upgrades](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49599569147) passed on Ubuntu DEB and AppImage, Fedora RPM, Windows Server 2022 and 2025. [Signed server upgrades](https://github.com/Nuklez16/invid-voice-server/actions/runs/49599569097) passed Debian 12 and 13, both Windows services and 2025 tray mode. Protected profiles, tamper rejection and recovery passed. The returning 1.0.0 client decrypted its previous text and picture before and after server promotion.
- [x] Final master CI passed on [desktop](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49595536686) and [server](https://github.com/Nuklez16/invid-voice-server/actions/runs/49594906249). The legacy draft restoration case timed out once, then passed eight local repetitions and the hosted retry. All 14 isolated keyring tests and five protected integration suites passed.
- [x] Published [Voice Server](https://github.com/Nuklez16/invid-voice-server/releases/tag/v1.1.0) followed by [Desktop](https://github.com/Nuklez16/invid-desktop-app/releases/tag/v1.1.0). Verified GitHub assets, public R2 package hashes and all three `stable-v1.json` feeds at 1.1.0. All three `latest.json` hashes are unchanged at 1.0.0.
- [x] Owner authorized publication. Merged [desktop #70](https://github.com/Nuklez16/invid-desktop-app/pull/70) and [server #26](https://github.com/Nuklez16/invid-voice-server/pull/26), then [desktop #71](https://github.com/Nuklez16/invid-desktop-app/pull/71) and [server #27](https://github.com/Nuklez16/invid-voice-server/pull/27) after the signed rehearsal exposed a Linux profile permission issue and test harness errors.

## Checks to run after every change

Run [scripts/test-native-desktop.sh](../scripts/test-native-desktop.sh) on Linux x86-64 for the desktop checks below. It builds the sibling Rust server and isolates the desktop keyring. The server CI checks remain separate.

Desktop, in `native/` (with `RUSTFLAGS="-L $PWD/target/local-lib"` and `LD_LIBRARY_PATH` set to the same folder):

- `cargo fmt -p invid-core -p invid-shell --check` (not `--all`, which reformats `src-tauri/engine`)
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo test --workspace --locked`, and the keyring tests with `-- --ignored` inside `dbus-run-session` with an unlocked gnome-keyring
- End to end against the Rust server, with `INVID_TEST_PROTECTED=1` and a fresh scratch `HOME` (keep `CARGO_HOME` and `RUSTUP_HOME` pointing at the real ones): the server's `native/control/tests/session.mjs` and `voice.mjs`, and this repository's `native/core/tests/text.mjs`, `moderation.mjs` and `share.mjs`.

Server, in `/srv/invid-voice-server`: everything listed in `.github/workflows/ci.yml` (`cargo fmt`, clippy, tests, `npm test`, and each `native/control/tests/*.mjs`).
