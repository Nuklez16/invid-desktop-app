# Slash commands: the message format

A slash command asks a bot for something: `/roll sides:20`. This page is the format of the message that asks. It is frozen: apps, bots and the phone app read it from here. The code is `native/core/src/command.rs` and `e2ee.rs`; the reasons are in [ADR 0014](../adr/0014-a-command-is-a-message-with-a-signed-record.md). The server's part (`command.set`, the `commands` event, `text.send` with `command`) is in the voice server's `docs/protocol.md`.

## The message

It is an ordinary sealed text message, v1 or v2, live and archived like any other. Its `body` has the command in words, so an app that knows nothing of commands shows those. Two fields are added at the end of the plaintext, after `sig` and, if the message has them, `preview` and `previewSig`:

```json
{
  "v": 1,
  "uid": "…",
  "body": "/roll sides:20 who:@ana",
  "…": "…",
  "sig": "b64url(64)",
  "command": {
    "bot": 4503599627370501,
    "name": "roll",
    "args": [
      { "name": "sides", "type": "integer", "value": 20 },
      { "name": "who", "type": "user", "value": 5 }
    ]
  },
  "commandSig": "b64url(64)"
}
```

`args` holds only the options that were given, in the order the bot lists them.

| `type` | `value` |
| --- | --- |
| `string` | 1 to 1000 characters |
| `integer` | a whole number from −(2^53 − 1) to 2^53 − 1 |
| `boolean` | `true` or `false` |
| `user` | a member's id, a number from 1 to 2^53 − 1 |
| `channel`, `role` | an id as the server writes it: 1 to 128 printable ASCII characters |

At most 10 arguments, each name once. Names of commands and options are 1 to 32 characters of `a-z`, `0-9`, `_` and `-`. The whole plaintext stays within a message's usual 12,272 bytes; a command that doesn't fit isn't sent.

### Exactly how it is written

Two programs that read one record differently would do different things on one order, so a record that isn't written exactly like this is no command:

- `command` and each argument are JSON objects, not arrays, `null` or anything else.
- `command` has `bot`, `name` and `args`; an argument has `name`, `type` and `value`. All are there, none twice, and there is nothing else. An unknown field is refused, not skipped: it might change what is meant. The order and the spacing are free.
- Whole numbers (`bot`, and the `value` of `integer` and `user`) are plain digits, with `-` before a negative one. `20.0`, `2e1`, `-0` and `"20"` are refused.

Check it on the text as it came. Many JSON readers keep the last of two equal keys, or turn `20.0` into `20`, without a word.

A new field or type therefore needs a new version of this format. In the plaintext around it, fields a reader doesn't know are skipped as before, and one of those it knows given twice makes the whole message unreadable.

An id is only what the sender chose. The person, channel or role may be gone, may never have been there, or may be one the sender can't see: whoever acts on it looks it up and decides whether this sender may ask that of it.

## The signature

`commandSig` is an Ed25519 signature by the device key that made `sig`, over

```
bytes("invid-e2ee-command-sig-v1\0" + channelId + "\0" + epoch + "\0" + authorId + "\0" + uid + "\0")
  ‖ SHA-256(bytes(JSON of [sig, command]))
```

`sig` is the plaintext's own string. `command` is hashed as the bytes that stand in the plaintext, not written anew, so the order of its fields and its spacing don't matter to who reads it. The hashed text is `["<sig>",<those bytes>]` with no space added. As `sig` covers the body, a record can't be moved to other words, another message, channel, epoch or author.

Beside the sealed message, `text.send` carries `command: { bot, name }`, which the server checks (the bot has this command, and the sender may use commands there) and passes on with the message.

## Reading one

A message is a command only when all of these hold:

1. it opens and its own `sig` verifies, as for any message;
2. `commandSig` verifies for the same device;
3. `command` keeps to the limits above, with no type but those listed;
4. the server's `command` is there and names the same bot and the same command;
5. for a bot that acts on it, a person wrote it: a command by a bot or a webhook is only words.

Otherwise it is shown as plain text and no bot is told of a command. The server's word alone says nothing about what the sender wanted, and the sender's alone doesn't say that they may use commands there. Arguments come from the plaintext only: the server never has them.

## Acting on one

A bot acts on a new message only (`message`), once for each `uid`:

- **An edit is never a command.** An edited message loses `command` and `commandSig` and is plain text from then on, for everyone, though the server keeps its own `command` beside it. Nothing signed says that a plaintext is an edit, so a server could serve one as a new message. If an edit kept the command, correcting the words of an old `/deploy prod` would sign the order again, today.
- **The time its sender signed has to be within 5 minutes of the bot's clock at the moment the bot is told**, however the message came: live, from the archive, or after waiting for its key. A server can hold back any of these. So the bot's clock has to be right, and so does the sender's. An older command is not told at all, and is counted (`MissedCounts::late`).
- The numbers of messages already told are kept for at least 10 minutes while the program runs, also over reconnections, for each author.
- What was sent while the bot was away is not told when it returns.
- A bot checks that `bot` is its own id, and the arguments against what it takes now: the sender may have seen an older list.

**Ordinary text has less protection.** A bot that acts on plain messages, such as one that answers to a word, should know that a dishonest server can serve someone's edit as a new message, and can deliver an old message late: `sent_at` says when it was signed, which for an edit is when it was edited. Use a command for anything that matters.

**Who signed.** A signature proves which device signed, and which person's it is comes from the server at first sight (trust on first use). A dishonest server can add a device of its own to an admin and sign commands with it. The bot can't tell that from an admin's new computer, but it can tell that the device is new: `Incoming::device`, `device_first_seen` and `device_added`, or `device_is_new(ago)`. Refuse or hold back a command that can't be undone from such a device. A device the bot knows never changes: other keys, or another person, under its id are refused. Roles are the server's word too.

## The words

The app writes the body from what was chosen: `/roll sides:20 why:for luck who:@ana where:#general`. Names of people, channels and roles in it mention nobody. The text of a `string` option goes in as it was typed, so it can mention: `/say text:@everyone` is a real mention, under the sender's usual permission to make one, and a bot that repeats it makes another under its own. The words are for reading only and are never parsed: a message with the same words and no record is just those words.

Its sender may also have signed one command over words that say another: nothing makes the two agree. So an app that knows commands shows what the record says, never the text, and the same goes for whatever is made from it: a reply's quote, a notification, a search result, a pin. Only the words of a message that isn't a verified command come from its text. `Incoming::body` is that text as it was signed: a bot goes by `command`, and does not repeat `body` as what was asked.

## Checking an implementation

`native/core/tests/fixtures/command-v1.json` has one message with an argument of each type, made by a separate program, with every step between: the text key, the associated data, what is hashed and what is signed.
