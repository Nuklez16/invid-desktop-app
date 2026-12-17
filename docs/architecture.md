# Codebase Structure & Build Guide

Invid Desktop is a Tauri 2 client for Invid.au. Vite builds the Preact and TypeScript frontend into local assets that Tauri loads in the system WebView. The Rust process owns the native window, the scoped HTTP client and operating-system integration. The app has two modes. **Messages** covers sign-in, the direct-message inbox, friends and notifications on Invid.au. **Voice** covers self-hosted voice servers, with voice, text channels, attachments, files and screen sharing, all end-to-end encrypted. See the [frontend guide](frontend/README.md) for screen behaviour and the design system.

## How this maps to Invid.au

The reference checkout is `/srv/invid/app/current`. The desktop app talks only to the JSON API mounted at `/mobile` (`routes/mobileAppRoutes.js`), the same one the mobile app uses, so authorisation, block rules and message writes are the server's. `docs/dm/DM_SYSTEM.md` in the web checkout documents the direct-message contract.

| Desktop feature | Server routes (under `/mobile`) | Server code |
| --- | --- | --- |
| Sign-in, two-factor, session refresh, sign-out | `auth/login`, `auth/verify-2fa`, `auth/refresh`, `auth/logout` | `controllers/mobileAppController.js`, `services/auth/mobileSessionService.js` |
| Conversation list, thread, send, compose, edit, delete, reactions, pin, mute, archive, add people, leave | `messages/…` | `controllers/mobile/dm/mobileDmController.js`, `services/dm/dmMobileThreadService.js` |
| Photos in a conversation | `messages/media/:year/:month/:day/:filename` | `mobileDmController.getMobileDMMedia` |
| Sending photos | `messages/media/upload` (multipart field `media`, up to 4 JPG, PNG, WebP or GIF of 10 MB), then the returned URLs as `mediaUrls` on `messages/send` | `mobileDmMediaController.uploadMobileDMMedia`, `middlewares/dm/dmMediaUpload.js` |
| Block and unblock | `users/:id/block`, `users/:id/unblock` | `services/friends/blockService.js` |
| Friends and friend requests | `user/:username/friends`, `friends/pending`, `friends/accept`, `friends/reject` | `controllers/mobileAppController.js` |
| Notifications and unread badges | `notifications`, `notifications/:id/open`, `notifications/read-all`, `unread-summary` | `controllers/mobile/mobileNotificationController.js` |
| Profile pictures | `/uploads/avatars/…` (site root, public) | `middlewares/avatarUploads.js` |
| Presence | `presence/heartbeat`, `presence/offline` | `controllers/mobileAppController.js` |
| Voice pass for a self-hosted voice server | `voice/pass` | `controllers/mobile/voice/mobileVoicePassController.js`, `services/voice/voicePassService.js` |
| Saved voice servers shared between an account's devices (names and addresses only, opt-in) | `voice/bookmarks`, `voice/bookmarks/:serverId` | `controllers/mobile/voice/voiceBookmarksController.js`, `services/voice/voiceBookmarkService.js` |

The app polls: the open conversation every 5 seconds, the conversation list every 15, the unread summary every 20 and friends every 60. The site's Socket.IO server refuses a handshake from a WebView origin (`config/socket.js` `allowRequest`), so live events and typing indicators need either that origin allowed on the server or a native socket client here.

## Voice servers

In **Voice** mode the app connects to self-hosted voice servers. These run the `invid-voice-server` package, which has its own repository (reference checkout `/srv/invid-voice-server`). The server keeps channels, categories, text history, roles, bans and devices, and supervises the native relay. Its `docs/protocol.md` is the contract between the two. Invid.au's only part is the voice pass.

1. **Tunnel.** The native side opens a loopback tunnel to the server and checks its certificate ([ADR 0002](adr/0002-voice-servers-through-a-loopback-tunnel.md)). The tunnel speaks TLS 1.3 with X25519MLKEM768 only ([ADR 0004](adr/0004-voice-tls-is-1-3-post-quantum-only.md)). A server that can't do that fails with "This voice server is out of date and needs updating". A certificate that no public authority vouches for asks the person to confirm its fingerprint.
2. **Session.** A signed voice pass, device ID and protocol number obtain an HTTP token and a short-lived QUIC ticket.
3. **Live state.** Rust pins the probed certificate and opens two QUIC streams for control and text. Device registration includes a signed challenge.
4. **Voice.** The hub checks membership and permissions. A roster change suspends publication until the new MLS group confirms its exporter.
5. **Media.** The native engine sends SFrame-encrypted Opus and H.264 over QUIC datagrams. The server forwards opaque packets.
6. **Attachments and files.** These are encrypted in the page, uploaded through the tunnel as opaque bytes, then downloaded through it and decrypted into `blob:` URLs. Custom emoji images are public server assets: they load from the tunnel without encryption.

**Connection loss.** The signed-in session owns the connection across views. Closing the tunnel cancels its streams and media worker. Reconnect with a fresh ticket, device proof and MLS groups.

The server enforces permissions and channel bitrate. See [Voice processing](frontend/README.md#voice-processing) and [ADR 0008](adr/0008-native-communications.md).

**Optional server features.** Protocol 2 is required. Abilities added since are listed by name in `features`, in `/api/info` and in `hello` (`categories`, `channel.description`, `channel.limit`, `members.list` and `category.image`), and the app shows only what the connected server lists (`hasFeature`). A server without `features` lists none, and an older app ignores the fields it does not know ([ADR 0006](adr/0006-optional-server-features-instead-of-a-protocol-bump.md)). A voice channel with a user limit refuses joins with `full`, except for people with `channel.manage` and people a moderator moves in.

### End-to-end encryption

Protocol 2 uses separate ephemeral MLS groups for voice and live text. The signed, wrapped text epochs of Invid E2EE v1 remain available for archive access, attachments and channel files. The optional history device receives only text archive keys.

In this repository the work is split by role:

- **`src/services/voice/e2ee/`** is the crypto library. It covers device bundles, hybrid X25519 + ML-KEM-768 key wraps, signed commits, sealed messages, file records and local key storage. It has no dependency on the UI or the connection, and `npm run test:unit` tests it under Node.
- **The key manager in `src/services/voice/`** holds this install's device and the pinned devices of everyone else. It tracks each channel's epochs, seals and opens messages and files, and reports devices that changed.
- **The connection client** sends and receives the `device.*` and `e2ee.*` operations and decrypts attachments into `blob:` URLs.
- **The native engine** verifies membership against pinned device credentials. It binds each media key to a sender, media kind and MLS epoch. New text records bind the MLS bytes to the signed archive through authenticated data.

On Windows, Rust generates and uses device private keys. IndexedDB holds a current-user DPAPI credential, pins and archive epoch secrets under the existing non-extractable WebCrypto AES-GCM key. The first load imports a legacy identity and verifies its public keys and deterministic bundle signature before replacing the encrypted record. A different Windows profile cannot silently replace a protected identity. The WebView still handles archive plaintext and derived wrapping keys. The server sees ciphertext, public device keys and wrapped keys. It also sees metadata: who is on the server, who sent a message and when, which channel it went to, sizes, reactions and typing. Text keys rotate on ban, kick, device removal and daily. Live voice and text groups rotate with membership and after 30 and 60 minutes respectively. Voice keys exist only in memory.

### Transport security

| Connection | TLS |
| --- | --- |
| Voice tunnel to a voice server | TLS 1.3 only, X25519MLKEM768 only, AES-256-GCM or ChaCha20-Poly1305 (aws-lc-rs) |
| HTTPS to invid.au and to `updates.invid.au` | rustls with aws-lc-rs installed as the process default in `run()`. X25519MLKEM768 is offered first and used where the server supports it, with classical X25519 and TLS 1.2 still accepted. |
| Live streams and media | QUIC with the tunnel certificate, TLS policy and ALPN `invid/2` |

## Top-level layout

```text
README.md                    What the app is, how to run and test it
GLOSSARY.md                  The domain language (presence, voice, encryption)
docs/
  architecture.md            This guide
  adr/                       Architecture decision records
  deployment/                Windows updates, installers and release flow
  frontend/                  Screens, design system and frontend testing
index.html                   WebView HTML entry for the main window
tray-menu.html               WebView HTML entry for the tray menu window
package.json                 Frontend dependencies, build and test commands
vite.config.ts               Frontend build and development server
playwright.config.ts         Browser test configuration
scripts/                     Release helpers (publishing the Windows update feed)
.github/workflows/           Pull-request checks and the Windows release workflows
src/
  main.tsx                   Frontend entry point
  app/                       App shell, title bar, startup update, preferences, native bridges
  assets/                    Brand mark, fonts, icon font and sounds from the web checkout
  components/                UI shared across features and the setup window
  features/                  Screens: sign-in, messages, friends and voice
  services/api/              HTTP transport, session and endpoint contracts
  services/voice/            Session, native commands, text, preferences and media controls
                             end-to-end key management, hotkeys, sounds, saved servers and
                             screen capture (native sources, the frame socket)
  services/voice/e2ee/       The end-to-end encryption library and its unit tests
  styles/                    Design tokens, fonts and stylesheets
  tray/                      The tray menu window
  setup/                     Invid.au Setup window (first installs on Windows)
src-tauri/
  Cargo.toml and Cargo.lock  Rust manifest and locked dependencies
  tauri.conf.json            App identity, windows, content security policy, build and bundle
  tauri.windows.conf.json    Windows-only: updater endpoint, public key and signed versions
  capabilities/              Window permissions, the HTTP allow-list and the updater
  icons/                     Native app, tray, overlay and installer icons
  installer/                 NSIS installer artwork
  src/lib.rs                 Tauri setup, tray icon, native commands, TLS provider
  src/tunnel.rs              Loopback TLS tunnel to voice servers, certificate pinning, tests
  src/links.rs               Checks and opens web links (`open_external`), tests
  src/images.rs              Fetches pictures linked from channel descriptions (`load_image`), tests
  src/capture/               Native screen capture: Windows capture and sources, the Linux portal and app sound, encoding (publish.rs)
setup/
  index.html, vite.config.ts Second Vite entry for the setup window, built to dist-setup/
  src-tauri/                 1.0.0 setup's native crate: embeds and runs that NSIS installer
tests/e2e/                   Browser workflows against a mocked Invid API, the setup states,
                             and the voice suite against a real voice server
```

## Native boundary

- **HTTP:** requests go through Tauri's Rust HTTP plugin. `src-tauri/capabilities/default.json` lists every allowed `https://invid.au/mobile/…` path, plus the public profile pictures under `https://invid.au/uploads/avatars/`. Add an endpoint there only after checking its server contract.
- **Voice tunnel:** `voice_tunnel_open` and `voice_tunnel_close` run `src-tauri/src/tunnel.rs`. The tunnel accepts a host name or IP only and forwards to that one server. A failed accept on the loopback port is logged and the tunnel keeps listening. Every failure reaches the page as `untrusted`, `changed` (each with a fingerprint) or `unreachable` (with a message the page shows). Quitting closes every tunnel.
- **Content security policy** (`app.security.csp` in `src-tauri/tauri.conf.json`). It applies to the installed app only: the browser preview used by the tests sends none.
  - `default-src 'self'`, `object-src 'none'`, `base-uri 'none'`. There is no `frame-src`, so frames fall back to `'self'`.
  - `script-src 'self' 'wasm-unsafe-eval'`: the RNNoise WebAssembly.
  - `img-src 'self' data: blob: http://127.0.0.1:*`: decrypted images (`blob:`), custom emoji through the tunnel, and pictures linked from a channel's description, which arrive as bytes from `load_image` and show from a `blob:` URL. The page loads no image from the web itself.
  - `media-src` allows local attachments and sound packs.
  - `connect-src` allows IPC and loopback HTTP for the TLS tunnel.
- **Window:** the window has no system frame. The title bar is the drag region and draws the minimise, maximise and close controls as line glyphs in 36x36 buttons, which need the `core:window` permissions in the same capability.
- **Presence:** presence follows the person at the computer, never the window, so it is the same with the window open, minimised or in the tray (see `GLOSSARY.md` and `docs/adr/0001-idle-through-the-heartbeat.md`). `src/app/presence.ts` sends `presence/heartbeat` every 60 seconds with `active`, true when there was keyboard or mouse input anywhere on the computer since about the last heartbeat. `system_idle_ms` reads that from Windows (`GetLastInputInfo`); where the system gives no answer the window goes by its own input. The server keeps the person online on every heartbeat and turns them idle once its idle period passes without an active one, so that period is never set in the app. The app checks every 5 seconds and sends a heartbeat at once when the person comes back. Quit, from the tray or the account menu, goes through `request_quit`: the main window calls `presence/offline`, then exits, and the app exits anyway after 3 seconds. A crash or a sleeping computer is noticed by the server when the heartbeats stop, within two minutes.
- **Tray and notifications:** closing the window hides it to the system tray so messages keep arriving; a left click on the tray icon reopens it. A right click opens the tray menu: Open, Mute notifications, Start with Windows, Check for updates and Quit. It is a second, frameless window (`tray-menu.html`, `src/tray/`) drawn with the app's tokens, because a native tray menu follows the system theme; `show_tray_menu` places it at the pointer inside the screen's work area and it hides when it loses focus. Its settings live in local storage, which it shares with the main window (`onPrefsChanged`), and "Check for updates" emits `check-updates` to the main window. Linux tray hosts report no clicks, so there the tray keeps a native Open and Quit menu. Starting the app again brings the running window forward (`tauri-plugin-single-instance`). `set_unread` puts a red dot on the tray icon and a count badge (1 to 9, then 9+) on the Windows taskbar button. When the unread count rises, `src/app/notify.ts` looks up the conversation behind it and, unless it is muted, plays the sound and, while the window is not in front, shows a desktop notification and flashes the taskbar button. The signed-in session sends local voice changes through `set_voice_activity`. Both commands update the same native state. Rust caches the voice symbols drawn over the original 32×32 RGBA tray icons under `src-tauri/icons/`. Only unread changes affect the taskbar count.
- **Start at sign-in:** a setting, off by default, registers the app to start with `--hidden` (`tauri-plugin-autostart`). The entry is the current user's (`HKCU\…\Run`), and Invid.au Setup writes the same one. The window is created hidden and `setup` shows it unless that argument is present.
- **Start-up update:** on Windows `src/app/Boot.tsx` shows the check, download progress and install hand-off from `src/app/updater.ts`. A failed check or download offers a retry or continuing without the update.
- **Right-click menus:** `src/components/contextMenu.tsx` replaces the WebView's own menu (Back, Reload, Inspect) everywhere. Conversations, messages, photos, friends and members open their own menus with `openMenu`; text fields get Cut, Copy, Paste and Select all; elsewhere nothing opens. Shift + right-click keeps the WebView's menu in development builds.
- **Photos:** the composer attaches photos from its button, the clipboard and drag and drop. The main window sets `dragDropEnabled: false` so dropped files reach the page instead of Tauri's native drop handler.
- **Links:** pages that live on the site (profiles, registration, password reset, notification targets) open in the user's browser through the `open_site` command. It accepts a root-relative path and always prefixes `https://invid.au`. Web links in a channel's description open through `open_external`, which takes `http` and `https` addresses only (no user name or password, at most 2048 characters) and checks them again in Rust, since the page is not trusted to have done it (`src-tauri/src/links.rs`).
- **Pictures in descriptions:** a picture linked from a channel's description loads only after the person clicks "Show image", because the site hosting it sees who looks. `load_image` (`src-tauri/src/images.rs`) fetches it and the page shows the bytes from a `blob:` URL. The address comes from a voice server, so the command treats it as hostile: the same `http`/`https` check as `open_external`, at most 5 redirects with each hop checked again, and no host that is or resolves to a loopback, private, link-local, unspecified, multicast or reserved address (IPv4 and IPv6, including IPv4-mapped), so a description cannot make the app probe the person's own network. Host names go through a resolver that refuses any name with such an address and hands reqwest only the addresses it checked, so a name cannot be re-pointed between the check and the connection. It sends no cookies, credentials or Referer, uses no proxy and a generic User-Agent, gives up after 15 seconds or beyond 8 MB, and accepts only PNG, JPEG, GIF and WebP, told by the file's first bytes rather than its Content-Type (never SVG). It uses the reqwest that `tauri-plugin-http` brings, not a second HTTP stack.
- **Screen capture** uses Windows Graphics Capture and process loopback on Windows. On Linux the ScreenCast portal asks what to share and sends it through PipeWire (`src/capture/portal.rs`), and the sound comes from one app through PulseAudio's per-stream monitor (`app_audio.rs`). Bounded queues feed the H.264 encoder (Media Foundation on Windows, Cisco's OpenH264 downloaded at run time on Linux) and Opus. Native viewers receive only authenticated frames. The WebView supplies surface geometry and displays the picker.
- **Session:** the access token stays in memory. With "Remember me", the rotating refresh token and the account name are kept in the WebView's local storage and exchanged for a new session on the next launch.

- **First install:** in 1.0.0, `Invid.au-Setup-<version>.exe` was a second, small Tauri app (`setup/src-tauri`, UI in `src/setup/`) that embedded that version's NSIS installer and ran it silently with the options picked in the designed setup window. From 1.2.1 the native app installs, updates and uninstalls with its own setup program, `native/setup`, which replaced both. See [Installers](deployment/windows-updates.md#installers).

Every Cargo command in CI uses `--locked`, so a new Rust dependency needs the crate's `Cargo.lock` (`src-tauri/` or `setup/src-tauri/`) updated on a machine with Rust installed. The pull-request check (`ci.yml`) type-checks and tests both crates on Windows when either changed. The dispatch-only `windows-release.yml` builds native desktop candidates; see [the release guide](native/release.md). The [README](../README.md#tests) lists which tests run where.

## Adding a feature

1. Locate the server route, controller and service for the workflow. Confirm the contract against a development instance.
2. Put the server call in `src/services/api/` and allow its path in the HTTP capability.
3. Add the screen under `src/features/<domain>/` and wire it into `src/features/messages/Messages.tsx` or `src/app/App.tsx`.
4. Cover the workflow in `tests/e2e/`, run `npm run build`, and exercise it in the native window with `npm run tauri dev`.

See the [local development commands](../README.md#local-development) and the [Tauri project structure](https://v2.tauri.app/start/project-structure/).
