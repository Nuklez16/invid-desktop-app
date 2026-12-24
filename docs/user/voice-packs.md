# Making your own voice pack

A voice pack replaces the sounds Invid Desktop plays for voice events: connecting, muting your microphone, someone joining your channel, and so on. A pack is a folder of audio files. A small text file in the folder, `pack.ini`, says which file plays for which event and gives the pack its name. Without one, the files are matched by their names.

Packs made for TeamSpeak work too: see [TeamSpeak packs](#teamspeak-packs).

## Quick start

1. In Invid, open the voice settings, go to **Voice sounds**, and choose **Save a pack template…**. Pick an empty folder. Invid writes a `pack.ini` there that lists every event.
2. Put your audio files in the folder.
3. Open `pack.ini` in a text editor. Fill in the name, and for each sound you want, remove the `#` at the start of its line and write the file name after the `=`.
4. Back in **Voice sounds**, choose **Add a pack…** and pick the folder. Invid checks every file, adds the pack, and switches to it.

The pack shows up in the **Sound pack** list by the name in its `pack.ini`. Its version and author show under the list.

## The pack file

`pack.ini` looks like this:

```ini
[info]
name    = My pack
version = 1.0
author  = Someone

[sounds]
connected   = play("welcome.wav")     # TeamSpeak style
mic_muted   = muted.ogg               # a plain file name works too
poke        = extra/poke.wav          # one folder down is fine
user_left   =                         # empty: this event is silent
```

The rules:

- `[info]` holds `name`, `version` and `author`. All three are optional. Names are cut to 40 characters, versions to 20 and authors to 60.
- `[sounds]` has one line per event: the event name, `=`, then the file.
- Write the file as `play("file.wav")` or just `file.wav`. Quotes are optional, but use them if the name has a `#` or `;` in it.
- An event that isn't listed plays its standard sound (see [Events](#events)).
- An event listed with nothing after the `=` is silent with this pack.
- `#` or `;` starts a comment: at the start of a line, or after a space.
- Event names are flexible about case and separators: spaces and hyphens count as underscores, and capitals don't matter. `Mic Muted`, `mic-muted` and `mic_muted` are the same event.
- Files must be inside the pack folder, or in a folder inside it (one level, no deeper). Full paths, `..`, shortcuts and links are refused.
- Other sections are ignored, so other programs can keep their settings in the same file.

## Packs without a pack file

A folder with no `pack.ini` still works the way it always has: each file is named after the event it replaces, for example `connected.wav`, `Mic Muted.mp3` or `member-kicked.ogg`. Files with other names are skipped, so you can keep a `readme.txt` or cover image in the folder. Only files directly in the folder are read (the first 256), and two files for the same event fail the import.

These packs show up in the list as "Imported pack" followed by six characters, for example "Imported pack 3fa9c1".

## Events

Each event has a standard sound, used when your pack has no file for it:

- **Tone**: the event's own tone (or, with the Spoken pack, its spoken phrase).
- **Like another event**: the newer, more precise events play what played for them before they existed. For example, before 1.8 everyone leaving your channel played `user_left`, so a pack with only `user_left` still plays it when someone loses connection or is kicked. A pack can give the precise event its own sound. With the Spoken pack these say their own words ("User lost connection").
- **Silent**: nothing, unless a pack gives the event a sound. These events are off in **Voice sounds** until you switch them on. Adding a pack that has sounds for them switches those on.

In **Voice sounds**, an event that plays like another one is switched on and off with that one until you switch it by itself.

### Connection

| Event | Plays when | Standard sound | TeamSpeak key |
|---|---|---|---|
| `connected` | You connect to a server | Tone | `CONNECTION_CONNECTED` |
| `disconnected` | You disconnect | Tone | `CONNECTION_DISCONNECTED` |
| `connection_lost` | The connection drops | Tone | `CONNECTION_LOST_CONNECTION` |
| `kicked` | You are kicked from the server | Tone | `YOU_WERE_KICKED_FROM_SERVER` |
| `banned` | You are banned from the server | Like `kicked` | `YOU_WERE_BANNED` |

### Channel

| Event | Plays when | Standard sound | TeamSpeak key |
|---|---|---|---|
| `channel_switched` | You join or change channel yourself | Tone | `YOU_SWITCHED_CHANNEL` |
| `moved` | Someone moves you to another channel, or out of yours | Tone | `YOU_WERE_MOVED…`, `YOU_WERE_KICKED_FROM_CHANNEL` |
| `channel_created` | A channel or category you create is saved | Silent | `CHANNEL_CREATED_BY_YOU` |
| `channel_deleted` | A channel or category you delete is gone | Silent | `CHANNEL_DELETED_BY_YOU` |
| `channel_edited` | A change you make to a channel or category is saved | Silent | `CHANNEL_EDITED_BY_YOU`, `CHANNEL_EDITED_…_BY_YOU` |
| `your_channel_edited` | Someone else changes the voice channel you are in | Silent | `CHANNEL_EDITED_CURRENT_BY_OTHER` |

### People in your channel

| Event | Plays when | Standard sound | TeamSpeak key |
|---|---|---|---|
| `user_joined` | Someone joins your channel, or connects straight into it | Tone | `CLIENT_SWITCHED_TO_CURRENT_CHANNEL…`, `CLIENT_CONNECTION_CONNECTED_CURRENT_CHANNEL` |
| `user_left` | Someone leaves your channel for another one | Tone | `CLIENT_SWITCHED_FROM_CURRENT_CHANNEL…` |
| `member_moved_in` | A moderator moves someone into your channel | Like `user_joined` | `CLIENT_MOVED_TO_CURRENT_CHANNEL…` |
| `member_moved_out` | A moderator moves someone out of your channel | Like `user_left` | `CLIENT_MOVED_FROM_CURRENT_CHANNEL…`, `CLIENT_WAS_KICKED_FROM_CHANNEL_CURRENT_CHANNEL` |
| `member_disconnected` | Someone in your channel leaves the server | Like `user_left` | `CLIENT_CONNECTION_DISCONNECTED_CURRENT_CHANNEL` |
| `member_lost_connection` | Someone in your channel drops off the server | Like `user_left` | `CLIENT_CONNECTION_LOST_CONNECTION_CURRENT_CHANNEL` |
| `member_kicked` | Someone in your channel is kicked from the server | Like `user_left` | `CLIENT_WAS_KICKED_FROM_SERVER_CURRENT_CHANNEL` |
| `member_banned` | Someone in your channel is banned from the server | Like `user_left` | `CLIENT_WAS_BANNED_CURRENT_CHANNEL` |
| `recording_started` | You or someone else in your channel starts recording it | Tone | none |
| `recording_stopped` | A recording of your channel stops | Tone | none |
| `share_started` | Someone starts a screen share | Tone | none |

How someone left comes from what the server tells Invid. A server that doesn't say plays `member_disconnected` for anyone who leaves the server.

### You

| Event | Plays when | Standard sound | TeamSpeak key |
|---|---|---|---|
| `mic_muted` | You mute your microphone | Tone | `SOUND_CAPTURE_MUTED` |
| `mic_unmuted` | You unmute your microphone | Tone | `SOUND_CAPTURE_UNMUTED` |
| `sound_muted` | You deafen (mute your sound) | Tone | `SOUND_PLAYBACK_MUTED` |
| `sound_unmuted` | You undeafen | Tone | `SOUND_PLAYBACK_UNMUTED` |
| `ptt_on` | You press push-to-talk | Tone | `SPECIAL_MIC_CLICK_SELF_ON` |
| `ptt_off` | You release push-to-talk | Tone | `SPECIAL_MIC_CLICK_SELF_OFF` |
| `server_muted` | An admin mutes you | Tone | none |
| `poke` | Someone pokes you | Tone | `OTHER_RECEIVED_POKE` |
| `role_added` | A role is added to you | Silent | `YOU_SERVERGROUP_ADDED…` |
| `role_removed` | A role is removed from you | Silent | `YOU_SERVERGROUP_REMOVED…` |
| `test` | You press **Play test sound** in Voice audio | Like `connected` | `SPECIAL_SOUND_TEST` |

### Chat

| Event | Plays when | Standard sound | TeamSpeak key |
|---|---|---|---|
| `message` | A new message arrives in a channel's chat | Tone | `CHAT_RECEIVED_MESSAGE_CHANNEL` |
| `mention` | Someone mentions you | Tone | none |
| `message_sent` | A message you send in a channel's chat is delivered (not edits) | Silent | `CHAT_SENT_MESSAGE_CHANNEL`, `CHAT_SENT_MESSAGE_CLIENT` |
| `dm_received` | A direct message arrives | The standard message sound | `CHAT_RECEIVED_MESSAGE_CLIENT` |

Whether a direct message plays a sound at all is set in **Messages** settings. `dm_received` only chooses which sound it is.

### Status, Files and Server

| Event | Plays when | Standard sound | TeamSpeak key |
|---|---|---|---|
| `away_on` | You are set away, by hand or after being idle | Silent | `STATUS_SET_AWAY` |
| `away_off` | You are no longer away | Silent | `STATUS_SET_PRESENT` |
| `file_done` | An upload or download of a channel file finishes | Silent | `OTHER_FILETRANSFER_COMPLETE` |
| `file_failed` | An upload or download of a channel file fails | Silent | `OTHER_FILETRANSFER_FAILED` |
| `no_permission` | The server refuses something you asked for because you lack permission | Silent | `SERVER_INSUFFICIENT_PERMISSIONS` |
| `error` | The server refuses something you asked for, for another reason | Silent | `SERVER_ERROR` |

`no_permission` and `error` play only for refusals Invid shows you ("Couldn't do that"), not for every request that fails quietly.

While Invid is connecting to a server, only `connected` plays. Everything else that happens as part of connecting stays quiet.

## TeamSpeak packs

A TeamSpeak 3 sound pack is a folder with a `settings.ini` and its sound files. Choose **Add a pack…** and pick that folder as it is.

- Invid reads the `[soundfiles]` section through the TeamSpeak keys in the tables above. `CHAT_SENT_MESSAGE_CLIENT` and similar keys with `…` cover all of TeamSpeak's variants of that key.
- The pack's name, version and author come from its `[info]` section.
- `${clientType}` in a file name is read as `neutral`. If the pack has no neutral voice for a sound, Invid uses `male`, then `female`.
- A key with an empty value makes that event silent, as in TeamSpeak.
- Where two keys fit one event (for example `CLIENT_SWITCHED_TO_CURRENT_CHANNEL…` and `CLIENT_CONNECTION_CONNECTED_CURRENT_CHANNEL` for `user_joined`), the first in the table wins.
- Only a single `play("file")` is read. Anything else, such as two sounds chained together, is skipped and never run.
- A missing file or one outside the folder is skipped rather than failing the import.
- If the folder has both a `pack.ini` and a `settings.ini`, Invid uses `pack.ini`.

After adding, Invid says how many sounds it imported and how many TeamSpeak sounds have no matching event in Invid. **Show what was left out** lists them.

Sounds for what Invid has no sound of its own for are left out: whispering, talk power, TeamSpeak's own recording sounds, the 3D sound test, channel groups, renaming, other channels' events and the per-voice variants.

## Audio requirements

| Rule | Limit |
|---|---|
| Formats | `.wav`, `.mp3`, `.flac`, `.ogg`, `.oga`, `.opus`, `.m4a`, `.webm` |
| Length | Up to 10 seconds per file |
| Channels | Mono or stereo (no 5.1 or other surround) |
| Sample rate | 8 kHz to 192 kHz (Invid converts everything to 48 kHz) |
| Pack size | Up to 20 MiB of audio in total |
| Pack file | Up to 64 KiB |

Notes on formats:

- `.m4a` files must be AAC. Apple Lossless (ALAC) `.m4a` files won't load.
- `.ogg`, `.oga`, `.opus` and `.webm` can hold Vorbis or Opus audio.
- Short clips work best: most events fire often, and anything over a second or two gets tiring. Keep long sounds for rare events such as `kicked` or `connection_lost`.
- Mono files play in both ears.

## When an import fails

Invid adds the whole pack or nothing. A problem in `pack.ini` names the line, for example:

| Message | What to fix |
|---|---|
| pack.ini, line 7: there is no sound called mic_mute. Did you mean mic_muted? | The event name is misspelled. |
| pack.ini, line 9: mic_muted is already set on line 4 | Two lines are for the same event. Remove one. |
| pack.ini, line 7: cannot find muted.ogg | The file isn't in the folder, or the name is spelled differently. |
| pack.ini, line 7: ../muted.ogg is outside the pack folder | Move the file into the pack folder. |
| pack.ini, line 7: a/b/muted.ogg is too deep | Keep files in the pack folder or one folder inside it. |
| pack.ini, line 7: muted.ogg is a link | Use the file itself, not a shortcut or link. |
| pack.ini, line 7: notes.txt is not a sound file Invid reads | Use one of the formats above. |
| pack.ini, line 7: write each sound as event = file.wav | The line isn't `event = file`, a `[section]` or a comment. |
| pack.ini lists no sounds | Fill in at least one line under `[sounds]`. |
| Cannot read pack.ini. | The file couldn't be opened, or it is a link. |

Other messages:

| Message | What to fix |
|---|---|
| muted.ogg: use a decodable mono or stereo clip of up to ten seconds. | The file is longer than 10 seconds, has more than two channels, is corrupt, or is in an unsupported codec. |
| A pack can contain up to 20 MiB of audio. | The files add up to more than 20 MiB. Shorten or compress them. |
| Choose files named for events… | A folder without `pack.ini` has no file named after an event. |
| Choose only one file for each sound. | A folder without `pack.ini` has two files for the same event. |
| settings.ini has no sounds Invid can use. | None of the TeamSpeak pack's sounds match an Invid event, or their files are missing. |
| Cannot protect the new sound pack. Unlock your keyring and retry. | On Linux, unlock your system keyring (for example GNOME Keyring or KWallet) and add the pack again. |

## Sharing a pack

Invid stores an imported pack encrypted for your computer, so the stored copy can't be copied to another machine. (The pack's name, version and author are kept beside it unencrypted, so the list can show them.) To share a pack, share the original folder (zip it up, for example). The other person unzips it and uses **Add a pack…** themselves.

Adding the same folder twice gives the same pack, not a duplicate. If two different packs have the same name, the list adds six characters of each pack's id to tell them apart.

## Changing or removing a pack

- **Change a pack:** edit the files or `pack.ini` in your folder and add it again. The changed folder becomes a new pack, so you can remove the old one.
- **Remove a pack:** select it in **Sound pack** and use the delete button next to it. Only packs added on this computer can be removed.
- **Silence a single event:** use the **Events** list on the same tab. This works with any pack.
- **Volume:** **Sound pack volume** sets the level for every event except `mention`, which has its own volume control. Direct messages play at the level they always have.
