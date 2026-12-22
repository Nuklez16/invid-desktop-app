# Invid Desktop next (draft)

Draft release notes for the next version; each change adds its own lines.

## Connection, screen shares and Watch together

- The voice bar says "Unstable connection" in amber, under the channel's name, once your own connection has been poor for 5 seconds (at least 5% packet loss or a 250 ms ping, the one-bar level of the member list). Hovering shows the figures, such as "Ping 310 ms · 7% packet loss. Voice and screen shares may break up." It goes after 5 seconds at fair or better. Your figures come from the voice connection each second, or from the server's measurement until then. No sound or pop-up.
- While you share your screen, the share popover shows what is being sent now, such as "720p · 15 fps · 0.9 Mbps · no audio". When the quality ladder sends less than you chose, "Reduced for connection" appears in amber, and its tooltip says why: "Your upload can't keep up." or "Viewers are losing data.", then "Sending 720p · 15 fps · 0.9 Mbps instead of 1080p · 60 fps." It goes when the share is back at your setting.
- A share you watch shows how it arrives on its caption: "30 fps · 2% loss · 80 ms delay", in amber at 5% loss or 250 ms late.
- Watch together keeps players closer: within 0.75 seconds instead of 1.5. A YouTube video a little off plays faster or slower for a few seconds to catch up instead of jumping (SoundCloud still jumps), and a player that stopped to load catches up as soon as it plays again. The person in control's player still only jumps, past 1.5 seconds. The clock estimate allows for half the round trip to the server and uses the least delayed of the last 30 seconds' readings. Jumps that don't hold back off, so a slow player isn't sent jumping over and over.
- On voice servers with `watch.sync` (later than 1.5.1), the server says where playback is every 10 seconds while something plays, which keeps each clock estimate fresh. On older servers the improvements above still apply.

Validation (this change):
- Unit tests: the notice's 5-second hysteresis, the share strings from ladder states, the viewer figures, the clock with jittery delays, which `watch.sync` events are followed, drift to nothing, a change of speed or a jump, buffering, and no jump loop without `watch.sync`.
- `native/core/tests/watch.mjs` against a server with `watch.sync` (every 600 ms) and against one without.
- `native/watch/tests/player.mjs` drives the player page with fake YouTube APIs. The real YouTube and SoundCloud players were not exercised, nor was anything on Windows.

## Link previews in channel chat

- A message with a link shows a card under its text in channel chat: the site, the page's title, a few lines of description and its picture. Click the title or picture to open the link.
- The sender's app makes the card while they type, and it goes encrypted with the message: people reading it never contact the linked site.
- The card shows above the message box before you send; × sends the link without it. Right-click your message and choose Remove preview to take it away later.
- Settings → Messages → Link previews turns them off: nothing is fetched or sent, and other people's cards are hidden.
- Needs a voice server with link previews (`link.preview`); on older servers links go without cards.
