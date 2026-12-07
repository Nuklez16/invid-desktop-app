# Frontend

Invid Desktop uses a local Preact and TypeScript UI built by Vite and displayed in Tauri's WebView. The screens implement the "Invid Desktop" Claude Design project, which mirrors the site's navigation, auth dialog and inbox. [Design system](design-system.md) documents the tokens and components. [Architecture](../architecture.md) describes the server and native boundaries.

## Where code goes

| Area | Location |
| --- | --- |
| Startup, session restore, unread polling, presence heartbeat | `src/app/App.tsx` |
| Title bar, notifications panel, window controls | `src/app/TitleBar.tsx` |
| Browser links, window actions, unread badge, quit | `src/app/native.ts` |
| Start-up update card | `src/app/Boot.tsx`, `src/app/updater.ts` |
| Sound, desktop notification and taskbar flash for a new message | `src/app/notify.ts` |
| Sound preferences | `src/app/prefs.ts` |
| Log in and two-factor | `src/features/auth/Login.tsx` |
| Conversation list, account menu, message settings | `src/features/messages/Messages.tsx` |
| Conversation, composer, details panel | `src/features/messages/Thread.tsx` |
| New message and "Add people" | `src/features/messages/Compose.tsx` |
| Friends and friend requests | `src/features/friends/Friends.tsx` |
| Icons, avatars, dialogs, toasts, time labels | `src/components/` |
| HTTP transport, session rotation and endpoint types | `src/services/api/` |

Components render server text as text nodes; nothing from the API is parsed as markup. Each screen aborts its requests when it unmounts.

## Screens

- **Log in** accepts a username or email and password, then asks for the verification code when the account uses email or authenticator two-factor. "Remember me" resumes the session on the next launch. Password reset, registration and support open on the site.
- **Loading** shows while a startup update is checked and while the first conversations load.
- **Messages** lists conversations with search, the All, Unread, Groups and Archived filters, pinned and muted markers, drafts, mentions and unread counts. A conversation shows history with earlier pages, replies, edits, deletes, reactions, mentions, photos, a "New messages" line and seen state. The header searches the loaded messages and holds pin, mute, archive, add people, block and leave. The details panel lists members and shared photos.
- **Friends** lists friends by presence with Online, All and Pending tabs, accepts or declines requests, and starts a direct or group message from a selection.
- **New message** picks recipients from friends or a player search and sends the first message. The same screen adds people to a group you own.
- **Notifications** in the title bar lists recent notifications, marks them read, and opens their target on the site.

Video and voice-note attachments are shown as a link to the site. Sending attachments, typing indicators and desktop alerts are not part of the app yet.

## Running and testing

Use `npm run tauri dev` to exercise the native WebView and the real Invid.au connection with an account. The browser preview can render the frontend and run against mocked, same-origin `/mobile` endpoints in tests.

```sh
npm ci
npx playwright install chromium
npm run test:e2e
```

Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE` to the path to a system Chromium to use it for the browser suite, and `SCREENSHOT_DIR` to a folder to save a screenshot of each screen. The suite builds the production frontend and covers sign-in errors, two-factor, a remembered session, reading and replying, reactions, pinning, search, friends, a new message, notifications, settings and sign-out. Browser tests use fixtures for credentials and messages. Native endpoint access, the frameless window and packaging need a host with the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).
