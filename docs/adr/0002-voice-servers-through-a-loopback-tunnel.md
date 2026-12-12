# The page reaches a voice server through a loopback tunnel in the native side

People address a self-hosted voice server by domain or, as on TeamSpeak, by bare IP. An IP-only server can only have a self-signed certificate, and a WebView will not open `wss://` to one or let the app pin it. So the Rust side listens on `127.0.0.1`, carries each connection to the server over TLS, and decides on the certificate itself: a public authority's word for a domain, or a SHA-256 fingerprint the person confirmed on first connect and that is pinned from then on (`src-tauri/src/tunnel.rs`). The page speaks plain HTTP and WebSocket to the loopback port, for every server, so there is one code path and the content security policy only opens `127.0.0.1`.

Only the control connection and LiveKit's signalling go through the tunnel. Media goes straight from the WebView to the server over WebRTC, which has its own encryption.

## Considered Options

- **Require a domain and a public certificate for every server.** Simplest for the app, and rejected because hosting by IP is what people coming from TeamSpeak expect.
- **Proxy each request through Tauri commands.** Works for the control API, but `livekit-client` opens its own WebSocket and cannot be handed one.
- **LiveKit's Rust SDK for media, with no WebView WebRTC.** Would remove the tunnel but means native audio capture, playback and screen capture. Kept as the fallback if WebView2 media proves unreliable.

## Consequences

- Any program on the same computer can connect to the loopback port while a tunnel is open. It reaches only that one server, which still asks for a session.
- A reinstalled server presents a new certificate; the app says its identity changed and asks before trusting it.
- Voice needs WebRTC in the WebView, which Windows (WebView2) has and Linux (WebKitGTK) does not, so Connections is hidden where it is missing.
