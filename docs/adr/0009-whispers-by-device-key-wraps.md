# Seal whispers with a key wrapped for each device, not an MLS group per list

A whisper is live speech to chosen people in voice, whatever channel they are in, while a key is held. It must start the moment the key goes down, it has one speaker, and whom it reaches changes as people come and go. The voice server's side is in its `docs/e2ee.md` ("Whispers") and `docs/protocol.md`; this records what the app does and why.

## Decision

**Keys.** The whisperer's device makes a random 32-byte secret and wraps it for each target device with the hybrid device wraps of Invid E2EE v1, the scheme that already carries text epochs, under a scope of its own (`whisper`). The wraps travel in a signed commit. The media key is derived from the secret, the sender number and the epoch the server gave (HKDF-SHA-384), and seals SFrame datagrams of kind 4. A target takes a commit only from a device it has pinned for that person, and only for the whisper it names.

**Ready before the key.** While a list has a hotkey, its whisper is kept open with the server, so that pressing the key only turns the microphone. The secret is replaced when the target devices change, when the whisperer reconnects, and after 30 minutes. The relay stops sending to someone who is no longer a target at once, before the next key.

**The microphone goes to one place.** The engine seals each frame for the whisper or for the channel, never both. While a whisper key is held and the whisper can't run (refused, muted, nobody to reach, reconnecting), the microphone goes nowhere, and it stays so until the key is let go of. Speech meant for a list never reaches the channel by a fault. When the key goes up, the encoder, its redundancy and the voice filters start afresh, so no whispered sound is carried into the channel's first frames.

**Whom it is for.** A whisper list names people, one role or one channel. The server works out who that is and answers with the devices. The app wraps only for those among them whose keys it has pinned, and, for a list of people, only for devices of those people.

**Whispers off.** An app whose person takes no whispers doesn't declare the `whisper` capability, and ignores any key that still arrives.

## Considered options

- **An MLS group for each list.** It is what the channel uses, and would give forward secrecy and healing with every commit. Rejected: every member of a list would have to be added and answer before the first word; 32 targets coming, going and reconnecting would churn a group nobody but one person speaks in; and up to 8 lists a person would each be such a group on every target's device.
- **The channel's own group with a marker on the frames.** Rejected: targets in other channels don't have that key, and everyone in the channel does.
- **Make the key when the hotkey goes down.** Fewer keys are made, but the first second of every whisper would wait for the server and the wraps, or be lost.

## Consequences

- **No forward secrecy inside a whisper beyond its re-keying.** Whoever obtains a whisper's secret can open everything sealed under that key, up to 30 minutes of whispers. Whoever obtains a target device's long-term wrap key can open the wraps of any commit they recorded, and with them every whisper recorded together with its commits. MLS would limit both. The server keeps no whisper commits, so the second needs someone who recorded the traffic at the server.
- Everyone who holds the key can seal with it. A target working together with the relay could pose as the whisperer to another target, as members of a voice channel's group could.
- An app remembers the commits it has taken only while it is connected. A malicious server could play an old whisper again to a device that has reconnected.
- The server sees who can whisper to whom, and when they do.
- The wrap and commit code is shared with text, and so is what is left to audit about it: the audit named in ADR 0008 is still pending and covers this too.
- A key is made for each list with a hotkey whether or not it is used, at most one every 3 seconds for a list, to stay under the server's limit of 20 a minute.
