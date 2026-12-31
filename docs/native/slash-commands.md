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
4. the server's `command` is there and names the same bot and the same command.

Otherwise it is shown as plain text and no bot is told of a command. The server's word alone says nothing about what the sender wanted, and the sender's alone doesn't say that they may use commands there. Arguments come from the plaintext only: the server never has them.

## Acting on one

A bot acts on a new message only (`message`), once for each `uid`:

- An edited message keeps its command and never asks again. Editing changes the words; the app signs the original's record again beside them, and the server keeps its own `command` as it was.
- A message held back and delivered later could be an old order. `Incoming` tells of one only if it came through the live group, which takes each message once, or if the time its sender signed is within 5 minutes of this computer's. So a bot's clock has to be about right.
- What was sent while the bot was away is not told when it returns.
- A bot checks that `bot` is its own id, and the arguments against what it takes now: the sender may have seen an older list.

## The words

The app writes the body from what was chosen: `/roll sides:20 why:for luck who:@ana where:#general`. Names of people in it mention nobody. They are for reading only and are never parsed: a message with the same words and no record is just those words.

## Checking an implementation

`native/core/tests/fixtures/command-v1.json` has one message with an argument of each type, made by a separate program, with every step between: the text key, the associated data, what is hashed and what is signed.
