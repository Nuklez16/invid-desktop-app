# The voice tunnel speaks only TLS 1.3 with X25519MLKEM768, using aws-lc-rs

*Superseded in part: the TLS policy stands, but the tunnel and Tauri plugins are gone; `invid-core` applies it to voice servers directly (`native/core/src/voice_tls.rs`), and HTTPS to invid.au uses hyper and rustls with aws-lc-rs ([architecture guide](../architecture.md#transport-security)).*

The release meets the Invid.au Voice & Text Communications Specification's transport requirement: TLS 1.3 with the hybrid post-quantum key exchange X25519 + ML-KEM-768. We decided the loopback tunnel to voice servers ([ADR 0002](0002-voice-servers-through-a-loopback-tunnel.md)) offers TLS 1.3 only, X25519MLKEM768 as its only key exchange group, and AES-256-GCM (preferred) or ChaCha20-Poly1305 as the only ciphers. A server that can't do that is refused rather than downgraded to, and the voice server enforces the same policy on its side. rustls's ring provider has no ML-KEM, so the tunnel builds its own rustls provider from aws-lc-rs (`provider()` in `src-tauri/src/tunnel.rs`). The rest of the app still links ring through Tauri's plugins.

HTTPS to invid.au (sign-in, direct messages, the voice pass) and to the update feed is not covered by this policy. Those requests go through tauri-plugin-http and tauri-plugin-updater, which use reqwest 0.12. reqwest uses the process-wide rustls provider when one is installed, so `run()` installs aws-lc-rs's default provider first. That provider offers X25519MLKEM768 ahead of the classical groups, so these connections are post-quantum wherever the server supports it. It still accepts classical X25519 and TLS 1.2, because invid.au and `updates.invid.au` (Cloudflare) are outside this policy.

## Considered Options

- **Offer X25519MLKEM768 first and fall back to X25519.** Rejected for the tunnel. An attacker on the path could strip the hybrid group, and the specification asks for post-quantum key exchange, not a preference for it.
- **Make the same restriction the process default, so invid.au must be post-quantum too.** Rejected for now. The app would stop working if the site's edge ever negotiated classical-only. The decision can be revisited once both hostnames are confirmed to offer X25519MLKEM768.
- **Keep ring everywhere.** Impossible: ring has no ML-KEM.

## Consequences

- A voice server from before the post-quantum change, or one behind a TLS-terminating proxy that lacks the hybrid group, can't be reached. The tunnel reports "This voice server is out of date and needs updating" instead of a raw TLS alert.
- Two crypto providers are compiled in. aws-lc-sys has prebuilt bindings and NASM objects for `x86_64-pc-windows-msvc`, so Windows builds need neither CMake nor NASM, but they do need a C compiler.
- If a dependency starts building its rustls config with an explicit provider instead of the process default, its connections quietly go back to classical key exchange. Check this when upgrading reqwest or the Tauri HTTP or updater plugins.
