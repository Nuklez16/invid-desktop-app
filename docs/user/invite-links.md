# Invite links

An invite link, such as `https://voice.invid.au/invite/hT7kQm4x`, lets someone join your voice server by clicking it. They don't need to type the address, compare the fingerprint or know the server's password. The voice server needs a version that has invites; on an older one the app doesn't offer them.

## Making a link

You need the **Create invites** permission, which only Admins have to start with. Choose **Invite people…** in one of these places:

- the server menu: press the server's name at the top of the channel list
- the right-click menu of a voice or text channel, which picks that channel for you
- the same menu on the server's button in the rail, its row in **All servers** or its bookmark, while you're connected to it

Then set:

- **Channel to open**: where people land when they join. With **None** they land where everyone does.
- **Expires after**: from 1 hour to 30 days, or **Never**.
- **Maximum uses**: how many different people can join with it, from 1 to 100, or **No limit**.

Press **Create link**, then **Copy**, and send it to the people you want to invite.

The app gets the link from the Invid website, so making one needs a connection to it. If the website can't be reached, the app says so and gives you the **direct link** instead: a longer one that starts with `invid://`. **Copy direct link** gives you that one at any time. See [Short and direct links](#short-and-direct-links).

The link uses the address the server's owner has set for it: its **Public address**, or the domain its certificate is for. You can then invite people from elsewhere even while you're connected over your own network.

If the owner has set neither, or on an older voice server, the link uses the address you're connected with. If that is an address on your own network, such as 192.168.1.20 or `nas.local`, people elsewhere can't use it, and the app says so. Connect with the server's public address first to invite them, or ask the owner to set one.

For such an address the app doesn't ask the website for a short link. It shows the direct link, and the website isn't told about your server. **Get a short link anyway** asks for one: it gives the website the address, the certificate's fingerprint and the invite, and still only works on your network. The app goes by how the address is written, so it can't tell that a public name leads to a private address.

## Joining with a link

The link opens a page in the browser that shows the server's address, with an **Open in Invid** button. Press it, or paste the link in the app where you would type a server's address. A direct link opens the app without the page.

When a page or another program opens a link, the app first asks **Open this invite?** and shows the address and port the link leads to. It connects to nothing until you press **Continue**; **Cancel** drops the link. A link you paste yourself skips this step: for a short link the app asks the Invid website which server it leads to, and then goes on as below.

The app then asks the server who it is, shows its name, its address and how many people are online, and joins only when you press **Join**. You stay connected to your other servers. If the invite leads to a voice channel, joining it leaves the one you're in on another server.

If you already have the server saved, there is nothing to join: **Open server** (or pasting the link) opens it as its bookmark does and takes you to the invite's channel. If you're a member of the server, that uses up nothing on the invite. An invite that no longer works still opens the server, but not the channel. The app recognises the server by the address in the link and the identity saved with the bookmark. If you saved it under another address, the app has to ask the server who it is first. If you're connected to the server already, the link takes you to the invite's channel too, and the app asks first if that means leaving voice on another server. An older voice server doesn't tell the app which channel that is; there the link only shows the server.

A server that counts a use for members too doesn't take you to the channel: there the app uses the invite only if the server would otherwise ask you for its password, or if you joined with this same invite. The app says so before it opens the server if it has asked it already.

If you're signed out, a link you click waits until you sign in. Only the last link you opened is kept.

The server is added to your bookmarks, and stays there until you remove it, whatever happens to the invite. If it has a password, or is given one later, the app keeps the invite and uses it whenever you connect again. Once the invite has expired, been revoked or stopped working, the app says so and asks for the password. A server without a password just lets you in.

The server doesn't say whether an invite it refuses is over or only paused, for example while its maker is banned. So the app keeps it and tries it again at most once a day, or as soon as you open its link again. If the server takes it, you no longer need the password. The app forgets an invite that is still refused 30 days after the first time, and when you remove the server. Entering the password doesn't change this.

If you open a new link while the app still has an older invite for that server that no longer works, the new one is used at once and kept in its place. An older invite that still works is the one the app keeps. The app asks for the password only if the server takes neither.

The app checks that it has reached the right server by the certificate named in the link. A certificate from a public authority, such as Let's Encrypt, is replaced every few weeks, so the app also accepts a newer one if a public authority confirms it for the address in the link. Links to such a server keep working.

With any other certificate the app refuses to join and doesn't offer to trust it. A server that makes its own certificate shows a different one after it is reinstalled: ask for a new link, from someone you know. The app also refuses if you saved this server with a certificate of its own and it now shows another.

## Managing invites

The invites are listed under **Invites** in [Server settings](server-settings.md), with who made them, how often they were used and when they expire. **Manage invites** in the **Invite people…** dialog takes you there. If you can create invites but don't have Server settings, the dialog lists them itself. You see your own; people with the **Manage the server** permission see everyone's, and those made in the server's web panel. The web panel can also change when an invite expires and how often it can be used.

A link keeps working after the person who made it leaves the server, until it expires or is revoked. It stops working while they are banned or may no longer create invites. Then the list says **Not working** with the reason, and there is no link to copy. It works again once that changes, so revoke it if it shouldn't.

Each working invite has two buttons, for copying its invite link and its direct link. For a link that only works on your own network, the first copies the direct link, and the second is **Get a short link anyway**. An invite has one short link for each address, however often you copy it.

**Revoke** stops a link at once. The app also takes the short link off the website if it made that link. People who joined with it stay on the server, but if it has a password they need it to connect again.

## Short and direct links

The short link is an address on the Invid website, which keeps what the direct link contains: the server's address, its certificate's fingerprint and the invite. The website forgets it when the invite expires, or, for one that never expires, 90 days after the link was last opened or copied. So:

- the website knows the address of each server that short links were made for, and who asks for a link can be told only by network address
- someone who broke into the website could join those servers with invites that still work, as anyone with the link can

A direct link leaves the website out. Use it if you'd rather not have that, or for a server that isn't connected to the internet.

Only links that start with `https://voice.invid.au/invite/` are invite links. The app never looks one up anywhere else.

## What a direct link contains

- the server's address
- the fingerprint of its certificate, so the app knows it has reached the right server
- a random token, which is the invite itself

Anyone who has the link can join until it expires, runs out of uses, is revoked or stops working because of its maker, so share it only with the people you want there. A ban still applies: a link doesn't let a banned person back in.

## Good to know

- On Windows, and on Linux with the .deb or .rpm package, links open in Invid by themselves.
- An AppImage only opens links once it is integrated into your desktop, for example with AppImageLauncher. Until then, copy the link and paste it as the server's address.
- Some apps don't make direct links clickable. Use the short one there, or copy and paste.
