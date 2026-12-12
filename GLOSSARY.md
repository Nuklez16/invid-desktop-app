# Invid Desktop

The desktop messaging client for Invid.au: sign-in, direct messages, friends and notifications, kept running in the system tray.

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
A named place on a **Voice server** where people talk, with its own text chat. A connected person sits in one channel or in none.
_Avoid_: Room, lobby

**Default channel**:
The **Channel** a person lands in when their **Connection** opens.
_Avoid_: Lobby, home channel

**Voice pass**:
A short-lived statement from Invid.au of who a person is, made out to one **Voice server**. It is how the server knows the person's name without ever seeing their Invid session.
_Avoid_: Token, ticket, login

**Fingerprint**:
The short identity of a **Voice server** reached by IP address, which the person confirms the first time they connect and the app holds the server to afterwards.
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
