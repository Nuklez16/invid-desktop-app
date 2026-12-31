# Server settings

The people who run a voice server manage it from one page in the app. Right-click the server in the rail, or open the menu at the top of its channel list, and choose **Server settings**. The server has to be connected.

The menu has the item if you may do at least one of these: **Manage the server**, **Manage roles**, **Ban people** or, on a server that has webhooks, **Manage webhooks**. Admins may do all of them.

The page opens over the server's channels, with its sections on the left. You only see the sections you can use. Press the cross at the top right or Esc to go back. The page also closes if you lose the connection to the server or the permissions for it. Anything you typed and didn't save is dropped when it closes.

## Overview

For people with **Manage the server**.

- **Server name**: 1 to 60 characters. Everyone sees the new name right away. Bookmarks keep the name each person gave them.
- **Server icon**: see [Server icons](server-icon.md).
- **Default name colour**: the colour of names of people whose roles have no colour. Choose the first circle to go back to the app's own text colour.

Changing the name and the name colour needs Voice Server 1.11.0 or later. On an older one the page shows the name and says the server needs updating. The owner can still change both in the server's web panel.

You can change the name and name colour up to 10 times a minute.

## Roles

For people with **Manage roles**. Create roles, choose their colour and permissions, change their order and delete them. You can only change roles below your own highest role, and only give permissions you have yourself.

To give someone a role, right-click them and choose their roles there.

## Invites

For people with **Create invites** or **Manage the server**, if they have Server settings and the server has invites. Make links and manage the ones made: see [Invite links](invite-links.md). With **Manage the server** you see everyone's, otherwise your own.

**Invite people…** in the server's menu is the quick way to make a link.

## Integrations

Other programs that work with the server. The section shows if you may manage at least one of the two parts.

- **Webhooks**, for people with **Manage webhooks**: make addresses that other programs can post messages to, and change or delete the ones made. See [Webhooks](webhooks.md).
- **Bots**, for people with **Manage the server**, on Voice Server 1.14.0 or later: make bots, give them new tokens, remove their devices and delete them. See [Bots and their commands](bot-commands.md).

## Bans

For people with **Ban people**. Who is banned, by whom and why, and **Unban** to let them connect again. To ban someone, right-click them.

## Privilege key

For people who aren't an Admin yet. A privilege key comes from the server's owner and gives you the Admin role, once.

If you don't have Server settings, **Use privilege key** is in the server's menu.

## What is somewhere else

Channels and categories are managed in the channel list, by right-clicking them. The AFK channel is set in a channel's own settings.

The server's web panel has the rest: the server's password, how many people can connect, upload limits, anti-spam, network settings and encryption.
