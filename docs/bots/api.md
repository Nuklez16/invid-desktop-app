# The bot API

`invid-bot` offers one bot to programs on the same computer: requests over HTTP and events over a WebSocket, both under `http://127.0.0.1:7087/v1`. Setting it up is in [the guide to bots](../user/bots.md). The [examples](examples/) are whole bots in Node and Python.

It is not Discord's API, though some of it looks alike. The version in the path changes only if something here is taken away or changes its meaning. Fields and events may be added, so ignore those you don't know.

## Using it

Every request, and the WebSocket's, needs the key from the file `api-key` in the state folder:

```
Authorization: Bearer <key>
```

```sh
curl -H "Authorization: Bearer $(cat ~/dice/api-key)" http://127.0.0.1:7087/v1/self
```

A request with an `Origin` header is refused, which keeps web pages out, and so is one whose `Host` isn't `localhost`, a loopback address (any IP address with `--allow-remote`) or the name given with `--allow-host`. A connection has 3 seconds to show the key, and ends after a request without it.

Bodies are JSON of up to 64 KB, and a field that isn't listed here is refused. The type of the body doesn't have to be declared. Answers are JSON, or nothing with status 204.

A message's, person's or bot's id is a number below 2^53, a channel's or a role's is text. Times are in milliseconds since 1970.

### Errors

```json
{ "error": { "code": "slow_down", "reason": "slow_mode", "message": "Slow mode is on. Try again in 4 s.", "retry_after": 4 } }
```

`message` is for people and may change. Go by the status and `code`. `reason` is there when the voice server refused, and is its own code for it, such as `slow_mode`, `timed_out` or `limit`; it can be one that isn't listed here.

| Status | Code | |
| --- | --- | --- |
| 400 | `invalid` | The request isn't as described here |
| 401 | `unauthorized` | The key is missing or wrong |
| 403 | `origin`, `host` | Not from a local program: see above |
| 403 | `forbidden` | The bot may not do that |
| 404 | `not_found` | No such path, channel, message, role or member, or the bot can't see it |
| 408 | `timeout` | The body took more than 10 seconds to come |
| 413 | `too_large` | The body is larger than 64 KB |
| 422 | `is_a_bot` | That can't be done to a bot |
| 422 | `refused` | The server, or `invid-bot` before it, refused it for the reason in `message` |
| 426 | `websocket` | `/v1/events` takes only a WebSocket |
| 429 | `slow_down` | Too fast, or too many requests are waiting. Nothing was done. Wait `retry_after` seconds, also in the `Retry-After` header |
| 500 | `failed` | A fault in `invid-bot`. It may have been done |
| 503 | `not_connected` | The bot isn't connected to its server now |
| 503 | `not_ready` | The list of members hasn't come yet, or the channel's encryption isn't ready. Nothing was done: try again in a moment |
| 503 | `full` | There are 16 WebSockets or 128 connections already |
| 504 | `unknown` | It was asked, but no answer came: it may have been done |

Each answer is for its own request, however many are made at once. A request that changes something is carried through even if your program stops waiting or disconnects.

After 504 nobody knows whether it was done, so look before you repeat a request. Read the channel's latest messages, for one, before you send a message again. After any other error nothing was changed, except 500.

### Limits

The server lets a bot make 60 requests at once and 20 a second after that, whatever they are, and has its own limits on how fast anyone posts. Slow mode counts for bots too.

## Requests

Paths are under `/v1`. `{channel}` may be a text channel, a voice channel (its chat) or a thread.

### The bot and its server

**`GET /health`** is for a monitor. The status is 200 while the bot is connected and 503 while it isn't, with the same body:

```json
{ "connected": true, "attempt": 0, "disconnected_since": null, "version": "1.20.0", "seq": 118, "clients": 1, "clients_dropped": 0, "messages_lost": 0, "lost": { "full": 0, "keys": 0, "late": 0 } }
```

`attempt` counts tries to reconnect, and `disconnected_since` is the time the connection was lost, or `invid-bot` started. It tries for ever, in the end every 5 minutes, so have your monitor say so when that time is long ago. `seq` is the number of the last event, `clients` how many WebSockets are open, and `clients_dropped` how many were let go for being too slow. `messages_lost` counts messages that weren't told to you, and `lost` says why:

- `full`: messages and changes that came faster than `invid-bot` could take them;
- `keys`: messages whose key didn't come;
- `late`: commands that were signed more than 5 minutes before they could be told, or by a clock that is wrong by as much. If this grows, check the time on the bot's computer first.

**`GET /self`**

```json
{ "id": 4503599627370501, "name": "Dice", "roles": ["role_x"], "permissions": ["channel.view", "text.send"], "timeout_until": null }
```

`permissions` are those for the whole server. A channel can add to them or take from them.

**`GET /server`**: `{ "id": "…", "name": "…", "version": "1.14.0" }`

**`GET /roles`**: a list of

```json
{ "id": "role_x", "name": "Crew", "colour": "#3b82f6", "position": 2, "permissions": ["member.kick"], "mentionable": false }
```

### Channels

**`GET /channels`** lists what the bot can see, in the server's order. **`GET /channels/{channel}`** gives one.

```json
{ "id": "ch_x", "name": "general", "kind": "text", "category": "cat_x", "topic": "", "description": "", "slowmode": 0, "can_send": true, "can_manage_messages": false }
```

`kind` is `text`, `voice` or `category`; a category has only `id`, `name` and `kind`. `slowmode` is in seconds. Threads aren't listed: you learn a thread's id from a message in it.

### Messages

A **message**:

```json
{
  "id": 812,
  "channel": "ch_x",
  "author": { "id": 11, "name": "Ana", "kind": "person" },
  "state": "ok",
  "content": "Hello",
  "created_at": 1798790400000,
  "edited": false,
  "pinned": false,
  "mine": false,
  "reply_to": null,
  "reactions": [{ "emoji": "👍", "count": 1, "me": false, "users": [12] }],
  "attachments": 1,
  "files": [{ "name": "cat.png", "type": "image/png", "size": 48213 }],
  "command": null
}
```

- `author.kind` is `person`, `bot` or `webhook`. **To tell who wrote something, go by `author.kind` and `author.id`, never by `author.name`.** A name is the nickname if they have one, two people can have the same, and a webhook can use anyone's.
- `content` is null unless `state` is `ok`, `webhook`, `unverified` or `unencrypted`. `ok` means that it was decrypted and that its author signed it: **do nothing on the word of any other**. `webhook` means that it came through a webhook. No member signed it: its text and the name shown come from whoever has the webhook's address, or from the server itself. `waiting` means the key hasn't come yet, and `unreadable` that it can't be read.
- `command` is `{ "bot": …, "name": "…" }` on a message that asks a bot for something.
- What files contain can't be read through this API, and files can't be sent. Neither can embeds.

**`GET /channels/{channel}/messages?limit=50&before={id}`** gives messages, oldest first: the latest ones, or those before `before`. `limit` is 1 to 100. Deleted ones are left out, so fewer than `limit` means that there are no older ones. If a part can't be read, the answer is an error and not a shorter list.

**`GET /channels/{channel}/messages/{id}`** gives one.

**`POST /channels/{channel}/messages`** sends one, and answers 201 with `{ "id": 813, "channel": "ch_x" }`:

```json
{ "content": "You rolled **4**.", "reply_to": 812 }
```

`content` is 1 to 4000 characters, with the app's formatting, links such as `[the page](https://example.com/)`, and mentions. `reply_to` may be left out. The first message in a channel can take up to a minute, while the bot makes or gets the channel's key.

`<@11>` mentions a person or bot. `@everyone`, `@here` and roles, `<@&role_x>`, mention nobody unless you say so, because a bot that repeats what somebody wrote would otherwise call everyone for them:

```json
{ "content": "<@&role_x> the server restarts at 9.", "allowed_mentions": { "everyone": false, "roles": ["role_x"] } }
```

`everyone` is for `@everyone` and `@here`. `roles` lists the roles that may be mentioned. Any other mention of these kinds stays readable, but `invid-bot` puts an invisible character (U+200B) after its `@`, so that it is plain text for every app. This also happens inside code, and counts towards the 4000 characters. The bot needs the permission to mention everyone as well.

**`PATCH /channels/{channel}/messages/{id}`** with `{ "content": "…" }` changes one of the bot's own. It takes `allowed_mentions` too: an edit without it breaks the mentions that were allowed before.

**`DELETE /channels/{channel}/messages/{id}`** deletes one: its own, or anyone's with **Manage messages**.

**`PUT`** and **`DELETE /channels/{channel}/messages/{id}/reactions/{emoji}`** add and take back the bot's reaction. The emoji is percent-encoded, such as `%F0%9F%91%8D`, or `:name:` for one of the server's own.

**`PUT`** and **`DELETE /channels/{channel}/messages/{id}/pin`** pin and unpin it.

**`POST /channels/{channel}/typing`** shows that the bot is typing, for a few seconds. 204 says only that it was asked.

Deleting, reacting and pinning go by the message's id alone: the channel in the path isn't compared, and the server checks what the bot may do in the channel the message is really in.

### Commands

**`PUT /commands`** says what people can ask the bot for. It takes the whole list, in place of the one before. The same list again changes nothing, so send it at each start.

```json
[
  { "name": "ping", "description": "Checks that the bot is there" },
  {
    "name": "roll",
    "description": "Rolls a die",
    "options": [{ "name": "sides", "description": "How many sides", "type": "integer", "required": true }]
  }
]
```

A name is 1 to 32 characters out of `a` to `z`, `0` to `9`, `_` and `-`. A description is 1 to 100 characters. `type` is `string`, `integer`, `boolean`, `user`, `channel` or `role`. A bot has up to 50 commands of up to 10 options, 32 KB together. It can change them 20 times a minute.

**`GET /commands`** gives the list as the server has it.

### Members and moderation

**`GET /members`** lists everyone the server knows, connected or not, with bots. **`GET /members/{id}`** gives one.

```json
{ "id": 11, "name": "Ana", "username": "ana", "nickname": "Ana", "kind": "person", "roles": ["role_x"], "online": true, "voice_channel": null, "timeout_until": null }
```

`roles` leaves out `everyone`, which everyone has. An Admin has `admin`.

What follows needs the permission for it, and a role above the other person's. All of it answers 204.

| Request | Body | |
| --- | --- | --- |
| `PUT /members/{id}/roles` | `{ "roles": ["role_x"] }` | Sets all their roles |
| `PUT /members/{id}/roles/{role}` | | Gives one |
| `DELETE /members/{id}/roles/{role}` | | Takes one |
| `PUT /members/{id}/nickname` | `{ "nickname": "Ana" }` | Null takes it away |
| `POST /members/{id}/kick` | `{ "reason": "…" }` | Disconnects them; they can come back |
| `PUT /members/{id}/timeout` | `{ "minutes": 10 }` | Up to 10080, a week. 0 ends it |
| `PUT /members/{id}/mute` | `{ "muted": true }` | In voice, for everyone |
| `PUT /bans/{id}` | `{ "reason": "…" }` | Bans them |
| `DELETE /bans/{id}` | | Takes the ban back |

A reason may be left out.

- Kicking, banning, timing out and muting work only on someone who is connected; otherwise the answer is 404.
- They can't be done to a bot, nor can a bot get a nickname (422 `is_a_bot`). Ending a bot's time-out works.
- A bot can't make bots, webhooks or keys, or join voice, whatever its roles are.

**`GET /bans`**: a list of `{ "id": 12, "name": "sam", "reason": "…", "by": …, "created_at": … }`

## Events

Connect a WebSocket to `/v1/events` with the same `Authorization` header. Each event is one text message:

```json
{ "seq": 119, "type": "MESSAGE_CREATE", "data": { } }
```

`seq` goes up by one with each event, from when `invid-bot` started. Nothing you send is read. The library you use answers pings by itself; a client that doesn't is let go after a minute.

`READY` always comes first, and has the number of the last event before it. If the bot isn't connected to its server yet, it comes once it is. **Events from while you weren't connected aren't sent later.** After you connect again, read what you need with requests.

### READY

```json
{ "api": 1, "version": "1.20.0", "connected": true, "self": { }, "server": { }, "commands": ["ping", "roll"] }
```

`self` and `server` are as from `/self` and `/server`. `commands` are the names the server has now.

### COMMAND

Someone asked this bot for something:

```json
{
  "message": 812,
  "channel": "ch_x",
  "author": { "id": 11, "name": "Ana", "kind": "person" },
  "name": "roll",
  "args": { "sides": { "type": "integer", "value": 20 } },
  "outdated": false,
  "created_at": 1798790400000,
  "sent_at": 1798790399820,
  "device": "5f0c…",
  "device_first_seen": 1798700000000,
  "device_added": false,
  "device_new": false,
  "reply_to": null
}
```

Answer with a message whose `reply_to` is `message`.

It comes only when the person chose the command in their app, signed it, and the server let them use commands in that channel. A message whose text looks like a command is a `MESSAGE_CREATE`. Don't take commands from text: anyone can type it, and none of that was checked.

- `args` has only the options that were given. A `user` is a number, a `channel` or `role` its id as text, and it may not exist: look it up.
- `outdated` is true when the command or its options aren't what the bot takes now, because the person's app had an older list. Don't rely on `args` then.
- `created_at` is the server's time, `sent_at` the one the person's app signed.
- Each command comes once while `invid-bot` runs. It doesn't remember commands over a restart, so a server that isn't honest could send one again within its 5 minutes: for what can't be undone, keep the `id` of each message you acted on and refuse one you have seen. An edit never makes one: an edited command is plain text from then on and comes as a `MESSAGE_UPDATE`.
- Anyone who may use commands can send it. If a command does something only some should do, check the author's roles.

#### New devices

A command is signed by one of the person's devices. Which person a device belongs to is something the bot hears from the server the first time, so someone who has taken over the server could add a device of their own to an Admin and send commands with it. To the bot that looks the same as an Admin with a new phone.

- `device` is the device's id. Its keys can't change after the bot has seen it.
- `device_first_seen` is when this bot first saw it, or null if that was before it kept the time.
- `device_added` is true if the bot already knew another device of this person by then. It stays true.
- `device_new` is true if `device_first_seen` is less than 24 hours ago, or isn't known.

For what can't be undone, such as a ban, a deletion or a deployment, we recommend:

- refuse while `device_new` is true, and say why in the answer;
- when `device_added` is true, also have it confirmed once in a way that doesn't go through the voice server, and keep the ids you have confirmed.

We chose 24 hours because the delay helps only if someone sees the new device in the meantime, and most people open the app within a day. With a few minutes, nobody would. It isn't proof: whoever controls the server can wait a day too, which is why `device_added` matters for the most dangerous commands. Everyone is new to a bot with an empty state folder, so expect this on its first day.

Roles and permissions also come from the server.

### Messages

**`MESSAGE_CREATE`**: a message somebody else sent, in any channel or thread the bot can see. The bot's own, and commands for it, aren't told here.

```json
{
  "id": 812,
  "channel": "ch_x",
  "author": { "id": 11, "name": "Ana", "kind": "person" },
  "state": "ok",
  "content": "Hello",
  "created_at": 1798790400000,
  "reply_to": null,
  "attachments": 0,
  "mentioned": false,
  "command": null
}
```

Only messages that were decrypted and checked come here, so `state` is `ok`, or `webhook` for one that no member signed. `mentioned` is true when it mentions the bot. `command` is there when it asks another bot for something. If you answer other bots, take care that two don't answer each other for ever.

**`MESSAGE_UPDATE`**: a message was edited, pinned, unpinned or reacted to, or something beside its text changed, such as a thread started from it. It is the whole message as it is now, as from a request, the bot's own among them.

**`MESSAGE_DELETE`**: `{ "id": 812, "channel": "ch_x" }`

### Members and channels

**`MEMBER_JOIN`**: someone the server didn't know before. **`MEMBER_UPDATE`**: anything about a member changed: connected or not, roles, nickname, voice channel, time-out. Both have the member as from `/members`. **`MEMBER_LEAVE`**: `{ "id": 12, "name": "sam" }`, when the server forgets someone. Going offline is a `MEMBER_UPDATE`.

**`CHANNEL_CREATE`** and **`CHANNEL_UPDATE`** have the channel as from `/channels`. **`CHANNEL_DELETE`**: `{ "id": "ch_x", "name": "general" }`. A channel the bot can see from now on is a `CHANNEL_CREATE` to it, and one it can't see any more a `CHANNEL_DELETE`. Categories come the same way.

**`RESYNC`**: `{ "what": "members", "count": 1804 }`. More than 100 members, or `channels`, changed at once, as after a reconnection. They aren't told one by one: ask for `/members` or `/channels` again.

After the bot reconnects, these tell what changed in between. Messages from that time aren't told.

### The connection

**`CONNECTION`**: `{ "connected": false }` when the server is gone, and `true` when the bot is back. Until then requests answer 503.

**`MESSAGES_LOST`**: `{ "count": 3, "full": 1, "keys": 0, "late": 2, "total": 7 }`. Some messages weren't told. `count` is how many since the last of these events, `full`, `keys` and `late` are its parts as in `/health`, and `total` counts from the start. They may be in the channel's history.

**`BOT_TOKEN_REPLACED`**: the token doesn't work any more. **`BOT_DELETED`**: the bot was deleted. Both have empty data, and `invid-bot` ends after them.

### Close codes

| Code | |
| --- | --- |
| 1001 | `invid-bot` was asked to stop |
| 4004 | The bot can't go on. The event before it, or the log of `invid-bot`, says why |
| 4008 | The client read too slowly: over 1024 events were waiting, or one couldn't be sent for 10 seconds |

A client that is too slow is always let go in this way and never misses an event unnoticed. Take the events from the socket at once and do slow work elsewhere.
