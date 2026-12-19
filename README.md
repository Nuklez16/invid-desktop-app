# Invid Desktop

Invid Desktop is the desktop client for Invid.au, for Windows and Linux. It is built with Tauri 2, Rust, Preact, TypeScript and Vite, and has two modes, switched in the title bar (Ctrl+1 and Ctrl+2):

- **Messages** covers Invid.au itself: sign-in with two-factor authentication, the direct-message inbox (conversations, replies, reactions, photos, groups), friends and notifications. The app keeps running in the system tray.
- **Voice** covers self-hosted voice servers (the separate `invid-voice-server` package): voice channels and text channels, chat with attachments, channel files and screen sharing. Voice, text, attachments and files are end-to-end encrypted, and the connection to the server is TLS 1.3 with post-quantum key exchange.

Releases target Windows x64 and Linux x64, with voice and screen sharing on both. On Linux, voice needs PulseAudio or PipeWire and a keyring (GNOME Keyring or KWallet) for the voice key; without a keyring voice is refused, never stored unprotected. Screen sharing goes through the desktop's ScreenCast portal and PipeWire, and its sound comes from one app picked in the share menu. H.264 is Cisco's OpenH264, downloaded and checked on first use. Voice requires a matching protocol 2 server. The hybrid MLS suite comes from pinned release candidates of a draft specification. It ships without an independent cryptographic audit; that audit is still pending. See [ADR 0008](docs/adr/0008-native-communications.md).

Voice channel managers can select **Voice** (mono speech) or **Music** (stereo) and a channel bitrate. A mode change takes effect for each person when they rejoin. Older servers default to Voice, and older clients may not follow the channel setting; the server cannot enforce a mode on end-to-end encrypted audio. Microphone and playback devices and processing remain personal settings.

Further reading:

- [Architecture guide](docs/architecture.md): how the app maps to Invid.au and the voice server, the native boundary, encryption and the repository layout.
- [Frontend and design system](docs/frontend/README.md): screens, components and frontend testing.
- [Windows updates and installers](docs/deployment/windows-updates.md): release flow, the update feed and Invid.au Setup.
- [Decision records](docs/adr/) and the [glossary](GLOSSARY.md).

## Security

**Trust model.** Who can join a server is decided by the server: its password, if it has one, and its bans. Encryption devices are trusted on first use. A new device for anyone, yourself included, joins voice and text groups straight away, with a "security keys changed" notice; people who want certainty compare security codes. There is no step where someone approves a new device. That is a deliberate choice, to keep joining and adding a computer easy; the cost is that a server that adds a device for someone is only caught by comparing codes. The MLS suite has not had an independent cryptographic audit (see above). If this computer's keys for a server stop working, after a Windows profile change or a reinstall, **Reset keys for this server** (offered where the connection fails, and in Settings, Security) gives it a new device.

## Repository layout

| Path | What it is |
| --- | --- |
| `src/` | The frontend (Preact and TypeScript): app shell, screens under `features/`, the Invid.au API client under `services/api/`, voice servers and end-to-end encryption under `services/voice/`, the tray menu window under `tray/`, and the setup window under `setup/` |
| `src-tauri/` | The app's native crate: windows, tray, native commands, the loopback TLS tunnel to voice servers, native screen capture, Tauri configuration and capabilities |
| `setup/` | Invid.au Setup, the branded first-install app that wraps the NSIS installer. Its native crate is in `setup/src-tauri/` and its frontend in `src/setup/`. |
| `tests/e2e/` | Playwright browser tests |
| `scripts/` | Release helpers |
| `.github/workflows/` | Pull-request checks (`ci.yml`) and the Windows release workflows |
| `docs/` | Architecture, frontend, deployment and decision records |

## Local development

You need the following installed:

- Node.js 24 or newer. `.nvmrc` pins the major version for nvm, fnm and similar tools.
- For the native app, current stable Rust and your platform's [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).
- A C and C++ compiler and CMake for native dependencies, including Opus. Use the MSVC build tools for Windows.

Then install the packages and start the app:

```sh
npm ci
npm run tauri dev
```

| Command | What it does |
| --- | --- |
| `npm run dev` | Serves the frontend in a browser at http://localhost:1420. Native commands are unavailable there. |
| `npm run build` | Type-checks (`tsc`) and bundles the frontend into `dist/` |
| `npm run tauri build` | Builds the native app and its installer bundles |
| `npm run dev:setup`, `npm run build:setup` | Same as `dev` and `build`, for the setup window (port 1421, `dist-setup/`) |

## Tests

| Layer | Command | Covers | Runs in CI |
| --- | --- | --- | --- |
| Unit | `npm run test:unit` | The end-to-end encryption library (`src/services/voice/e2ee/*.test.ts`): key wraps, signatures, tamper rejection, pinning, sealed messages and file records. Also the plain modules in `src/services/voice/*.test.ts`: the key manager, permissions, paging, search, mentions, notifications, preferences, file types, links in descriptions, the channel list and its reordering, the User List and the server log's new count, the screen capture wire format and upload failure wording, the timing of reconnect attempts and resetting a server's device keys. And `src/services/*.test.ts`: the diagnostics report and its redaction. Runs under Node's test runner, with no browser. | Every pull request, and before signing in both release workflows |
| Browser | `npm run test:e2e` | Builds both frontends, then runs Playwright against them with a mocked Invid.au API: sign-in, messages, friends, notifications, settings, and every state of the setup window | Every pull request |
| Voice, end to end | `cd src-tauri/engine && cargo test --features testing --test e2e_server` | The engine against the real voice server and QUIC relay (`../invid-voice-server`, or `INVID_VOICE_SERVER_DIR`, after `npm ci && npm run build:relay` there; needs Node 24). Through `session::connect`, the code the app runs: HTTPS session, QUIC with a pinned certificate, device proof, MLS voice groups, SFrame audio heard both ways, live text through the MLS text group (authenticated, replay and tampering refused), a corrupt key package releasing only its sender, and a kicked member getting the reason before the connection ends. The `testing` feature swaps the Windows-protected credential and the microphone for a plain seed and a test tone; the app never enables it. Skips, passing, without the server. Runs on Linux. | No: the server repository is private. A CI job needs a token that can read it |
| Voice, devices | Windows or Linux development build | Use a matching protocol 2 server. Windows: WASAPI, Windows Graphics Capture. Linux: PulseAudio/PipeWire, a keyring, the ScreenCast portal. | No |
| Voice, Linux | `scripts/smoke-linux-voice.sh`, `smoke-linux-video.sh`, `smoke-linux-share.sh` with a built binary | In the app (`--smoke-test=voice/video/share`): sound devices, the keyring-sealed key, the microphone test; Cisco's codec and share tiles; sharing through a headless sway desktop's portal with another app's sound. | Yes, on the packages (`linux-release.yml`) |
| Rust, app | `cd src-tauri && cargo test` | The voice tunnel: fingerprints, the TLS 1.3 / X25519MLKEM768-only policy against test servers, refusing an out-of-date server, and surviving a failed accept. Link validation for `open_external`, and the screen capture framing (frame conversion, and the loopback socket's handshake, origin check and messages). | Pull requests that change native code, and before signing in both release workflows |
| Rust, setup | `cargo test --manifest-path setup/src-tauri/Cargo.toml` (needs the variables below) | Version comparison for existing installs | Pull requests that change native code |

To run the browser tests, install Chromium for Playwright first. Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE` to use a system Chromium instead. Playwright reuses preview servers already running on ports 4173 and 4174, so several specs can run at once against one build.

```sh
npx playwright install chromium
npm run test:e2e
```

For native development, prepare the companion server in its checkout with Rust, Cargo and Node 24.

```sh
cd ../invid-voice-server
npm ci
npm run build:relay
```

The unit tests are run, not type-checked. Node strips the types, and `tsc` skips `*.test.ts` because the project has no Node type definitions. The Rust crates compile the built frontend into the binary, so run `npm run build` (or create `dist/index.html`) before `cargo test` in `src-tauri/`.

The pull-request workflow (`.github/workflows/ci.yml`) works like this:

- A job on Ubuntu runs the unit tests and the browser suite.
- When `src-tauri/`, `setup/src-tauri/` or the workflow itself changed, a Windows job runs `cargo check` and `cargo test --locked` for both crates. It uses stand-in frontends and a stand-in setup payload.
- In the same case, a Linux job on Ubuntu 22.04 checks and tests the app crate and the engine. Setup is Windows-only.
- The installer and the Linux packages are built only by the release workflows.

## Invid.au Setup

From 1.2.1 the native app installs, updates and uninstalls with one file, `Invid.Desktop_<version>_x64-setup.exe`, built from `native/setup` (see [Installers](docs/deployment/windows-updates.md#installers)). The rest of this section is about 1.0.0, whose users installed with **Invid.au Setup** (`Invid.au-Setup-<version>.exe`). That setup embeds the NSIS installer from the same build and runs it silently with the options picked in its window.

To build setup, first build the NSIS installer, then point setup's build at it:

```sh
npm run tauri build -- --bundles nsis
npm run build:setup
INVID_SETUP_PAYLOAD="src-tauri/target/release/bundle/nsis/Invid Desktop_<version>_x64-setup.exe" \
INVID_SETUP_INSTALLED_BYTES=<bytes a silent install leaves> \
cargo build --manifest-path setup/src-tauri/Cargo.toml --release --features tauri/custom-protocol
```

`setup/src-tauri/build.rs` refuses a payload that isn't named for `package.json`'s version. To compile or test setup without a real installer, use any non-empty file named `<anything>_<version>_x64-setup.exe` with `INVID_SETUP_INSTALLED_BYTES=1`. See [Installers](docs/deployment/windows-updates.md#installers) for how setup works.

## Releases

Follow the [desktop release guide](docs/native/release.md): bump the version, open the release PR, build unsigned candidates on `develop`, merge as the owner, approve signing, rehearse the installed upgrades, then publish from the release host.

**Windows x64 installer** and **Linux x64 packages** are dispatch-only. They build unsigned candidates on `develop`; an owner-dispatched signing run on `master` reuses those exact bytes after verifying identical git trees and receiving the owner's `production-signing` approval. Linux packages build on Ubuntu 22.04 and are installed and checked on Ubuntu and Fedora. GitHub Actions never publishes the release or update feeds.

Both platforms use `stable-v1.json` for native updates. The legacy `latest.json` bridge feeds remain unchanged.

## Installing on Linux

Download the package for your distribution from the [latest release](https://github.com/Nuklez16/invid-desktop-app/releases/latest), then:

| Distribution | Command |
|---|---|
| Fedora | `sudo dnf install ./Invid.Desktop-<version>-1.x86_64.rpm` |
| Debian, Ubuntu | `sudo apt install ./Invid.Desktop_<version>_amd64.deb` |
| Any other | `chmod +x Invid.Desktop_<version>_amd64.AppImage` and run it (needs FUSE 2: `fuse-libs` on Fedora, `libfuse2` on Ubuntu) |

The app updates itself, as on Windows: it checks for a new version at start and from **Check for updates…** in the tray menu. The AppImage replaces its own file, so keep it somewhere you can write to. The .deb and .rpm install the update with `dpkg` or `rpm` after asking for an administrator password. Each update is signed, and the app installs only what that signature allows. You can also install a newer package by hand, the same way as the first. The tray icon needs a desktop with a system tray. GNOME, Fedora's default, shows tray icons only with the AppIndicator extension (`gnome-shell-extension-appindicator`); without one, closing the window still keeps the app running, so quit it from the app's account menu.

Voice needs a keyring for the voice key (GNOME Keyring or KWallet, which most desktops run) and PulseAudio or PipeWire. Screen sharing needs `xdg-desktop-portal` with your desktop's backend (GNOME, KDE and wlroots desktops have one); the desktop asks what to share. The first time you watch or share a screen, the app downloads Cisco's OpenH264 codec and checks it; OpenH264 Video Codec provided by Cisco Systems, Inc. System-wide voice hotkeys on Wayland need the GlobalShortcuts portal (KDE Plasma, GNOME 48 or later); elsewhere they work while the app has the focus.
