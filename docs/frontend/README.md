# Frontend

Invid Desktop uses a local TypeScript UI built by Vite and displayed in Tauri's WebView. [Design system](design-system.md) documents the desktop implementation of the web platform's public graphite kit. [Architecture](../architecture.md) describes the server and native boundaries.

## Where code goes

| Area | Location |
| --- | --- |
| App startup and navigation | `src/main.ts` and `src/app/shell.ts` |
| Sign-in and two-factor prompts | `src/features/auth/` |
| Direct-message inbox and thread reader | `src/features/messages/` |
| Shared buttons, loading and empty states | `src/components/ui.ts` and `src/styles/base.css` |
| Design tokens, fonts and global shell | `src/styles/` |
| HTTP transport, session rotation and endpoint types | `src/services/api/` |

Feature modules own their view state and events. The shell mounts the active screen and cancels its reads when navigation changes. Set user-supplied names, message text and server errors through `textContent`. Use HTML templates for fixed markup.

## First screens

- **Log in** accepts a username or email and password, then prompts for the verification code if the server requires email or authenticator two-factor authentication. The form shows progress and errors in place.
- **Messages** opens after sign-in. The list supports search and the All, Unread, Groups and Archived filters. Users can read conversations, load earlier messages and refresh the inbox. Opening a thread advances the server-side read cursor. Older pages leave it alone.
- **Home** provides a route back into Messages. The header shows the signed-in account and provides a server-backed log-out action.

The first inbox is a reader with attachment labels. Sending, attachment playback and realtime updates are outside this stage. The session lives in memory for the current window. Reopening the app requires sign-in.

## Running and testing

Use `npm run tauri dev` to exercise the native WebView and the real Invid.au connection with an account. The native HTTP capability is scoped to the required HTTPS endpoint paths on `invid.au`. The browser preview can render the frontend and run against mocked, same-origin `/mobile` endpoints in tests.

```sh
npm ci
npx playwright install chromium
npm run test:e2e
```

Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE` to the path to a system Chromium to use it for the browser suite. The suite builds the production frontend and covers sign-in, two-factor, loading, server errors, session refresh, inbox navigation, paging and log-out. Browser tests use fixtures for credentials and messages. Native endpoint access and packaging need a host with the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).
