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
_Avoid_: Away, AFK

**Offline**:
The **Presence** of a person with no running, signed-in app: they quit, signed out, or the computer is asleep or off.
_Avoid_: Invisible, disconnected

**Active**:
A person is active when they are using the computer at all: keyboard or mouse input anywhere, in any program.
_Avoid_: At the keyboard, focused, in the app

**Idle period**:
How long a person may go without being **Active** before their **Presence** turns **Idle**. The platform sets it, and it is the same on web, mobile and desktop.
_Avoid_: Timeout, away timer

### Voice

**Voice server**:
A server someone hosts themselves that people connect to from the app to talk, chat and share screens. It is not run by Invid.au.
_Avoid_: TeamSpeak server, voice chat, room

**Connection**:
The app's link to one **Voice server**. A person has at most one at a time, and it lasts until they disconnect, are removed, or quit.
_Avoid_: Session, call

**Channel**:
A named place on a **Voice server** where people talk, with its own text chat. A connected person sits in one channel or in none. Where the difference matters it is called a voice channel, as opposed to a **Text channel**.
_Avoid_: Room, lobby

**Text channel**:
A named place on a **Voice server** for text chat, attachments and files only. Nobody sits in it or talks in it, and it is never the **Default channel**.
_Avoid_: Chat room, text-only channel

**Default channel**:
The **Channel** a person lands in when their **Connection** opens.
_Avoid_: Lobby, home channel

**Voice pass**:
A short-lived statement from Invid.au of who a person is, made out to one **Voice server**. It is how the server knows the person's name without ever seeing their Invid session.
_Avoid_: Token, ticket, login

**Fingerprint**:
The short identity of a **Voice server** whose certificate no public authority vouches for, such as a self-signed one, whether the server is addressed by domain or by IP address. The person confirms it the first time they connect, and the app holds the server to it afterwards.
_Avoid_: Certificate, key, hash

**Saved server**:
A **Voice server** the person has connected to, kept so they can return in one click.
_Avoid_: Bookmark, favourite

**Admin**:
A person who may manage a **Voice server** from the app: its **Channels**, and moving, muting, kicking and banning people. The only role today.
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

**Security code**:
Twelve groups of five digits that sum up a person's **Devices**. Two people compare what one sees for the other with what the other sees as their own, to confirm that nobody added a device in between.
_Avoid_: Safety number, fingerprint, verification code

**Epoch**:
One numbered generation of the keys for a **Channel**'s voice or text. A new epoch begins when the people who may read change, and on a regular schedule. Messages stay tied to the epoch they were written in.
_Avoid_: Key version, generation, session key

**History device**:
A **Device** that belongs to a **Voice server** itself. The server's operator may turn it on so that newcomers can read older text history without waiting for a member. While it is on, that operator can read the server's text history.
_Avoid_: Server key, escrow, backup device

**Not encrypted**:
The label on a message or file from before a **Voice server** encrypted end to end. Nothing new is ever sent this way.
_Avoid_: Plain, insecure, legacy

**Server log**:
The running account of what happens on a **Voice server** while a person is connected: people connecting, leaving and moving, admin actions, file changes, and changed **Devices**.
_Avoid_: Activity feed, audit log, history
