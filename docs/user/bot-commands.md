# Bots and their commands in the app

A bot is a program that takes part in a voice server as a member. This guide is about what you see of bots in Invid Desktop, how to ask one for something, and how to manage them. To run a bot of your own, see [Bots](bots.md). It needs Voice Server 1.14.0 or later.

## Telling a bot from a person

A bot has the tag **BOT** beside its name in chat, in replies, in pins and search, and in Members. The app sets the tag, so a person can't give it to themselves and a bot can't take it off.

Choose a bot's name to see its card: its roles, whether it's online and its commands. Who made it shows only to people with **Manage the server**. Bots have no profile, are never in voice, and can't be poked, muted, kicked or banned. What a bot may do comes from its roles, which you give it as you would a person: choose it in **Members**, then **Roles…**.

A bot reads every channel its roles let it see, and so can whoever runs it.

## Using a command

1. Type `/` in an empty message box. The commands of the server's bots are listed, each bot's under its name. Type more to narrow the list.
2. Pick one with the arrow keys and Enter or Tab, or choose it with the mouse.
3. Fill in its options. Those the command needs come first; the others say **Optional**. For a person, channel or role, type part of the name and pick from the list. If more options are below what fits, a line beside **Send** says how many.
4. Press Enter or **Send**. Escape gives the command up.

You need the **Use bot commands** permission in the channel. Without it, or if no bot has a command that starts with what you typed, `/` is ordinary text. It is also ordinary text in direct messages, while you edit a message, and when files are attached.

A command has to be picked from the list. `/roll 20` typed out and sent is a message like any other, and no bot acts on it.

A bot that is offline still shows its commands, dimmed. You can send one, but the bot won't answer it, not even when it comes back.

## What others see

A command shows as a message with its options and, under it, "Used /roll from Dice". The app shows what was really asked, from the signed command, and not the words sent along with it. The names of its options are bold and texts are in quotes, so a text can't pass for another option. A message without the "Used" line only looks like a command.

- Everyone who can read the channel can read the command.
- A text option can mention people, as a message can, if you may mention them. Picking someone for an option doesn't mention them.
- A command can't be edited in this app. Delete it and send another. Older apps can edit one, as they take it for ordinary text: it then is ordinary text everywhere, without the "Used" line, and no bot acts on the change.
- If the connection drops while a command is on its way, the app can't tell whether it arrived. **Send again** then warns that the bot may get it twice.
- Older versions of the app and the phone app show a command as its plain words, and a bot as an ordinary member.

## Managing bots

**Server settings**, **Integrations**, **Bots** is for people with **Manage the server**. It lists the bots with who made each one, who holds its token, whether it's online, and its devices.

- **Create bot** makes one and shows its token once. The token is hidden until you choose the eye beside it; **Copy** works either way. It goes when you close the dialog, leave the section or lose the connection.
- The pencil renames a bot, and the bin deletes it. Its messages stay.
- **New token** ends the old one at once and disconnects the bot. If someone else may have the token, also tick **Also remove this bot's devices**. The bot then has to start again with a new, empty state folder.
- **Remove** takes away one of the bot's devices. Stop the bot first: a device that is connected can't be removed.

You can't change a bot whose highest role is as high as yours or higher.

If you change roles or permissions so that a bot could do more than the person who holds its token, that token stops working. The app then names the bots at the top of the window, and the list says which ones need a new token.
