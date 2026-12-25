# Link previews: the sealed format

How Invid Desktop carries a link preview in channel chat. This is the app's
half of the voice server's `link.preview` feature (server `docs/protocol.md`,
"Link previews", and `docs/e2ee.md`); the canonical end-to-end encryption
document lives in the server repository and should take this section when
it is next updated.

## Who makes it

Only the sender's app reads the linked page (`native/core/src/link_preview.rs`).
Readers never contact the site: they show what the sender sealed. Only
pressing Play does ("Play on links" below).

- The link is the first web address in the message's text, as
  `text::markup::links` finds it, outside code spans, code blocks and
  spoilers (`link_preview::body_links`).
- HTTPS only, port 443 only; an `http:` link is asked for over HTTPS. No user
  name or password in the address.
- The app resolves the name itself and connects to the first address that is
  public (refused: loopback, `0.0.0.0/8`, private `10/8`, `172.16/12`,
  `192.168/16`, shared `100.64/10`, link-local `169.254/16`, `192.0.0/24`,
  documentation and benchmarking ranges, multicast, `240/4` and broadcast;
  IPv6 unspecified, loopback, `::/96`, multicast, unique-local `fc00::/7`,
  link-local `fe80::/10`, site-local `fec0::/10`, discard `100::/64`, Teredo,
  documentation and other `2001::/23` assignments; IPv4-mapped, NAT64 and
  6to4 addresses are judged by the IPv4 address inside them). The address
  checked is the one connected to; the name is never resolved again for that
  request, so a second DNS answer can't point it elsewhere. TLS checks the
  certificate against the name (webpki roots).
- At most 3 redirects, each checked as the first link. 5 seconds for the whole
  card, 2 cards fetched at a time, the last 64 kept for 10 minutes.
- The request carries `User-Agent: InvidDesktop link preview`,
  `Accept: text/html,application/xhtml+xml` and `Accept-Language: en`: no
  cookies, no referrer, nothing about the person.
- A page is read up to 512 KiB (`text/html` or `application/xhtml+xml`
  only); what was read is parsed. Title from `og:title`, `twitter:title`, then
  `<title>`; description from `og:description`, `twitter:description`, then
  `meta name=description`; site from `og:site_name`, else the host without
  `www.`; picture from `og:image` (or `twitter:image`), resolved against the
  page's final address. No title, no card. Text is cleaned of control and
  reordering characters, spaces collapsed, and cut to 80 (title), 200
  (description) and 40 (site) characters.
- A link that is itself a picture becomes a card with the picture and the
  file's name as its title.
- YouTube, SoundCloud and Spotify links that `watch::parse` recognises take
  their title, author and picture from the providers' oEmbed answers, as Watch
  together reads titles. Twitch and Kick links are read like any page.
- The picture is fetched under the same rules, up to 5 MiB, and must be
  `image/jpeg`, `image/png`, `image/webp` or `image/gif` both by its type and
  by its first bytes. It is decoded with bounds (at most 4096 pixels a side),
  fitted within 480 pixels a side, laid on white and encoded again as a JPEG
  of at most 480 KiB (quality 80, then smaller). The page's own bytes are
  never sent on.

The app makes a card only where the server lists `link.preview` and the
person may attach files in the channel, and only while the Link previews
setting is on.

## Carrying it

The picture is uploaded like an image attachment: `POST
/api/attachments?channel=&kind=image`, encrypted under its own fresh key
(AES-256-GCM, empty AAD), at most 512 KiB of ciphertext. `text.send` names it
in `previewIds: [id]`, never in `attachmentIds`. The server returns it in the
message's `previews`, apart from `attachments`, so the attachment check
against the sealed text is unchanged.

The card's text travels inside the sealed plaintext, in both the live (MLS)
record and the archive record, as two optional top-level fields after `sig`:

```json
{
  "v": 1,
  "uid": "…",
  "body": "look at https://example.com/a",
  "sentAt": 1765500000001,
  "attachments": [],
  "sig": "…",
  "preview": {
    "url": "https://example.com/a",
    "title": "A page",
    "description": "About it",
    "site": "Example",
    "image": { "id": "att_…", "key": "b64url(32)", "iv": "b64url(12)", "w": 480, "h": 252 }
  },
  "previewSig": "b64url(64)"
}
```

`description`, `site` and `image` may be absent. `v` stays 1 (2 with
mentions), so older apps read the message and ignore both fields.

`previewSig` is an Ed25519 signature by the same device key as `sig`, over

```
"invid-e2ee-preview-sig-v1\0" + channel + "\0" + epoch + "\0" + author + "\0" + uid + "\0"
  + SHA-256(JSON.stringify([sig, preview]))
```

where `preview` is the object exactly as serialised in the plaintext. The
message's `sig` already covers the body, attachments, time and mentions, so
the preview is bound to this message and this text: it can't be moved onto
another message, kept across an edit without signing again, or changed by
another member who holds the channel's key. The engine's device-key signer
allows this domain.

## Checking it

A reader shows the card only when all of these hold; otherwise the message
shows as usual without it:

- the message's own signature verifies, and `previewSig` verifies over it;
- `url` is one of the message's links (`body_links`, as the sender chose);
- title 1 to 80, description up to 200, site up to 40 characters, none empty
  and none with control or reordering characters;
- the picture, if named, has a valid id, a 32-byte key, a 12-byte IV and a
  size of 1 to 2048 pixels a side, and the message's `previews` is exactly
  one image upload with that id of at most 512 KiB.

The picture is fetched with `GET /api/attachments/{id}`, decrypted, and must
be a JPEG of the size the server gave less the 16-byte tag.

## Size

A sealed record's ciphertext is at most 12288 bytes, so the plaintext is at
most 12272. A card's text is small (about 1 KB at most, with 80/200/40
characters of 3-byte text, the image fields and `previewSig`), but a long
message may leave less room. The app measures the plaintext with the card
and trims the description first (ending it with "…"), then drops the site,
then leaves the card out, before signing.

## Edits

An edit keeps the card, signed again over the new `sig`, while its link is
still in the text; the server keeps the picture. An edit whose text no
longer has the link, or that the person made to remove the card, leaves the
card out and sends `previewIds: []`, which deletes the picture. An edit never
adds a card.

## Play on links

A link that a provider's own player can play gets **Play**
(`chat/preview.rs`), which plays it in its message with the personal player
(`personal.rs`). It adds nothing to the sealed format and sends nothing to the
server.

- `watch::parse` (`native/core/src/watch.rs`) decides from the link's text
  alone. `Media::together_on` says whether Watch together takes it as well, on
  the server the person is on.
- Play is on the message's card when the card's link plays. Otherwise it is in
  a slim row for the first link in the text that does, looked for where a
  card's link is (`body_links`). The row fetches nothing.
- With Link previews off there is no card, no row and no Play.
- Until Play is pressed, nothing contacts the provider. Then the page of
  `native/watch` loads the provider's player, and a link without a card has its
  title read from the provider's oEmbed answer, where there is one.

| Link | Watch together | Steered by the app |
| --- | --- | --- |
| YouTube `watch?v=`, `youtu.be`, `shorts`, `live`, `embed` | yes | play, pause, seek, time, volume, speed |
| SoundCloud track or set | yes | play, pause, seek, time, volume |
| Twitch channel (`twitch.tv/<channel>`) | with `watch.twitch` | play, pause, volume |
| Twitch video (`twitch.tv/videos/<id>`) | with `watch.twitch` | play, pause, seek, time, volume |
| Twitch clip (`clips.twitch.tv/<slug>`, `twitch.tv/<channel>/clip/<slug>`) | no | mute |
| Kick channel (`kick.com/<channel>`) | no | mute |
| Spotify track, episode, album, playlist, show or artist (`open.spotify.com/[intl-xx/]<kind>/<id>`) | no | play, pause, seek, time, mute |

The page says what it can steer in `{"can": …}` (`invid_watch::Can`) as it
loads an item. A message has the provider's own controls, and the app adds
mute where there is no volume. A player that gives no
position is never given one: a live channel reports only whether it plays, and
a player that takes no commands reports nothing. A provider the page doesn't
know is the error `provider`.

Mute (volume 0) is the web view's own (`ICoreWebView2_8::SetIsMuted`,
`webkit_web_view_set_is_muted`), so it works for players that take no volume.

What the page works around, as seen with WebKitGTK 4.1 and WebView2 159:

- **Twitch** videos may stall before their first picture until they are
  seeked, and lose a seek or start asked for in a stall. The page nudges a
  stalled one every 5 seconds, three times, and checks where it is once it
  plays. Without a start it goes on from where this
  person last watched, so it always gets one, and for a second or two after a
  seek it still tells the place before. Its own seeks fire pause and play, so only a change that holds once
  they have settled counts as the person's. A video that isn't there fires
  nothing: after 20 seconds it is the error `twitch-silent`. A channel that
  isn't live is `twitch-offline`; if it played here first, it `ended` before
  that. A clip that is gone, like a Kick channel
  that isn't live, says so only inside its frame.
- **Twitch** asks for at least 400 x 300 (`invid_watch::least_size`). The Linux
  window keeps to that. In a message its player is 534 x 300, and never lower
  than 300 pixels; where the chat is narrower than 400 it waits and says so
  (`player::measured`). Watch together's pane gives it the height, hiding the
  chat where the window is too low for both, but not for the next item in the
  queue while someone has the chat open.
- **Twitch** gives no reason for a stop: a stream that fails after an ad, as
  WebKitGTK's sometimes does ("Error #4000"), looks like the person pausing.
  The page reports whether it plays, and never says that the person did it. It
  may also ignore a play, so the page asks again every 1.5 seconds, three
  times, until it says that it plays.
- **Spotify** plays previews (about 30 seconds of a track), because nobody is
  signed in to Spotify in the player; **Open in Spotify** has the whole. The
  API has no volume, and no event for the end: it is over when the position
  has been at the length for 2 seconds.
- **Spotify** doesn't start when the page's language is invalid, which it is
  with a locale such as `C.UTF-8`. WebKitGTK takes the language from `LC_ALL`,
  `LC_CTYPE` or `LANG`, not from `LC_MESSAGES`. The Linux player is then
  started with the language of `LC_MESSAGES` or `LANG` if one names one, else
  with `en_US.UTF-8`; any other locale is left alone.
- **Kick** has no public API. Nothing is put into its frame. That frame and a
  Twitch clip's are sandboxed: they can't take the page elsewhere.
- **Blocked starts.** YouTube may refuse to start by itself. The page then says
  `blocked`, which nobody takes for a pause.

The page is served on `127.0.0.1`, once per process, with a random key in it.
The app hears only messages that start with that key, so a provider's frame
can't speak for the page; `closed` is never heard from a page at all. The web
view's top page can only be that page, and it opens no windows.

### In the message

- `invid_watch::inline_size` has each player's size at 100%. Videos keep their
  shape in a narrower chat. The sound players are 152, 352 or 166 pixels high
  at every interface scale, as they are made. `window_size` gives the Linux
  window the same shape.
- The chat's list drops rows that are out of sight, so the chat keeps the
  player, not the row. Out of sight it plays on, and `Chat::player_bar` shows.
  A deleted message ends it, and so does opening another channel.
- YouTube's developer policies forbid playing a video that isn't displayed. So
  where the player is in the app, a YouTube video whose box no frame has
  painted for a second, or whose window is minimised, is paused, and only the
  person starts it again (`Personal::keep_in_sight`). A menu or dialog over it
  doesn't count.
- On Windows the web view is a child window above everything the app draws. The
  box's paint records where it is and which part is in sight, and right after
  that frame the view is moved there and cut to that part with `SetWindowRgn`,
  less what the app draws over it (`ui::cover`: "Jump to present", the message
  buttons, the pickers, toasts, tooltips). Only what is in sight of those
  counts: a message's buttons end where the messages do. Anything new that is
  drawn over the messages needs a `cover()` in it. The view shows only while
  the last frame of its own window painted its box (`player::new_frame`). A
  poll every 150 ms sees to menus and dialogs.
- Where it may not show it is moved off the window, not hidden: hidden, its
  page is told, and Twitch pauses some seconds later and stays so.
- Making a web view handles Windows' messages until it is there, so
  `player::start` does it in a task of its own with nothing of the app
  borrowed. Never make one from a click, a draw or `cx.defer`.
- Escape comes from the web view itself (`AcceleratorKeyPressed`), as the page
  sees no keys pressed in a provider's frame.
- To test two copies of the app on one computer, start each with its own
  `WEBVIEW2_USER_DATA_FOLDER`. In a shared one, two SoundCloud players pause
  each other.

Watch together and the personal player each keep a `player::Web`, which holds
what they share: starting and ending the web view or its window, its volume,
its place on screen, and full screen. Only one of them has something to play at a time.
