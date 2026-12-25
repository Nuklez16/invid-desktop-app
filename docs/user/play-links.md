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

The player opens above the chat, like a screen share. It has the link's title, the service's name and **Close**.

The controls depend on what the service allows:
- **YouTube, SoundCloud and Twitch videos:** play and pause, the position, the time and volume.
- **Live Twitch channels:** play and pause, and volume.
- **Spotify:** play and pause, the position, the time, and mute.
- **Kick and Twitch clips:** mute. For the rest, use the buttons in the player itself.

On Windows there is also full screen. Escape or the same button leaves it.

Spotify plays a preview, about 30 seconds of a track. To hear all of it, press **Open in Spotify**.

One link plays at a time. Pressing **Play** on another one replaces it. The player also closes when you leave the server, close Invid's window or join Watch together.

If a screen share is open too, one of them is large and the other small, as with [Watch together](watch-together.md#more-than-one-open).

- **Windows.** The player hides for a moment while a menu or dialog is open, or while you're on another screen; the sound carries on. Twitch needs a larger player than the others: in a low window the chat hides to make room, and in a small tile it waits until it is the large one again. The player needs Microsoft Edge WebView2, which comes with Windows 10 and 11.
- **Linux.** The player opens in a window of its own. If you close that window, choose **Show player** to bring it back, or **Close** to stop. It needs WebKitGTK 4.1, as Watch together does.

## Play or Watch together

**Play** is only for you. Nobody else sees what you play, and the voice server isn't told.

To play a link in step with the others in your voice channel, press **Watch together** beside **Play**. It does the same as typing `/watch` and the link. The button shows for YouTube and SoundCloud links while you're in a voice channel where you may start Watch together. It shows for Twitch channels and past videos too, on Voice Server 1.8.0 or later.

There is one player, so while you're watching together, leave that before you press **Play**.

## Privacy

Reading a message with a link never contacts the site. Pressing **Play** does: the site's own player opens, as if you had opened the link in a browser, with its own ads and sign-in rules.

To hide **Play**, turn off **Link previews** in **Settings → Messages**.
