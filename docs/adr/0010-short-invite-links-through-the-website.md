# Share invites as short links that the Invid website keeps

An invite was an `invid://join?a=…&fp=…&t=…` link: long, not clickable in many apps, and nothing to someone without Invid Desktop. The link people share is now `https://voice.invid.au/invite/<code>`. The website's side is in its `docs/voice/invite-links.md`, and the voice server's in its `docs/operating.md`; this records what the app does and why.

## Decision

**The website shortens, and nothing more.** It keeps the direct link's three parts (address, certificate fingerprint, invite token) under a random code. Its page shows the address and a button that opens the direct link. It never contacts the voice server and doesn't know whether the invite still works.

**A short link becomes a direct link, then nothing differs.** The app asks the website what a pasted code stands for, checks the answer by the rules for a direct link, and goes on exactly as if that had been pasted. A link opened from outside is always a direct one, since the page's button opens it, so the voice server is still not contacted before the person agrees.

**One host.** Only `https://voice.invid.au/invite/<code>` is a short link, not the same path on `invid.au`. The app asks `invid.au`, whose address is built in: nothing from the pasted text is ever contacted, only its code is sent. A build made with `INVID_LINK_SITE=dev.invid.au` uses the development website for both instead. Releases are built without it.

**Asked for when copied.** The app asks for a link when an invite is made or its link is copied, not for every invite it lists. The same invite and address give the same code, and asking again lengthens the life of a link to an invite without an end.

**The direct link stays.** It can always be copied, and stands in, with a message, when the website gives no short one.

**Taking links down.** A link belongs to whoever made it first, app or web panel, and a secret takes it down. The app makes the secret and keeps it with the invites, sealed on this computer, before it asks for the link. If the answer is lost, it asks again with the same secret, so no link is left that nobody can take down. Once an invite it has such a secret for is revoked, it deletes the link. Otherwise the link stays until its end and leads to an invite the server refuses.

## Considered options

- **Put the whole invite in the web link**, for example after a `#`, which browsers don't send. The website would keep nothing. Rejected: the link would be as long as before, and short is what was asked for.
- **Seal the invite with a key in the link.** The website could then not read it. The key would have to be part of the link and make it over twenty characters longer, and the page would need a script to open it. Rejected for the same reason.
- **Have the voice server serve the page.** Most have a certificate that browsers refuse, and the address would be what the short link is meant to spare people.

## Consequences

- **The website holds working invites.** Whoever reads its table can join the servers in it as a guest, until each invite expires, runs out, is revoked or its short link is dropped. They get what anyone with the link gets: the start of a new member, and no way past a ban. Someone who can change what the website answers could also send people to another server. For links opened from outside the app shows the address first, and for all of them the name and address before joining.
- The website learns which voice servers exist, by address, once someone makes a short link for them, and the network address of whoever opens one.
- Codes can be guessed in principle. The website's limits and the 57^8 possible codes make that impractical; its documentation has the numbers.
- Making and pasting short links need the website. Links already joined with, saved servers and direct links don't.
