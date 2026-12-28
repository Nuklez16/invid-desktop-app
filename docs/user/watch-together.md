# Watch together

Watch together plays a YouTube video, a SoundCloud track or a Twitch stream for everyone in your voice channel who joins in, in step, while you keep talking.

Screen shares open and look the same way, so this page covers them too where the two work alike.

## Start one

In a voice channel's chat, type `/watch` and a link, then press Enter:

```
/watch https://www.youtube.com/watch?v=dQw4w9WgXcQ
```

You can also choose **+** › **Watch together**, which puts `/watch ` in the box for you.

These links work:
- YouTube: `youtube.com/watch?v=…`, `youtu.be/…`, Shorts and live streams.
- SoundCloud: tracks and sets (`soundcloud.com/artist/track`). Shortened `on.soundcloud.com` links don't work; open them and copy the full address.
- Twitch: live channels (`twitch.tv/name`) and past videos (`twitch.tv/videos/…`). These need Voice Server 1.8.0 or later, and Invid Desktop 1.11.0 or later for everyone watching.

These links in the chat also have a **Watch together** button, which does the same.

Twitch clips, Kick and Spotify can't be watched together. You can [play them for yourself](play-links.md).

## Join and leave

When someone in your voice channel shares their screen or starts Watch together, a card appears above the message box, whichever text channel you're reading. Choose **Open**.

- Nothing opens by itself.
- At most two cards show. If more is live, a line says how many, such as "2 more are live".
- Up to 8 screen shares can be shown at once. After that, **Open** on further shares is off.

You can also use the channel list. Next to a person in your voice channel, press **LIVE** to open their screen share, or the Watch together icon to open Watch together. The icon is coloured until you've joined. If what you press is already open, it becomes the large one.

**Leave** closes it for you only; the others carry on. The card comes back, so you can open it again. When the last person leaves Watch together, it ends and its queue is cleared.

## The controls

A screen share and Watch together are laid out alike, above the chat: a title row, the video, and a row of controls.

The title row says what is playing. For Watch together it also says who is in control. **Leave** is on the right.

Watch together's controls are:
- play or pause, and skip, for the person in control
- the position in the video. Only the person in control can move it.
- the time. A live Twitch channel has no position or time, and says "Live" instead.
- volume, for you only. Press the icon to mute or unmute. The slider appears beside it when you point at it or move to it with the keyboard.
- the queue, while something is waiting
- full screen (Windows)

A screen share's controls show how it is arriving, such as "30 fps · 0.0% loss · 80 ms delay", with "Poor connection" in amber when it is poor. Then come volume, its own small window, and full screen. In full screen, the title and controls hide after a moment if the pointer doesn't move. F, Escape or a double-click leaves it.

In a narrow window, the volume slider goes, and Watch together drops the time too.

### The ⋯ menu

The person in control has a **⋯** button next to **Leave**:
- **Hand control to** another person who is watching
- **Stop for everyone**

Stop for everyone asks first, and says how many people it ends for and how many queued videos it clears. After it, anyone who may start Watch together can begin again with a new link. Typing `/watch stop` does the same thing without asking.

On Voice Server 1.4.0, which can't end Watch together that way, stopping stops the video, clears the queue and takes you out. The others stay until they leave.

If you're a moderator who can take control, the **⋯** menu has **Take control**.

## Who's in control

The person who started it is in control. Only they can:
- play and pause, for everyone
- seek
- skip to the next link
- add links with `/watch`
- remove links from the queue and move them up
- stop it for everyone

They can also use the player's own buttons. If you're not in control and press play, pause or seek in the player, it goes back to where everyone else is.

Twitch's own pause button pauses only for you, and only for a moment, whoever is in control: Twitch also pauses by itself, for an ad or an error, and doesn't say which it was. Invid starts it again. To pause Twitch for everyone, the person in control uses **Pause for everyone** under the player. Moving a past video in Twitch's own bar does move it for everyone. If Twitch won't start again, a message says "Twitch stopped playing here"; the others carry on.

If the person in control leaves, control passes to whoever has been watching longest.

While you're watching, the chat says when control changes. For example: "You're in control. ben handed over to you, so you can pause, skip and seek for everyone." or "cara is in control now." These lines go after two minutes.

The chat also has short lines when a link is added to the queue, and when a screen share or Watch together ends.

## The queue

Links added while something is playing wait in the queue. When one ends, or a Twitch channel goes offline while you watch it, the next starts for everyone. A queue holds up to 50 links.

The queue button in the controls shows how many are waiting. It opens **Up next** beside the video, with each title and who added it. In a wide window it starts open. In a narrow window it takes the video's place while the sound carries on. Press the button again, or the close button, to shut it.

When a link is added, the chat says so, with **Show queue** if you're watching.

## More than one open

You can have screen shares and Watch together open at the same time. The one you opened last is large. The others are small beside it, each with buttons to swap it with the large one, mute it, or leave it. Swapping doesn't restart anything. You hear everything that's open.

In a narrow window the small ones are hidden. A button in the controls shows how many there are, and opens them in the video's place.

The queue button shows only while Watch together is the large one.

## Small windows

In a low window, the controls have a chat button: **Hide the chat** or **Show the chat**. With the chat hidden, the video fills the space. In a very low window the chat starts hidden. With Twitch, which needs a larger player, that happens a little sooner. If the queue moves on to Twitch while the chat shows, the chat stays, and the player says that it needs more room: choose **Hide the chat** to give it that. A dot on the button means something new has arrived in the chat.

## When it can't play

The video area says why.

| It says | What you can do |
| --- | --- |
| Its owner doesn't allow it to play outside YouTube. | The person in control presses **Skip**. |
| This video was removed or made private. (and other player errors) | The person in control presses **Skip**. |
| This channel isn't live right now. | The person in control presses **Skip**. |
| Twitch needs a larger player. | Make it the large one, hide the chat, or give the window more room. The others carry on, and you rejoin them where they are. |
| The queue is empty. | The person in control presses **Add a link**, which puts `/watch ` in the message box. |
| Install Microsoft Edge WebView2 to watch together. | Install it, then press **Try again**. |
| Waiting for ben's screen… | Wait for the picture. |
| This screen share can't be shown. (with the reason) | Press **Try again**. |

When a Twitch link can't be added or joined, a message says why. "This server needs updating" means its voice server is older than 1.8.0. "ben needs to update Invid to watch this" means ben is watching with a version older than 1.11.0: he can update, or leave Watch together until the Twitch link is over.

## Windows and Linux

- **Windows.** The player sits above the chat. It hides for a moment while a menu or dialog is open, or while you're on another screen; the sound carries on. Watch together needs Microsoft Edge WebView2, which comes with Windows 10 and 11.
- **Linux.** The player opens in a window of its own, called *Watch together*. Invid shows "Playing in its own window." in its place. If you close the player window, choose **Show player** to bring it back. The queue opens under that box. When Watch together is one of the small ones, **Show player** is beside its other buttons. It needs WebKitGTK 4.1: the `libwebkit2gtk-4.1-0` package on Debian and Ubuntu, or `webkit2gtk4.1` on Fedora. The Invid packages recommend it, so it's normally installed with them.

## Good to know

- Each person watches through YouTube's, SoundCloud's or Twitch's own player, so ads and sign-in rules are theirs, and everyone may see different ads. After an ad, the player catches up with the others.
- Everyone stays within about a second of the person in control. A YouTube video that falls a little behind or ahead plays slightly faster or slower for a few seconds to catch up; further off, or on SoundCloud and Twitch, it jumps to the right place. If your player stops to load, it catches up as soon as it plays again.
- A live Twitch channel isn't kept in step: each person sees it as Twitch sends it, so one may be some seconds ahead of another.
- The voice server only passes on the link, its title and where playback is. It keeps nothing, and a session ends if the server restarts.
- Watch together needs a voice server version that has it, and the **Watch together** permission in that channel, which everyone has unless an admin turns it off.
