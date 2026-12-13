# Invid protocol 2 security review

Development review of desktop PR #25 and voice server PR #8. The release ships without an independent cryptographic audit of the pinned draft suite and its integration; that audit is still pending.

## Trust boundaries

The server authenticates the account, publishes device lists and decides membership, permissions and availability. The app verifies bundle signatures, device keys, the exact ordered roster binding and MLS group confirmation. First use trusts the directory. Compare codes over a separate trusted channel to protect subsequent device changes. A self-signature alone cannot establish the owner's real identity. A compromised server can omit members or present inconsistent views. The server collects matching exporter confirmations and can withhold progress. This is not an independent consistency service.

A compromised main window can request signing and read displayed content. Current-user DPAPI protects the stored credential. Neither this protection nor MLS protects against a compromised endpoint. All authorised members can derive symmetric group media keys. The relay checks sender identity and permissions. SFrame alone cannot attribute a frame against collusion by another group member and the relay.

Encrypted archives permit later reading. Retained archive keys, including an optional operator history device, prevent a forward secrecy claim for stored text. Live group rotation neither erases archives nor removes copies already received. Hybrid key establishment uses Ed25519 authentication.

## Findings and controls

| ID | Change and remaining boundary |
| --- | --- |
| MLS-01 | Require current MLS envelopes for posts and edits. Match local echoes once. Metadata can update reactions, pins and thread summaries without replacing the original body. Only historical reads support pre-encryption plaintext. |
| MLS-02 | Persist explicit code confirmations under the local account and server. Block replacement keys and changed verified sets pending comparison. Exclude blocked recipients from MLS, local key sharing and sealed pokes. Other devices make their own trust decisions. A new device for an unverified contact is trusted on first use with a warning only, so this protects against replaced keys, not against an added device. |
| MLS-03 | Remove the message ID and IV plaintext cache. Recheck archive authentication and the SHA-384 digest of the signed MLS body on every live open. |
| MLS-04 | Reject invalid signatures from known senders and unverifiable live records. Missing historical keys show a warning. Require verified plaintext for notifications and trusted mentions. |
| MLS-05 | On retirement wipe remaining OpenMLS memory store records and release leases. Clear application-owned epoch buffers and temporary decrypted storage bytes. Immutable strings, external libraries, freed buffers, paging and crash dumps preclude a comprehensive erasure guarantee. |
| MLS-06 | Retry once with fresh keys. Release affected voice seats or expire a failed text channel. Do not silently exclude readers from a text retry. |
| MLS-07 | Pin the development suite and check the dependency inventory below. Independent cryptographic review is outstanding. |
| MLS-08 | Regression cases cover two-peer replay and encrypted frames, three devices across a change in membership, device verification, message comparison and server group failure. Cross-repository and hardware validation remain separate. |

## Dependency inventory

The desktop Windows runtime uses OpenMLS 0.10.0-rc.2, openmls_libcrux_crypto 0.5.0-rc.2, openmls_basic_credential, openmls_traits and openmls_memory_storage 0.7.0-rc.2, hpke-rs and hpke-rs-libcrux 0.8.2, libcrux-ml-kem 0.0.13, ed25519-dalek and x25519-dalek 3.0.0, SFrame 2.1.0, Quinn 0.11.12 and rustls 0.23.48. The [hybrid suite](https://datatracker.ietf.org/doc/draft-ietf-mls-pq-ciphersuites/) requires the draft feature. The relay does not participate in MLS.

Runtime trees from `cargo tree --locked -e normal` for Windows GNU desktop and engine, and Linux relay, were compared against non-withdrawn [RustSec entries at 9af89d8](https://github.com/RustSec/advisory-db/tree/9af89d8dc6de67777f9d58b78106c8add835ea2b/crates) using each advisory's patched and unaffected semver ranges. Updating the desktop app lock to serde_json 1.0.157 resolved version matches for [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html) and [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html). No remaining version matches appeared in those trees. This snapshot excludes build-only and development dependencies and cannot establish coverage for release candidates. Recheck both lockfiles and [upstream OpenMLS advisories](https://github.com/openmls/openmls/security/advisories) before release.

## Release checks

- Obtain independent review of the pinned implementation against [RFC 9420](https://www.rfc-editor.org/rfc/rfc9420.html), the applicable hybrid draft and [RFC 9605](https://www.rfc-editor.org/rfc/rfc9605.html). Record the exact revisions and resolve material findings.
- Verify interoperability with the companion server on Windows. Exercise account switching, a changed security code, removal during an active share, stale confirmations, late archive keys, metadata updates and historical records with missing credentials.
- Run the server regression suite and confirm unrelated channels survive failures. Measure Windows capture, synchronisation, device changes and background performance before shipping.
