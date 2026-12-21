# Invid Desktop (next release, draft)

- **Text formatting in channel chat.** Voice server channels now show Discord-style formatting: `**bold**`, `*italic*` or `_italic_`, `__underline__`, `~~strikethrough~~`, `` `inline code` ``, code blocks between ```` ``` ```` fences, `> ` quotes and `||spoilers||`. See [Formatting text in channel chat](../user/text-formatting.md).
  - **Mentions, emoji and links keep working** inside bold, italic, underline, strikethrough, spoilers and quotes. Nothing inside code is read, so a mention or `:emoji:` there stays as typed.
  - **Spoilers** are a solid block until clicked, and stay open until you leave the channel. A click on a hidden spoiler only opens it, even when a link is underneath. Replies, pinned messages, search results, thread names and notifications show *[spoiler]* in its place, so a spoiler never shows there.
  - **Nothing changes on the wire.** Messages are still encrypted and stored exactly as typed. People on the website and on older versions of Invid Desktop see the symbols. **Copy text** and **Edit** give the message as typed. Direct messages stay plain text, as on the website.
  - Symbols with nothing to pair with stay as typed, as do `* spaced *` ones and underscores inside words (`snake_case`). A backslash keeps a symbol as itself: `\*`.
- **The unread line.** Opening a channel with unread messages puts a red line marked **New** above the first one you haven't read, and opens the chat there rather than at the newest message. It also appears when you come back to the window and messages arrived meanwhile. It stays put as you read, and goes when you leave the channel, send a message there, choose **Mark as read** or **Mark server as read**, or press **Esc** with nothing else open. A reconnect doesn't bring it back.
- **Deleting a channel message asks first.** Hold Shift to skip the question. An edit emptied of its text offers to delete the message, in channels and in direct messages. A message with files is not offered for deletion: in a channel, the edit takes its caption away and the files stay.
- **Drafts are kept per channel.** Each voice channel, on each server, keeps what you typed in its box. An edit in progress ends when you change channel and gives back what was in the box before it. A message still being sent is not kept as the draft, so it isn't offered again. If you replace the box's text while an edit is saving, what you typed stays.
- **Reconnects no longer hide things.** Alerts, error messages, pokes, Watch together notices and the Server log's new count are counted afresh on each connection, so none are missed after the connection comes back. The Server log counts nothing new while it is open.
- **Smaller fixes.**
  - Scrolling a channel's chat with the mouse wheel while at the newest message no longer crashes the app.
  - Up in an empty direct message box edits your last message.
  - Friends says when it is loading, or why it couldn't load, with **Try again**.
  - Quick reactions have tooltips.
  - The tooltip of a message's More button no longer covers the menu it opened.
  - The More button in direct messages, rows in **Members** and profile cards close when pressed again. A profile card toggles from the name that opened it.
  - Watch together says why its player couldn't start, and can try again.
  - Upright videos (1080 x 1920) fill the screen in full screen.
  - **Reset keys** works before the first connection.
  - Being signed out is noticed straight away.

## Known limits

- Formatting is drawn by this app only. The website, direct messages and older apps show the symbols as typed.
- The message box shows the symbols as typed; there is no formatting toolbar.
- A message is drawn with at most 64 paragraphs, quotes and code blocks. Beyond the 63rd, the rest is one last paragraph, shown as typed.
- Spoilers can't be opened from the keyboard: messages can't take the keyboard focus yet.
- Muted channels have no unread count, so they get an unread line only from the server's read marker.
- The unread line can only sit where the loaded messages reach. If the first unread message is older than the loaded history, the chat opens at the newest message as before, and the line appears once you scroll up to it.

## Validation

- Clippy with warnings denied passes for the workspace, and for `invid-shell` with the `preview` feature. Formatting passes for `invid-core` and `invid-shell`.
- Unit tests pass (core 259, shell 197 + 21). New ones cover each formatting rule: every marker, nesting, unmatched, empty and spaced markers, underscores in words, addresses and mentions left whole, code left unread, backslashes, code fences and quotes. Adversarial input (4000 characters of `*` and `|`, long runs and deep nesting of every marker, multi-byte characters beside markers, and random marker soup) never panics and reads in linear time. Other tests cover plain text for replies, alerts and search; mentions, emoji and links inside formatting; and the unread line opening, staying while read, going on Escape, a send, Mark as read and a channel change, and not coming back after a reconnect. Others cover a message of more than 64 blocks, an emptied caption, a draft switched away from while sending, a box replaced while an edit saves, and pokes counted per connection. Two more turn the mouse wheel over the channel chat: at the newest message, and back to it after scrolling away while new messages arrived.
- The `voice-chat-formatting` preview state was captured on Linux under Xvfb.

## Not tested

- Formatting and the unread line against a live voice server.
- The Windows capture of `voice-chat-formatting` (added to the Windows CI preview list), and Consolas in code there.
