# Link previews: the sealed format

How Invid Desktop carries a link preview in channel chat. This is the app's
half of the voice server's `link.preview` feature (server `docs/protocol.md`,
"Link previews", and `docs/e2ee.md`); the canonical end-to-end encryption
document lives in the server repository and should take this section when
it is next updated.

## Who makes it

Only the sender's app reads the linked page (`native/core/src/link_preview.rs`).
Readers never contact the site: they show what the sender sealed.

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
- YouTube and SoundCloud links take their title, author and picture from the
  providers' oEmbed answers, as Watch together reads titles.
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
