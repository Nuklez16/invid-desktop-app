# Next release: draft notes

## Push to talk as a switch

- Settings → Voice → Transmit → Push to talk has a new switch, "Press once to talk, press again to stop". Off by default: the key is held, as before.
- With it on, one press of the push-to-talk key opens the microphone and it stays open until the next press. Releasing the key does nothing.
- Muting, deafening, going away, changing channel, being muted by the server, or changing the key or the transmit mode switches it off, so the microphone is never left open by something else.
- The push-to-talk on and off sounds play on each press.

## Not yet checked

- Push to talk as a switch: covered by a unit test of the on/off rule; not yet tried with a real microphone or on Windows.
