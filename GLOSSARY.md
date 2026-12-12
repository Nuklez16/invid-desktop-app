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
