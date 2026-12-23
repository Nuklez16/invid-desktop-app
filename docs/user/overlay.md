# The overlay

The overlay shows who is in your voice channel over whatever else is on your screen, so you can see who is talking while you play. A green ring marks the people talking. Crossed-out icons mark anyone who is muted or deafened; a red microphone means an admin muted them.

You can't click it. Clicks go through to the game or window below, and it never takes the keyboard.

## Turn it on

Open **Settings** › **Overlay** and turn on **Show the overlay**. It appears when you join a voice channel and goes when you leave.

You can also choose:

- **Corner**: which corner of your main screen it sits in.
- **Size**: small, medium or large.
- **Opacity**: from 20% to 100%.
- **Only show people who are talking**: everyone else is left out. People stay for a second after they stop.

It shows up to 10 people, then a line such as "+3 more". Anyone talking is shown before people who aren't.

To show or hide it from the keyboard, open **Settings** › **Hotkeys**, add a hotkey and choose **Show or hide overlay**. Hotkeys work while you're connected to a server.

## Where it works

- **It shows over games that run in a window or in borderless full screen, not in exclusive full screen.** If you don't see it in a game, look for "borderless" or "windowed" in the game's display settings.
- On Linux in an X11 session, it needs a compositor, which most desktops run.
- On Linux under Wayland, it needs a desktop that lets apps keep a window above others (the "layer shell"). GNOME doesn't have it. Where the overlay can't be shown, its settings say so.

Closing Invid closes the overlay too. If Invid is only hidden in the tray, the overlay stays.
