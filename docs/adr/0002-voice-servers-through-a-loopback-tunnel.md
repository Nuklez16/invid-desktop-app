# The page reaches a voice server through a loopback tunnel in the native side

*Superseded: since the native app (1.1.0) there is no tunnel or WebView; `invid-core` connects to the voice server directly and pins its certificate itself (`native/core/src/discovery.rs`, `session.rs`, `voice_tls.rs`; [ADR 0008](0008-native-communications.md)).*

People address a self-hosted voice server by domain or, as on TeamSpeak, by bare IP. A server with a self-signed certificate is common, and always the case for one reached by bare IP. A WebView won't open `wss://` to such a server or let the app pin its certificate. So the Rust side listens on `127.0.0.1`, carries each connection to the server over TLS, and makes the certificate decision itself (`src-tauri/src/tunnel.rs`). A certificate a public authority vouches for is accepted. Any other is accepted only by a SHA-256 fingerprint the person confirmed on first connect, and that fingerprint is pinned from then on. The page speaks plain HTTP and WebSocket to the loopback port for every server, so there is one code path and the content security policy only opens `127.0.0.1`. The TLS itself is TLS 1.3 with post-quantum key exchange only ([ADR 0004](0004-voice-tls-is-1-3-post-quantum-only.md)).

Everything the page sends to the voice server over HTTP or WebSocket goes through the tunnel. That covers the control connection, LiveKit's signalling, attachment and file uploads and downloads, and custom emoji images. Voice and screen share media go straight from the WebView to the server over WebRTC (DTLS-SRTP), and the frames inside are also end-to-end encrypted ([ADR 0005](0005-own-e2ee-scheme-instead-of-mls-for-this-release.md)).

## Considered Options

- **Require a domain and a public certificate for every server.** Simplest for the app. Rejected, because hosting by IP is what people coming from TeamSpeak expect.
- **Proxy each request through Tauri commands.** Works for the control API, but `livekit-client` opens its own WebSocket and can't be handed one.
- **LiveKit's Rust SDK for media, with no WebView WebRTC.** Would remove the tunnel, but needs native audio capture, playback and screen capture. This is the direction of the planned native engine.

## Consequences

- Any program on the same computer can connect to the loopback port while a tunnel is open. It reaches only that one server, which still asks for a session.
- A reinstalled server presents a new certificate. The app says its identity changed and asks before trusting it. Once a public authority vouches for a server's certificate, the app drops the pin.
- Voice needs WebRTC in the WebView. Windows (WebView2) has it and Linux (WebKitGTK) doesn't, so Voice mode is hidden where it is missing.
