# Codebase Structure & Build Guide

Invid Desktop is a Tauri 2 client for Invid.au. Vite builds the Preact and TypeScript frontend into local assets that Tauri loads in the system WebView. The Rust process owns the native window, the scoped HTTP client and operating-system integration. The app is a messaging client: sign-in, the direct-message inbox, friends and notifications. See the [frontend guide](frontend/README.md) for screen behaviour and the design system.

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

The app polls: the open conversation every 5 seconds, the conversation list every 15, the unread summary every 20 and friends every 60. The site's Socket.IO server refuses a handshake from a WebView origin (`config/socket.js` `allowRequest`), so live events and typing indicators need either that origin allowed on the server or a native socket client here.

## Voice servers

Under **Connections** the app connects to self-hosted voice servers: the `invid-voice-server` package (its own repository, reference checkout `/srv/invid-voice-server`), which keeps channels, text history, roles and bans and runs LiveKit for media. Its `docs/protocol.md` is the contract between the two. Invid.au's only part is the voice pass.

1. The native side opens a loopback tunnel to the server and checks its certificate ([ADR 0002](adr/0002-voice-servers-through-a-loopback-tunnel.md)).
2. The page reads `/api/info`, asks Invid.au for a voice pass addressed to that server ([ADR 0003](adr/0003-voice-identity-by-a-signed-pass.md)) and trades it for a session.
3. A WebSocket carries live state (channels, who is where, text, admin actions). Joining a channel returns a LiveKit token, and `livekit-client` connects its signalling through the same tunnel.
4. Voice and screen shares flow directly between the WebView and the server over WebRTC (UDP 7882, or TCP 7881).

The server decides everything about permissions; the app only hides what a person cannot do. Voice is Opus at the channel's bitrate. Screen shares are captured and sent at no more than 1920x1080 and 30 frames a second, a cap the app applies (`SCREEN_SHARE` in `src/services/voice/media.ts`).

## Top-level layout

```text
docs/                        Architecture, frontend and deployment documentation
index.html                   WebView HTML entry
package.json                 Frontend dependencies and build commands
vite.config.ts               Frontend build and development server
src/
  main.tsx                   Frontend entry point
  app/                       App shell, title bar, startup update, preferences, native bridges
  assets/                    Brand mark, fonts, icon font and sounds from the web checkout
  components/                UI shared across features and the setup window
  features/                  Sign-in, messages and friends screens
  services/api/              HTTP transport, session and endpoint contracts
  services/voice/            Voice server connection, media (LiveKit), saved servers
  styles/                    Design tokens, fonts and stylesheets
  setup/                     Invid.au Setup window (first installs on Windows)
src-tauri/
  Cargo.toml and Cargo.lock  Rust manifest and locked dependencies
  tauri.conf.json            App identity, window, build and bundle configuration
  capabilities/              Window permissions and the HTTP allow-list
  icons/                     Native app and installer icons
  src/lib.rs                 Tauri setup, tray icon and native commands
  src/tunnel.rs              Loopback TLS tunnel to voice servers, certificate pinning
setup/
  index.html, vite.config.ts Second Vite entry for the setup window, built to dist-setup/
  src-tauri/                 Setup's native crate: embeds and runs the NSIS installer
tests/e2e/                   Browser workflows against a mocked Invid API, and the setup states
```

## Native boundary

- **HTTP:** requests go through Tauri's Rust HTTP plugin. `src-tauri/capabilities/default.json` lists every allowed `https://invid.au/mobile/…` path; add an endpoint there only after checking its server contract.
- **Voice tunnel:** `voice_tunnel_open` and `voice_tunnel_close` run `src-tauri/src/tunnel.rs`. The content security policy allows `http://127.0.0.1:*` and `ws://127.0.0.1:*` for it, and `mediastream:` for playback. The tunnel accepts a host name or IP only and forwards to that one server.
- **Window:** the window has no system frame. The title bar is the drag region and draws the minimise, maximise and close controls, which need the `core:window` permissions in the same capability.
- **Presence:** presence follows the person at the computer, never the window, so it is the same with the window open, minimised or in the tray (see `GLOSSARY.md` and `docs/adr/0001-idle-through-the-heartbeat.md`). `src/app/presence.ts` sends `presence/heartbeat` every 60 seconds with `active`, true when there was keyboard or mouse input anywhere on the computer since about the last heartbeat. `system_idle_ms` reads that from Windows (`GetLastInputInfo`); where the system gives no answer the window goes by its own input. The server keeps the person online on every heartbeat and turns them idle once its idle period passes without an active one, so that period is never set in the app. The app checks every 5 seconds and sends a heartbeat at once when the person comes back. Quit, from the tray or the account menu, goes through `request_quit`: the main window calls `presence/offline`, then exits, and the app exits anyway after 3 seconds. A crash or a sleeping computer is noticed by the server when the heartbeats stop, within two minutes.
- **Tray and notifications:** closing the window hides it to the system tray so messages keep arriving; a left click on the tray icon reopens it. A right click opens the tray menu: Open, Mute notifications, Start with Windows, Check for updates and Quit. It is a second, frameless window (`tray-menu.html`, `src/tray/`) drawn with the app's tokens, because a native tray menu follows the system theme; `show_tray_menu` places it at the pointer inside the screen's work area and it hides when it loses focus. Its settings live in local storage, which it shares with the main window (`onPrefsChanged`), and "Check for updates" emits `check-updates` to the main window. Linux tray hosts report no clicks, so there the tray keeps a native Open and Quit menu. Starting the app again brings the running window forward (`tauri-plugin-single-instance`). `set_unread` puts a red dot on the tray icon and a count badge (1 to 9, then 9+) on the Windows taskbar button. When the unread count rises, `src/app/notify.ts` looks up the conversation behind it and, unless it is muted, plays the sound and, while the window is not in front, shows a desktop notification and flashes the taskbar button. Tray and badge pixels are raw 32x32 RGBA files under `src-tauri/icons/`.
- **Start at sign-in:** a setting, off by default, registers the app to start with `--hidden` (`tauri-plugin-autostart`). The window is created hidden and `setup` shows it unless that argument is present.
- **Start-up update:** on Windows `src/app/Boot.tsx` shows the check, download progress and install hand-off from `src/app/updater.ts`. A failed check or download offers a retry or continuing without the update.
- **Right-click menus:** `src/components/contextMenu.tsx` replaces the WebView's own menu (Back, Reload, Inspect) everywhere. Conversations, messages, photos, friends and members open their own menus with `openMenu`; text fields get Cut, Copy, Paste and Select all; elsewhere nothing opens. Shift + right-click keeps the WebView's menu in development builds.
- **Photos:** the composer attaches photos from its button, the clipboard and drag and drop. The main window sets `dragDropEnabled: false` so dropped files reach the page instead of Tauri's native drop handler.
- **Links:** pages that live on the site (profiles, registration, password reset, notification targets) open in the user's browser through the `open_site` command. It accepts a root-relative path and always prefixes `https://invid.au`.
- **Session:** the access token stays in memory. With "Remember me", the rotating refresh token and the account name are kept in the WebView's local storage and exchanged for a new session on the next launch.

- **First install:** `Invid.au-Setup-<version>.exe` is a second, small Tauri app (`setup/src-tauri`, UI in `src/setup/`) that embeds the NSIS installer from the same build and runs it silently with the options picked in the designed setup window. The NSIS installer stays the update payload. See [Installers](deployment/windows-updates.md#installers).

CI builds both crates with `cargo --locked`, so a new Rust dependency needs the crate's `Cargo.lock` (`src-tauri/` or `setup/src-tauri/`) updated on a machine with Rust installed.

## Adding a feature

1. Locate the server route, controller and service for the workflow. Confirm the contract against a development instance.
2. Put the server call in `src/services/api/` and allow its path in the HTTP capability.
3. Add the screen under `src/features/<domain>/` and wire it into `src/features/messages/Messages.tsx` or `src/app/App.tsx`.
4. Cover the workflow in `tests/e2e/`, run `npm run build`, and exercise it in the native window with `npm run tauri dev`.

See the [local development commands](../README.md#local-development) and the [Tauri project structure](https://v2.tauri.app/start/project-structure/).
