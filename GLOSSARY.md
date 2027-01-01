# Invid Desktop

The desktop client for Invid.au: sign-in, direct messages, friends and notifications, kept running in the system tray, and connections to self-hosted voice servers for voice, text chat and screen sharing.

## Language

### Presence

**Presence**:
What other people see about whether a person is reachable right now: **Online**, **Idle** or **Offline**. It follows the person at the computer, never the state of the app's window.
_Avoid_: Status, availability

**Online**:
The **Presence** of a signed-in person who has been **Active** within the **Idle period**, whether the window is open, minimised or in the tray.
_Avoid_: Active (as a presence value), available

**Idle**:
The **Presence** of a signed-in person whose app is still running but who has not been **Active** for the **Idle period**.
_Avoid_: Away (on a **Voice server**, Away is the state a member sets, or is put in when idle, as other members there see it), AFK

**Offline**:
The **Presence** of a person with no running, signed-in app: they quit, signed out, or the computer is asleep or off.
_Avoid_: Invisible, disconnected

**Active**:
A person is active when they are using the computer at all: keyboard or mouse input anywhere, in any program. The app reads it from the system on Windows and in an X11 session on Linux; where it can't (a Wayland session), only input in the app's window counts.
_Avoid_: At the keyboard, focused, in the app

**Idle period**:
How long a person may go without being **Active** before their **Presence** turns **Idle**. The platform sets it, and it is the same on web, mobile and desktop.
_Avoid_: Timeout, away timer

### Voice

**Voice server**:
A server someone hosts themselves that people connect to from the app to talk, chat and share screens. It is not run by Invid.au.
_Avoid_: TeamSpeak server, voice chat, room

**Connection**:
The app's link to one **Voice server**. Several are open at once, one for each **Bookmark** that **Stays connected**, and voice is on one of them at a time: joining a voice **Channel** on another server leaves the one before. It lasts until the person disconnects, is removed, or quits. A **Connection** that drops is won back automatically, so it survives a loss; it ends when the person is kicked or banned, replaced by another window of the same **Device**, or, for one the person opened themselves, reconnecting is given up.
_Avoid_: Session, call

**Stay connected**:
A **Bookmark**'s switch that has the app keep a **Connection** to its server whenever it is running. On for every bookmark until turned off, and kept on this computer only. A server that wants its password and has no **Saved password**, or whose certificate the person hasn't confirmed, waits for them with a mark in the **Server rail**.
_Avoid_: Connect on startup (an older mark, which only says where a launch goes), auto-connect

**Saved password**:
A **Voice server**'s password that the person had the app keep, so that it connects without asking. Off for every **Bookmark** until turned on. Encrypted, on this computer only, for one account and one server's identity; never synced or shown.
_Avoid_: Remembered password, stored login

**Channel**:
A named place on a **Voice server** where people talk, with its own text chat. A connected person sits in one channel or in none. Where the difference matters it is called a voice channel, as opposed to a **Text channel**.
_Avoid_: Room, lobby

**Text channel**:
A named place on a **Voice server** for text chat, attachments and files only. Nobody sits in it or talks in it, and it is never the **Default channel**.
_Avoid_: Chat room, text-only channel

**Category**:
A named, collapsible heading with an icon (or, with the `category.image` **Feature**, a picture set in the server's panel) that groups **Channels** in a **Voice server**'s channel list. The server keeps it, so everyone sees the same ones. A channel is in at most one. Needs the `categories` **Feature**.
_Avoid_: Folder, group, section

**Description**:
The longer text of a **Channel**, shown in **Channel info**, where web links open in the browser and picture links load only on request. Not the topic, which is the short line under the channel's name. Needs the `channel.description` **Feature**.
_Avoid_: About, summary

**User limit**:
The most people a voice **Channel** holds at once. A full channel refuses newcomers, except people who may manage channels, such as **Admins**, and people moved in by someone who may move people. Needs the `channel.limit` **Feature**.
_Avoid_: Capacity, slots, max users (that is the whole server's size)

**Channel password**:
A password a voice **Channel** asks for before letting someone in. People who may manage channels, people already inside and people moved in by someone who may move people don't need it. The app keeps it in memory only, to go back in after a lost **Connection**, and never shows what it is. Never on a **Text channel**, the **Default channel** or the **AFK channel**. Needs the `channel.password` **Feature**.
_Avoid_: Channel key, PIN, lock (a locked channel is one you may not join at all)

**Channel info**:
The panel beside a **Channel**'s chat with its details and **Description**.
_Avoid_: Channel details, channel settings (that is the dialog an **Admin** edits it in)

**Formatting**:
The marks a person types around words in a **Channel**'s chat to draw them bold, italic, underlined, struck through, as code, as a quote or as a **Spoiler**, as Discord reads them. A message is stored and sent exactly as typed, so the website, direct messages and older apps show the marks.
_Avoid_: Markdown (only these marks are read), rich text

**Spoiler**:
Words in a channel message between `||` marks, drawn as a solid block until the person clicks them, and as "[spoiler]" wherever a message's text is shown plainly: replies, pins, search results and notifications.
_Avoid_: Hidden text, blur

**Link preview**:
A card under a channel message that has a link: the linked page's site, title, a few lines of its description and its picture. The sender's app makes it as they type, fetching the page itself, and it goes sealed with the message, so the people who read the message never contact the linked site. The sender can send without it, or remove it later; anyone can turn **Link previews** off in Settings, which also hides other people's. On a link a provider's player can play, it has **Play**, which plays it there in the **Personal player**; only pressing that contacts the site. Needs the `link.preview` **Feature** to send one.
_Avoid_: Embed, unfurl, link card

**Webhook**:
A secret address on a **Voice server** that an outside service, such as GitHub or Grafana, posts to, so that its messages appear in one **Channel**'s chat. It belongs to that channel. It isn't a person: it can't read anything, has no profile, and isn't among the **Members**. Each message may give itself another name and picture, so one webhook can show under several names. Needs the `webhook` **Feature**.
_Avoid_: Integration (the part of **Server settings** they are made in), hook, bot (that reads and answers)

**Bot**:
A program that takes part in one **Voice server** as a member of its own, reading and posting messages with keys it holds itself. Made for that server by someone who may manage it. Unlike a **Webhook** it can read the channels its roles let it view. It is among the **Members** and can have roles and be mentioned, but it has no Invid account, signs in with a token, and never joins voice. Needs the `bot` **Feature**.
_Avoid_: App, integration, user, robot

**Command**:
Something a **Bot** can be asked for by name, such as `/roll`, with options that each take one kind of value. Using one sends a message everyone in the **Channel** sees, whose signed record tells the bot what was chosen. The same words typed by hand are not a command. Needs the `command` **Feature** and, in that channel, the permission to use bot commands.
_Avoid_: Slash command (except where the name needs explaining), order, action

**Embed**:
The card a **Webhook**'s or **Bot**'s message carries: a coloured bar, an author, a title, a description, fields, pictures and a footer, written by whoever posts it, as Discord's embeds are. A message has up to ten. A person's message never has one: the card under a link they send is a **Link preview**, and a provider's player in a message is the **Personal player**.
_Avoid_: Link preview, attachment, rich message

**Tag**:
The small label in capitals beside a name that says it isn't a person's: WEBHOOK or BOT. The app sets it from who really wrote the message, so nobody can give it to themselves or leave it off.
_Avoid_: Badge (that is a count), role, flair

**Unread line**:
The accent line labelled New above the first message in a **Channel**'s chat that the person hadn't read when they opened it, never above their own. It stays where it was drawn as they read on, and goes when they leave the channel, send a message there, mark it read or press Escape; a reconnect never brings it back.
_Avoid_: New line, new messages bar, read marker (that is the server's record of how far each person has read)

**Members**:
The panel beside a **Channel**'s chat listing everyone the **Voice server** has seen, grouped Online, Away and Offline. Offline there means not connected to that server, which is not the platform's **Offline**. Who is in the list comes from the server's list of **Known members**; which group they are in comes only from who is connected now. Needs the `members.list` **Feature**.
_Avoid_: User List, roster, people panel

**Known member**:
Someone who has signed in to the **Voice server** at least once and is not banned, whether connected now or not. A **Known member** who is not connected is shown Offline in **Members**, with when they were last seen.
_Avoid_: Registered user, account

**Feature**:
An optional ability a **Voice server** lists by name in what it tells the app, added without a new protocol number. The app shows what a server lists and hides the rest.
_Avoid_: Capability, flag, extension

**Default channel**:
The **Channel** a person lands in when their **Connection** opens.
_Avoid_: Lobby, home channel

**AFK channel**:
The one voice **Channel** of a **Voice server** where members are moved once every one of their apps has gone without being **Active**, talking or sharing for its timeout (1 to 240 minutes, 15 to start with). Nobody can talk, share a screen or start **Watch together** in it. Never the **Default channel** and never with a **Channel password**; nobody is moved back. Only apps that tell the server about activity are ever moved, so older apps never are. Needs the `channel.afk` **Feature**.
_Avoid_: Idle channel, away channel (Away is a member's own state)

**Source**:
The screen or window a person shares. Picked in the app on Windows, or by the system's picker where the app can't list them.
_Avoid_: Display, monitor, capture target

**Viewers**:
The people watching a screen share now, in the sharer's **Channel**, each counted once however many **Devices** they watch on. Shown as "3 watching" on the share, its card and to the sharer, and as an eye and a number in the channel list and picture-in-picture. Hovering the count on the share or in the channel list gives their names. Needs the `share.viewers` **Feature**.
_Avoid_: Audience, spectators, watchers

**Picture-in-picture**:
A screen share in its own small window, apart from the app's window, so it can be watched over other apps. The share stays watched, and so counted among the **Viewers**. On Windows it stays above other windows.
_Avoid_: Mini player, overlay (popping a share out is how it gets there)

**Nickname**:
What a person is called on one **Voice server**, shown there in place of their account name. Set by themselves, or by someone with the permission and a higher role. The account name stays the same everywhere, and finds the person too.
_Avoid_: Display name, alias, username (that is the account name)

**Custom status**:
A short text, an emoji or both that a person sets to show by their name on **Voice servers**, until they clear it or its time passes. Separate from **Presence** and from being away, which has a message of its own.
_Avoid_: Away message, activity, presence

**Overlay**:
The list of who is in the person's voice **Channel**, and who of them is talking, **Muted** or **Deafened**, drawn over other windows such as a game. Clicks go through it. It shows only while it is turned on in Settings and the person is in a voice channel, and never over a game in exclusive full screen.
_Avoid_: HUD, widget, picture-in-picture (that is a screen share in its own window)

**Recording**:
A sound file a person makes of the voice **Channel** they are in, with their own microphone in it, kept on their computer only. Everyone in the channel is shown that it runs, and the **Voice server** ends it when that can't be so. Needs a permission and the `voice.record` **Feature**.
_Avoid_: Capture, clip, voice message (that is recorded to be sent in chat)

**Priority speaker**:
A person whose voice turns everyone else in the voice **Channel** down while they hold a key and talk. Each listener's app does the turning down, and a listener may turn that off. Needs a permission and the `voice.priority` **Feature**.
_Avoid_: Broadcaster, announcer, priority mode

**Whisper**:
Speech to chosen people on a **Voice server** while a key is held, whatever voice **Channel** they are in. The speaker's own channel doesn't hear it. The people it is for are its targets; each is shown who whispers to them, and can turn whispers off. Needs a permission and the `voice.whisper` **Feature**.
_Avoid_: Private call, direct talk, poke (that is a note, not speech)

**Whisper list**:
Whom one whisper key is for on one **Voice server**: people by name, everyone with a role, or everyone in a channel. Kept on this computer with the hotkeys; other people don't see it.
_Avoid_: Group, whisper group, contact list

**Voice pass**:
A short-lived statement from Invid.au of who a person is, made out to one **Voice server**. It is how the server knows the person's name without ever seeing their Invid session.
_Avoid_: Token, ticket, login

**Fingerprint**:
The short identity of a **Voice server** whose certificate no public authority vouches for, such as a self-signed one, whether the server is addressed by domain or by IP address. The person confirms it the first time they connect, and the app holds the server to it afterwards.
_Avoid_: Certificate, key, hash

**Invite link**:
A link that lets people join a **Voice server** without typing its address, checking its **Fingerprint** or knowing its password. The one people share is short, `https://voice.invid.au/invite/<code>`, and stands for a direct link (`invid://`) that the Invid website keeps. It may lead to one **Channel**, and works until it expires, reaches its maximum uses or is revoked. Making one needs a permission and the `invite` **Feature**; what the server keeps behind the link is the invite.
_Avoid_: Join link, server link, invite code; short link, unless set against the direct one

**Bookmark**:
A **Voice server** the person keeps so they can return in one click, with its name and address. Up to 20; the name and address sync between one account's devices. Bookmarks sit in **Bookmark folders** or loose below them, and each **Stays connected** unless that is turned off.
_Avoid_: Saved server, favourite

**Bookmark folder**:
A named group of **Bookmarks**, one level deep, kept on this computer only along with their order and each bookmark's default channel.
_Avoid_: Group, category (a category groups **Channels**)

**Server icon**:
The picture a **Voice server** has for itself, shown in place of its initials on the **Server rail** and wherever else the app draws the server. Set by people who may manage the server, in the app or the server's panel, and the same for everyone. The app keeps each **Bookmark**'s last one on this computer, so it shows without a **Connection**. Needs the `server.icon` **Feature**.
_Avoid_: Logo, avatar (that is a person's picture), server picture

**Server rail**:
The column down the left of the window, in both modes, with Messages, **All servers**, a button for each **Bookmark** in its folders' order, and one to add a server or folder. Each server's button has marks for its unread mentions, its other unread messages and its **Connection**, and a sign on the one voice is on. Clicking a server shows it and changes no **Connection**. Only shown while signed in.
_Avoid_: Server list, dock, sidebar (that is the column with a server's **Channels**)

**All servers**:
The page with every **Bookmark** in its folder: how many people are online and which voice **Channels** there are. A connected server's row is live. While the page is on screen the app asks the others for their count, and shows their channels as they were at the last visit.
_Avoid_: Server browser, directory (it lists only the person's own bookmarks)

**Server settings**:
The page where the people who run a **Voice server** manage it from the app: its name, icon and default name colour, roles, invites, bans, and redeeming a **Privilege key**. It is about the server whose menu opened it, whichever one voice is on, and each section shows only to people who can use it. What only the server's owner sets is in the server's web panel.
_Avoid_: Server admin, admin panel (the web panel is the server's own), Settings (those are the app's)

**Watch together**:
A YouTube, SoundCloud or Twitch link played in step for the people in a voice **Channel** who join it, each in the provider's own player. Twitch needs a **Voice server** with that **Feature**, and an app that plays it for everyone watching; a live channel is only played and paused together, as it has no position. One person at a time is in control of play, pause, seeking and the queue; they can hand control to another viewer, and it passes to the earliest viewer when they leave. Only the queue and where playback is are shared, through the **Voice server**, and nothing of it is stored.
_Avoid_: Watch party, stream (a stream is a screen share), listen along

**Personal player**:
The provider's own player in a message of a **Channel**'s chat, where the card's picture was, after a person presses **Play** on its link, for them alone: YouTube, SoundCloud, Twitch, Kick, or a preview from Spotify. Nothing of it goes to the **Voice server** and nobody else sees it, so it needs no **Feature**. There is one player: **Play** on another link moves it there, and joining **Watch together** ends it. Once its message is out of sight it plays on, with a bar above the message box. On Linux it is a window of its own, and the message says so. In the app it is called "the player".
_Avoid_: Embed, embedded player, media player, mini player

**Admin**:
A person who may manage a **Voice server** from the app: its **Channels**, and moving, muting, kicking and banning people. The top role: it holds every permission.
_Avoid_: Moderator, owner, operator

**Privilege key**:
A code from a **Voice server**'s owner that makes whoever enters it an **Admin**, once.
_Avoid_: Token, admin password, invite

**Server mute**:
An **Admin** stopping a person from being heard on a **Voice server**. Distinct from **Muted**, which a person does to themselves.
_Avoid_: Silence, gag

**Muted**:
A person has closed their own microphone.

**Deafened**:
A person has chosen to hear nothing from their **Channel**; they are not heard either.
_Avoid_: Speakers off, sound muted

### End-to-end encryption

**Device**:
One install of the app as it is known to a **Voice server**, with its own keys. A person may have several. Each one receives keys separately and can be removed on its own.
_Avoid_: Client, install, session

**Account device**:
One install of an Invid app, on a computer or a phone, signed in to a person's Invid.au account. It has a name only that person sees, and it can be signed out from any of the others. It is not the **Device** a **Voice server** knows, which has keys and no name. In the interface it is called a "device".
_Avoid_: Session, client, login

**Epoch**:
One numbered generation of the keys for a **Channel**'s voice or text. A new epoch begins when the people who may read change, and on a regular schedule. Messages stay tied to the epoch they were written in.
_Avoid_: Key version, generation, session key

**History device**:
A **Device** that belongs to a **Voice server** itself. The server's operator may turn it on so that newcomers can read older text history without waiting for a member. While it is on, that operator can read the server's text history.
_Avoid_: Server key, escrow, backup device

**Webhook device**:
The server's own **Device** that seals and signs what **Webhooks** post. It is given the newest text key of each **Channel** with a webhook, so the server can read what is said there under it, and of nothing else. The app pins it on first sight and accepts no other for that server.
_Avoid_: Bot device, server key

**Not encrypted**:
The label on a message or file from before a **Voice server** encrypted end to end. Nothing new is ever sent this way.
_Avoid_: Plain, insecure, legacy

**Connection pane**:
The card that fills Voice mode's main area while the **Voice server** on screen is connecting, reconnecting or has ended its **Connection**, with the reason and what to do next. An ended **Connection** stays on it until the person closes it.
_Avoid_: Disconnect notice, toast

**Server log**:
The running account of what happens on a **Voice server** while a person is connected: people connecting, leaving and moving, admin actions, file changes, and changed **Devices**. It says how each person went (disconnected, lost connection, left the server, kicked or banned and by whom) when the server tells it, and its own lines cover the server closing or restarting and this **Connection** dropping and reconnecting. A reconnect to the same server carries the log on; connecting again by hand starts a new one. It lasts for the connection, unless the person has their app keep it on their computer (**Server Log Settings**): then earlier connections' lines stand above this one's. Its new count on the channel header counts nothing while the log is open or its feed is muted.
_Avoid_: Activity feed, audit log, history
