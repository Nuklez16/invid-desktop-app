# Watch together: voice server protocol (Voice Server 1.4.0)

Watch together lets the people in a voice channel play a YouTube, SoundCloud or Twitch link in step. Each app plays the item in the provider's own embedded player. The server only holds the shared state and relays it: the queue, who is in control, and where playback is.

The state is kept in memory for each voice channel, like `share.watch`. It is not stored, and it is gone after a restart.

## Discovery

- Feature flag: `watch` (in `FEATURES`).
- Feature flag: `watch.twitch` (Voice Server 1.8.0 and later). Twitch links are taken, from and for apps that declare the `watch.twitch` capability ([below](#twitch-and-older-apps)).
- Channel permission: `watch.start` ("Watch together"). It lets someone start a session and, while they are in control, use it. Schema step 13 grants it to the `everyone` role.
- Taking control from someone else needs `watch.start` and the moderator permission used for muting or moving others in that channel.

Ids follow the rest of the protocol: user ids are numbers (as in `share.viewers`), channel ids are strings.

## Items

```json
{ "id": "w7", "provider": "youtube", "mediaId": "M7lc1UVf-VE",
  "url": "https://www.youtube.com/watch?v=M7lc1UVf-VE",
  "title": "Some video", "addedBy": 42 }
```

- `id` is unique within the server's lifetime.
- `title` comes from the app that adds the item. It is trimmed, stripped of control characters, at most 200 characters, and falls back to `url`.

### Links the server accepts

Every other link is `invalid`. The server returns the canonical `url`.

**YouTube.** Hosts: `youtube.com`, `www.youtube.com`, `m.youtube.com`, `music.youtube.com`, `youtu.be`. Forms:
- `/watch?v=ID`
- `/shorts/ID`
- `/live/ID`
- `/embed/ID`
- `youtu.be/ID`

`ID` matches `[A-Za-z0-9_-]{11}`. Other query parameters are ignored. The canonical URL is `https://www.youtube.com/watch?v=ID`.

**SoundCloud.** Hosts: `soundcloud.com`, `www.soundcloud.com`, `m.soundcloud.com`. The path is `/<user>/<track>` or `/<user>/sets/<set>`, and each segment matches `[A-Za-z0-9_-]{1,100}`. `mediaId` is the path without its leading slash. The canonical URL is `https://soundcloud.com/<path>`. Short links (`on.soundcloud.com`) are refused, because resolving them would mean fetching them.

**Twitch** (feature `watch.twitch`). Hosts: `twitch.tv`, `www.twitch.tv`, `m.twitch.tv`. Forms:
- `/<channel>`, a live stream: 3 to 25 of `[A-Za-z0-9_]`, made lower case, and not a page of the site such as `/directory`. `mediaId` is `channel/<name>`.
- `/videos/<id>`, a recording: 1 to 20 digits. `mediaId` is `video/<id>`.

The canonical URLs are `https://www.twitch.tv/<channel>` and `https://www.twitch.tv/videos/<id>`. Clips are refused, because Twitch's clip player takes no commands.

The desktop recognises more links than these for its personal player ([link-previews.md](link-previews.md#play-on-links)). It never sends them here: `/watch` refuses them first (`Media::together`), and a Twitch link on a server without `watch.twitch` too (`Media::together_on`).

Only `https` and `http` schemes are accepted. Fragments are ignored.

### Live streams

A Twitch channel (`mediaId` `channel/…`) has no position. Its `positionMs` is always 0, in `watch.state` and `watch.sync`. Play and pause work, and their `positionMs` is not used. `watch.seek` is taken and changes nothing. An app sends `watch.ended` when the stream goes offline.

## Twitch and older apps

An app without a Twitch player would load the item in the wrong one, so the server keeps such apps out of a session with a Twitch item, current or queued:

- An app that plays them declares `watch.twitch` with `client.caps`, before `channel.join`. `client.caps` replaces what was declared before, so the capability has to be in every later one too: a viewer whose app leaves it out stops watching a session with a Twitch item. The desktop builds the whole list in one place (`voice::caps_record`), at connect and when **Allow whispers from** changes.
- `watch.add` of a Twitch link is `unsupported` when the caller's app or a viewer's lacks the capability. `watch.join` and `watch.take` are when the caller's does. `userIds` names whose, sorted.
- The desktop puts that in words with the people's names: "ben needs to update Invid to watch this."

## Requests (control stream, with `id`; reply `ok` or the usual error codes)

Each request applies to the voice channel the caller's session is in. A caller in no voice channel gets `not_found`.

| op | fields | who | effect |
|---|---|---|---|
| `watch.add` | `url`, `title` | `watch.start`. With no session, anyone with it; with a session, only the controller, otherwise `forbidden` with `controllerId` | With no session, starts one: the caller is controller and first viewer, and the item plays from 0. Otherwise the item joins the end of the queue, or plays at once if nothing is current. At most 50 queued (`invalid`). Rate limited like poll creation. Sends `watch.notice` (`started` or `added`). |
| `watch.join` | | anyone in the channel | Joins the viewers, at the end of the order. Repeating it changes nothing. |
| `watch.leave` | | a viewer | Leaves the viewers. If the caller was controller, control passes to the earliest remaining viewer. With no viewers left, the session ends. |
| `watch.play` | `positionMs` | controller | `playing = true` at `positionMs`. |
| `watch.pause` | `positionMs` | controller | `playing = false` at `positionMs`. |
| `watch.seek` | `positionMs` | controller | Moves to `positionMs` and keeps `playing`. |
| `watch.skip` | | controller | The next queued item becomes current, playing from 0. If none is queued, nothing is current and `playing = false`. The session stays. |
| `watch.ended` | `itemId` | any viewer | If `itemId` is current, the same as `skip`; otherwise it changes nothing. Any viewer may send it, because the controller's player can lag. |
| `watch.remove` | `itemId` | controller | Removes it from the queue. Removing the current item is the same as `skip`. |
| `watch.move` | `itemId`, `index` | controller | Moves a queued item to `index` (clamped). |
| `watch.handover` | `userId` | controller | The new controller must be a viewer, otherwise `invalid`. |
| `watch.take` | | `watch.start` + moderator | The caller becomes controller, joining the viewers if they aren't one. |
| `watch.stop` | | controller | Ends the session for everyone at once; `watch.state` follows with `session: null`. With no session, `not_found`. Only on servers that list the `watch.stop` feature (later than 1.4.0). On older ones the desktop removes each queued item, skips the current one and leaves. |

`positionMs` is a non-negative integer of at most 24 h; anything else is `invalid`. A request from someone other than the controller, where only the controller may send it, is `forbidden`.

Leaving or changing voice channel, or disconnecting, acts as `watch.leave`. If a user has more than one session in the channel, they stay a viewer while any of them remains.

## Events

### `watch.state`

```json
{ "event": "watch.state", "channelId": "12",
  "session": null | {
    "controllerId": 42,
    "viewers": [42, 7],
    "current": <item> | null,
    "playing": true,
    "positionMs": 63000,
    "atMs": 1766300000000,
    "queue": [<item>, "..."]
  },
  "nowMs": 1766300000123 }
```

- Sent to every session in the voice channel on each change, and to a session as it joins the channel, whether or not they are a viewer.
- `session: null` means no session (it ended, or never started).
- `viewers` lists viewers in the order they joined, which is the hand-over order.
- `atMs` is the server clock when `positionMs` was true. While `playing`, the current position is `positionMs + (now - atMs)`.
- `nowMs` is the server clock when the event was sent, so apps can estimate their clock offset.

### `watch.sync`

```json
{ "event": "watch.sync", "channelId": "12", "itemId": "w7", "playing": true,
  "positionMs": 63000, "atMs": 1766300000000, "nowMs": 1766300010123 }
```

- Feature flag: `watch.sync` (servers later than 1.5.1). Every 10 seconds while something plays, to every session in the voice channel. Not sent while paused or with nothing current.
- `positionMs`, `atMs` and `nowMs` mean what they do in `watch.state`; `itemId` is the current item's `id` and `playing` is always true.

How the desktop uses it (`core/src/watch.rs`):
- It is a fresh reading of the server's clock (`nowMs`), taken like the one in every `watch.state`, and the position of the current item.
- The position is passed over when `itemId` isn't the current item, when the session held is paused, when this device's own play, pause or seek is still waiting for its answer, and when the state held is newer (its `atMs` is later than the sync's). The clock reading is kept in each case.
- Servers without the feature: the desktop works as with it, from `watch.state` alone.

### Keeping the players in step (desktop)

These need no help from the server, so they work with every server that has `watch`.

- **Clock.** Each `nowMs` (from `watch.state` and `watch.sync`) is a reading of the server's clock that arrived some time after it was taken. The desktop keeps the readings of the last 30 seconds and uses the least delayed one (the largest `nowMs - local time`), plus half the media connection's smoothed round trip (the engine's figure; the server's `quality` ping of this person until the engine has one; 0 before either). A reading more than a second below the best kept means this computer's clock was set forward, and the older readings are dropped.
- **Drift.** Where the player should be is `positionMs + (server now - atMs)`. A viewer's player may be 0.75 seconds off. Between that and 3 seconds it plays a little faster or slower until it has caught up: the speed nearest normal that the video offers (YouTube usually offers 0.75 and 1.25) that catches up within 20 seconds, then normal speed again. SoundCloud's and Twitch's players can't change speed, so they jump. Further than 3 seconds off, it jumps.
- **After a change.** Drift counts 3 seconds after the player was changed (an item loaded, play, pause, a jump). A jump that doesn't hold doubles the wait, up to 24 seconds, so a player that can't keep up isn't sent jumping over and over. Where a jump lands says how long the player takes to resume, and the next jump aims that much further ahead (at most 2 seconds).
- **Live streams.** A Twitch channel is only told to play or pause, again if it does the other for more than 1.5 seconds, and then at most every 6 seconds. It is never seeked, sped up or slowed down, and its seek bar and time aren't shown. A stream that played here and goes offline is ended with `watch.ended`. One that was offline when it loaded is not: the app says "This channel isn't live right now." and waits for the person in control to skip it, so a queue of offline channels doesn't run through by itself.
- **Room.** Twitch asks for a player of at least 400 x 300. On Windows the pane gives it that height, from the chat in a small window. Where it can't have it, as in a small tile, the app pauses it on this device only, says so, and goes on where the others are once there is room.
- **Presses in the player.** For the person in control, play, pause and a seek in the provider's own controls are sent on. The page is sure of a press within a second, so a player that does the other of playing and paused is only told again after 1.5 seconds. A press reported while the web view is off the window isn't one.
- **Twitch's pauses.** Twitch fires the same pause for the person, its ads and its errors, so its play and pause are never sent on, whoever is in control: the player is told to play again on this device. If it doesn't the first time, the app says that it stopped here. A seek in a recording's own bar is sent on.
- **Buffering.** The player tells buffering apart from playing. Drift doesn't count while it buffers. When a player that stalled on its own plays again, it is brought back at once, without the 3-second wait; buffering after the app's own jump waits as usual. The server is told nothing about buffering.
- **The person in control.** Their player is the session's reference. It is never sped up or slowed down, and it jumps only when it is more than 1.5 seconds off, as before.
- **The person's own changes.** A jump of more than 2 seconds in the player that the app didn't ask for is still the person seeking, at whatever speed the player runs.

### `watch.notice`

```json
{ "event": "watch.notice", "channelId": "12", "kind": "started" | "added",
  "userId": 42, "title": "Some video", "itemId": "w7" }
```

Sent to everyone who can view the channel, the same audience as message events. It is not stored, so it never appears in `text.history`.
