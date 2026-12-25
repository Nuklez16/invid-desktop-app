# Play links in the chat

When a message in a voice server's channel chat has a link to a video, a track or a live channel, you can play it in Invid Desktop, for you only. Press **Play** on its card. If the link has no card, a line under the message has the service's name and **Play**.

It works in every channel, whether or not you're in voice, and on every voice server.

These links work:

| Service | Links |
| --- | --- |
| YouTube | Videos, Shorts and live streams |
| SoundCloud | Tracks and sets |
| Twitch | Live channels, past videos (`twitch.tv/videos/…`) and clips |
| Kick | Live channels |
| Spotify | Tracks, episodes, albums, playlists, shows and artists, as previews |

Shortened links such as `on.soundcloud.com` and `spotify.link` don't work. Open them and copy the full address. If a message has more than one link, **Play** is for the first one that works.

## The player

The link plays in its message, where the card's picture was, or under the line with **Play**. You can also press the picture. Each service's player has its own size: a video is wide, and Spotify and SoundCloud are low.

Use the buttons in the player itself to pause, move and change the volume. Under it are:
- **Stop**, which ends it and brings the picture back.
- **Full screen**, on Windows. Escape or the same button leaves it.
- **Mute**, for Spotify, whose player has no volume. Kick and Twitch clips have it too.
- **Open in Spotify**. Spotify plays a preview, about 30 seconds of a track; this goes to all of it.

You can scroll on and read while it plays. When its message is out of sight, a bar above the message box says what is playing. It has **Jump to message** and **Stop**. The bar is there too while a screen share has taken the chat's place in a low window.

A YouTube video pauses once it is out of sight for a moment, because YouTube doesn't allow it to play unseen. The bar then says "Paused". Go back to the message and press play in the player to go on. The other services play on. On Linux, where the player has its own window, YouTube plays on too.

One link plays at a time. Pressing **Play** on another one moves the player there. It also stops when:
- you open another channel or leave the server
- you close Invid's window
- you join Watch together
- the message is deleted

What else to know on each system:
- **Windows.** The player hides for a moment while a menu or dialog is open, or while you're on another screen. The sound carries on, except YouTube's when you go to another screen or minimise Invid. To scroll the chat, point beside the player, not at it. Twitch needs a larger player than the others: in a narrow window it waits, and goes on when there is room. The player needs Microsoft Edge WebView2, which comes with Windows 10 and 11.
- **Linux.** The player opens in a window of its own, and its message says so. **Show player** brings that window to the front, or opens it again if you closed it. It needs WebKitGTK 4.1, as Watch together does.

## Play or Watch together

**Play** is only for you. Nobody else sees what you play, and the voice server isn't told.

To play a link in step with the others in your voice channel, press **Watch together** beside **Play**. It does the same as typing `/watch` and the link. The button shows for YouTube and SoundCloud links while you're in a voice channel where you may start Watch together, unless someone else is in control of it there. It shows for Twitch channels and past videos too, on Voice Server 1.8.0 or later.

There is one player, so while you're watching together, leave that before you press **Play**.

## Privacy

Reading a message with a link never contacts the site. Pressing **Play** does: the site's own player opens, as if you had opened the link in a browser, with its own ads and sign-in rules.

To hide **Play**, turn off **Link previews** in **Settings → Messages**.
