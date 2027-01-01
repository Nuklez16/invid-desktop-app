# Native UI

The GPUI app in `native/shell` is being rebuilt to look and behave like
1.0.0, whose Preact source is at git tag `v1.0.0` (`src/`). Values come from
`src/styles/tokens.css`, `base.css`, `shell.css` and `messages.css`; rules
from `docs/frontend/design-system.md`. Reference captures at 1440x900, with
per-element measurements in JSON, are in `native/target/reference-100/`.

## Layout of the code

- `src/root.rs`: the window's root view. It draws the title bar, the
  server rail (signed in), the screen for the current mode, toasts and the right-click menu, gives Escape to the
  newest layer and owns the resize edges. `root::window_options` makes the
  frameless 1280x800 window (minimum 940x600).
- `src/state.rs`: `AppState`, what the frame shows (mode, signed in, unread
  counts, voice's signal). Views observe it; a screen's own state
  lives in the screen's entities, so typing redraws only that screen.
- `src/titlebar.rs`: the 64px bar. On Windows the system drags and runs the
  buttons through `window_control_area`; on Linux the app does, and hides its
  buttons when GPUI reports server decorations. The notifications popover's
  content is a view handed to `TitleBar::set_notifications`.
- `src/rail.rs`: the 72px server rail on the left in both modes. It is given
  the voice screen by `Root::set_voice`, and shows a server through
  `VoiceScreen::go_to_server`; it never connects or joins. What each button
  says comes from `VoiceSession::server_signal`, drawn by
  `voice::style::server_mark` and worded by `voice::menus::state_words`.
- `src/screens/messages/*` and `src/screens/voice/*`: one module per screen.
  The messages side and the voice side never touch each other's files.
- `src/theme.rs`: every token. Screens use these and never colour or size
  literals. `theme::Z` is the z-order table from `layers.ts`.
- `src/ui/*`: the components, one per file, with base.css's hover, active,
  focus-visible and disabled states.
- `src/assets.rs` and `assets/`: fonts, icons, logo, default avatar and the
  notification sound, embedded. Regenerate with
  `scripts/generate-native-assets.py` (fonttools and brotli in a venv), which
  also exports every Material Symbol named in `src/`. Font families are
  "Invid Inter", "Invid Saira", "Invid Causten" and "Invid Emoji".

## Sizes and the interface scale

The interface scale (80% to 150%, Settings > Advanced > Interface size)
changes every size at run time, so **never size the interface with
`gpui::px`**:

- Write sizes as their pixels at 100% through `theme::sp(n)`, which returns
  `Rems` (`n / 16`). Theme size constants (`theme::CONTROL`, `TEXT_BODY`,
  `NAV_HEIGHT`, radii) are already `Rems`. Every style method (`w`, `h`,
  `p*`, `gap`, `text_size`, `rounded`, `line_height`, `top`…) accepts them.
- `Root` sets each window's rem size to `theme::REM * UiScale` (the global
  `state::UiScale`, 1.0 at 100%) on every frame, so 100% is exactly the
  pixels written, and other scales follow without a restart.
- Where an API needs `Pixels` (canvas or hitbox maths, `anchored` offsets
  and margins, list and scroll positions, viewport breakpoints), convert at
  the point of use: `theme::scaled(n, window)`, or
  `theme::SOME_CONSTANT.to_pixels(window.rem_size())`. For arithmetic on
  `Rems`, use `theme::design(r)` (its 100% pixels) and wrap the result in
  `sp` again.
- Components that take a size take `Rems` or `impl Into<AbsoluteLength>`
  (`Icon::size`, `Avatar::size`, `IconButton::icon_size`, `Dialog::width`,
  `TextField::multiline`), so callers pass `sp(n)`.
- Window sizes, the resize band and box shadows stay in `gpui::px`.

## Components (`invid_shell::ui`)

Call `ui::init(cx)` once, after `Application::with_assets(Assets)`.

| Component | Use |
| --- | --- |
| `Button::new(id, label)` | `.primary()`, `.ghost()`, `.danger(true)`, `.small()`, `.large()`, `.icon(name)`, `.square()`, `.block()`, `.disabled(b)`, `.title(tooltip)`, `.on_click` |
| `IconButton::new(id, icon, label)` | 28px; `.medium()` for 36px, `.active(b)`, `.outlined()`, `.fill(b)`, `.expanded(b)`, `.child(badge)` |
| `CopyButton::new(id, label, text)` | copies `text` and shows a check for 1.5s, while its name says "Copied" and a `Role::Status` element announces it; `.track_focus`. A press on it leaves the selection around it alone |
| `Icon::new(name)` | `.size`, `.fill(true)`, `.color`, `.hover_color(group, c)`. Names are Material Symbols; `assets::has_icon` checks one |
| `TextField` (entity) | `cx.new(\|cx\| TextField::new(cx).placeholder(..))`; `.secret()`, `.multiline(max_h)`, `.chrome(FieldChrome::Large/Bare)`, `.leading_icon`, `.on_key(\|FieldKey, w, cx\| handled)` for Enter, Up, Escape; `.on_context_menu` for extra right-click items; `set_underlines(ranges)`; `set_styles(ranges with a FieldStyle)` draws stretches in another font, weight, colour or background without changing the value, for the value as it is now: set them again on every `FieldEvent::Changed`; `set_tokens` likewise draws stretches as other text (`<@12>` as a name), each one unit to the caret, selection and deleting, while `value()` and Copy keep what is typed; `set_newline_rule(\|text before the caret\| bool)` for where Enter adds a line rather than submitting; subscribe to `FieldEvent` (`Moved` when only the caret did) |
| `formatting::attach(&field, names, cx)` | shows mentions as `names` has them, as tokens in a mention's look (call `formatting::rename` when names may have changed), and Formatting in a voice channel chat box as it is typed, following the one Show formatting as you type switch (mentions show whatever the switch), and makes Enter add a line in a code block left open (whatever the switch). What is formatted comes from `markup::marks`, the same pass as the sent message's `markup::parse`. Never attach it to a direct message's box: they have no formatting |
| `spelling::attach(&field, cx)` | checks the spelling in a `TextField` of prose: underlines, suggestions, Add to dictionary and Ignore, following the one Check spelling switch. Every box shares one speller, loaded once off the UI thread. Never attach it to names, passwords, searches or addresses |
| `Switch`, `Checkbox` | `::new(id, checked, label).on_change(\|bool, w, cx\|)` |
| `Slider::new(id, value, min, max)` | `.step`, `.label`, `.on_change(\|f32, ..\|)`; drag, click and keys |
| `Select::new(id, options, selected)` | a dropdown list in a popover; `.unset(words)` shows words in place of a selection |
| `Segmented::new(id, options, selected)` | `.compact()` for the share popover's size |
| `chips_box(focused)` with `Chip` | the New message recipient box; put a `Bare` field inside |
| `Tag::new(text)`, `Tag::for_author(kind)` | the pill beside a name that isn't a person's: WEBHOOK, BOT. `for_author` gives none for a person. It isn't read out: name the author with `tag::spoken(name, kind)` ("Deploys, webhook") in the label |
| `Avatar::new(name)` | `.picture(src)`, `.size`, `.round(true)`, `.icon(name)`, `.presence(Some(Presence::Online))`, `.surface(colour under the dot)` |
| `Count::new(n)`, `ToolBadge::new(n)`, `RailBadge(n)` | pill counts; the corner badge on a title bar tool and on a rail button |
| `tooltip(text)` | for `.tooltip(..)` on any stateful element |
| `Popover::new(id, open, trigger, on_dismiss)` | `.content(popover_surface().child(menu_list()..))`, `.placement`, `.gap`; outside clicks and Escape dismiss |
| `MenuRow::new(id, label)` | rows for popover menus: `.icon`, `.checked`, `.danger`, `.small()` |
| `context_menu::open(pos, items, w, cx)` | right-click menu: `Item::action(label, run)` with `.icon .hint .danger .disabled`, `Item::Separator`, `Item::reactions(..)`, `Item::custom(..)`; `open_from_keyboard` for Shift+F10. `Item::heading`, `Item::submenu(label, items)` (its rows take the menu's place), `.ticked(b)`, `.tooltip(text)` |
| `context_menu::press(key, side, click, items, w, cx)` | a button's menu, 264px wide, beside or below it: opens it, or closes the one it opened. Put `context_menu::place(key)` in the button, which must be `.relative()`; `open_beside_button` for its menu key, `open_wide` for a right-click |
| `context_menu::message_toolbar()` | a hovered message's buttons. Draw it with `raised(bar, TOOLBAR_RAISE, 0.)`, which stands it over the row's top edge (inside the row for the first one in sight), and tell `MessageHover::changed` about `Over::Row` from the row and `Over::Toolbar` from the bar |
| `Dialog::new(id, title, on_close)` | `.child`, `.footer`, `.autofocus(&handle)`, `.width`; scrim below the title bar, focus trap, focus return |
| `ConfirmDialog::new(id, Confirm, on_close, on_confirm)` | delete confirmations; `.busy(b)` |
| `toast::show(Toast::info/danger/done(..).action(..), cx)` | one at a time, 5s (8s with a button) |
| `Lightbox::new(id, picture, on_close)` | the photo viewer's frame |
| `profile_card::show(opener, Person, click, w, cx)` | a person's card from their name, toggled by its opener; `hover` reads it ahead. Lookups go through the `profile_card::Directory` global that `main.rs` sets |
| `StatusLine` | a custom status: `.element()` in one line, `.wrapped()` whole, `.emoji()` alone; made by `voice::status::line` |
| `Scrollbar::new(id, &scroll_handle)` / `Scrollbar::list(id, &list_state)` | overlay scrollbar; place in a relative parent beside the scroller |
| `Spinner`, `Busy::new(label)`, `Alert`, `EmptyState` | status pieces |
| `Spaced`, `overline(text)`, `display_title(text)` | letter-spaced text (GPUI has no letter-spacing) |
| `focus::handle(id, w, cx)`, `focus::visible`, `focus::ring` | keyboard focus and the focus-visible ring for custom controls |

Rules that are easy to miss:

- Set line heights explicitly (`relative(1.5)` for body). GPUI's default
  is about 1.6.
- CSS margins collapse; GPUI's do not, and list items ignore margins. Use
  padding and work out the collapsed gap (see the system message in
  `src/screens/messages/thread.rs`).
- `svg()` does not inherit the text colour: use `Icon` with `.color`.
- An element takes one `.hover(..)`; a second call panics.
- Do not read an entity in a callback that runs while that entity is being
  updated (keep what a close needs outside the entity, as `context_menu` does).
- Inline styled runs (mentions, links) need `StyledText` highlights; the
  proof screen draws its mention as a separate box, which only works for a
  leading mention.

### Selectable text (`ui::selectable`)

Message text can be selected with the pointer, within one text or across
several, and copied, as in 1.0.0. A region (a conversation, a channel's
chat) keeps one `ui::Selection` and wraps each text:

    let styled = StyledText::new(shown.clone()).with_highlights(highlights);
    let layout = styled.layout().clone();
    let content = styled.into_any_element(); // or InteractiveText for links
    selectable(key, layout, content, shown, hidden, &self.selection)

- `key` orders the texts for selections that span several (an entry index
  in reading order); `hidden` lists byte ranges of `shown` that copies
  leave out (the thin spaces that pad mentions).
- `.names(ui::Names { ranges, on_click, on_hover })` makes stretches of the
  text clickable with the click's event, which `profile_card::show` needs:
  mentions use it. A drag from one still selects. Draw the name
  `selection.over(key)` gives underlined.
- The region's own left mouse-down calls `selection.press_elsewhere()`:
  `None` means the press started a selection on a text (focus the region so
  Ctrl+C reaches it), `Some(true)` means a selection was cleared.
- On Ctrl+C with the region focused, `selection.copy(cx)`. The right-click
  menu offers "Copy" (Ctrl+C) instead of "Copy text" while
  `!selection.is_empty()`.
- The selection is painted in `theme::SELECTION` (1.0.0's `--ui-selection`)
  behind the glyphs. Dragging past the visible rows does not scroll.

## Layers

`ui::layers` keeps the open dialogs, viewers and popovers per window, in the
order they opened. Each registers with `Layer::open(Z::…, region, w, cx,
close)` and keeps the `Layer` while it shows (`Dialog`, `Popover` and
`Lightbox` do this themselves). Escape, handled by `Root`, closes only the
newest. A press outside a popover dismisses it, except on its own trigger.
When a layer closes or its owner drops it, focus returns to what had it
before, unless it has since moved elsewhere. Paint order is `theme::Z` through
`deferred(..).priority(z.priority())`: popover 30, title bar 50, floating 55,
dialog 60, viewer 65, overlay 75, menu 80, toast 90.

## Previews and captures

The thread list offers Open and Archived filters and labels locked threads.
Search results with no text show an attachment count or explain that the message
cannot be read on this device. A result opens its channel or thread at the
message, which stays lit for a moment. A thread shows its name and the way back
over its messages. Capture these cases with:

    scripts/capture-native-ui.sh 1280x800 voice-search-matches voice-threads-open voice-thread-found voice-threads-archived voice-threads-archived-empty

The Windows CI preview list includes these states and `voice-bar-in-messages`,
which shows DM navigation selected while voice stays connected. A GPUI test
clicks both thread filters, checks the requested channel and archive flag, and
verifies that the current draft survives. These are focused additions to
[#64](https://github.com/Nuklez16/invid-desktop-app/issues/64) and
[#76](https://github.com/Nuklez16/invid-desktop-app/issues/76); they do not complete
the full session-boundary suite or the remaining 1.0.0 screenshot comparisons.

`examples/preview.rs` opens a named state from fixture data with no account,
keyring or server, with reduced motion so captures are stable. It needs the
`preview` feature:

    cargo run -p invid-shell --features preview --example preview -- thread 1440x900

Run it with no state to list them all: `thread` (the proof screen from
02-thread.png), `gallery`, `dialog`, `menu`, `toast`, `lightbox` and the
other Messages and settings states, then Voice mode's. To add one, write a
function `fn(&Entity<AppState>, &mut Window, &mut App) -> Built` in one of
the modules under `examples/preview/` and add a `(name, about, build)` line
to `STATES` in `preview.rs` (`Built::view(view)` for a plain view; set
`after` for what opens once the frame exists). Keep screen fixtures in the
example, not in `src/`.

Voice mode's states are the exception: their fixtures and scenes need
private parts of the voice screens, so they live in
`src/screens/voice/fixtures.rs` and `scenes.rs`, compiled only for tests and
with the `preview` feature (`#[cfg(any(test, feature = "preview"))]`), as are
the screens' `*_for_test` hooks they call. A release build leaves them out.
Every script and workflow that builds the preview passes `--features
preview`.

`scripts/capture-native-ui.sh [WxH] [state…]` captures states under Xvfb with
the lavapipe Vulkan driver into `native/target/preview/<state>-<W>x<H>.png`
(all states at 1440x900 by default). Compare with the reference at the same
size; the JSON next to each reference gives element boxes to check against.
`INVID_PREVIEW_PLAYER=1` lets Watch together's player start, `INVID_PREVIEW_SCALE=150` sets the interface size, and `INVID_PREVIEW_EMBEDDED=1` lays Watch together out as on Windows (the video box and full screen button, with no player) so E1 and E3 to E6 can be captured on Linux.

The overlay (`src/screens/voice/overlay.rs`) has a window of its own, which a
capture of the preview's window can't include. `overlay` draws its list inside
the preview instead, over a stand-in for a game, and `settings-overlay` and
`settings-overlay-unavailable` show its settings. `INVID_PREVIEW_OVERLAY` takes
any of `top-right`, `bottom-left`, `bottom-right`, `small`, `large` and
`talking`. To try the real window, run `overlay-window` by hand on a desktop
that can show it: the game under it counts the clicks that reach it, those on
the overlay included.

Recording and priority speakers: `record-menu`, `record-own`, `record-other`,
`record-refused`, `record-saved`, `priority-speaker` and `settings-recordings`.
`overlay` has one of each in its list.

Whispers: `whisper-lists`, `whisper-lists-end`, `whisper-editor` and
`whisper-editor-role` are the lists in Settings; `whisper-own`,
`whisper-other`, `whisper-both` and `whisper-refused` the voice screen; and
`whisper-overlay` the overlay with someone who whispers from another channel.

Mentions: `mention-composer` is the message box with a person, a role, someone
offline in bold and @here picked, beside a name only typed, and `mention-card`
the card a mention in a message opens.

Formatting in the chat: `voice-chat-formatting`, and `voice-code-copy` for
code in more languages, one block pointed at so that its copy button and the
raised toolbar show. `voice-composer-formatting` is the message box with a
draft that has every kind, and `voice-composer-formatting-off` the same draft
with the setting off.

Webhooks: `voice-webhook` (the tag beside a name, a reply to one, a masked
link and the same marks in a person's message), `voice-webhook-embed` and
`voice-webhook-fields` (embed cards, one with a picture that wasn't
delivered), `voice-webhook-names` (one webhook posting under several names),
`voice-webhook-link` (the question before a masked link opens),
`voice-webhook-pictures` (a picture in every place that takes one, and one
that wasn't delivered), `voice-webhook-viewer` (one of them in the viewer) and
`voice-webhook-pins`. In each, the header says that the server can read the
channel; in `voice-webhook-key` also that the server's webhook key changed,
and in `voice-webhook-still` that it can read on until the channel's next key,
though no webhook is left. A message's author is always named with
`View::message_author`, its text read with `lines::formatted_with(body,
m.kind.markup(), …)` or `Message::plain`, and a link whose text hides its
address opened through `Chat::ask_link`, never `cx.open_url`. An embed's
title, author, field names and footer are drawn as they came; its
description and field values have formatting.

Bots: `voice-bots` (the tag in chat, replies and Members, commands that were
sent, one with a text that tries to look like another option, and a person's words that only look like one), `voice-bot-card` and
`voice-bot-menu`, and `voice-bots-need-token` (the notice that a change ended
some bots' tokens, over whatever page is open; `VoiceScreen::token_notice`).
A bot's card is `profile_card::Person` with its `bot` set, and is never looked
up. A server's own numbers for bots and webhooks start at 2^52.

Slash commands (`voice::chat::command`): `voice-slash` (all, those of a bot
that is offline dimmed), `voice-slash-filter`, `voice-slash-form` (each kind of
option), `-wrong` (what is missing or can't be read), `-find` (someone to pick)
and `-offline`. A message with `Message::command` is drawn from that record,
never from its body, which a changed app can make say something else: use
`command::plain(view, m)` wherever a message is put in words, and
`command::editable(m)` before offering Edit. Texts in it are in quotes and
cleaned (`invid_core::command::clean`, and `Invocation::as_read` for plain words) of line breaks and direction marks, so that none looks like another
option. `voice-command-again` is one whose connection dropped, with Send
again (`PendingStatus::twice`).

Server icons: `rail-icons` (icons and initials with every mark over them),
`browse-icons`, `voice-bookmarks-icons`, and changing one in `server-icon`,
`server-icon-empty`, `server-icon-chosen` and `server-icon-error`. A server's
face is always `voice::server_icon::ServerFace`, given
`VoiceSession::icon_of(address)`; never draw initials for one by hand.

Server settings (`voice::server_settings`): `server-settings` (Overview),
`server-settings-changed` (a name too long and a colour not saved yet),
`server-settings-old` (a server that can't be renamed from the app),
`server-settings-roles`, `server-settings-invites`, `server-settings-bans`,
`server-settings-key`, and `server-settings-moderator` for someone who may only
manage roles and ban; `voice-roles` is Roles on another server. Open the page
with `VoiceScreen::open_server_settings(address, section, …)`. Who gets which
section is `server_settings::sections(view)`. A name colour is chosen with
`voice::colour::ColourField`, for roles too.

Webhooks in Server settings (`voice::webhooks`): `server-settings-webhooks`
(several, one waiting for its key), `-off` (a server that takes no posts),
`-channel` (opened from a channel's menu, which is `-menu`), `-edit`, `-made`,
`-made-off`, `-made-local` and `-made-owner` (the address, shown once, the last
two of no use elsewhere), `-blocked` (opened at a channel this person can't
write in), `-failed` (the list was refused), `-empty` and `-regenerate`. Open it at a channel with `VoiceScreen::open_webhooks(channel, …)`.

Bots in Server settings (`voice::bots`), under the webhooks:
`server-settings-bots` (one running, one that needs a new token, one never
started), `-empty`, `-failed`, `-rename`, `-token` and `-token-shown` (the
token, shown once, hidden and revealed) and `-renew` (New token's question);
`server-settings-webhooks-bots` has both parts, opened at the bots with
`VoiceScreen::open_bots`. A secret shown once is a `.secret()` field with
`webhooks::reveal_button` beside it.

Server passwords: `voice-connect-password` (the connect dialog asked for one,
with saving it ticked), `voice-bookmarks-password` (one saved) and
`voice-bookmarks-password-refused`. In `rail`, Work has unread messages and
Dota 2 Launch Cup unread mentions.

The chat's header sheds what a narrow pane has no room for
(`model::HeaderFit`), and never the channel's name. Joining
voice, Members and Channel info are in its ⋯ menu; leaving is in the voice bar. Look at `voice-server` and
`voice-two-servers` at 940x600 with `INVID_PREVIEW_SCALE=150` after changing it.

Spelling: `voice-spelling` and `voice-spelling-menu`. The saved Server log:
`voice-log-kept`, `voice-log-kept-menu` and `voice-log-kept-clear` are the
panel; `settings-server-log`, `settings-server-log-open` and
`settings-server-log-stop` its setting.

## Known differences from 1.0.0

- The window's own buttons are hidden on X11 without a compositor, where the
  system draws the frame.
- Text in text fields sits on GPUI's line box; Chromium's default input
  padding (1px 2px) is not reproduced unless a screen adds it.
- Causten (the wordmark) has no licence file in `src/assets/fonts`. The
  project owner confirmed on 16 December 2026 that Invid is licensed to use it.
