# Codebase Structure & Build Guide

Invid Desktop is a native Rust client for Invid.au, for Windows and Linux. The interface is drawn with GPUI; everything below it (accounts, voice server sessions, encryption, saved settings) lives in `invid-core`, and voice and media in the engine. The app has two modes. **Messages** covers sign-in, the direct-message inbox, friends and notifications on Invid.au. **Voice** covers self-hosted voice servers, with voice, text channels, attachments, files and screen sharing, all end-to-end encrypted. Until 1.0.0 the app was a Tauri and WebView app; that bridge is retired ([upgrade path](native/bridge.md)).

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

The app polls: the open conversation every 5 seconds, the conversation list every 15, the unread summary every 20 and friends every 60 (`native/core/src/inbox.rs`). A Socket.IO connection to the site (`native/core/src/inbox/live.rs`), authenticated as the mobile app's is, says at once when the inbox or an open conversation changes and who is typing; the views still fetch over HTTPS, and the polls are the fallback while it is down.

## Voice servers

In **Voice** mode the app connects to self-hosted voice servers. These run the `invid-voice-server` package, which has its own repository (reference checkout `/srv/invid-voice-server`). The server keeps channels, categories, text history, roles, bans and devices, and supervises the native relay. Its `docs/protocol.md` is the contract between the two. Invid.au's only part is the voice pass.

1. **Discovery and TLS.** `invid-core` connects to the server directly: no proxy, WebView or local listener (`discovery.rs`, `session.rs`). TLS is 1.3 with X25519MLKEM768 only ([ADR 0004](adr/0004-voice-tls-is-1-3-post-quantum-only.md), `voice_tls.rs`). A server that can't do that fails with "This voice server is out of date and needs updating". A certificate no public authority vouches for, or a changed one, asks the person to confirm its fingerprint. (1.0.0 went through a loopback tunnel, [ADR 0002](adr/0002-voice-servers-through-a-loopback-tunnel.md); the native app does not.)
2. **Session.** A signed voice pass, device ID and protocol number obtain an HTTP token and a short-lived QUIC ticket.
3. **Live state.** The core pins the probed certificate and opens two QUIC streams for control and text. Device registration includes a signed challenge.
4. **Voice.** The hub checks membership and permissions. A roster change suspends publication until the new MLS group confirms its exporter.
5. **Media.** The engine sends SFrame-encrypted Opus and H.264 over QUIC datagrams. The server forwards opaque packets.
6. **Attachments and files.** The core encrypts them before upload and decrypts them after download; the server stores opaque bytes. Custom emoji images are public server assets and are not encrypted.

**Connection loss.** The signed-in session owns the connection across views. Reconnecting takes a fresh ticket, device proof and MLS groups.

The server enforces permissions and channel bitrate. See [ADR 0008](adr/0008-native-communications.md).

**Optional server features.** Protocol 2 is required. Abilities added since are listed by name in `features`, in `/api/info` and in `hello` (`categories`, `channel.description`, `channel.limit`, `members.list`, `member.leave`, `category.image`, `share.viewers`, `channel.password`, `poll.create`, `watch` and `watch.stop`), and the app shows only what the connected server lists. A server without `features` lists none, and an older app ignores the fields it does not know ([ADR 0006](adr/0006-optional-server-features-instead-of-a-protocol-bump.md)). A voice channel with a user limit refuses joins with `full`, except for people with `channel.manage` and people a moderator moves in.

### End-to-end encryption

Protocol 2 uses separate ephemeral MLS groups for voice and live text. The signed, wrapped text epochs of Invid E2EE v1 remain available for archive access, attachments and channel files. The optional history device receives only text archive keys.

In this repository the work is split by role:

- **The engine** (`native/engine`) runs the MLS groups and SFrame. It verifies membership against pinned device credentials and binds each media key to a sender, media kind and MLS epoch. New text records bind the MLS bytes to the signed archive through authenticated data.
- **`invid-core`'s `e2ee` module** is the Invid E2EE v1 text archive: key wraps, signed commits and sealed messages, byte for byte as 1.0.0 made them.
- **`invid-core`'s `device` module** binds this computer's protected device identity to an account and server, making one when there is none and never replacing one that fails.

Device private keys are protected by the operating system: DPAPI for the current user on Windows, the Secret Service keyring (GNOME Keyring or KWallet) on Linux. Without a keyring, voice is refused rather than stored unprotected. Programs without a desktop, such as a bot, keep a key file instead, which the app never uses ([ADR 0013](adr/0013-a-headless-core-with-a-key-file.md)). Saved settings and saved servers are kept in sealed files under the same protection (for example `native-profile-v1.sealed` and `native-servers-v1.sealed`). The server sees ciphertext, public device keys and wrapped keys. It also sees metadata: who is on the server, who sent a message and when, which channel it went to, sizes, reactions and typing. Text keys rotate on ban, kick, device removal and daily. Live voice and text groups rotate with membership and after 30 and 60 minutes respectively. Voice keys exist only in memory.

### Transport security

| Connection | TLS |
| --- | --- |
| Voice servers (HTTPS and QUIC) | TLS 1.3 only, X25519MLKEM768 only, AES-256-GCM or ChaCha20-Poly1305 (aws-lc-rs), ALPN `invid/2` for QUIC |
| HTTPS to invid.au and to `updates.invid.au` | hyper and rustls with aws-lc-rs: X25519MLKEM768 where the server supports it, with classical X25519 and TLS 1.2 still accepted |

## Top-level layout

```text
README.md                    What the app is, how to run and test it
GLOSSARY.md                  The domain language (presence, voice, encryption)
docs/
  architecture.md            This guide
  adr/                       Architecture decision records
  deployment/                Windows updates, installers and release flow
  native/                    Native app notes, release notes and the release guide
native/                      The Cargo workspace (Rust version in rust-toolchain.toml)
  shell/                     The app: window, title bar, server rail, tray, screens, components, theme;
                             assets/ is generated from assets-source/
  core/                      Account, inbox, voice sessions, text, moderation, share,
                             settings, the protected profile; tests/ has end-to-end scripts
  engine/                    Voice and media (its own workspace and lock file);
                             devices/ is sound and video devices
  capture/                   What a screen share captures (Windows, Linux portal)
  update/                    Update checks and signature verification (pinned key)
  setup/                     The Windows setup program: install, update, uninstall
  taskbar/                   The Windows taskbar badge and the system-wide hotkey hooks
  watch/                     Watch together's player: the providers' embedded players in a web view
  watch-player/              invid-watch, that player's own window on Linux
  packaging/                 Windows installer and Linux .deb, .rpm and AppImage builds
  icons/                     App, installer and tray icons
package.json                 The Tauri CLI only, for its update signer (release signing)
scripts/                     Release helpers and test harnesses
.github/workflows/           Pull-request checks and the release workflows
```

Every Cargo command in CI uses `--locked`, so a new dependency needs `native/Cargo.lock` (or `native/engine/Cargo.lock`) updated. The pull-request check (`ci.yml`) builds and tests the workspace and the engine on Windows and Linux. The dispatch-only release workflows build installers and packages; see [the release guide](native/release.md). The [README](../README.md#tests) lists which tests run where.

## Adding a feature

1. Locate the server route, controller and service for the workflow. Confirm the contract against a development instance.
2. Put the call and its state in `invid-core`, with unit tests there.
3. Add the screen under `native/shell/src/screens/` and its parts under `native/shell/src/ui/`, using the theme's tokens.
4. Run `cargo test --workspace --locked` and `cargo clippy --workspace --all-targets --locked -- -D warnings` in `native/`, and try it in the app with `cargo run -p invid-shell`.

See the [local development commands](../README.md#local-development).
