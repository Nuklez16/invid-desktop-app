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

## Screen shares that never showed a picture (Linux sharers)

- A share from Linux could show as LIVE while viewers saw a black tile. The encoder made keyframes of 200–320 kB for a detailed screen, too large to arrive inside the receiver's 150 ms window. Keyframes are now held to a quarter second of the bitrate (32–128 kB); the picture is softer for a moment and sharpens within about a second.
- Receivers allow longer for large frames (150 ms + 2 ms per datagram, up to 1 s) and queue 16 frames instead of 3.
- "Viewers can't see your screen" appears for the sharer when keyframes can't be sent or a viewer gets frames but no pictures for 5 seconds; a viewer's tile says why a share can't be shown.
- The share popover shows your own live picture.
- Viewers on 1.7.0 and earlier keep the 150 ms window: a 128 kB keyframe needs about 7 Mbit/s to reach them.

## Linux and Wayland

- Watch together on KDE Plasma (Wayland): the player window opened behind Invid and "Show player" did nothing. The app now passes the player an activation token, so it comes to the front. When the app and the player start at the same moment the player can still land behind; "Show player" brings it forward.
- The player's video stayed black under XWayland; WebKit's DMA-BUF renderer is now off for the player in a Wayland session.
- The player reports its real error instead of always "It needs WebKitGTK 4.1".
- A share that gets no usable picture from the desktop for 10 seconds ends and says why.
- Copy diagnostics includes the session type, desktop, package, portal status, the last capture's format and buffer counts, and the last player and share errors.
- `scripts/smoke-kde-wayland.sh` checks capture and the player in a headless KDE session.

## Faster recovery and steadier voice on a poor connection

- Viewers ask for a keyframe when a frame is lost, so a share recovers in about half a second instead of up to 2 seconds (servers with `share.feedback`).
- A share lowers its bitrate, then frame rate, then resolution when the upload or viewers can't keep up, and climbs back a step every 5 clean seconds.
- Voice: error correction at every frame size, a second copy of each frame above 4–8% loss when everyone in the channel supports it, and a lower bitrate under sustained loss. Share sound gets error correction too.

## AFK channel

- A manager can make a voice channel the AFK channel and set the time (1–240 minutes, 15 by default). Members who are away that long are moved there; nobody can talk or share in it. Needs a server with `channel.afk`. See `docs/user/afk-channel.md`.
- "Away" uses activity across the whole computer (Windows and X11); on Wayland it uses activity in Invid's window.

## Server log

- The log says how someone left: disconnected, lost connection, left the server, kicked or banned (with who and why), and moves by an admin (servers with `member.gone`).
- Server events have their own filter: shutting down, restarting, updating, connection lost, reconnecting and reconnected. The log is kept across reconnects to the same server.

## Messages

- Sending is instant in DMs and channel chat: the box empties, and the message shows as pending with the picture and its upload progress. A failed send stays in place with Retry and Remove.
- "Jump to present" is a centred pill above the message box, shown once you are about 400 px up or when there are new messages; DMs have it too.

## Files

- Files show their real names instead of "file", in the list, the save dialog and the messages.
- The list updates when someone else uploads or deletes.
- Uploads show a percentage, then "Finishing…", then "Uploaded"; two at a time.

## Sounds

- Connecting plays one sound instead of three, and sounds start sooner (decoded clips are kept, and the output stays open for 20 seconds).
- Sound packs can carry a `pack.ini` (name, version, author and which file plays for which event); TeamSpeak packs with a `settings.ini` import directly; "Save a pack template…" writes a commented starting point. See `docs/user/voice-packs.md`.
- 22 new events, among them: someone in your channel lost connection, was kicked, banned or moved; you were banned; channel created, deleted or edited; message sent; DM received; away on and off; file transfer done or failed.

## Hotkeys

- A lock key (Caps Lock, Num Lock, Scroll Lock) bound as a hotkey no longer leaves the lock stuck on Windows: Ctrl + Shift + the key switches the lock, and a switch under the binding lets the key do both on every press.

## Small fixes

- The tray menu has its top border on Windows.

## Not yet checked

- Windows: the tray border, system-wide idle time, the Media Foundation encoder's live bitrate and requested keyframes, the 16-frame viewer queue, and the lock-key probe (`hotkey_probe`).
- Real YouTube and SoundCloud players for the speed nudges; a real website for link previews; a real KDE or GNOME desktop; sounds by ear.
