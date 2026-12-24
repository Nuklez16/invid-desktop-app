# Keeping the Server log

The Server log lists what happens on a voice server while you're connected: who connects, leaves and moves, admin actions, file changes, and your own connection dropping and coming back. Open it from **⋯** (More) at the top right of a channel.

Normally it starts empty each time you connect. You can have Invid keep it on your computer and show the earlier lines next time.

## Choose how long to keep it

Open **Settings** › **Notifications** › **Server Log Settings** and choose:

| Choice | What happens |
| --- | --- |
| **Keep All time** | Lines are saved and not deleted for their age. |
| **On Connection** | Nothing is saved. The log lasts while you're connected. This is the choice until you change it. |
| **7 Days**, **14 Days**, **30 Days** | Lines are saved, and deleted once they are that old. |

The choice is for all your servers. A shorter time deletes older lines at once. Older lines are also deleted when Invid starts and every hour while it runs.

Going back to **On Connection** deletes the saved logs of all your servers. Invid asks first.

At most the newest 20,000 lines are kept for each server, also with **Keep All time**. Past that the oldest are deleted.

## Read earlier lines

Earlier lines are in the same panel, above a red line that says **Since you connected**, with a heading for each day. The filters in the panel's **⋯** menu apply to them too. A filter only hides lines; everything is still saved.

Invid can only save what happens while you're connected. What happened while you were away isn't there.

## Delete it

- **Clear saved log…** in the panel's **⋯** menu deletes what is saved for the server you're on.
- **Clear the log** only empties the panel. Saved lines are back the next time you connect.
- Removing a saved server deletes its log.
- Signing out keeps the logs. Each account on a server has its own, so another account doesn't see yours.

## Where it is

The log is on your computer only, encrypted with a key that your system's key store protects. It has what the panel shows, including names and the notes in pokes sent to you. It never says who whispered to whom.
