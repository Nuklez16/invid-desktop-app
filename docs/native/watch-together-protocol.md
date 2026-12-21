# Watch together: voice server protocol (Voice Server 1.4.0)

Watch together lets the people in a voice channel play a YouTube or SoundCloud link in step. Each app plays the item in the provider's own embedded player. The server only holds the shared state and relays it: the queue, who is in control, and where playback is.

The state is kept in memory for each voice channel, like `share.watch`. It is not stored, and it is gone after a restart.

## Discovery

- Feature flag: `watch` (in `FEATURES`).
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

Only `https` and `http` schemes are accepted. Fragments are ignored.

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

### `watch.notice`

```json
{ "event": "watch.notice", "channelId": "12", "kind": "started" | "added",
  "userId": 42, "title": "Some video", "itemId": "w7" }
```

Sent to everyone who can view the channel, the same audience as message events. It is not stored, so it never appears in `text.history`.
