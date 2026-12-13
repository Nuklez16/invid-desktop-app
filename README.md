# Invid Desktop

Invid Desktop is the Windows desktop client for Invid.au. It is built with Tauri 2, Rust, Preact, TypeScript and Vite, and has two modes, switched in the title bar (Ctrl+1 and Ctrl+2):

- **Messages** covers Invid.au itself: sign-in with two-factor authentication, the direct-message inbox (conversations, replies, reactions, photos, groups), friends and notifications. The app keeps running in the system tray.
- **Voice** covers self-hosted voice servers (the separate `invid-voice-server` package): voice channels and text channels, chat with attachments, channel files and screen sharing. Voice, text, attachments and files are end-to-end encrypted, and the connection to the server is TLS 1.3 with post-quantum key exchange.

Releases are Windows x64 only. A Linux build runs for development, but it has no voice because WebKitGTK lacks WebRTC. Choosing a screen or window to share inside the app is Windows-only too; elsewhere the system's own picker is used.

Further reading:

- [Architecture guide](docs/architecture.md): how the app maps to Invid.au and the voice server, the native boundary, encryption and the repository layout.
- [Frontend and design system](docs/frontend/README.md): screens, components and frontend testing.
- [Windows updates and installers](docs/deployment/windows-updates.md): release flow, the update feed and Invid.au Setup.
- [Decision records](docs/adr/) and the [glossary](GLOSSARY.md).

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
- A C compiler, which aws-lc-rs (the post-quantum TLS provider) builds with. On Windows, the MSVC build tools from the Tauri prerequisites are enough; CMake and NASM are not needed.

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
| Unit | `npm run test:unit` | The end-to-end encryption library (`src/services/voice/e2ee/*.test.ts`): key wraps, signatures, tamper rejection, pinning, sealed messages and file records. Also the plain modules in `src/services/voice/*.test.ts`: the key manager, permissions, paging, search, mentions, notifications, preferences, file types, links in descriptions, the channel list and its reordering, the User List and the server log's new count, the screen capture wire format and upload failure wording and the timing of reconnect attempts. Runs under Node's test runner, with no browser. | Every pull request, and before signing in both release workflows |
| Browser | `npm run test:e2e` | Builds both frontends, then runs Playwright against them with a mocked Invid.au API: sign-in, messages, friends, notifications, settings, and every state of the setup window | Every pull request |
| Voice browser | part of `npm run test:e2e` | `tests/e2e/voice*.spec.ts`: signed-in windows against a real voice server and LiveKit. Covers voice, text, files, a server going away and coming back, admin actions, roles, categories, channel info, the screen share popover and in-app picker (through a test stand-in for native capture), and encryption (no plaintext on the server, security codes, frame encryption, key sharing, the history device). | No. They skip themselves when the voice server checkout is missing. |
| Rust, app | `cd src-tauri && cargo test` | The voice tunnel: fingerprints, the TLS 1.3 / X25519MLKEM768-only policy against test servers, refusing an out-of-date server, and surviving a failed accept. Link validation for `open_external`, and the screen capture framing (frame conversion, and the loopback socket's handshake, origin check and messages). | Pull requests that change native code, and before signing in both release workflows |
| Rust, setup | `cargo test --manifest-path setup/src-tauri/Cargo.toml` (needs the variables below) | Version comparison for existing installs | Pull requests that change native code |

To run the browser tests, install Chromium for Playwright first. Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE` to use a system Chromium instead. Playwright reuses preview servers already running on ports 4173 and 4174, so several specs can run at once against one build.

```sh
npx playwright install chromium
npm run test:e2e
```

The voice suite needs a checkout of the voice server beside this one (`../invid-voice-server`). Set `INVID_VOICE_SERVER_DIR` to point elsewhere. Prepare it once:

```sh
cd ../invid-voice-server
npm ci
npm run fetch:livekit
```

The unit tests are run, not type-checked. Node strips the types, and `tsc` skips `*.test.ts` because the project has no Node type definitions. The Rust crates compile the built frontend into the binary, so run `npm run build` (or create `dist/index.html`) before `cargo test` in `src-tauri/`.

The pull-request workflow (`.github/workflows/ci.yml`) works like this:

- A job on Ubuntu runs the unit tests and the browser suite.
- When `src-tauri/`, `setup/src-tauri/` or the workflow itself changed, a Windows job runs `cargo check` and `cargo test --locked` for both crates. It uses stand-in frontends and a stand-in setup payload.
- The installer is built only by the release workflows.

## Invid.au Setup

Windows users install with **Invid.au Setup** (`Invid.au-Setup-<version>.exe`). Setup embeds the NSIS installer from the same build and runs it silently with the options picked in its window. The NSIS installer stays the update payload.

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

Version bumps, the signed update feed at `updates.invid.au`, and the two release workflows are described in the [Windows updates guide](docs/deployment/windows-updates.md#publish):

- **Windows x64 update** publishes to installed apps.
- **Windows x64 installer** builds Invid.au Setup for first installs.

Both run the unit and Rust tests before building and signing.
