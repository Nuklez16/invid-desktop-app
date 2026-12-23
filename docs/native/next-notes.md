# Next release: draft notes

## Mute and deafen are independent

- Unmuting the microphone while deafened no longer turns the sound back on. The microphone button and hotkey change only the microphone; the headphones button and hotkey change only the sound.

## Screen shares and Watch together work alike

- A screen share or Watch together now shows as a card above the message box, with **Open**, whichever text channel you are reading. At most two cards show; any more are counted in a line. The "Watch ben's screen" buttons and the Join card are gone.
- The LIVE badge and the Watch together icon in the channel list open the same thing. The LIVE badge is larger.
- Both show in one layout above the chat: a title row with **Leave**, the video, and a row of controls. A share's figures, volume, own window and full screen are in that row, not on top of the video.
- Watch together's hand over, take control and stop are in a **⋯** menu. **Stop for everyone** from the menu asks first. `/watch stop` still stops at once.
- The queue opens in a panel beside the video, so it no longer takes height from the chat. In a narrow window it takes the video's place while the sound carries on.
- With more than one open, the last opened is large and the others are small beside it, each with swap, mute and leave.
- The chat says who is in control of Watch together when that changes, and has short lines for queued links and for what ended.
- In a window under 700 pixels high, a button hides or shows the chat, with a dot when something new arrives. The message box stays on screen down to 940 × 600.
- When a video or share can't play, the video area says why, with **Skip**, **Add a link** or **Try again** where one helps.

## Not yet checked

- Tried only through unit tests of the mute rule, not in a live voice channel.

Screen shares and Watch together:

- Nothing in this work has run on real Windows yet. That includes the web view following the large pane and the small tiles; hiding under menus, dialogs, the narrow queue and the can't-play states (it may cover the words for up to 150 ms); full screen; Windows display scaling at 125% and 150%; **Try again** after installing WebView2; and **Add a link** from full screen.
- Not run against a live voice server: control messages with two accounts; a server without `watch.stop` (1.4.0); restarting a share with **Try again** (others may see the viewer count change briefly).
- Headless KDE (`scripts/smoke-kde-wayland.sh`, 23 December 2026): screen sharing through KDE's portal and the player window opening and playing passed. Closing the player window, **Show player** and swap inside the app have not been run.
- The LIVE and Watch together buttons in the channel list: hover and drag-start are untested by hand. The test of the Stop for everyone dialog calls the function rather than pressing the button. The count and accessible name of the button for the others aren't asserted. The dot on the chat button has a test but no capture. No screen reader has been run.

Known differences from the designs:

- Preview fixtures show play, not pause.
- The letterbox is black.
- Cancel in the Stop for everyone dialog has no border.
- LIVE and the eye in the channel list sit a few pixels to the left.
- The **Open** label is about 3 pixels wider.

Known limits:

- At 940 × 600 with 125% or 150% interface scale, the channel header runs off the right edge (this was already so).
- When the queue empties, the web view is dropped and made again for the next link (this was already so).
- On Windows, the only share failure reported is a picture too large to draw.
- @name and emoji suggestions may extend over the video, where the Windows web view would cover them (seen in the code only).
- The two small-window preview scenes aren't in CI, because the Windows CI script opens scenes at 1000 × 700.
- `scripts/generate-native-assets.py` would delete icons missing from `icons/NAMES` (this was already so).
