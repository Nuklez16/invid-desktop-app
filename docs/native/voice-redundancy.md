# Voice on a bad uplink: FEC, bitrate steps and redundancy

Engine code: `native/engine/src/protection.rs` (policy, RED format), `audio.rs` (encoder, playout), `voice.rs` (send and receive), `share.rs` (share sound), `session.rs` (loss measurement, stats). Core negotiates RED (`core/src/voice.rs`).

## Loss measurement

Once a second the engine reads QUIC's path counters: packets sent and packets declared lost. Path MTU probes are subtracted from the sent count because quinn counts them as sent but never as lost. The per-second loss is smoothed: it rises at once and falls by 20 % a second, capped at 30 %.

This is the loss on the whole path, not on voice alone. QUIC detects loss per packet, and quinn 0.11 does not record what a lost packet carried, so it cannot be split by kind. Every packet on one path meets the same loss rate, so the figure stands for voice too. The server's `transport.stats` (its downlink to this client) is also per connection and says nothing about what others receive, so it does not drive the encoder.

### Listeners' loss

A talker never sees what its listeners lose on their downlinks. So core also reports the worst loss among the other members in this voice channel, taken from the server's `quality` broadcast (every 5 s), to the engine with `{"op":"local.listeners","loss":<percent>}`.

- The engine forgets this figure 15 s after the last report, so with no `quality` it counts as 0.
- A figure of 50 % or more is ignored: that link is dying, and redundancy won't save it. Anything below is capped at 30 %.
- `quality` loss is per connection, covering every media kind, and is the worse of the member's two directions. So a member with a bad uplink raises it too, even though what they lose sending is not what they lose hearing us. That is accepted: it can only turn protection on early.
- `quality` comes from each client's `stats.report`, which is QUIC path loss. The relay's test loss rig drops datagrams before they reach a receiver's QUIC connection, so rig drops never show up in `quality`.

### What drives what

| Consumer | Driven by |
|---|---|
| Opus in-band FEC percentage (voice and share sound) | the worse of own smoothed uplink loss and listeners' loss |
| RED on/off | the worse of own smoothed uplink loss and listeners' loss |
| Bitrate ladder (75 %, 50 %) | own smoothed uplink loss and send-buffer backlog only |

A listener's bad downlink is no reason to encode less. RED already halves each frame.

## In-band FEC

FEC is enabled at both packet lengths, and the encoder is told the smoothed loss (5 to 30 %). Opus carries FEC (LBRR) only in SILK and hybrid packets:

- 10 ms voice: hybrid at the usual bitrates. FEC rides in every other packet, because SILK codes 20 ms. At 16 kbps (SILK) and at 32 kbps with 5 % loss, Opus adds none.
- 5 ms voice: always CELT, so there is never any FEC. Enabling it changes nothing on the wire. RED is what protects these channels.
- Share sound (10 ms stereo, 128 kbps): FEC is on. It is told the measured loss with no 5 % floor, so a clean link costs nothing (CELT, as before). With loss reported, Opus moves to hybrid packets that carry FEC when the sound suits SILK.

DTX stays as it was: on for 10 ms packets only. Git history has no documented reason for tying it to 10 ms. It was left alone, as asked.

## Bitrate steps

The encoder stays at constant bitrate. Under trouble it encodes below the grant:

| Level | Bitrate |
|---|---|
| 0 | the grant |
| 1 | 75 % of the grant |
| 2 | 50 % of the grant, never below 16 kbps |

Trouble is either own smoothed uplink loss of 8 % or more (never the listeners'), or more than 128 KiB waiting in the datagram send buffer. Three troubled seconds in a row step down one level. Ten seconds below 3 % loss with no backlog step up one level. Seconds in between count toward neither direction, so the level never moves back and forth. Only seconds with at least 20 packets sent count. The state is kept across voice generations.

## Redundancy (RED)

### When it is sent

RED is sent only when all of these hold:

1. The server lists `voice.red` in hello `features`. Only then does the app send `{"op":"client.caps","caps":["voice.red"]}` right after hello.
2. Every other member in this voice channel has `"voice.red"` in their presence `caps`.
3. The worse of own smoothed loss and listeners' loss is 8 % or more for 10 ms packets, or 4 % or more for 5 ms packets. RED stays on until that figure falls below 3 % (10 ms) or 2 % (5 ms). 5 ms packets are CELT, carry no FEC, and would otherwise be unprotected between 3 and 8 %.
4. The grant leaves room for it: two frames plus the 6-byte header must fit in one frame of the grant, at 16 kbps or more each. That needs a grant of at least 37 kbps for 10 ms packets, or 42 kbps for 5 ms packets.

While RED is on, the encoder runs at `floor((grant × ms / 8000 − 6) / 2)` bytes per frame. For example, a 64 kbps grant with 10 ms packets gives 37 bytes, about 29.6 kbps. Each datagram then fits the relay's existing per-datagram size bound and its rate limit for the grant. RED needs no change to the relay's limits, and its packets stay constant size.

### Wire format

The format lives inside the SFrame-sealed payload of a voice datagram (kind 1), so it is authenticated:

```
0x52 0x45 0x44 0x01            "RED", version 1
u16 big-endian                 length of the previous frame (1..=1275)
previous frame                 the Opus packet sent in the previous datagram
current frame                  the Opus packet for this datagram's timestamp (1..=1275 bytes)
```

The previous frame is always the one with SFrame counter `seq − 1` and timestamp `timestamp − frame samples`. The sender includes it only when the two are contiguous: never across a pause in talking, and never while the bitrate step means both would not fit.

The flag could not go in the media header. Bytes 1 and 6–7 of the 32-byte authenticated header are spare, but the relay (`header()` in the voice server's `native/src/lib.rs`) drops any voice datagram where they are not zero. So the marker is the payload's first bytes, and two rules keep it unambiguous:

- Only a receiver that declared `voice.red` (and so sent `client.caps`) parses it. Every other receiver treats the payload as plain Opus.
- As an Opus TOC, `0x52` means config 10, code 2: two 40 ms SILK frames, 80 ms of sound. Our encoders only produce 5 and 10 ms packets. A packet like that also cannot decode into a 5 or 10 ms playout frame (`OPUS_BUFFER_TOO_SMALL`), so no plain packet that could ever play is mistaken for RED. The trace tests assert that no packet we encode starts with `0x52`.

A payload that starts with the magic but is malformed is dropped and nothing plays from it. Malformed means a length of 0, a length that reaches or passes the end, or a part over 1275 bytes.

### Receiving

The current frame is queued as usual. The previous frame fills the `seq − 1` slot only if that slot is empty and its turn has not passed. A copy never replaces a packet that arrived, and a packet that arrives later replaces its copy. A frame whose turn has passed is never queued again, so nothing plays twice. A RED copy plays as a real frame. It is used before in-band FEC or concealment, because those only apply once the slot is still empty when its turn comes. Copies are not used for jitter estimates.

Share sound never carries RED.

## Share sound and picture

Share video waits for the share sound's playout clock, but at most 120 ms after a frame arrives (`Shares::expire`). Share sound used to wait up to the voice ceiling of 300 ms. On a bad link the sound therefore fell up to about 130 ms behind the picture (noted in 1.4.0). The share sound's playout ceiling is now 130 ms: video's longest wait plus one 10 ms frame. Sound held longer than the picture can wait now gives way, by concealing or skipping, rather than drifting.

The alternative was raising video's wait to follow the sound. That was rejected because it adds delay to the picture, and it would need a larger video reorder queue (6 frames today). Both belong to the video sender and receiver, which are out of scope for this change.

In the trace tests (30–80 ms jitter, 200 ms stalls every 2 s), the worst offset was 123–127 ms with the 300 ms ceiling and 17–27 ms with the 130 ms ceiling. Frames that arrive later than their sound already played are counted apart as stale.

## Diagnostics

`native.stats` → `diagnostics` adds:

- `encodeBitrate`: the bitrate encoded now
- `bitrateStep`: 0 to 2
- `red`: whether datagrams carry the previous frame now
- `fecRecoveries`: lost frames rebuilt from in-band FEC, counted only when the next packet actually carried it
- `redRecoveries`: lost frames played from a RED copy
- `listenerLossPercent`: the listeners' loss in use now (0 once stale)

`voiceBitrate` (sent in `stats.report`) is now the encode bitrate, not the grant. These figures appear in the Advanced tab's copied diagnostics under Transport, and in the voice settings' engine figures.
