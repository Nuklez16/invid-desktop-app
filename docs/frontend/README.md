# Frontend

Invid Desktop uses a local Preact and TypeScript UI built by Vite and displayed in Tauri's WebView. The screens implement the "Invid Desktop" Claude Design project, which mirrors the site's navigation, auth dialog and inbox. [Design system](design-system.md) documents the tokens and components. [Architecture](../architecture.md) describes the server and native boundaries.

## Where code goes

| Area | Location |
| --- | --- |
| Startup, session restore, unread polling, sign-out, going offline on quit | `src/app/App.tsx` |
| Refusing files dropped where no drop zone takes them, so the WebView never opens one in place of the app | `src/main.tsx` |
| Presence heartbeat: online while the computer is in use, idle once it is not | `src/app/presence.ts` |
| Title bar, notifications panel, window controls | `src/app/TitleBar.tsx` |
| Browser links, window actions, unread badge, quit | `src/app/native.ts` |
| Start-up update card | `src/app/Boot.tsx`, `src/app/updater.ts` |
| Tray icon menu (its own small window) | `src/tray/TrayMenu.tsx`, `src/styles/tray.css` |
| Invid.au Setup window (first install) and its native commands | `src/setup/Setup.tsx`, `src/setup/native.ts`, `src/styles/setup.css` |
| Sound, desktop notification and taskbar flash for a new message | `src/app/notify.ts` |
| Sound preferences | `src/app/prefs.ts` |
| Log in and two-factor | `src/features/auth/Login.tsx` |
| Conversation list, account menu, message settings, Ctrl+1 and Ctrl+2 | `src/features/messages/Messages.tsx` |
| Conversation, composer, photo attachments, details panel | `src/features/messages/Thread.tsx` |
| New message and "Add people" | `src/features/messages/Compose.tsx` |
| Friends and friend requests | `src/features/friends/Friends.tsx` |
| Connect dialog, password and fingerprint check; whether the WebView can do voice | `src/features/voice/Connections.tsx` |
| Voice mode's shared state (selected server and channel, open dialog, drafts), kept while you switch to Messages and back | `src/features/voice/useVoiceUi.ts` |
| Voice sidebar: server tile and switcher, text channels, voice channels with their people (`.vmember`) | `src/features/voice/VoiceSidebar.tsx` |
| Voice main area: the selected channel, or the Connect card and the connecting spinner with Cancel | `src/features/voice/VoiceMain.tsx` |
| One channel: header, screen shares, chat, message box, server log; replies, edits, reactions and deletes | `src/features/voice/ChannelPane.tsx`, `ChannelHeader.tsx`, `ChannelMessages.tsx`, `ChannelComposer.tsx` |
| Channel chat extras: emoji and `:shortcuts:`, attachments and the viewer, typing, name colours, the server log, connection signal, sealed-message text | `src/features/voice/Chat.tsx` |
| Right-click menus for a channel, a person and the server | `src/features/voice/menus.ts` |
| Smaller dialogs: a line of text, channel settings, a person's volume, a channel's files | `src/features/voice/dialogs.tsx` |
| Client info: figures, security code, your devices on the server | `src/features/voice/ClientInfo.tsx` |
| Voice settings: Capture, Playback, Sounds, Hotkeys and Away | `src/features/voice/VoiceSettings.tsx` |
| Mute, deafen, share and disconnect above the account | `src/features/voice/VoiceBar.tsx` |
| Small helpers (addresses, byte and time formats, error toasts) | `src/features/voice/util.ts` |
| Voice server connection (`VoiceClient`, `useVoice`): a facade over `state.ts` (state and the hook), `connection.ts` (tunnel, session, requests, reconnect timing), `events.ts`, `text.ts` (history, live messages, edits, reactions), `transfers.ts` (attachments and channel files), `away.ts` (away, auto-away, typing), `serverLog.ts`, `hotkeyActions.ts`, `stats.ts` (client info figures), `fileTypes.ts` (checking an attachment's bytes match its type) | `src/services/voice/client.ts` and those files |
| Microphone, playback and frame encryption on LiveKit; the room's voice keys; screen shares | `src/services/voice/media.ts`, `voiceKeys.ts`, `screenShare.ts` |
| RNNoise background-noise removal, levels, and the gate the microphone is sent through (voice activation, push to talk) | `src/services/voice/rnnoise.ts`, `levels.ts`, `gate.ts` |
| Sound packs: built-in tones, the spoken pack, imported packs | `src/services/voice/sounds.ts` |
| Hotkeys, system-wide in the desktop app | `src/services/voice/hotkeys.ts` |
| End-to-end encryption for one connection (`KeyManager`): this device, pinned devices, epoch keys, sealing and opening text and files | `src/services/voice/keys.ts`, using the crypto library and its IndexedDB store in `src/services/voice/e2ee/` |
| Saved servers; voice settings; the tunnel bridge | `src/services/voice/bookmarks.ts`, `prefs.ts`, `tunnel.ts` |
| Icons, avatars, dialogs, layers, menus, toasts, time labels, brand mark and window controls | `src/components/` |
| HTTP transport, session rotation and endpoint types | `src/services/api/` |

Components render server text as text nodes; nothing from the API is parsed as markup. Each screen aborts its requests when it unmounts.

## Screens

- **Log in** accepts a username or email and password, then asks for the verification code when the account uses email or authenticator two-factor. "Remember me" resumes the session on the next launch. Password reset, registration and support open on the site.
- **Loading** shows while a startup update is checked and while the first conversations load.
- **Messages** lists conversations with search, the All, Unread, Groups and Archived filters, pinned and muted markers, drafts, mentions and unread counts. A conversation shows history with earlier pages, replies, edits, deletes, reactions, mentions, photos, a "New messages" line and seen state. Photos can be attached with the button, pasted or dropped on the conversation, and are uploaded when the message is sent. Editing a message puts what was typed in the box aside and brings it back when the edit ends. Delete asks first; Shift skips the question. Video and voice-note attachments are shown as a link to the site. The header searches the loaded messages and holds pin, mute, archive, add people, block and leave. The details panel lists members and shared photos. A new message plays a sound and, while the window is not in front, shows a desktop notification and flashes the taskbar button (not for muted conversations). Direct messages have no typing indicator.
- **Friends** lists friends by presence with Online, All and Pending tabs, accepts or declines requests, and starts a direct or group message from a selection.
- **New message** picks recipients from friends or a player search and sends the first message. The same screen adds people to a group you own.
- **Voice** (see below) is the title bar's second button, "Voice (Ctrl+2)"; "Messages (Ctrl+1)" goes back. A dot on Voice shows a server is connected or connecting.
- **Notifications** in the title bar lists recent notifications, marks them read, and opens their target on the site.
- **Setup** (`setup/`, its own window) installs the app: options (folder, open at sign-in, desktop shortcut), install progress, then finish, closed or error. An existing install is updated in place.
- **Tray menu** (`src/tray/`, its own window so it wears the app's colours) opens the app, mutes notifications, sets opening at sign-in, checks for updates (shown as an overlay over the app), and quits.

## Voice mode

Voice mode replaces the inbox in the sidebar with the voice server on screen: a switcher for saved servers and "Connect to a server…", then its text channels (with unread counts) and its voice channels with the people in them (a ring marks who is talking; double-click a voice channel or use "Join voice" in its header to join). Text channels are chat only; nobody joins them or is dragged into them. The main area shows the selected channel's chat with screen shares above it, or a Connect card for a saved server that is not connected.

- **Connecting.** A server whose certificate no public authority vouches for (self-signed, or reached by IP) shows its fingerprint to confirm once, and is not connected to without saying so if it later changes. A saved server that answers with a different server id, or one that claims another saved server's id, is refused.
- **Admin and people.** Admins get channel and member actions on right-click, and anyone can enter a privilege key from the server menu. Dragging a person onto a channel moves them: anyone can drag themselves, an admin can drag others. Right-clicking a person offers Client info (ping, idle time, packet loss, bytes and bandwidth, reported each second by that person's own app), muting them or turning them down for yourself. Signal bars beside each person come from their ping and packet loss, and a warning shows when your own connection is poor.
- **Files.** Each channel keeps files, opened from the folder button in its header or its right-click menu. A download is decrypted into a `blob:` URL and saved through an `<a download>` link, so the window never navigates (which would drop the voice connection).
- **Chat.** Channel chat takes standard emoji and the server's custom emoji by `:shortcut:` (suggested as you type, or from the emoji button), and images, video and sound up to the limits the server's panel sets: attach, paste or drop them on the chat, and they upload before the message is sent. Who is typing shows under the chat, each name in its colour and your own in the direct-message red. Hovering or focusing a message shows its action bar: three quick reactions, any emoji as a reaction, reply, edit and delete (Shift skips the question); the same are on its right-click menu. Reactions gather under the message as chips you click to add or take back yours. A reply shows what it answers above it (click to jump there), and a reply to you is highlighted. Messages are edited in place (Up in an empty box edits your last one; Escape cancels, Enter saves, emptying it offers to delete). A message's images are laid out together and open in a viewer that pages through them with arrows, the arrow keys or thumbnails.
- **Server log.** The clock button in a channel's header opens the log beside the chat: people connecting and leaving, moves, away and admin mutes, file changes, encryption warnings, each kind with a filter you can switch off (remembered) and a Clear button; while closed it counts what is new.
- **Voice bar and settings.** The voice bar stays above the account in both modes while connected. The gear in the voice sidebar opens Voice settings, which save as they change and apply at once: **Capture** (microphone, voice activation with a level meter and marker, push to talk, continuous, a test that plays your voice back as the channel would hear it, RNNoise background-noise removal, echo cancellation and automatic gain), **Playback** (speakers and volumes), **Sounds** (tones, phrases spoken by the system voice, or a folder of audio files named after the events, kept in IndexedDB; each event can be switched off), **Hotkeys** (registered with the system through `tauri-plugin-global-shortcut` only while connected, and caught in the window where that is unavailable) and **Away** (auto-away after a chosen idle time, an away message, and an option to mute and deafen while away; "Set away" is also on your own right-click menu and can be a hotkey). Mute and deafen can be remembered for the next connection.
- Voice is shown only where the WebView has WebRTC.

### Reconnecting

A connection that drops is retried after 2, 5, 10 and then every 30 seconds while the failure may pass: the server unreachable, HTTP 429 or 5xx, or the codes `server_error`, `full`, `slow_down`, `timeout`, `disconnected` and `voice_offline`. Retrying stops, the server is disconnected and the reason is shown, when the certificate changed or needs approval, the password changed, the server refused in some other way, or the error was unexpected. A reconnect keeps mute, deafen, away and the away message as they were, rejoins the voice channel you were in, and keeps the text channel on screen; every channel's text reloads so messages sent while you were gone appear. Cancel on the connecting card (or Disconnect) ends a connect or reconnect at any stage, and an attempt that finishes after being cancelled closes what it opened.

### Local data

Saved servers (never their passwords), voice settings and the app's preferences are in local storage; sound packs are in IndexedDB. Encryption state is in the `invid-e2ee` IndexedDB database, every value sealed with AES-256-GCM under a non-extractable key kept in the same database: this computer's device and the epoch secrets it was given are stored per server and account, so two accounts on one computer get a device each, and pinned devices are stored per server. Signing out disconnects voice (which wipes the keys, decrypted text and decrypted attachments held in memory), goes offline, revokes the session and forgets the remembered sign-in. Devices, epoch secrets, pins, saved servers and settings stay for the next sign-in.

## Voice server encryption

Voice, channel text, chat attachments and channel files are end-to-end encrypted with Invid's own group key scheme ("Invid E2EE v1", `docs/e2ee.md` in the voice server; see [ADR 0005](../adr/0005-own-e2ee-scheme-instead-of-mls-for-this-release.md)). It is built from standard primitives (AES-256-GCM, X25519 with ML-KEM-768, HKDF-SHA-384, Ed25519) and is not MLS; voice uses LiveKit's frame encryption, not SFrame. The server stores and relays only ciphertext, public keys and wrapped keys.

- **Devices.** Each install makes a device per server and account and registers it on every connect. Everyone's devices are pinned the first time they are seen; a new or changed device for someone already pinned adds "…'s security keys changed. Check their security code." to the server log and a warning beside their name until their Client info is opened. A new device on your own account adds "A new device was added to your account on this server" to the log.
- **Security codes and devices.** Client info shows a person's security code (12 groups of 5 digits over their devices' public keys), with a warning if their keys changed since you last looked; on yourself it is "Your security code", followed by "Your devices on this server": when each was added, "This computer", and Remove for the others (after a confirmation). The server removes devices unseen for 90 days.
- **Text.** Each channel has numbered epochs. Opening a channel fetches the keys this device was given; the first message makes epoch 1, a sender whose epoch is a day old starts the next, and a ban or kick makes a new one when the server asks. A sender who can't get the newest key within a few seconds starts a new epoch rather than being unable to send. Messages and edits are sealed (an edit keeps the message's uid); nothing plain is sent. Reactions and typing are not encrypted. A message shows "Waiting for a member to share the keys" while its key is asked for, "The keys for this message were never shared with you" once it has been asked for 2 minutes (asked again on reconnect, and it still opens if the key comes), "This message can't be decrypted" if it fails to open or repeats another message's uid, and "Sender couldn't be verified" if its signature doesn't match a pinned device of its author. Messages from before encryption carry a "Not encrypted" label.
- **Attachments and files.** Each is encrypted with its own key before upload (as `application/octet-stream`), and shown or saved by decrypting it into a `blob:` URL; the last few decrypted attachments are kept. Since the server can't look inside, the app checks an attachment's first bytes match its type before encrypting. Channel file names and keys travel in a record sealed with the channel's files key; old files show their name with "Not encrypted", and a file whose uploader doesn't match a pinned device shows "Uploader couldn't be verified".
- **Voice.** The channel's longest-present member is asked to make a new voice epoch whenever the people in it change; its key goes to LiveKit's key provider at index `epoch % 16`. Voice keys live only in memory. Until the first key arrives the status reads "Securing voice…" and the microphone stays closed. A system without insertable streams or `RTCRtpScriptTransform` can't join voice.
- **History device.** When a server's operator lets newcomers read history straight away, the channel header shows an eye icon: "History on this server can be read by its operator". The lock beside every channel name reads "End-to-end encrypted".

## Keyboard

- Ctrl+1 and Ctrl+2 switch between Messages and Voice.
- Escape closes only the topmost dialog, viewer or popover; the right-click menu handles its own Escape, arrow keys, Home and End. Dialogs keep Tab inside and give focus back to what opened them.
- Messages in a conversation and in channel chat take focus with Tab; focus shows their action bar, and the context-menu key or Shift+F10 opens their menu.
- In a message box Enter sends and Shift+Enter adds a line; Escape cancels a reply or edit. In channel chat, Up in an empty box edits your last message, and arrow keys, Enter, Tab and Escape drive the `:shortcut:` suggestions.
- In the image viewer, the left and right arrow keys page through the images.
- Voice hotkeys are set in Voice settings.

## Running and testing

Use `npm run tauri dev` to exercise the native WebView and the real Invid.au connection with an account. The browser preview can render the frontend and run against mocked, same-origin `/mobile` endpoints in tests.

```sh
npm ci
npm run test:unit
npx playwright install chromium
npm run test:e2e
```

`npm run test:unit` runs `node --test` over `src/services/voice/*.test.ts` and `src/services/voice/e2ee/*.test.ts` (the encryption library, the key manager, voice preferences and file-type checks). Node strips the types without checking them.

`npm run test:e2e` builds both production frontends (the setup one is served on port 4174) and runs Playwright. Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE` to the path to a system Chromium to use it, and `SCREENSHOT_DIR` to a folder to save a screenshot of each screen. `tests/e2e/desktop.spec.ts` covers sign-in errors, two-factor, a remembered session, reading and replying, right-click menus, photo attachments, editing with the draft put aside, keyboard access to messages, dialog focus and closing, the window's drop guard, friends, a new message, notifications, the tray menu, presence and sign-out, with fixtures for credentials and messages. `tests/e2e/setup.spec.ts` covers every setup state with the native commands stubbed at `window.__TAURI_INTERNALS__`.

`tests/e2e/voice.spec.ts` and `tests/e2e/voice-sweep.spec.ts` run signed-in windows against a real voice server and `livekit-server` from `../invid-voice-server` (`INVID_VOICE_SERVER_DIR` to point elsewhere; run `npm ci && npm run fetch:livekit` there first), with Chromium's fake microphone and screen. They are skipped when that checkout is missing. `voice.spec.ts` covers voice, text and screen shares, moderation, voice settings and hotkeys, chat (custom emoji, uploads, typing, away, the server log, signal bars, reactions, replies, editing, deleting, the image viewer), text channels, and encryption: no plaintext in the server's database or files, matching security codes, voice through the frame-encryption worker, a newcomer waiting for keys, and the history device. `voice-sweep.spec.ts` covers cancelling a slow connect and a dropped connection that comes back still muted with the text sent while it was gone. In a browser the app reaches the server directly over TLS, so the native tunnel and its certificate prompt are covered by the Rust tests in `src-tauri/src/tunnel.rs` instead.

Every pull request runs `.github/workflows/ci.yml`: the unit tests and the browser suite (where the voice specs skip themselves) on Ubuntu, then, only when `src-tauri`, `setup/src-tauri` or the workflow changed, `cargo check` and `cargo test` for the app crate and the Invid.au Setup crate on Windows. The installer is built only by `windows-release.yml` and `windows-update.yml`, which run the unit tests and the app crate's Rust tests before building and signing. Native endpoint access, the frameless window and packaging need a host with the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).
