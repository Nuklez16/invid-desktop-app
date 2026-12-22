# Watch together

Watch together plays a YouTube video or a SoundCloud track for everyone in your voice channel who joins in, in step, while you keep talking.

## Start one

In a voice channel's chat, type `/watch` and a link, then press Enter:

```
/watch https://www.youtube.com/watch?v=dQw4w9WgXcQ
```

You can also choose **+** › **Watch together**, which puts `/watch ` in the box for you.

These links work:
- YouTube: `youtube.com/watch?v=…`, `youtu.be/…`, Shorts and live streams.
- SoundCloud: tracks and sets (`soundcloud.com/artist/track`). Shortened `on.soundcloud.com` links don't work; open them and copy the full address.

The channel's chat shows "*you* started watching *title*" for a couple of minutes, with **Join** for the others.

## Join and leave

A Watch together card appears under the screen shares for everyone in the voice channel. Choose **Join** to watch. **Leave** stops it for you only; the others carry on. When the last person leaves, the session and its queue end.

The person in control can end it for everyone: choose **Stop** on the card, or type `/watch stop`. That ends the session for everyone: the card closes, and anyone who may start Watch together can begin again with a new link. On Voice Server 1.4.0, which can't end a session that way, playback stops, the queue is cleared and the person in control leaves; the others stay on an empty card until they leave too.

Your volume slider is yours alone.

## Who's in control

The person who started it is in control. Only they can:
- play and pause, for everyone
- seek
- skip to the next link
- add links with `/watch`
- remove links from the queue and reorder it
- stop it for everyone, with **Stop** or `/watch stop`

They can also use the player's own buttons. If you're not in control and press play, pause or seek in the player, it goes back to where everyone else is.

To pass control on, choose the hand-over button (⇄) and pick someone who is watching. If the person in control leaves, control passes to whoever has been watching longest. Moderators who can mute others can take control.

## The queue

Links added while something is playing wait in **Up next**, under the player. When one ends, the next starts for everyone. A queue holds up to 50 links.

## Windows and Linux

- **Windows.** The player sits in the voice screen. It hides for a moment while a menu or dialog is open, or while you're on another screen; the sound carries on. The full-screen button fills the screen with it. Watch together needs Microsoft Edge WebView2, which comes with Windows 10 and 11. If it's missing, the card says so.
- **Linux.** The player opens in a window of its own, called *Watch together*. If you close it, choose **Show player** to bring it back. It needs WebKitGTK 4.1: the `libwebkit2gtk-4.1-0` package on Debian and Ubuntu, or `webkit2gtk4.1` on Fedora. The Invid packages recommend it, so it's normally installed with them.

## Good to know

- Each person watches through YouTube's or SoundCloud's own player, so ads and sign-in rules are theirs, and everyone may see different ads. After an ad, the player catches up with the others.
- Everyone stays within about a second of the person in control. A YouTube video that falls a little behind or ahead plays slightly faster or slower for a few seconds to catch up; further off, or on SoundCloud, it jumps to the right place. If your player stops to load, it catches up as soon as it plays again.
- Some videos can't be played outside YouTube, at their owner's choice. The card shows that, and the person in control can skip.
- The voice server only passes on the link, its title and where playback is. It keeps nothing, and a session ends if the server restarts.
- Watch together needs a voice server version that has it, and the **Watch together** permission in that channel, which everyone has unless an admin turns it off.
