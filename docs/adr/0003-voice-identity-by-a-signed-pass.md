# A voice server learns who someone is from a pass Invid.au signs

Voice servers are run by third parties, and the site's session tokens are signed with a secret only the site holds. We decided the app asks Invid.au for a voice pass: a 60 second Ed25519-signed token naming the account and addressed to one server's id. The server checks it against Invid's published public keys and then issues its own session. People appear under their real Invid name, and no server ever holds anything it could use against Invid.au or another server.

## Considered Options

- **Send the Invid access token to the voice server, which asks Invid.au to check it.** Rejected: every server operator would see live tokens for their users' accounts.
- **TeamSpeak-style identities: a key pair made by each install and a nickname the person picks.** Needs nothing from the site, but names are unverified and an identity is lost on reinstall.

## Consequences

- Connecting needs Invid.au to be reachable. An open connection carries on without it.
- The pass names the account at the moment of connecting; a later username change shows on the next connection.
- Rotating the signing key means publishing the old public key alongside the new one until servers have refreshed (`docs/voice/voice-pass.md` in the web checkout).
