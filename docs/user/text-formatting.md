# Formatting text in channel chat

In a voice server's channel chat you can make words bold, hide a spoiler or share a piece of code by typing a few symbols around them, as in Discord. The message box shows the formatting as you type, and the sent message shows it without the symbols.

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

You can also write ```` ```code``` ```` on one line.

Until you type the closing backticks, **Enter** adds a line to the code instead of sending the message. Once the block is closed, **Enter** after it sends the message as usual. With the cursor back inside the block, it adds a line again. **Shift+Enter** always adds a line, and the send button always sends.

Point at a block of code to see its copy button in the top right corner. It copies all of the code, without the backticks and the language.

### Colours for a language

Write a language straight after the opening backticks, such as ```` ```rust ````, and the code is shown in colour. The word itself isn't shown. Without one, or with one that isn't listed here, the code stays in one colour.

| Language | Type |
|---|---|
| AsciiDoc | `asciidoc`, `adoc` |
| AutoHotkey | `autohotkey`, `ahk` |
| Bash and other shells | `bash`, `sh`, `shell`, `zsh` |
| C and C++ | `c`, `cpp`, `c++`, `cc`, `cxx`, `h`, `h++`, `hpp`, `hxx` |
| C# | `cs`, `csharp`, `c#` |
| CoffeeScript | `coffeescript`, `coffee` |
| CSS | `css` |
| Diff | `diff`, `patch` |
| FIX | `fix` |
| GLSL | `glsl` |
| Go | `go`, `golang` |
| INI and TOML | `ini`, `toml` |
| Java | `java` |
| JavaScript and TypeScript | `js`, `javascript`, `jsx`, `mjs`, `cjs`, `ts`, `typescript`, `tsx` |
| JSON | `json`, `jsonc`, `json5` |
| Markdown | `md`, `markdown`, `mkd` |
| OCaml | `ml`, `ocaml` |
| PostScript | `ps`, `postscript` |
| PowerShell | `powershell`, `pwsh`, `ps1` |
| Prolog | `prolog` |
| Python | `py`, `python` |
| Rust | `rust`, `rs` |
| SQL | `sql` |
| TeX and LaTeX | `tex`, `latex` |
| XL | `xl` |
| XML and HTML | `xml`, `html`, `xhtml`, `svg`, `rss`, `plist` |
| YAML | `yaml`, `yml` |

You can combine them: `**bold *and italic***`, or `||**a bold spoiler**||`. Mentions, emoji and links still work inside bold, italic, underline, strikethrough, spoilers and quotes. Nothing inside code is changed: a mention or an emoji shortcut there stays as typed.

## While you type

The message box draws the formatting in place, both in new messages and in ones you edit. Your text doesn't change: the symbols stay where you typed them, in grey, and the words between them turn bold, italic, underlined or struck through. Code is in a fixed-width font on a lighter background, in the colours of its language. A spoiler has a grey background and stays readable. Emoji shortcuts stay as you typed them.

Nothing is formatted until you type the closing symbol. If it isn't formatted in the box, it won't be in the message.

To see plain text instead, turn off **Settings** › **Messages** › **Show formatting as you type**. Mentions still show as names. Messages are still sent and shown with their formatting, and **Enter** still adds lines inside a block of code.

## Mentions

Type **@** and the start of a name, then pick someone or a role from the list. The message box shows them as they will look in the message: `@` and the name they have on that server, highlighted. The name is one piece, so **Backspace** removes all of it and the arrow keys step over it. A name you type without picking it from the list stays plain text and mentions nobody. **@everyone** and **@here** work typed or picked.

Click someone's name in a message to open their profile card, as you can with the name of who wrote it. Click again, or press **Escape**, to close it. Roles, **@everyone** and **@here** don't open anything.

In group conversations under Messages, the @name of a member is highlighted and opens their card in the same way. There it is ordinary text: it works whether you type or pick it, and **Backspace** removes one letter at a time.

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
