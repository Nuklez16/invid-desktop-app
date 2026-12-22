# The AFK channel

A voice server can have one AFK channel. If you sit in a voice channel without using your computer for a while, the server moves you there, so the channel you left shows who is really around. Nobody can talk, share a screen or start Watch together in the AFK channel. Its chat works as usual.

The AFK channel has a moon beside its name in the channel list. Its **Channel info** says how long people can be idle before they're moved, for example "AFK channel: after 15 min".

## Setting it up

You need to be able to manage channels.

- Right-click a voice channel and choose **Make AFK channel**. The server has only one; choosing another replaces it.
- To change the time, right-click the AFK channel, choose **Edit channel** and set **Move here after (minutes)**, from 1 to 240. A new AFK channel starts with the server's current time, 15 minutes unless someone changed it.
- To turn it off, right-click the AFK channel and choose **Stop using as AFK channel**. Deleting the channel turns it off too.

The default channel can't be the AFK channel, because everyone lands there when they connect, and neither can a channel with a password. The menu greys out **Make AFK channel** on those and says why.

## What counts as active

The app tells the server you're still there, at most every 30 seconds, while any of these is true:

- you've used the keyboard or mouse since the last time, in any program
- you're talking (your microphone is sending)
- you're sharing your screen

On Windows the app sees input anywhere on the computer. On Linux it does in an X11 session; under Wayland it only sees input in the Invid window, so talking or sharing is what keeps you active while you work in other programs.

You're also never moved while someone is watching your screen share, or while Watch together is playing in your channel. Joining a channel or sending a message counts as activity on the server too.

If you have the app open on more than one computer, you're only moved once all of them have been idle that long.

## Good to know

- Nobody is moved back automatically. Join your channel again when you return.
- The Server log says "*name* was moved to *channel*: away too long", and your own log says "You were moved to *channel* for being away".
- Only apps that report activity are ever moved: older Invid apps, and older servers, never move anyone. The AFK channel needs a voice server version that has it.
