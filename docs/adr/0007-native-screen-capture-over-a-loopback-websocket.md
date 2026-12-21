# On Windows the app captures the screen natively and feeds the page over a loopback WebSocket

*Superseded: the native app has no page or WebView to feed; `native/capture` captures the source and the engine encodes and sends it ([ADR 0008](0008-native-communications.md)).*

People expect to pick a screen or window inside the app, with thumbnails, and to share a window's sound, as in Discord. In the WebView that is `getDisplayMedia`, which opens the system's own picker, and WebView2 gives the app no way to choose the source for the person: its `ScreenCaptureStarting` event can only cancel the picker. LiveKit's frame encryption runs in the WebView, so whatever is shared has to be published as a track from the page, or the share would go out unencrypted. We decided the Rust side lists sources and captures the chosen one (Windows Graphics Capture for the picture, WASAPI process loopback for the sound), and streams I420 frames and PCM over a WebSocket on `127.0.0.1` to the page, which turns them into a `MediaStreamTrackGenerator` track and an `AudioWorklet` track and publishes both with `livekit-client` (`src-tauri/src/capture/`, `src/services/voice/capture.ts`). The socket serves one client, the first to open it with a random per-share token in the path from the app's own origin. A share the native side can't start, or that can't be listed, falls back to the system's picker.

## Considered Options

- **A WebView2 shared buffer** (`PostSharedBufferToScript`). Faster than a socket, but it cannot be tested off Windows, where the socket's framing and handshake are tested everywhere. It is a candidate for later.
- **A hidden second webview with Chromium's auto-select flag for `getDisplayMedia`.** Rejected: a second webview is a heavy and fragile way to get around a limit, and the shared track would have to be carried back to the page that holds the room and its frame encryption.
- **Encode natively and decode with WebCodecs in the page.** Rejected: the picture would be encoded twice, once to cross into the page and once more by WebRTC.
- **Keep the system picker only.** Simplest, and still the fallback. Rejected as the main path because the person cannot see what they are choosing, and a window's sound cannot be shared this way.

## Consequences

- Raw frames cross the loopback socket, so 1080p at 60 frames a second depends on the machine. Frames are dropped, not queued, when the page falls behind.
- Windows 10 draws its capture border around what is shared; Windows 11 lets the app leave it out.
- Sharing sound needs Windows 11 (process loopback). A window share carries that app's sound, and a screen share carries everything except the app's own, so the call does not hear itself. On Windows 10 the sound option is unavailable in the in-app picker.
- Other platforms, and a WebView without `MediaStreamTrackGenerator`, use the system picker and offer only the quality options.
- Any program on the computer can find the port, but it is refused without the share's token and the app's origin, and the socket closes with the share.
