# The server holds a key for channels with a webhook

A webhook lets a program outside, such as a build server, post to a text channel with one HTTPS request in plain JSON. Channel text is end-to-end encrypted, and those programs can't encrypt. So the text reaches the voice server in the clear, and something has to seal it for the channel and vouch for who posted it. The owner chose that the server seals it, over storing it in plain text beside the encrypted messages.

## Decision

**The server has one webhook device**, made with its first webhook and kept for the server's life. Apps give it the text key of each channel that has a webhook. It seals posts in an envelope of their own (version 3) and signs them. The format is in the voice server's `docs/e2ee.md`, "Webhook messages".

**What it may do:** receive text keys of channels the server lists as having a webhook, and sign webhook messages.

**What it may not do**, whatever the server says:

- Sign a key. A commit or share by it is refused, also when the server lists it as a person's device or the history device.
- Get a key of a thread, a voice channel, a whisper or a poke, or of a channel without a webhook. Only an id in the server's channel list counts, and never one met as a thread. Asked for an older key of a channel than the newest, the app doesn't answer.
- Speak for a person. A version 3 message counts only from an author the server marks as a webhook, and such an author's only in version 3. The app can't make one.
- Post where no webhook is listed. A live message from there stays unreadable until the server lists the channel. One in the history opens, because its webhook may be gone since.

**It is pinned on first sight**, beside the pins of people's devices and under the server's id. The server never replaces it, so another one later is refused: it gets no keys, its messages are unreadable, and the channel header and the Server log say that the key changed. Messages by the first one still open.

**The first key.** A channel nobody has written in has no text key, so posts to it would be refused. The app that makes the webhook makes the key. If it can't, the other apps that may write there do, each after a random wait of 3 to 8 seconds.

**Mentions.** A webhook mentions nobody. Its messages count as unread, and notify only where the person asked for all messages, as anybody's would that mention nobody.

## Considered options

- **Reuse the history device.** It signs shares of old keys and holds every channel's. A webhook needs neither, and servers without history would have had to turn it on.
- **Store posts in plain text.** The channel's other messages would have stayed out of the server's reach, but anyone who can write to the server's database could post in a webhook's name, and apps would need a way to show unencrypted text beside encrypted.
- **Accept a new key after a warning**, as for people. A server has no reason to change it, so a prompt would only teach people to accept.

## Consequences

- From the first key the device is given, the server can read everything written in that channel under that key and later ones, people's messages included. What was written under earlier keys stays closed to it. The channel header says so.
- When a channel's last webhook is removed, the server asks an app for a new key without it. Until one that is online makes it, the server can still read what is written.
- Older versions of the app and the phone app don't know version 3 and show webhook messages as ones they can't open. They give the webhook device no keys either, so where everybody uses one, posts wait for somebody who doesn't.
- After a member is removed the channel gets a new key. Until an app gives it to the device, posts are sealed with the key before, which that member still has. The server doesn't send them those posts.
- A server restored without its webhook device's keys, but with the same server id, can't get its webhook messages shown again to people who saw the first one. There is no way in the app to accept another.
