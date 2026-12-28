# Your voice servers

Invid Desktop stays connected to all the voice servers you've bookmarked, so you see who is in voice, new messages and mentions on each of them without opening it. You can talk on one server at a time.

## The rail

While you're signed in, a column down the left of the window has, from the top:

- **Messages**, with how many conversations are unread
- **All servers**, a page with every server you've bookmarked
- a button for each server, in the order of your bookmarks, with a line between folders
- **+**, to connect to a server, make a folder or manage your bookmarks

A server's button shows the server's own [icon](server-icon.md), or its initials if it has none.

Click a server to look at it. That never connects, disconnects or moves you in voice.

The marks on a server's button:

| Mark | Meaning |
| --- | --- |
| A red number, top right | Unread messages that mention you |
| A small white mark at the window's edge | Unread messages. Channels and servers you muted don't count |
| Green sound bars | You're in voice on this server |
| Green dot | Connected |
| Amber dot | Connecting or reconnecting, or the server needs something from you: its password, or for you to check its certificate |
| Grey dot | Waiting for your internet connection |
| Red dot | The connection is over: it was lost for good, or you were removed |
| No mark | Not connected |

Point at the button to read which it is.

## Staying connected

**Stay connected** is on for every bookmark. The app then connects to the server whenever it's running, and connects again if the connection drops.

To turn it off, right-click the server in the rail and choose **Stay connected**, or use the switch in **Manage bookmarks…**. If you're in voice there, the app disconnects once you leave voice. The setting is kept on this computer.

**Disconnect from this server**, in the same menu, closes one connection until you connect again or the app is next opened. It isn't there while you're in voice on that server: leave voice first, in the bar at the bottom.

After you open the app, a server with a password waits for you to enter it, unless you saved the password (see below) or joined with an invite link that still works. A server whose certificate you haven't confirmed, or whose certificate changed, also waits for you. Press **Enter password** or **Check certificate** in its menu.

### Saving a server's password

Tick **Save password on this computer** when you enter a server's password, or turn on **Save password** for the server in **Manage bookmarks…**. The app then connects without asking. It's off until you turn it on, for each server.

- The password is encrypted and kept on this computer only. It never syncs to your other devices, and the app never shows it again.
- The app sends it only to the server you saved it for, after checking the server's certificate as always. Another server at the same address doesn't get it.
- If you tick the box, the password is saved once the server has accepted it.
- If the server stops accepting it, the server waits for you with **Enter password**. The app stops sending the old password until you replace it or open the app again.
- Signing out keeps the saved password, for the next time you sign in with the same account on this computer.

To delete it, turn **Save password** off or press **Remove**. It's also deleted when you remove the bookmark, change its address, leave the server or forget its identity.

With many bookmarks it can take a minute or two after the app opens until all of them are connected.

## Voice on one server

Joining a voice channel leaves the one you were in, also when it is on another server. The app says so before you join: "You'll leave Lobby on Invid Comms."

While you look at another server, All servers or Messages, the bar at the bottom shows which server you're in voice on. Press it to go back there.

## A server you're not connected to

The app shows its voice channels from your last visit. Click one and press **Join**, or press **Connect** to connect without choosing a channel. If the server asks for its password or shows a new certificate first, the app still joins the channel you chose.

## All servers

Each row shows how many people are online. For a server you're connected to, the row also has their pictures, and opens to show who is in which voice channel now. For the others it opens to the voice channels from your last visit.

You can search for servers and channels (Ctrl+F), or show only one folder or only the servers with people online.

## What a server learns

A server you're connected to shows you as online to its members, and counts you towards its size, for as long as the app runs. Turn **Stay connected** off for servers where you don't want that.

The app asks a server you're not connected to only how many people are online. It does this about once a minute while All servers is on screen and the app's window is in front, and once when you open the server. The server sees your IP address then, but not who you are. The app stops when you leave the page and doesn't keep the answers. It never accepts a certificate this way.
