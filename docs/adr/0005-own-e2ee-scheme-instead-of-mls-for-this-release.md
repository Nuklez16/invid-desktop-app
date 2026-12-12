# Voice and text use Invid's own end-to-end encryption scheme for this release, not MLS

The Invid.au Voice & Text Communications Specification asks for end-to-end encryption by default, with MLS for group keys, SFrame for voice frames, QUIC transport and a native Rust media engine. The app's media runs in WebView2 through WebRTC and LiveKit, and building a native engine would have taken weeks. For this release we decided to meet the specification on the current stack with our own group key scheme, "Invid E2EE v1". It uses standard primitives: AES-256-GCM for content, X25519 combined with ML-KEM-768 for wrapping keys to each device, HKDF-SHA-384 and Ed25519. Voice uses LiveKit's frame encryption with keys from the scheme. The scheme is described as Invid's own and never as MLS or SFrame. The native engine with MLS, SFrame, QUIC and 10/5 ms frames is planned for the next release.

The scheme is specified in the voice server repository (`/srv/invid-voice-server`, `docs/e2ee.md`). The same repository's `docs/spec-conformance.md` records which parts of the specification this release meets, which it meets only partly, and which are deferred.

## Considered Options

- **MLS (OpenMLS) compiled to WebAssembly for the page.** Rejected for this release. It is a large dependency to run and test inside the WebView, and it would be replaced when the native engine arrives.
- **SFrame for voice.** Not available through LiveKit's WebRTC frame encryption in the WebView. It comes with the native engine.
- **Ship without end-to-end encryption until the native engine.** Rejected. The specification makes encryption the default, and plain messages stored now would stay plain.

## Consequences

- Newcomers to a channel can read older text history only when a member who holds the keys is online to share them. The exception is a server whose operator turns on the **History device**, which lets that operator read text history and is announced in every channel header.
- Within one text **Epoch**, keys don't ratchet per message as MLS would. Text keys rotate on ban, kick and device removal, and daily. Voice keys rotate whenever someone joins or leaves.
- Devices are trusted on first use and checked by **Security code**. Until Invid.au signs device keys, a voice server could add a device for someone, which pinning and security codes reveal.
- The next release replaces this scheme. Messages stored under it need a migration path or must stay readable.
