# Native core API for the 1.0.0 interface

This page lists where the native interface finds each 1.0.0 feature in
`invid-core`. Voice-server features go through a session `Feed`: send
`voice::Command`s with `Feed::voice` and read `session::View`.
`Command::Community(community::Request::…)` answers in
`View::community.result`, a `(seq, Outcome)` pair whose `seq` grows with
each answer.

## Account and messages (Invid.au)

| 1.0.0 feature | Core |
| --- | --- |
| Avatars (own, people, senders) | `Discovery::avatars()` → `Avatars::cached` / `fetch(url)`; `inbox::my_avatar`, `Message::sender_avatar` |
| Unread summary, bell | `Inbox::watch_summary()` → `Summary { messages, notifications }` |
| Notifications panel | `Inbox::notifications`, `open_notification(id)`, `read_all_notifications` |
| Add people, leave a group | `Inbox::add_participants(id, names)`, `Inbox::leave(id)` |
| New-message notification text | `Inbox::announce()` → `Announcement` |
| Pending attachments | `Message::pending_attachments` |
| Live changes, DM typing (new, not in 1.0.0) | `Inbox::live()` → `Live::next()` → `LiveUpdate` (inbox, conversation, typing); `LiveHandle::open` / `close` / `typing` / `stop_typing`. Socket.IO to the website with the access token, as the mobile app; the polls remain the fallback |
| Presence offline on sign-out/quit | done inside `account` sign-out (waits at most 3 s) |
| Message preferences | `NativeProfile::message_prefs` / `save_message_prefs` (`settings::MessagePrefs`) |
| Details panel open | `NativeProfile::details_open` / `save_details_open` |
| Time formats (`time.ts`) | `local_time::{short_time, day_label, clock_time, message_time, relative_time, same_day}` |
| Drafts | 1.0.0 kept them in memory only; the window keeps them |

## Voice servers: people and administration

| 1.0.0 feature | Core |
| --- | --- |
| Online members, avatar, away message, time-out | `View::members` (`Member::avatar`, `away_message`, `timeout_until`) |
| Everyone incl. offline, last seen | `Community::known`: asked for with each connection to a server that lists `members.list`, and kept current by member events |
| Roles (colour, hoist, position, mentionable, permissions) | `Community::roles`, `role(id)`, `name_colour`, `hoisted`, `author_colour` |
| Role create/update/delete/reorder | `Request::CreateRole`, `UpdateRole`, `DeleteRole`, `ReorderRoles` |
| Member roles, Admin | `Request::MemberRoles`, `MemberAdmin` |
| Bans, unban | `Request::ListBans` → `Community::bans`; `Request::Unban` |
| Privilege key | `Request::RedeemKey` |
| Leave server (deletes local keys) | `Request::Leave` → session ends with `Error::Left` |
| Away message | `Request::AwayMessage` (saved) + `Command::Away` |
| Voice on another device, take it back | `Community::elsewhere`; `Command::Join(channel)` |
| Typing | `Request::Typing(channel)`; `Community::typing_in(channel)` |
| A server's own icon | `ServerInfo::icon` (`/api/server-icon?v=n`, on servers with `server.icon`); `Command::picture(ServerPicture::Icon(path))`, always square. Fetching it keeps it for the bookmark in `native-server-icons-v1/`: `Discovery::server_icons()` reads those, asking no server, and `forget_server_icon(address)` deletes one. Set or remove: `server_icon::Picked::open(path)`, then `Command::server_icon(Some(picked) or None)`, whose error is for the person. Needs `server.manage` |
| A server's name and default name colour | `Request::UpdateServer(ServerChange)` on servers with `server.update` (`community::RENAMES`), sending only the fields set; `name_colour: Some(None)` takes the colour away. `community::server_name(text)` cleans and checks a name as the server does. The answer and the `server` event both update `Community::server`. Needs `server.manage` |
| Webhooks | On servers with `webhook::FEATURE` (`webhook`), for people with `webhook::MANAGE` (`webhook.manage`): `Request::ListWebhooks` → `Community::webhooks` (`webhook::Webhook`, oldest first, `ready` once the server holds the channel's key), or why not in `webhooks_refused`, with no outcome in `result` either way; `CreateWebhook { number, name, channel }`, `UpdateWebhook { number, id, name, channel }` (None leaves one as it is), `RegenerateWebhook { number, id }` and `DeleteWebhook(id)`. The caller's `number` comes back in `Community::webhook_answer` with whether it was taken; a refusal is also in `result`, in words. The answers keep the list current; other people's changes aren't told, so list again when showing it. Creating and regenerating also fill `Community::made_webhook` (the number and a `webhook::Made`), whose `address(&community)` is the only time the address is known: None while the server takes no posts (`Community::integrations_port`). Take it and send `ForgetWebhook(number)` at once, also when nobody waits for it any more: until then it is in every copy of the view. The core drops it too on a newer request for an address and when its webhook is deleted. Never log it; Debug leaves it out. `Made` wipes its own copies, but not what a text field, a screen reader or the clipboard was given. Making, moving and regenerating need `Details::can_send_text` in the channel. `webhook::name(text)` cleans and checks a name as the server does |
| Bots | On servers with `bot::FEATURE` (`bot`), for people with `bot::MANAGE` (`server.manage`): `Request::ListBots` → `Community::bots` (`bot::Bot`: who made it, who holds its token, `needs_token`, `devices`), or why not in `bots_refused`; `CreateBot { number, name }`, `UpdateBot { number, id, name }`, `RegenerateBot { number, id, remove_devices }` and `DeleteBot(id)`. They answer as webhooks do: `bot_answer` with the caller's `number`, `result` in words. Creating and regenerating fill `made_bot` (the number and a `bot::Made`), whose `token.secret()` is told only this once. Take it and send `ForgetBotToken(number)` at once, also when nobody waits for it any more. Never log it. Other people's changes aren't told, so list again when showing it. `RemoveDevice(id)` takes one of a bot's devices away. `bot::name(text)` cleans and checks a name |
| Bots that need a new token | `Community::bots_need_token` (`bot::NeedToken { seq, bots }`): what this person just did (a role, a permission, a ban) ended those bots' tokens. Any request can. Tell it once for each new `seq`; a bot leaves the list when this app gives it a token or deletes it. Listed bots get `needs_token` at the same time |
| A bot among the members | `Member::kind`, `KnownMember::kind` or `View::kind_of(id)` (`AuthorKind::Bot`). It is an ordinary member: roles, mentions, unread and time-outs shown as for a person. `Standing::allowed` offers only `info`, and `lift_timeout` while one it got from the anti-spam limits runs (`Action::Timeout(0)`). The server refuses the rest, and a nickname, so offer neither |
| Commands | `Community::commands` (`command::BotCommands`, those with commands only, connected or not; `View::online(id)` tells). Whether the open channel lets this person use them: `TextView::can_command` (`command::USE`, also in `CHANNEL_PERMISSIONS`). Send one with `Command::Invoke(Post { nonce, channel, reply, .. }, command::Invocation { bot, name, args })`; the core writes the words, and answers in `TextView::sends` as for `Command::Post`. `Invocation::fits(&command)` says what is wrong beforehand. The server doesn't tell whether a bot can see a channel. A bot that is away can still be asked, but never answers |
| Custom emoji, category pictures | `Community::emojis`, `category_images`; `Command::picture(ServerPicture)` |
| Client info | `Request::Info(user)` → `Community::info` (`MemberInfo::stats`: network loss over the last 10 s, rates over the last second). `version` and `os` are what their app told a server that lists `client.info`; the shell says what this app is with `client_info::introduce(version, os)` at startup, and each Connection tells such a server once |

## Connection

Several Connections are open at once, one feed each, with voice on one of
them ([ADR 0011](../adr/0011-several-connections-voice-on-one.md)).

| What | Core |
| --- | --- |
| Open one | `Discovery::open(address, Open)` → `Feed`: `Open::Person { password, channel }` (someone waits for it), `Open::Launch { channel }` (back where voice was), `Open::Background` (keeps a bookmark connected). Dropping the feed disconnects. A second feed to one server waits until the first has closed; feeds to different servers don't wait for each other |
| Which to keep open | `Discovery::staying()` (addresses, in the order shown); "Stay connected" is `Discovery::stay_connected` / `set_stay_connected(address, on)`, or `Layout::stays` / `set_stays` in a layout that is then saved. On unless switched off, and kept on this computer only |
| A saved server password | `Discovery::save_password(address, server_id, password)`, `forget_password(address)`, `saved_passwords()` → `SavedPassword { address, refused }`, never the password. Sealed in `native-server-passwords-v1.sealed` by address and account, bound to the server's identity (`server_password.rs`). Every open and reconnect uses it by itself, after a kept invite and only once the certificate and identity are checked. Refused: `Error::SavedPasswordOver` (`Needs::Password`), kept but not sent again in this run until replaced. Goes with the bookmark, its address, its identity and Leave server; signing out keeps it |
| Where an invite leads, while connected | `Command::Community(Request::OpenInvite(number, link))` where the server has `community::OPENS_INVITES` → `Community::opened_invite` `(number, Ok(channel or None) \| Err(words))`. Joining it is a normal `Command::Join` |
| Which have a feed | `Discovery::connected()`: connected, connecting, reconnecting or closing |
| What a quiet one needs | `Update::Ended(error)` with `error.needs()`: `Needs::Password` ("Needs password"), `Trust(fingerprint)` ("Not trusted yet"), `Changed(fingerprint)` ("Certificate changed"), `Identity`, `SignIn`. None: it ended for good, as when banned. It isn't tried again until opened anew |
| Someone opens one that is still trying | `Remote::retry_now()`: at once, ahead of the background |
| Voice on one | the core's doing: when `Command::Join` succeeds on one server, the channel on any other is left. A Connection that comes back doesn't take voice from a later choice |
| Trying again | while "Stay connected" is on, for ever: after 2, 5 and 10 s, then every 30 s, after 15 attempts every minute and after 25 every five (`Update::Reconnecting(n)`, where `n` passes 15). Off, or opened with the older `connect` functions: 15 attempts |
| Sign-in queue | `logins.rs`: two at once, 12 voice passes a minute in the background and 16 in all (the website allows 20), those a person waits for first |
| Removed on another device | kept while it has a feed; `Discovery::removed_elsewhere()` lists them after `sync()`. Drop the feed and sync again to let it go |
| Signing in or out, quitting | `Discovery::account` and `shutdown` end every feed, which then gives no last update (`next()` is None) |
| Set on all, or on one | Mute, deafen and `Command::Audio` are taken up from the last one set anywhere when a Connection goes into voice. `Command::{Devices, Away, Whispers}`, `Request::{Status, AwayMessage}` and `client.activity` reach only the Connection they are sent on: send them to each. A status whose emoji is one server's own (`CustomStatus::picked_on`) goes to the others without it |

| 1.0.0 feature | Core |
| --- | --- |
| Server name, colour, features | `Community::server` (`ServerInfo::has`) |
| Next retry, "Try now" | `Remote::next_retry()`, `Remote::retry_now()` |
| Voice offline | `Community::service` |
| Ban reason, restart message, device limit | `Update::Ended(Error::Banned(reason) / Closing(msg) / TooManyDevices(msg))` |
| Connect on startup, resume | `NativeProfile::startup_target`, `set_connect_on_startup`, `save_resume`; `Discovery::connect_on_launch(index, channel)` (keeps trying a server it can't reach; never takes voice from another device, waiting for the member list; `Voice::back` says when it couldn't go back) |
| Quality, ping, loss | `Community::quality` |
| Own media stats, developer stats | `Community::stats`; `Request::DeveloperStats(true)` → `Community::developer` |

## Text

| 1.0.0 feature | Core |
| --- | --- |
| Who reacted | `Message::reactors` (aligned with `reactions`) |
| Author avatar, role colour | `Message::author_avatar`; `Community::author_colour(id, &members)` |
| Inline images, audio, video | `Message::attachments`; `Command::media(channel, id, index)` → `text::Media` (bytes, decoded `picture`) |
| Who wrote it | `Message::kind` (`AuthorKind::{Person, Webhook, Bot}`); the name to show is `View::message_author(&message)`, as a webhook may name itself (`shown_name`) and give itself a picture (`shown_picture`, in `pictures`). In a line shared with other text, `kind.short_name(name)`; without a tag, `kind.named(name)`. Never look a webhook's `author_id` up among people |
| Embeds (new) | `Message::embeds` (`text::Embed`), at most 10 and 6000 characters; `text/embed.rs` has the limits. Filled with `Message::set_webhook(webhook, embeds, pictures)` or, for a bot, `set_embeds`. Pictures: `Message::pictures` (`PictureSlot`), named by `name` in the embeds and the webhook's `avatar`, and to be fetched with `Command::media` at `embed::picture_index(n)`. `id` is there only when the signed message and the server's own list agree on the picture (`webhook::Picture::file`); its bytes are checked against the signed type and size and must decode (`avatars::fetched`), else the command fails and the link or the default picture is shown |
| Webhook messages (new) | `text/webhook.rs` ([ADR 0012](../adr/0012-the-server-holds-a-key-for-channels-with-a-webhook.md)). Only one signed by the server's webhook device, as pinned here on first sight, is shown; any other is `Content::Unreadable` with `kind` still `Webhook`. `TextView::webhook_reads`: the open channel has a webhook, so the server can read it. `TextView::webhook_still_reads`: it has none, but the server was given the key in use, so it can read it until the next one; the next message sent makes that key first. A channel that gets a webhook has a line in the Server log. `TextView::webhook_key_changed`: the server presents another device than the one pinned, which is given no key; the Server log says so too. The `webhooks` event reaches the text side through `Session::webhooks`, and the channel list through `Session::rooms` once it was read and found whole. An `ok` reply with `webhook.channelId` reaches `Text::webhook_answered`, which makes a channel's first text key, so whoever sends `webhook.create` or `webhook.update` has nothing more to do |
| A command somebody used | `Message::command` (`command::Invocation`), only when the server's word and the sender's signature agree ([slash-commands.md](slash-commands.md)); otherwise the message is plain text. The arguments' ids may name nothing. None once the message was edited. Show its record, never the message's text, which may say something else: `Invocation::as_read` with a name for each id (`Invocation::words` is the text that is sent, not one to show). Quotes, notifications, search and `Message::plain()` already go by the record |
| Search | `Command::Search(text)`, `StopSearch`, `ClearSearch` → `TextView::search` (`search::Status`, `Hit`) |
| Notification with sender and text | `TextView::alert`; `View::notification(&alert)` → (title, body). `Alert::kind` and `shown_name` say who wrote it: "Deploys (webhook): …". A webhook's message never counts as a mention, so it raises one only where the person asked for all messages. A bot's counts as a person's does, mentions too |

## Security

Security codes are gone from the interface: new devices and keys are trusted
as they arrive. `Request::SecurityCode` and `ConfirmCode` remain in the core
for `examples/community_probe.rs` only.

| 1.0.0 feature | Core |
| --- | --- |
| Own devices | `Community::security.own_devices`, kept current from the server's device list. Shown in Settings, Devices, under the account's devices |
| Remove a device | `Request::RemoveDevice(id)` |
| Reset keys for a server | disconnect; `NativeProfile::reset_keys(index, user)`; connect; then `RemoveDevice(old)` |

## Account devices

The computers and phones signed in to the Invid.au account. This is the
website's list; voice servers never get it or its names.

| Feature | Core |
| --- | --- |
| This computer's name | the shell calls `account_devices::introduce(name)` at startup; signing in and renewing the session send it with the app's version and system |
| List, rename, sign out one or all others | `Discovery::account_devices(DeviceRequest)` → the list after the change, this device included |
| A name before it is sent | `account_devices::device_name(text)` tidies it, or says why it can't be used |
| A website without the feature | `Error::Inaccessible` when listing |

## Saved settings (sealed, starting from 1.0.0's)

| 1.0.0 feature | Core |
| --- | --- |
| Notification levels, mutes, suppression | `NativeProfile::server_notify(id)`; apply and save with `Command::Notify(ServerNotify)` |
| Folded categories | `NativeProfile::collapsed` / `save_collapsed` |
| Hotkeys (13 actions) | `NativeProfile::voice_settings()` (`VoiceSettings::hotkeys`, `HotkeyAction::ALL`) / `save_voice_settings`; the shell binds them while connected (`screens/voice/hotkeys.rs`) |
| Share choices, panels | `VoiceSettings::{share_height, share_fps, share_audio, show_log, show_users, group_by_role}` |
| Remember mute and deafen | `VoiceSettings::remember_mute` (sessions start muted from it) |

## Screen share

| 1.0.0 feature | Core |
| --- | --- |
| Source thumbnails | `ShareView::sources` → `Sources::thumbnails` (Windows); `share::thumbnail(jpeg)` |
| Watching several shares | `Command::Watch` for the main one; `Command::Tile { user, area }` for more (`ShareView::tiles`) |
| Your own share's preview (new) | `Command::Preview(true)` while the share popover's live pane shows, `false` when it closes: the engine decodes this device's share only then (`stage::latest(me)`), asking its encoder for a keyframe to start from |
| Share quality on a bad connection (new) | `ShareView::sending` (`Sending`: kbps, fps, height now and as chosen, ladder `level`, `reason` `Reduced::{Upload, Viewers}`; `reduced()` for "Reduced for connection"); the engine's ladder in `engine/src/share/ladder.rs` |
| How watched shares arrive (new) | `ShareView::arriving`: sharer → `Arriving { fps, loss_tenths, delay_ms, keyframes_expired }`, each second |
| Keyframes that can't arrive (new) | Linux encodes with OpenH264's rate control off: `encoding::Quantiser` keeps every frame within `keyframe_budget` (a quarter second of the bitrate, 32 to 128 kB), making a too-large frame again as a coarser keyframe, and as a last resort a smaller picture for 30 s. Receivers give a frame 150 ms plus 2 ms a datagram (up to 1 s) to arrive. `Sending::{largest_keyframe, trouble}`: `Trouble::Keyframes` when deltas were held 5 s for a keyframe that fits the upload, `Trouble::Viewers` when a viewer reported frames but no pictures for 5 s ("Viewers can't see your screen"); a Linux viewer's tile says when no full picture arrived for 5 s. `share::keyframe_diagnostics()` for the diagnostics |
| Keyframe requests and receiver reports (new) | Engine only, on servers with `share.feedback` (`local.config` `shareFeedback`); `engine/src/share/feedback.rs`. This app declares `share.keyframe` in `client.caps` there; only while every other member of the channel lists it (`shareKeyframePeers`) does the encoder drop its 2 s rebuild for requested IDRs and one every 10 s, so viewers on older apps never wait long for a picture |

## Headless

For programs that run on a machine without a desktop, such as a bot on a bare Linux server ([ADR 0013](../adr/0013-a-headless-core-with-a-key-file.md)).

```toml
invid-core = { path = "../core", default-features = false }
```

The default feature `desktop` is the app's build. `invid-engine`, `invid-devices` and `invid-capture` have one of the same name, which core's turns on. Without it:

| Stays | Not there |
| --- | --- |
| Discovery, TLS, the account, voice passes, sessions and reconnecting | Sound devices: `audio_profile::list_devices` is empty, sounds and voice notes don't play or record |
| Text: archive keys and MLS groups, files, pictures, search, webhooks | Voice: `Command::Join` sets the notice "This device cannot join voice." and asks the server nothing |
| `community::Request`, roles, moderation, the Server log | Screen sharing and watching a share |
| Every sealed file, with a key file | Playing video attachments (they can still be downloaded), and downloading Cisco's codec |
| | On Linux the desktop's keyring: `KeyStore::System` fails there. On Windows DPAPI stays |

The program links only libc, libm and libgcc on Linux: no PipeWire, PulseAudio, X11, Wayland, D-Bus or GTK. `scripts/check-headless.sh` checks that, and CI builds and tests this core on Linux, before the desktop's libraries are installed, and on Windows. The code that decodes sound (Symphonia, Opus) is still compiled in; it needs no library. `examples/headless_probe.rs` is a small client, run by `tests/headless.mjs`. `examples/bot_probe.rs` is a bot, run by `tests/bot.mjs`.

Build it by itself (`-p`). In one `cargo` command with the app, Cargo gives both the app's features.

| What | Core |
| --- | --- |
| Open a profile | `NativeProfile::open_with(folder, vault::KeyStore::File)`. The folder is given in full; if it is missing it is made, private to the user. Opened first, it gets a new key and an empty profile. `NativeProfile::open(folder)` is `KeyStore::System`, the app's |
| Its key | `native-profile.key` (`vault::KEY_FILE`) in the folder. Other files may be there too, but none named `native-…` or ending in `.sealed` |
| A server | `add_server(address, name)`, then `Discovery::trust(address, fingerprint)` once, with the certificate's SHA-256 as the operator gave it. `Discovery` has its own runtime: drop it outside asynchronous code |
| A device | made at the first connection to a server, as in the app, and sealed with the same key |
| Sign a bot in | `Discovery::open_bot(address, bot::Token::new(text)?)` → `(Feed, mpsc::Receiver<text::Incoming>)`. No account and no password. The token isn't kept: give it at each start |

**A bot's session.** It is an ordinary `Feed` that tries again for ever, with `Community::is_bot` true. It ends for good with `Error::BadToken` (no bot has this token), `BotTokenOver` (it got another one, or a change to roles ended it) or `BotDeleted`: the same token will never work again, so don't try it again. `Error::TooManyDevices` means that its two devices are registered elsewhere, and one has to be removed. `Error::Discovery(Failure::Untrusted(_) | Changed(_))` needs `trust`. Too many wrong tokens are `Error::SlowDown`, which is waited out. So is a server that stops, or is too busy, while the bot signs in. The first sign-in with an empty folder connects twice, since only the server can say which bot a token is for.

**What is said.** Each new message by someone else, in any channel the bot can view, comes once through the receiver as `text::Incoming`, after its sender was verified, whether or not a channel is open. `command` is there only for a verified command by a person; compare its `bot` with the bot's own id, and check the arguments, whose ids may name nothing. A command is told only within 5 minutes of `sent_at`, by the clocks of its sender and of this computer. Edits, deletions and what was said while the bot was away don't come, but a dishonest server can serve an edit of plain text as a new message.

**Who says it.** `device` signed it. `device_first_seen` is when this bot first saw that device, over every start with the same folder, and `device_added` says that its person already had another here then. `device_is_new(ago)` is both: added, less than `ago` before now. Refuse or hold back what can't be undone from such a device ([slash-commands.md](slash-commands.md), "Acting on one"). For someone wholly new here `device_added` is false: look at `device_first_seen`. Other keys for a known device are refused in a bot's session, with a line on stderr, and what it signs isn't told.

**What is missed.** `Discovery::open_bot_session(address, token)` gives a `BotSession { feed, messages, changes, missed }`; `open_bot` is the same with `messages` alone. `changes` has each message that was edited, deleted, pinned or reacted to in any channel the bot can view, as it is now. `Missed::counts()` → `MissedCounts`, which only grow: `full` (of more than 1024 messages or changes waiting to be taken, further ones are lost), `keys` (no key came: at most 256 a channel and 4096 in all wait for theirs, and none past the end of the session) and `late` (signed too long ago, or by a clock that is wrong). Look at it from time to time, and say so in the bot's log when one grew.

**Many channels.** A device takes part in at most 32 live text groups at a time, and a bot is in the group of every channel it can view where someone has written since the server started. In a 33rd it doesn't answer the server's exchange. The first message there stalls: the server gives up on the bot after two tries of 8 seconds, the sender may be told "Encryption could not be confirmed. Try again in a moment.", and the group then forms without the bot. The bot still reads that channel, from the archive (`Incoming::live` is false), but can't write there. This lasts until it is in fewer groups, and they don't end by themselves when a channel goes quiet: they end when the bot can no longer view the channel or connects again. So a bot's owner should let it view only the channels it works in, at most about 30: take `channel.view` away from its role elsewhere, and on a large server from the start.

**What it says.** `Command::Post(Post { .. })` to any channel, answered in `TextView::sends`. `Request::SetCommands(Vec<SlashCommand>)` replaces the list of what it can be asked for; send it once after each start. As in the app, outcomes are shown in the view, where the latest takes the place of the one before. A program that has to say what became of each request uses `asked::ask(|answer| Asked::…)` instead, which gives a `Command` and where its own answer comes: `Act`, `Post`, `Edit`, `History`, `Moderate` and `Community`. None of them needs the channel open. A `Denied` has words for a person and a `Why`: `Refused` with the server's `error` code and how long to wait, `Invalid`, `NotYet` (never sent, may work in a moment) or `Unknown` (sent, and nobody knows whether it was done). If the connection ends, the sender is dropped, which means the same as `Unknown`. `Command::Join` is refused with the notice "A bot can't join voice."

The folder may be reached through a link, as `/var/lib/<name>` is with systemd's `DynamicUser=yes`; the app's may not. A first start that was cut short is taken up again: a key file that is empty or incomplete is replaced while nothing in the folder is sealed.

`open_with(folder, KeyStore::File)` fails with the kinds below. It never changes a profile or its key then, but it may have made the folder and its lock file, `native-profile.lock`.

| `ErrorKind` | Why |
| --- | --- |
| `InvalidInput` | The folder isn't given in full. With `KeyStore::System`, also when the folder is a link |
| `NotFound` | There is a profile but no key file: the key was lost, or the profile is the app's, in a folder of its own choosing. A new key is never made then, as it could open nothing |
| `PermissionDenied` | The folder is the app's own data folder (`au.invid.desktop`) or in it, whatever it holds; nothing is made there. Or the key file can be read or written by others, is another user's, is a link or not a plain file, or has a second name. On Linux only, also when the folder is another user's or others can write to it. With `KeyStore::System`, the folder has a key file (`vault::has_key_file(&error)` tells that from the rest) |
| `InvalidData` | The key file is damaged, or is not the one this profile was sealed with. On Windows, also when another account made it |
| `WouldBlock` | Another program has the profile open |

Other kinds are the system's own, such as a full disk.

**Who can read the key.** Whoever can read the key file and the folder has the device's private keys and every text key kept there: they can read what the bot could, and sign as its device. That is the trust a bot's token file has, so keep the folder as you keep the token, and leave it out of backups others can read. On Linux the file has mode 600 and holds the key itself, so root, and anything running as the same user, can read it; run a bot as a user of its own. On Windows the key in it is sealed with DPAPI for the user who made it: a copy is of no use to another user or on another computer, and it has to be opened by the account the bot runs as. If the key may have leaked, remove the bot's device from the server and start with a new folder.
