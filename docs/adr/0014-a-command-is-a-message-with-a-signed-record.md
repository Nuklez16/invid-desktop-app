# A command is a message with a signed record

A slash command asks a bot for something, sometimes something with consequences, such as removing messages. The bot has to know who asked, for what exactly, and that they may. The server can't read messages, and could be dishonest. People in the channel should see what was asked, also in apps from before commands.

## Decision

**It is an ordinary sealed message.** Its text has the command in words, so older apps and the phone app show `/roll sides:20`, and history, replies, search and deletion need nothing new.

**What the bot goes by is a record beside the text**, with the bot, the command's name and its typed arguments, under a signature of its own. It is added to the plaintext as a link preview is (`previewSig`), because older apps ignore a field they don't know but refuse a plaintext of another version. The signature covers the message's signature too, so it belongs to that message alone.

**Two have to agree**: the server, which says that the sender may use commands in this channel, and the sender's signature, which says which command of which bot. Where they don't, it is plain text to everyone, and the bot hears of no command.

**A command is asked once, and soon.** A bot is told of new messages, never of edits or history, and each one once. The time the sender signed has to be within 5 minutes as the bot is told, however the message came. An edit drops the record: the message is plain text from then on. Nothing signed says that a plaintext is an edit, so with the record kept, a server could have served the correction of an old command as a new one.

**The record is read strictly**: objects only, each field once, no others, plain whole numbers. Otherwise two readers could take one signed record for two different orders.

The format is in [docs/native/slash-commands.md](../native/slash-commands.md).

## Considered options

- **Reading the command from the text.** No format to agree on, but names of people and channels are ambiguous, text has to be quoted, and a bot would act on a message pasted by someone who may not use commands. It can't tell a word from an order.
- **A plaintext of a new version.** Every app from before it, and the phone app, would show an unreadable message.
- **A request to the server instead of a message.** The server would see the arguments, or a second path of sealed records would be needed, with its own keys, history and moderation. The channel wouldn't see what was asked.
- **Sealing the arguments for the bot only.** The people in the channel would see an answer without the question. A private command can still be added later.
- **Trusting the server's `command`.** A dishonest server could turn any message into an order.
- **Keeping the record in an edit, with a signed mark that it is one.** The message would go on showing what was asked. But a reader that doesn't check the mark follows an old order, and showing it isn't worth that.
- **Taking a live message whatever its age.** The live group shows each one once, but not when: a server can hold it back while the group lasts.

## Consequences

- The server sees that a message uses a command, which one and of which bot, but not the arguments.
- Everyone who can read the channel sees the arguments. A secret must not be one.
- A dishonest server can keep a command from its bot, or drop its own mark so that the command isn't followed. It can't change one, or make one up in the name of a device the bot knows. It can hold one back for up to 5 minutes, or longer from a sender whose clock is ahead, and could repeat one within that time to a bot that has restarted since.
- It can make one up with a device of its own. Which person a device belongs to is the server's word when the device is first seen, and a server that lists its own as an admin's can sign as that admin. This is what trust on first use means everywhere in Invid, but a bot acts with nobody watching. So a bot is told which device signed and how long it has known it, and refuses other keys for a known device, where the app would take them. A device present when the bot first started can't be judged at all.
- Who may use commands, and which roles someone has, are the server's word as well.
- A clock that is wrong by more than 5 minutes, the bot's or the sender's, makes commands do nothing. The bot can count them.
- An edited command no longer shows as one.
- A new type of argument or a new field is a change to the format: a reader that doesn't know it takes the message as plain text.
