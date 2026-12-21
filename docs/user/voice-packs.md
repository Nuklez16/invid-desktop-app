# Making your own voice pack

A voice pack replaces the sounds Invid Desktop plays for voice events: connecting, muting your microphone, someone joining your channel, and so on. A pack is a folder of audio files, one file per event, each named after the event it replaces.

## Quick start

1. Make a new folder, for example `My pack`.
2. Put one audio file in it for each sound you want to replace, named after the event: `connected.wav`, `mic_muted.mp3`, `user_joined.ogg`.
3. In Invid, open the voice settings, go to **Voice sounds**, and choose **Add a pack…**.
4. Pick the folder. Invid checks every file, adds the pack, and switches to it.

The pack shows up in the **Sound pack** list as "Imported pack" followed by six characters, for example "Imported pack 3fa9c1".

## File names

The file name (without its extension) must be one of these event names:

| File name | Plays when |
|---|---|
| `connected` | You connect to a server |
| `disconnected` | You disconnect |
| `connection_lost` | The connection drops |
| `mic_muted` | You mute your microphone |
| `mic_unmuted` | You unmute your microphone |
| `sound_muted` | You deafen (mute your sound) |
| `sound_unmuted` | You undeafen |
| `user_joined` | Someone joins your channel |
| `user_left` | Someone leaves your channel |
| `channel_switched` | You change channel |
| `moved` | Someone moves you to another channel |
| `kicked` | You are kicked from the server |
| `server_muted` | An admin mutes you |
| `poke` | Someone pokes you |
| `message` | A new text message arrives |
| `share_started` | Someone starts a screen share |
| `ptt_on` | You press push-to-talk |
| `ptt_off` | You release push-to-talk |
| `mention` | Someone mentions you |

Names are flexible about case and separators: spaces and hyphens count as underscores, and capitals don't matter. These all work for the same event:

- `mic_muted.wav`
- `Mic Muted.WAV`
- `mic-muted.wav`

Files with any other name are skipped without an error, so you can keep a `readme.txt` or cover image in the folder.

You don't need all 19. Any event without a file in your pack plays the standard tone instead.

## Audio requirements

| Rule | Limit |
|---|---|
| Formats | `.wav`, `.mp3`, `.flac`, `.ogg`, `.oga`, `.opus`, `.m4a`, `.webm` |
| Length | Up to 10 seconds per file |
| Channels | Mono or stereo (no 5.1 or other surround) |
| Sample rate | 8 kHz to 192 kHz (Invid converts everything to 48 kHz) |
| Pack size | Up to 20 MiB of audio in total |
| Files per sound | Exactly one per event |

Notes on formats:

- `.m4a` files must be AAC. Apple Lossless (ALAC) `.m4a` files won't load.
- `.ogg`, `.oga`, `.opus` and `.webm` can hold Vorbis or Opus audio.
- Short clips work best: most events fire often, and anything over a second or two gets tiring. Keep long sounds for rare events such as `kicked` or `connection_lost`.
- Mono files play in both ears.

## Folder rules

- Invid reads only the files directly inside the folder you pick, not subfolders.
- Only the first 256 files in the folder are looked at.
- Two files for the same event fail the whole import, for example `mic_muted.wav` together with `Mic Muted.mp3`. Remove one and try again.
- A folder with no correctly named files is refused with "Choose files named for events, such as connected.wav or mic_muted.mp3."

## When an import fails

Invid adds the whole pack or nothing. The message tells you what to fix:

| Message | What to fix |
|---|---|
| Choose files named for events… | No file in the folder has an event name from the table above. |
| Choose only one file for each sound. | Two files map to the same event. |
| Use decodable mono or stereo clips of up to ten seconds each. | A file is longer than 10 seconds, has more than two channels, is corrupt, or is in an unsupported codec. |
| A pack can contain up to 20 MiB of audio. | The files add up to more than 20 MiB. Shorten or compress them. |
| Cannot read the selected sound file. | A file couldn't be opened, or it is a shortcut or link rather than a real file. |
| Cannot protect the new sound pack. Unlock your keyring and retry. | On Linux, unlock your system keyring (for example GNOME Keyring or KWallet) and add the pack again. |

## Sharing a pack

Invid stores an imported pack encrypted for your computer, so the stored copy can't be copied to another machine. To share a pack, share the original folder of audio files (zip it up, for example). The other person unzips it and uses **Add a pack…** themselves.

Adding the same files twice gives the same pack, not a duplicate.

## Changing or removing a pack

- **Change a pack:** edit the files in your folder and add it again. The changed folder becomes a new pack, so you can remove the old one.
- **Remove a pack:** select it in **Sound pack** and use the delete button next to it. Only packs you imported can be removed.
- **Silence a single event:** use the **Events** list on the same tab. This works with any pack.
- **Volume:** **Sound pack volume** sets the level for every event except `mention`, which has its own volume control.
