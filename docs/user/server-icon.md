# Server icons

A voice server can have its own icon. It takes the place of the server's initials on the rail at the left of the window, in All servers, in Manage bookmarks and on the server's own page while it isn't connected.

## Changing it

You need the **Manage the server** permission (`server.manage`), which admins have, and the server needs Voice Server 1.10.0 or later. Without either, there is no **Server icon** to change.

In the app:

1. Right-click the server in the rail, or open the menu at the top of its channel list, and choose **Server settings**. The server has to be connected. The icon is under **Overview**, in [Server settings](server-settings.md).
2. Press **Choose picture…**. You see the picture as the rail will show it.
3. Press **Save**.

To go back to the initials, press **Remove**, then **Save**.

The server's owner can also change the icon in the server's web panel.

Everyone who connects to the server sees the icon. People who are connected see a change right away.

## Sizes and ideal settings

| | |
| --- | --- |
| Shape | Square. The app cuts any other shape to its middle |
| Size | 512 × 512 pixels works best. Use at least 128 × 128 |
| File type | PNG, JPEG or WebP |
| File size | Up to 256 KB |

The icon is small on screen: 44 pixels a side on the rail, 40 in All servers and between 28 and 56 elsewhere, always with rounded corners. The larger size keeps it sharp on high-resolution screens and with a larger interface size.

- Keep the subject in the middle with some space around it, so the rounded corners don't cut it. On the page of a server that is connecting or was lost, the icon is a circle.
- Avoid small text and thin lines. They can't be made out at 44 pixels.
- Use PNG for flat art, logos and transparency. The app's dark background shows through transparent parts, so dark art on a transparent background is hard to see.
- Use JPEG or WebP for photos. They make smaller files.

If the picture isn't square or is larger than 512 × 512, the app cuts it to its middle and makes it smaller before sending it. The file you choose still has to be 256 KB or less.

## While you're not connected

The app keeps a copy of each bookmarked server's last icon on this computer, so the rail shows it when the server is offline, waits for its password or has **Stay connected** off. The app gets the icon only from servers you're connected to. The copy is replaced when the icon changes, and deleted when the server removes its icon or you remove the bookmark. It doesn't sync to your other devices.
