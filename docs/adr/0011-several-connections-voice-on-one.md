# Stay connected to several voice servers, with voice on one

The app had one Connection at a time: opening a server closed the last one, and everything on the others (who was in voice, messages, mentions) was unseen until the person went back. People who are on several servers want them as in Discord, always there. The owner chose real Connections over showing an online count and the channels as they were at the last visit.

## Decision

**A Connection per bookmark, all open at once.** Each is what the single one was: its own sign-in, QUIC connection, encryption and view. The voice server is not changed and sees an ordinary app.

**Voice is on one server at a time.** The latest join wins: once it succeeds, the channel on any other server is left. The core sees to that, not the interface, so no way of joining can leave two microphones open. A Connection that was lost and comes back returns to its channel only if nobody joined another meanwhile.

**A slot per server.** Two sessions to one server never overlap, because the server would take the second for the same device connecting again and end the first. That was one lock for the whole app and is now one per address. Signing in or out and quitting end all sessions, since they belong to the account.

**Sign-ins queue.** Each needs a voice pass, and the website gives an account 20 a minute over all its devices. Two sign-ins run at once, with at most 12 passes a minute for the background and 16 in all, and one that a person waits for goes first. Before a background sign-in takes its turn the server is asked who it is, so one that is down, not trusted or wants a password costs neither a turn nor a pass.

**In the background nothing asks.** A Connection the app opens by itself joins no channel and opens no sound device. Where it needs the server's password, or trust in a certificate, it ends with an error that says which, for a mark beside the server. Anything that may pass is tried again for as long as the app runs, ever less often.

**"Stay connected" is on for every bookmark**, and can be turned off for each. It is kept in the file with the folders and order, on this computer: the bookmark record refuses fields it doesn't know, so an older version could not read a list with one more. Only the bookmarks switched off are written, so an installation from before has them all on. The older "connect on startup" mark is still read, kept to one bookmark and synced with as before. It limits nothing now; it only says where a launch goes when there is no place to go back to.

**A server password is kept only if the person asks.** "Save password" is off for each bookmark until turned on. A saved one is sealed on this computer, apart from the bookmarks so that it never syncs, and bound to the account and the server's identity; it is sent only after the certificate is checked, and not again in that run once refused. A server with a password connects by itself only with that or a kept invite. Otherwise it waits for the person after each launch, and wins its Connection back by itself while the app runs.

## Considered options

- **Ask servers for a summary now and then**, without connecting. Cheaper, but it shows no messages and mentions, and servers tell strangers only how many are online.
- **One QUIC endpoint for all Connections.** It would save a socket each. The tickets, certificates and keep-alives are per server anyway, and a fault in one would reach the others.
- **Let the interface keep voice on one server.** Then every way of joining, and every reconnect, has to remember to.

## Consequences

- Every server a person has bookmarked sees them online for as long as the app runs, and counts them towards its size. Turning "Stay connected" off is the way out.
- Twenty idle Connections cost little: about half a percent of one core, one UDP packet a second per server (keep-alives and answers, both ends together), two changes of view a second over all of them, 25 more threads and 10 MB. Nothing is merged or slowed down for the background. The core has two worker threads instead of one, so a busy server does not hold up the one with voice; the idle cost does not need it.
- More than 12 bookmarks take over a minute to all connect after a launch or a lost network.
- A bookmark removed on another device stays while it is connected here, which can now be for as long as the app runs, unless the app lets go of it (`Discovery::removed_elsewhere`).
- An older version of the app that rearranges bookmarks drops the switches, and everything is on again.
