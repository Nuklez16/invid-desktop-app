# Invite links

An invite link lets someone join your voice server by clicking it. They don't need to type the address, compare the fingerprint or know the server's password. The voice server needs a version that has invites; on an older one the app doesn't offer them.

## Making a link

You need the **Create invites** permission, which only Admins have to start with. Choose **Invite people…** in one of these places:

- the server menu, at the top of the channel list
- the right-click menu of a voice or text channel, which picks that channel for you
- the menu of the server's bookmark, while you're connected to it

Then set:

- **Channel to open**: where people land when they join. With **None** they land where everyone does.
- **Expires after**: from 1 hour to 30 days, or **Never**.
- **Maximum uses**: how many different people can join with it, from 1 to 100, or **No limit**.

Press **Create link**, then **Copy**, and send it to the people you want to invite.

The link uses the address you're connected with. If that is an address on your own network, such as 192.168.1.20, the app warns you: people elsewhere can't use it. Connect with the server's public address first.

## Joining with a link

Click the link, or paste it where you would type a server's address.

When you click a link, or another program opens one, the app first asks **Open this invite?** and shows the address and port the link leads to. It connects to nothing until you press **Continue**; **Cancel** drops the link. A link you paste yourself skips this step.

The app then asks the server who it is, shows its name, its address and how many people are online, and joins only when you press **Join**. If you're connected to another server, joining leaves it.

If you already have the server saved, there is nothing to join: **Open server** (or pasting the link) opens it as its bookmark does. That uses up nothing on the invite, and it doesn't matter whether the invite still works. The app recognises the server by the address in the link and the identity saved with the bookmark. If you saved it under another address, the app has to ask the server who it is first. The link's invite is only used if the server would otherwise ask you for its password.

If you're signed out, a link you click waits until you sign in. Only the last link you opened is kept.

The server is added to your bookmarks, and stays there until you remove it, whatever happens to the invite. If it has a password, or is given one later, the app keeps the invite and uses it whenever you connect again. Once the invite has expired, been revoked or stopped working, the app says so and asks for the password. A server without a password just lets you in.

The app checks that it has reached the right server by the certificate named in the link. A certificate from a public authority, such as Let's Encrypt, is replaced every few weeks, so the app also accepts a newer one if a public authority confirms it for the address in the link. Links to such a server keep working.

With any other certificate the app refuses to join and doesn't offer to trust it. A server that makes its own certificate shows a different one after it is reinstalled: ask for a new link, from someone you know. The app also refuses if you saved this server with a certificate of its own and it now shows another.

## Managing invites

The same dialog lists the invites with who made them, how often they were used and when they expire. You see your own; people with the **Manage the server** permission see everyone's, and those made in the server's web panel. The web panel can also change when an invite expires and how often it can be used.

A link keeps working after the person who made it leaves the server, until it expires or is revoked. It stops working while they are banned or may no longer create invites. Then the list says **Not working** with the reason, and there is no link to copy. It works again once that changes, so revoke it if it shouldn't.

**Revoke** stops a link at once. People who joined with it stay on the server, but if it has a password they need it to connect again.

## What a link contains

- the server's address
- the fingerprint of its certificate, so the app knows it has reached the right server
- a random token, which is the invite itself

Anyone who has the link can join until it expires, runs out of uses, is revoked or stops working because of its maker, so share it only with the people you want there. A ban still applies: a link doesn't let a banned person back in.

## Good to know

- On Windows, and on Linux with the .deb or .rpm package, links open in Invid by themselves.
- An AppImage only opens links once it is integrated into your desktop, for example with AppImageLauncher. Until then, copy the link and paste it as the server's address.
- Some apps don't make `invid://` links clickable. Copy and paste works there too.
