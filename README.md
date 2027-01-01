# Invid Desktop

Invid Desktop is the desktop client for Invid.au, for Windows and Linux. It is a native Rust app (the GPUI interface toolkit), and has two modes, switched in the server rail down the left of the window or with Ctrl+1 and Ctrl+2:

- **Messages** covers Invid.au itself: sign-in with two-factor authentication, the direct-message inbox (conversations, replies, reactions, photos, groups), friends and notifications. The app keeps running in the system tray.
- **Voice** covers self-hosted voice servers (the separate `invid-voice-server` package): staying connected to several servers at once with voice on one of them, voice channels and text channels, chat with attachments, channel files and screen sharing. Voice, text, attachments and files are end-to-end encrypted, and the connection to the server is TLS 1.3 with post-quantum key exchange.

Releases target Windows x64 and Linux x64, with voice and screen sharing on both. On Linux, voice needs PulseAudio or PipeWire and a keyring (GNOME Keyring or KWallet) for the voice key; without a keyring voice is refused, never stored unprotected. Screen sharing goes through the desktop's ScreenCast portal and PipeWire, and its sound comes from one app picked in the share menu. H.264 is Cisco's OpenH264, downloaded and checked on first use. Voice requires a matching protocol 2 server. The hybrid MLS suite comes from pinned release candidates of a draft specification. It ships without an independent cryptographic audit; that audit is still pending. See [ADR 0008](docs/adr/0008-native-communications.md).

Voice channel managers can select **Voice** (mono speech) or **Music** (stereo) and a channel bitrate. A mode change takes effect for each person when they rejoin. Older servers default to Voice, and older clients may not follow the channel setting; the server cannot enforce a mode on end-to-end encrypted audio. Microphone and playback devices and processing remain personal settings.

Further reading:

- [Architecture guide](docs/architecture.md): how the app maps to Invid.au and the voice server, the native boundary, encryption and the repository layout.
- [Native app](docs/native/README.md): the native workspace, its screens and test evidence, and [the interface guide](docs/native/ui.md).
- [Windows updates and installers](docs/deployment/windows-updates.md): release flow, the update feed and Invid.au Setup.
- [Your voice servers](docs/user/servers.md): staying connected to several, and what the rail's marks mean. The other user guides are beside it.
- [Your devices](docs/user/devices.md): naming the computers and phones on your account, and signing one out.
- [Server settings](docs/user/server-settings.md): managing a server from the app, and what is in its web panel.
- [Webhooks](docs/user/webhooks.md): letting other programs post in a channel, and what the server can then read.
- [Bots and their commands](docs/user/bot-commands.md): asking a bot for something, telling bots from people, and managing them.
- [Bots](docs/user/bots.md): making a bot, running `invid-bot`, and what a bot can read. [Its API](docs/bots/api.md) is for whoever writes one.
- [Server icons](docs/user/server-icon.md): changing a server's icon, and which pictures work best.
- [Decision records](docs/adr/) and the [glossary](GLOSSARY.md).

## Security

**Trust model.** Who can join a server is decided by the server: its password, if it has one, and its bans. Encryption devices are trusted on first use. A new device for anyone, yourself included, and new keys for a known device are trusted as they arrive and pinned again: they join voice and text groups straight away, with no notice and no codes to compare. There is no step where someone approves a new device. That is a deliberate choice, to keep joining and adding a computer easy; the cost is that the app cannot catch a server that adds a device for someone. Settings, Security lists your own devices on the server and can remove them. The MLS suite has not had an independent cryptographic audit (see above). If this computer's keys for a server stop working, after a Windows profile change or a reinstall, **Reset keys for this server** (offered where the connection fails, and in Settings, Security) gives it a new device.

## Repository layout

| Path | What it is |
| --- | --- |
| `native/shell/` | The app: window, title bar, tray, screens (`src/screens/messages`, `src/screens/voice`), components, theme and bundled assets (`assets/`, generated from `assets-source/`) |
| `native/core/` | Everything below the interface: the Invid.au account and inbox, voice server sessions, encrypted text, moderation, screen share, saved settings and the protected profile |
| `native/engine/` | Voice and media: MLS groups, SFrame, Opus, QUIC transport, sound devices (`engine/devices`). Its own Cargo workspace and lock file. |
| `native/capture/` | What a screen share captures: Windows Graphics Capture and WASAPI loopback, the Linux ScreenCast portal and one app's sound |
| `native/update/`, `native/setup/`, `native/taskbar/` | Update checks and signature verification; the Windows setup program (install, update, uninstall); the Windows taskbar badge and system-wide hotkey hooks |
| `native/watch/`, `native/watch-player/` | The player for Watch together and for links played from the chat: the providers' own players in a web view, and `invid-watch`, its own window on Linux |
| `native/packaging/` | Building and signing the Windows installer and the Linux .deb, .rpm and AppImage |
| `native/icons/` | App, installer and tray icons |
| `scripts/` | Release helpers and test harnesses |
| `.github/workflows/` | Pull-request checks (`ci.yml`) and the release workflows |
| `docs/` | Architecture, native app notes, deployment and decision records |

## Local development

You need Rust (the version is pinned in `native/rust-toolchain.toml`), and a C and C++ compiler and CMake for native dependencies, including Opus. Use the MSVC build tools on Windows. On Debian or Ubuntu, also install `libpulse-dev libopus-dev libdbus-1-dev libpipewire-0.3-dev libclang-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libwayland-dev libfontconfig1-dev libfreetype-dev` and a keyring (GNOME Keyring or KWallet).

```sh
cd native
cargo run -p invid-shell
```

Node.js 24 (pinned in `.nvmrc`) is needed only for release signing (`npm ci` installs the Tauri CLI, whose signer signs update packages) and for some test harnesses.

## Tests

| Layer | Command | Covers | Runs in CI |
| --- | --- | --- | --- |
| Native workspace | `cd native && cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings` | The shell, core, capture, update, setup, taskbar, watch and watch-player crates | Every pull request, on Windows and Linux |
| Protected profile | `cargo test --locked -p invid-core --lib -- --ignored --test-threads=1` inside `dbus-run-session` with an unlocked throwaway GNOME Keyring (see `ci.yml`) | Keyring and DPAPI protection, profile import | Every pull request, on Windows and Linux |
| Engine | `cargo test --locked --manifest-path native/engine/Cargo.toml` | Voice, text and device protection | Every pull request, on Windows and Linux |
| Voice, end to end | `cd native/engine && cargo test --features testing --test e2e_server` | The engine against the real voice server and QUIC relay (`../invid-voice-server`, or `INVID_VOICE_SERVER_DIR`, after `npm ci && npm run build:relay` there; needs Node 24): HTTPS session, QUIC with a pinned certificate, device proof, MLS voice groups, SFrame audio heard both ways, live text, a corrupt key package releasing only its sender, and a kicked member getting the reason. The `testing` feature swaps the protected credential and the microphone for a plain seed and a test tone; the app never enables it. Skips, passing, without the server. Runs on Linux. | No: the server repository is private |
| Windows app | `scripts/test-gpui-windows.ps1` (disposable Windows guests only) | The debug app with a seeded DPAPI profile: its icon, accessible names through UI Automation, the tray icon and menu, closing to the tray, restarting, and screenshots of the preview states | Every pull request |
| Release tooling | `python3 -m unittest discover -s scripts/release`, `bash scripts/test-upgrade-feed.sh`, `python3 scripts/release/bump.py --check` | Release, provenance and version scripts, and the update feed | Every pull request |
| Voice, devices | Windows or Linux development build | Use a matching protocol 2 server. Windows: WASAPI, Windows Graphics Capture. Linux: PulseAudio/PipeWire, a keyring, the ScreenCast portal. | No |

The pull-request workflow (`.github/workflows/ci.yml`) runs the release-tooling checks on Ubuntu, builds and tests the native workspace and the engine on Windows (and tests the installer with the debug app), tests the engine on Ubuntu, and runs formatting, Clippy, the workspace tests and the protected-profile tests on Ubuntu. Installers and Linux packages are built only by the release workflows.

## Invid.au Setup

The native app installs, updates and uninstalls on Windows with one file, `Invid.Desktop_<version>_x64-setup.exe`, built from `native/setup` (see [Installers](docs/deployment/windows-updates.md#installers)).

## Releases

Follow the [desktop release guide](docs/native/release.md): bump the version, open the release PR, build unsigned candidates on `develop`, merge as the owner, approve signing, rehearse the installed upgrades, then publish from the release host.

**Windows x64 installer** and **Linux x64 packages** are dispatch-only. They build unsigned candidates on `develop`; an owner-dispatched signing run on `master` reuses those exact bytes after verifying identical git trees and receiving the owner's `production-signing` approval. Linux packages build on Ubuntu 22.04 and are installed and checked on Ubuntu and Fedora. GitHub Actions never publishes the release or update feeds.

Both platforms use `stable-v1.json` for updates. The legacy `latest.json` feeds still offer 1.0.0; see [the upgrade path](docs/native/bridge.md).

## Installing on Linux

Download the package for your distribution from the [latest release](https://github.com/Nuklez16/invid-desktop-app/releases/latest), then:

| Distribution | Command |
|---|---|
| Fedora | `sudo dnf install ./Invid.Desktop-<version>-1.x86_64.rpm` |
| Debian, Ubuntu | `sudo apt install ./Invid.Desktop_<version>_amd64.deb` |
| Any other | `chmod +x Invid.Desktop_<version>_amd64.AppImage` and run it (needs FUSE 2: `fuse-libs` on Fedora, `libfuse2` on Ubuntu) |

The app updates itself, as on Windows: it checks for a new version at start and from **Check for updates…** in the tray menu. The AppImage replaces its own file, so keep it somewhere you can write to. The .deb and .rpm install the update with `dpkg` or `rpm` after asking for an administrator password. Each update is signed, and the app installs only what that signature allows. You can also install a newer package by hand, the same way as the first. The tray icon needs a desktop with a system tray. GNOME, Fedora's default, shows tray icons only with the AppIndicator extension (`gnome-shell-extension-appindicator`); without one, closing the window still keeps the app running, so quit it from the app's account menu.

Voice needs a keyring for the voice key (GNOME Keyring or KWallet, which most desktops run) and PulseAudio or PipeWire. Screen sharing needs `xdg-desktop-portal` with your desktop's backend (GNOME, KDE and wlroots desktops have one); the desktop asks what to share. The first time you watch or share a screen, the app downloads Cisco's OpenH264 codec and checks it; OpenH264 Video Codec provided by Cisco Systems, Inc. System-wide voice hotkeys on Wayland need the GlobalShortcuts portal (KDE Plasma, GNOME 48 or later); elsewhere they work while the app has the focus.
