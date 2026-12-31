# A command is a message with a signed record

A slash command asks a bot for something, sometimes something with consequences, such as removing messages. The bot has to know who asked, for what exactly, and that they may. The server can't read messages, and could be dishonest. People in the channel should see what was asked, also in apps from before commands.

## Decision

**It is an ordinary sealed message.** Its text has the command in words, so older apps and the phone app show `/roll sides:20`, and history, replies, search and deletion need nothing new.

**What the bot goes by is a record beside the text**, with the bot, the command's name and its typed arguments, under a signature of its own. It is added to the plaintext as a link preview is (`previewSig`), because older apps ignore a field they don't know but refuse a plaintext of another version. The signature covers the message's signature too, so it belongs to that message alone.

**Two have to agree**: the server, which says that the sender may use commands in this channel, and the sender's signature, which says which command of which bot. Where they don't, it is plain text to everyone, and the bot hears of no command.

**A command is asked once.** Editing its message changes the words only. A bot is told of new messages, never of edits or history, and each one once.

The format is in [docs/native/slash-commands.md](../native/slash-commands.md).

## Considered options

- **Reading the command from the text.** No format to agree on, but names of people and channels are ambiguous, text has to be quoted, and a bot would act on a message pasted by someone who may not use commands. It can't tell a word from an order.
- **A plaintext of a new version.** Every app from before it, and the phone app, would show an unreadable message.
- **A request to the server instead of a message.** The server would see the arguments, or a second path of sealed records would be needed, with its own keys, history and moderation. The channel wouldn't see what was asked.
- **Sealing the arguments for the bot only.** The people in the channel would see an answer without the question. A private command can still be added later.
- **Trusting the server's `command`.** A dishonest server could turn any message into an order.

## Consequences

- The server sees that a message uses a command, which one and of which bot, but not the arguments.
- Everyone who can read the channel sees the arguments. A secret must not be one.
- A dishonest server can keep a command from its bot, or drop its own mark so that the command isn't followed. It can't invent one or change it. It can hold one back for up to 5 minutes, and could repeat one within that time to a bot that has restarted since.
- A new type of argument is a change to the format: a reader that doesn't know it takes the message as plain text.
