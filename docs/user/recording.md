# Recording a voice channel

You can record the voice channel you're in, if the server lets you. The recording has everyone you hear and your own voice, screen share sound included. Everyone in the channel is told while it runs.

## Record

1. Join a voice channel.
2. Open **⋯** (More voice options) in the voice bar and choose **Record**.
3. To stop, press **Stop** in the red strip above the voice bar, or choose **Stop recording** in the same menu.

The strip shows how long the recording has run. After you stop, **Show in folder** opens the folder with the file.

To use the keyboard, open **Settings** › **Hotkeys**, add a hotkey and choose **Start or stop recording**.

If **Record** isn't in the menu, the server doesn't have recording (it needs Voice Server 1.7.0 or later) or your roles don't allow it in this channel. Nobody but Admins may record until a role is given the **Record** permission. Nobody can record in the AFK channel.

## What others see

Everyone in the channel sees a line such as "ben is recording" at the top of the channel, and a red mark by your name in the channel list, the Members panel and the overlay. They hear a sound when it starts and stops, and the Server log keeps a line for each.

Everyone in the channel needs a version of Invid that can show this: Desktop 1.10.0 or later. If someone has an older one, Invid says who and the recording doesn't start. If someone with an older version joins while you record, the recording stops.

## What is recorded

- What you hear, at the volumes you set for each person. The overall voice volume doesn't change it. Someone you muted for yourself isn't in it.
- Your microphone as others hear it: nothing while you're muted, or while push to talk is up.
- While you're deafened you hear nothing, so only silence is recorded.

Invid's own sounds and other programs aren't recorded.

## The file

Recordings are Ogg Opus files (`.ogg`) in stereo, about 45 MB an hour at most. Most players and audio editors open them.

They are saved in **Invid Recordings** in your Music folder, or in Documents if you have no Music folder (or your home folder if you have neither). To change that, open **Settings** › **Voice audio** › **Recordings**. A file is named after the server, the channel and the time it started.

The file is written as you record. If Invid or the computer stops suddenly, everything up to the last second or so is still there.

## When it stops by itself

Invid keeps the file and says why:

- you leave the channel, are moved, or join voice from another device
- you lose the permission to record there
- someone joins with a version of Invid that can't show the recording
- the connection to the server is lost (it doesn't start again by itself)
- the disk is full, or the folder can't be written to any more
