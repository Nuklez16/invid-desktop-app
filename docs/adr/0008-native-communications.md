# Move voice, sharing and channel text to native communications

Protocol 2 development implementation for a coordinated upgrade. The pinned OpenMLS and libcrux release candidates use a draft hybrid suite. The release ships without an independent cryptographic audit of the suite and its integration; that audit is still pending.

## Decision

The signed-in session owns a Rust engine. Preact sends preferences, intent and surface geometry, and receives status, speaking changes and requested diagnostics. PCM, codec buffers, frame counters and private MLS state stay native. Capture and playback callbacks use bounded queues. Codec, network and device changes run outside those callbacks. Windows uses WASAPI and Media Foundation. The existing Windows capture sources feed native encoders directly.

The voice server daemon supervises an opaque Rust QUIC relay. Node owns membership, device identity, bans, permission changes and durable history. QUIC uses the pinned server identity and TLS policy from ADR 0004. A grant belongs to one device and one connection generation. Invalidation takes precedence over buffered output. A reconnect obtains a new grant and keys before sending.

Use independent MLS groups for text readers and current voice devices. Bind credentials to verified device keys. Derive distinct SFrame keys per sender, epoch and media kind. The operator history device can receive text history only when explicitly enabled. Preserve the old reader for immutable v1 ciphertext and never copy current group secrets into history.

## Considered options

A native LiveKit client would keep a second transport during the migration and would not satisfy QUIC datagrams. A mixed room would need plaintext translation or incompatible membership views. Require coordinated upgrades instead. ADR 0006 permits a protocol change for incompatible semantics.

## Consequences

Protocol 2 supersedes the media portions of ADRs 0005 and 0007 for protocol 2. Keep certificate pinning, signed passes, user settings and independent unread and voice tray indicators. Do not reuse a key and counter on restart. Refuse incompatible peers before publication. Back up data and device state before cutover. Roll back both binaries and matching snapshots together, retaining newer encrypted data separately.

## Recovery and device ownership

Use the successful pinned TLS probe address for QUIC, including IPv6. Rotate online groups every 30 minutes for voice and 60 minutes for text. Stalled exchanges get one fresh roster before the server releases affected voice seats or expires the failed text group. Other channels remain available. See the [security review](../openmls-review.md). A replacement group always needs fresh confirmations.

The main window requests domain-specific signatures and hybrid wrap derivation from Rust. Protect the device credential using the current Windows profile and the device ID. A legacy record is replaced only after the protected credential reproduces its signed public bundle. Keep an original-profile backup before migration. An older client cannot read the new credential. A compromised main window can still request operations and read displayed history.

Use 48 kHz shared-audio timestamps and 90 kHz video timestamps from the same capture clock. Bound each video reorder queue to six frames and 120 ms of waiting. Use a short video-only delay when there is no current audio clock. Reduce encoding bitrate at keyframes under uplink pressure, reserve queue space for speech and update 10 ms Opus loss estimates from QUIC. These are initial tuning values pending Windows measurements. Verify under load, during device removal and tray operation, and across monitors with different scaling.
