# Webhooks

A webhook lets another program, such as GitHub, Grafana or a script of your own, post messages in one channel of your voice server. The program sends each message to the webhook's address. It can't read anything.

It needs Voice Server 1.13.0 or later; on an older one the app doesn't offer webhooks. You need the **Manage webhooks** permission, which only Admins have to start with, and you must be able to send messages in the channel.

## Making a webhook

1. Open **Server settings** and choose **Integrations**, or right-click a text or voice channel and choose **Webhooks**, which picks that channel for you.
2. Type a name, such as "Deploys", and choose the channel. Messages show under this name unless the program gives another.
3. Press **Create webhook**, then **Copy**. The address is hidden until you choose the eye beside it, in case someone can see your screen.
4. Paste the address where the other program asks for a webhook URL. If it offers several kinds, choose Discord.

The address is shown only once, because the server doesn't keep it: it goes when you press **Done**, open another section, close the page or open it again, go to another server, or lose the connection, even if the app reconnects by itself. If you copied it, it stays in your clipboard until you copy something else. Anyone who has it can post in the channel, so keep it as safe as a password. If you lose it, or someone has it who shouldn't, press **New address** beside the webhook. The old address stops working at once.

A channel can have 15 webhooks and a server 500.

## If there is no address

Webhooks use a port of their own, which is off until whoever runs the server sets **Webhook port (TCP)** in the web panel, under **Settings**, **Webhooks**. Until then the app makes the webhook but has no address to show. Once the port is on, press **New address** to get one.

The address uses the server's public address if its owner has set one, and otherwise the address you're connected with. If that address only works on the server's own network, whichever of the two it is, the app says so: programs elsewhere can't post to it.

A server that makes its own certificate is refused by most services, GitHub among them. They need one from a public authority, such as Let's Encrypt.

## Posting a message

The address takes messages in Discord's format. To try it, with your own address in place of this one:

```sh
curl -H "Content-Type: application/json" \
  -d '{"username": "Deploys", "content": "Version 2.4 is **live**."}' \
  "https://voice.example.com:9989/api/webhooks/4503599627370496/your-webhooks-secret"
```

`content` is the message. `username` is the name to show for this message, and `embeds` adds cards with a title, text and fields. Files can't be sent.

A webhook takes 5 posts in 2 seconds. More than that are refused, and the answer says how long to wait.

## Pictures

`avatar_url` is the picture beside this message's name, and embeds can name pictures too. The server fetches each one once and stores it encrypted for the channel, so the site it comes from sees the server and never who reads the message.

A message can have 6 pictures of up to 2 MB each: PNG, JPEG, GIF or WebP. Where an embed's picture couldn't be fetched there is a link to it. If a picture doesn't show:

- The server may not know its public address. Whoever runs it sets that in the web panel, where pictures can also be turned off.
- Addresses that redirect to another aren't followed. GitHub's profile picture links do that.
- The picture has to be on the internet, not on your own network.

## The WEBHOOK tag

Messages from a webhook have the tag **WEBHOOK** beside the name. The app adds it from who really posted the message, so a webhook that calls itself by a member's name still has the tag, and nobody can take it off.

## "Waiting for the channel's key"

Messages in a channel are encrypted, and the server needs the channel's key before a webhook can post there. It gets the key from the app of someone who can see the channel. If a webhook is waiting, someone with an up-to-date app has to come online. Until then its posts are refused.

## What the server can read

Normally the server can't read a channel's messages. A webhook's messages reach the server unencrypted, and the server encrypts them itself with the channel's key. So **the server, and whoever runs it, can read the messages in a channel that has a webhook**, including those people write. If a channel must stay private from the server, don't make a webhook there.

After a channel's last webhook is deleted or moved away, the server asks for a new key at once, and the app of someone who is online makes one that the server doesn't have. If nobody's could, the next message anyone sends does. Until then the channel's header says that the server can still read it. The server could still read what was written while it had the old one.

## Changing and deleting

**Integrations** lists the webhooks of the channels you can see, with who made each one and when it was last used. The pencil renames a webhook or moves it to another channel; its address stays the same. The bin deletes it. Messages it posted stay.

A webhook keeps working after the person who made it leaves the server or loses the permission. Delete it, or give it a new address, if they shouldn't be able to post any more.

## Older apps and the phone app

Messages from webhooks can be read in Invid Desktop 1.19.0 and later. Older versions and the phone app can't read them yet.
