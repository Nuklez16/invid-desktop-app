# Idle is reported through the presence heartbeat, not a socket

The desktop app showed everyone as Online for as long as it ran, because the platform's heartbeat endpoint marked the person both online and active on every call, and idle is worked out on the server from the age of that activity mark. We decided the heartbeat takes an optional `active` flag: the app reads how long the whole computer has gone without input and sends `active: false` once that passes the platform's idle period, which keeps the person online while the server's existing rule turns them Idle.

Presence follows the person at the computer, as Discord does, so the window being open, minimised or in the tray never changes it.

## Considered Options

- **A native Socket.IO client sending `activity:ping`**, as the mobile app does. Rejected for this work: the platform refuses a WebView origin, so it needs a socket client in Rust and a server origin change. It would also bring live messages and typing, and should be judged on those.
- **Stop heartbeating while hidden in the tray.** Rejected: a person working with the app in the tray would read as Offline while still being notified of messages.

## Consequences

- An idle desktop no longer holds back phone push notifications, which the old heartbeat did for as long as the app ran.
- People on the website see a desktop-only person turn Idle on their next refresh, not live, because the platform's live broadcast only covers socket connections.
- Clients that send no flag are treated as active, so the mobile app and older desktop versions behave as before.
