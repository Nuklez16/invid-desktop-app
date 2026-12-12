# Frontend

Invid Desktop uses a local Preact and TypeScript UI built by Vite and displayed in Tauri's WebView. The screens implement the "Invid Desktop" Claude Design project, which mirrors the site's navigation, auth dialog and inbox. [Design system](design-system.md) documents the tokens and components. [Architecture](../architecture.md) describes the server and native boundaries.

## Where code goes

| Area | Location |
| --- | --- |
| Startup, session restore, unread polling, going offline on quit | `src/app/App.tsx` |
| Presence heartbeat: online while the computer is in use, idle once it is not | `src/app/presence.ts` |
| Title bar, notifications panel, window controls | `src/app/TitleBar.tsx` |
| Browser links, window actions, unread badge, quit | `src/app/native.ts` |
| Start-up update card | `src/app/Boot.tsx`, `src/app/updater.ts` |
| Invid.au Setup window (first install) and its native commands | `src/setup/Setup.tsx`, `src/setup/native.ts`, `src/styles/setup.css` |
| Sound, desktop notification and taskbar flash for a new message | `src/app/notify.ts` |
| Sound preferences | `src/app/prefs.ts` |
| Log in and two-factor | `src/features/auth/Login.tsx` |
| Conversation list, account menu, message settings | `src/features/messages/Messages.tsx` |
| Conversation, composer, details panel | `src/features/messages/Thread.tsx` |
| New message and "Add people" | `src/features/messages/Compose.tsx` |
| Friends and friend requests | `src/features/friends/Friends.tsx` |
| Connect dialog and fingerprint check; whether the WebView can do voice | `src/features/voice/Connections.tsx` |
| Voice mode: sidebar (server switcher, channels, people) and main area (channel text, screen shares, connect card), admin menus, voice settings | `src/features/voice/VoiceView.tsx` |
| Mute, deafen, share and disconnect above the account | `src/features/voice/VoiceBar.tsx` |
| Voice settings: Capture, Playback, Sounds, Hotkeys and Away | `src/features/voice/VoiceSettings.tsx` |
| Channel chat extras: emoji and `:shortcuts:`, attachments, typing, name colours, the server log, connection signal | `src/features/voice/Chat.tsx` |
| The gate the microphone is sent through (voice activation, push to talk) | `src/services/voice/gate.ts` |
| Sound packs: built-in tones, the spoken pack, imported packs | `src/services/voice/sounds.ts` |
| Hotkeys, system-wide in the desktop app | `src/services/voice/hotkeys.ts` |
| Voice server connection and state (`VoiceClient`, `useVoice`) | `src/services/voice/client.ts` |
| Microphone, playback and screen share on LiveKit | `src/services/voice/media.ts` |
| Saved servers, device choices; the tunnel bridge | `src/services/voice/bookmarks.ts`, `src/services/voice/tunnel.ts` |
| Icons, avatars, dialogs, toasts, time labels, brand mark and window controls | `src/components/` |
| HTTP transport, session rotation and endpoint types | `src/services/api/` |

Components render server text as text nodes; nothing from the API is parsed as markup. Each screen aborts its requests when it unmounts.

## Screens

- **Log in** accepts a username or email and password, then asks for the verification code when the account uses email or authenticator two-factor. "Remember me" resumes the session on the next launch. Password reset, registration and support open on the site.
- **Loading** shows while a startup update is checked and while the first conversations load.
- **Messages** lists conversations with search, the All, Unread, Groups and Archived filters, pinned and muted markers, drafts, mentions and unread counts. A conversation shows history with earlier pages, replies, edits, deletes, reactions, mentions, photos, a "New messages" line and seen state. The header searches the loaded messages and holds pin, mute, archive, add people, block and leave. The details panel lists members and shared photos.
- **Friends** lists friends by presence with Online, All and Pending tabs, accepts or declines requests, and starts a direct or group message from a selection.
- **New message** picks recipients from friends or a player search and sends the first message. The same screen adds people to a group you own.
- **Messages** and **Connections** in the title bar switch between the app's two modes (Ctrl+1 and Ctrl+2). Voice mode replaces the inbox in the sidebar with the voice server on screen: a switcher for saved servers and "Connect to a server…", then its channels with the people in them (a ring marks who is talking; double-click a channel to join). The main area shows the selected channel's text chat with screen shares above it, or a Connect card for a saved server that is not connected. A server reached by IP shows its fingerprint to confirm once, and warns if it later changes. Admins get channel and member actions on right-click, and anyone can enter a privilege key from the server menu. Dragging a person onto a channel moves them: anyone can drag themselves, an admin can drag others. Right-clicking a person offers Client info (ping, idle time, packet loss, bytes and bandwidth, reported each second by that person's own app). Each channel keeps files, opened from the folder button in its header or its right-click menu; downloads load in a hidden sandboxed frame so the app's window never navigates, which would drop the voice connection. The voice bar stays above the account in both modes while connected, and a dot on Connections shows the connection. The gear in the voice sidebar opens Voice settings, which save as they change and apply at once: **Capture** (microphone, voice activation with a level meter and marker, push to talk, continuous, a test that plays your voice back as the channel would hear it, and noise removal, echo cancellation and automatic gain), **Playback** (speakers and volumes), **Sounds** (the sound pack: tones, phrases spoken by the system voice, or a folder of audio files named after the events, kept in IndexedDB; each event can be switched off) and **Hotkeys** (keys bound to push to talk, mute, deafen, next microphone and more; registered with the system through `tauri-plugin-global-shortcut` only while connected, and caught in the window where that is unavailable). A watcher can mute a screen share's sound for themselves on its tile, and mute or turn down a person from their right-click menu. Mute and deafen are remembered for the next connection (**Away** in Voice settings, with auto-away after a chosen idle time, an away message, and an option to mute and deafen while away; "Set away" is also on your own right-click menu and can be a hotkey). Channel chat takes standard emoji and the server's own custom emoji by `:shortcut:` (suggested as you type, or from the emoji button), and images, video and sound up to the limits the server's panel sets: attach, paste or drop them on the chat, and they upload before the message is sent; images open full size. Who is typing shows under the chat as Discord does, each name in its colour and your own always in the direct-message red, which also colours names in the chat. Hovering a message shows Discord's action bar: three quick reactions, any emoji (or server emoji) as a reaction, reply, edit and delete (Shift skips the question); the same are on its right-click menu. Reactions gather under the message as chips you click to add or take back yours, with who reacted on hover. A reply shows what it answers above it (click to jump there), and a reply to you is highlighted. Messages are edited in place (Up in an empty box edits your last one; Escape cancels, Enter saves, emptying it offers to delete). A message's images are laid out together (one large, two side by side, three as one tall and two stacked, four in a square) and open in a viewer that pages through them with arrows, the arrow keys or thumbnails. The clock button in a channel's header opens the server log as a panel beside the chat: people connecting and leaving, moves, away and admin mutes, file changes, each with filters you can switch off (remembered) and a Clear button; while closed it counts what is new. Signal bars beside each person come from their ping and packet loss, and a warning shows when your own connection is poor. Voice is shown only where the WebView has WebRTC.
- **Notifications** in the title bar lists recent notifications, marks them read, and opens their target on the site.
- **Setup** (`setup/`, its own window) installs the app: options (folder, open at sign-in, desktop shortcut), install progress, then finish, closed or error. An existing install is updated in place.

In direct messages, video and voice-note attachments are shown as a link to the site. Sending attachments, typing indicators and desktop alerts are not part of direct messages yet.

## Running and testing

Use `npm run tauri dev` to exercise the native WebView and the real Invid.au connection with an account. The browser preview can render the frontend and run against mocked, same-origin `/mobile` endpoints in tests.

```sh
npm ci
npx playwright install chromium
npm run test:e2e
```

Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE` to the path to a system Chromium to use it for the browser suite, and `SCREENSHOT_DIR` to a folder to save a screenshot of each screen. The suite builds both production frontends (the setup one is served on port 4174) and covers sign-in errors, two-factor, a remembered session, reading and replying, reactions, pinning, search, friends, a new message, notifications, settings and sign-out, plus every setup state with the native commands stubbed at `window.__TAURI_INTERNALS__`. `tests/e2e/voice.spec.ts` runs two signed-in windows against a real voice server and `livekit-server` from the checkout beside this one (`INVID_VOICE_SERVER_DIR` to point elsewhere; run `npm ci && npm run fetch:livekit` there first), with Chromium's fake microphone and screen: voice, mute and deafen, text, a screen share no larger than 1080p, channel files, client info, voice activation, push to talk and hotkeys, the microphone test, sound packs, muting a stream, a privilege key, drag and drop, a live voice quality change, moving, muting and kicking, custom emoji added through the server's panel, emoji suggestions, image uploads (and refusals by type and by panel limit), typing with name colours, away, the server log, signal bars and remembered mute, reactions, replies, editing in place, deleting, a gallery of images in the viewer, and the server log panel's filters, Clear and count. It is skipped when that checkout is missing. Browser tests use fixtures for credentials and messages. Every pull request runs this suite on GitHub (`.github/workflows/ci.yml`), and type-checks and tests the app's Rust crate on Windows when `src-tauri` changed; the installer is only built by `windows-release.yml`. Native endpoint access, the frameless window and packaging need a host with the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).
