# Formatting text in channel chat

In a voice server's channel chat you can make words bold, hide a spoiler or share a piece of code by typing a few symbols around them, as in Discord. Invid Desktop shows the result once the message is sent. The message box itself shows the symbols as you type them.

## What you can type

| Type this | To get |
|---|---|
| `**bold**` | **bold** |
| `*italic*` or `_italic_` | *italic* |
| `__underline__` | underlined text |
| `~~strikethrough~~` | ~~strikethrough~~ |
| `` `code` `` | `code`, in a fixed-width font |
| `||spoiler||` | a grey block that shows its text when you click it |
| `> ` at the start of a line | a quote, with a bar down its left side |

For a block of code, put three backticks on the lines before and after it:

````
```
fn main() {
    println!("gg");
}
```
````

A word straight after the opening backticks, such as `rust`, is taken as the code's language and isn't shown. You can also write ```` ```code``` ```` on one line.

You can combine them: `**bold *and italic***`, or `||**a bold spoiler**||`. Mentions, emoji and links still work inside bold, italic, underline, strikethrough, spoilers and quotes. Nothing inside code is changed: a mention or an emoji shortcut there stays as typed.

## When the symbols stay as typed

- A symbol with nothing to pair with stays as you typed it: `**open` or `5 * 3`.
- The text inside needs to start and end with a letter, a number or a sign, not a space: `* not italic *` stays as typed.
- An underscore inside a word never makes italics, so `snake_case_name` stays as it is.
- Links are never changed by symbols in them.
- To show a symbol as itself, put a backslash before it: `\*not italic\*` shows `*not italic*`.

## Spoilers

A spoiler shows as a solid grey block. Click it to read it. It stays open while you are in that channel, and is hidden again when you come back. Spoilers are hidden in replies, pinned messages, search results and notifications too, where they read *[spoiler]*.

## Who sees the formatting

Messages are stored and sent exactly as you typed them; only the way they are shown changes. People on the Invid website, and anyone using an older version of Invid Desktop, see the symbols as typed, spoilers included. **Copy text** and **Edit** always give the message as you typed it.

Direct messages are plain text, as on the website, so they show the symbols as typed.

## Where you left off

When you open a channel with unread messages, a red line marked **New** sits above the first message you haven't read, and the chat opens there instead of at the newest message. The line also appears when you come back to the window and messages arrived while it was in the background.

The line stays put while you read. It goes away when you leave the channel, send a message there, choose **Mark as read**, or press **Esc** in the chat when nothing else, such as a reply or a menu, is open for Esc to close. It isn't shown above your own messages.
