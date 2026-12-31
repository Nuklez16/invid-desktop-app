# The server holds a key for channels with a webhook

A webhook lets a program outside, such as a build server, post to a text channel with one HTTPS request in plain JSON. Channel text is end-to-end encrypted, and those programs can't encrypt. So the text reaches the voice server in the clear, and something has to seal it for the channel and vouch for who posted it. The owner chose that the server seals it, over storing it in plain text beside the encrypted messages.

## Decision

**The server has one webhook device**, made with its first webhook and kept for the server's life. Apps give it the text key of each channel the server lists as having a webhook. It seals posts in an envelope of their own (version 3) and signs them. The format is in the voice server's `docs/e2ee.md`, "Webhook messages".

**What a malicious server can do with it: read any channel it likes.** The app can't know which channels really have a webhook; it has only the server's word. A server that lists a channel is given its key. The price is that the app shows it: a notice in that channel's header for as long as the server holds the key in use, and a line in the Server log each time a channel becomes listed.

**What the app sees to, whatever the server says.** The device gets no key

- of a thread. The server numbers threads `th_…`, which is never taken for a channel, and any other thread the app has met is remembered on this computer, up to 1000 for a server. With that many, only an id that starts `ch_` is taken for a channel. Nor of an id that isn't a text or voice channel in a whole channel list, of a voice call, a whisper or a poke;
- of a channel the server doesn't list as having a webhook;
- silently. The newest epoch given is saved on this computer before the key is sent, and if it can't be saved the key isn't sent to the device. The note is taken back if the server says that key was never used. An epoch another member gave it counts too, if the signed list of a commit's receivers names the device. After the channel is no longer listed, the notice stays until there is a key the device wasn't given;
- more than a day old, or older than the newest this app knows or has kept. Asked for an old one, the app makes a new one for the channel instead.

And the device never

- signs a key. A commit or share by it is refused, also when the server lists it as a person's device or the history device;
- speaks for a person. A version 3 message counts only from an author the server marks as a webhook, and such an author's only in version 3. The app can't make one;
- posts live where no webhook is listed. Such a message stays unreadable until the server lists the channel. One in the history opens, because its webhook may be gone since.

**Nothing is written under a key the server should no longer have.** Before sending to a channel that isn't listed but whose key was given to the device, the app makes a new key without it. If that fails, the message isn't sent. A commit that is refused is tried again with a new secret, because the server has seen the wraps of the first.

**It is pinned on first sight**, beside the pins of people's devices and under the server's id. The server never replaces it, so another one later is refused: it gets no keys, its messages are unreadable, and the channel header and the Server log say that the key changed. Messages by the first one still open.

**The first key.** A channel nobody has written in has no text key, so posts to it would be refused. The app that makes the webhook makes the key. If it can't, the other apps that may write there do, each after a random wait of 3 to 8 seconds.

**Mentions.** A webhook mentions nobody. Its messages count as unread, and notify only where the person asked for all messages, as anybody's would that mention nobody.

## Considered options

- **Reuse the history device.** It signs shares of old keys and holds every channel's. A webhook needs neither, and servers without history would have had to turn it on.
- **Store posts in plain text.** The channel's other messages would have stayed out of the server's reach, but anyone who can write to the server's database could post in a webhook's name, and apps would need a way to show unencrypted text beside encrypted.
- **Accept a new key after a warning**, as for people. A server has no reason to change it, so a prompt would only teach people to accept.
- **Ask the person before giving a key.** It would need someone to answer whenever a key changes, and whoever made the webhook has already decided.

## Consequences

- Given an epoch, the server can read everything written under it, people's messages included, also what was written before the webhook came: up to a day of it. What was written under earlier epochs stays closed to the device, unless the server lists the channel while one of them is the newest.
- When a channel's last webhook is removed, the server asks an app for a new key without it. Until there is one the header says that the server can still read the channel, and whoever writes first makes it.
- The age of a key is what the member who made it signed, or who gave it to this device: one shared lately with a new member can look newer to that member than it is.
- A member's app sees an epoch another gave the device only when the device is among the receivers of the commit it got its own key by. A key given afterwards, in answer to the server, is known to the app that gave it alone. The log line and the notice while the channel is listed are there for everyone who is connected.
- Older versions of the app and the phone app don't know version 3 and show webhook messages as ones they can't open. They give the webhook device no keys either, so where everybody uses one, posts wait for somebody who doesn't.
- After a member is removed the channel gets a new key. Until an app gives it to the device, posts are sealed with the key before, which that member still has. The server doesn't send them those posts.
- A server restored without its webhook device's keys, but with the same server id, can't get its webhook messages shown again to people who saw the first one. There is no way in the app to accept another.
