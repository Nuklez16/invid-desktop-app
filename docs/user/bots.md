# Bots

A bot is a program that takes part in your voice server as a member. It reads and posts in the channels its roles let it see, and people can ask it for things with [commands](bot-commands.md) such as `/roll`.

There are two sides to one. Someone who manages the server makes the bot in the app and gives it roles. Someone, perhaps the same person, runs `invid-bot`: a small program that signs in as the bot, holds its encryption keys, and lets the bot's own code read and post through it. That code can be in any language. What it can do is in [the API](../bots/api.md), with [two examples](../bots/examples/).

Bots need Voice Server 1.14.0 or later.

## Making a bot

You need the **Manage the server** permission.

1. Open **Server settings**, **Integrations**, **Bots**.
2. Type a name, such as "Dice", and press **Create bot**.
3. Press **Copy** and give the token to whoever runs the bot. It's shown only once.
4. Give the bot the roles it needs, as you would a person.

A new bot can do what everyone can. It can't join voice, and can't make bots or webhooks. If it should kick, ban or time people out, give it a role with that permission, above the roles of the people it acts on.

## What a bot can read

Channels are encrypted, and a bot is an ordinary member with keys of its own. So **a bot, and whoever runs it, can read every channel the bot can see**, with the history it is given keys for. If it needs only one channel, take **View channel** from it in the others.

The server still can't read those channels because of a bot. That is different from [webhooks](webhooks.md).

## The token

Whoever has the token is the bot. Keep it as safe as a password: not in your code, not in a chat, and not in a command, where other users of the computer can see it.

A token stops working when:

- someone chooses **New token** for the bot, or deletes it;
- the person who was last shown the token is banned, leaves the server or loses **Manage the server**;
- someone else changes roles or channel permissions so that the bot can do more than that person can, or ranks as high as they do.

In the last two cases the app tells whoever made the change, and the bot is marked in the list as needing a new token. The bot keeps its name, roles and messages.

### If a token gets out

1. Choose **New token** beside the bot, and turn on **Also remove this bot's devices**. Whoever had the token may have signed in with it already, and a new token alone leaves their device's keys in place.
2. Start `invid-bot` with the new token and a new, empty state folder.
3. Look at what the bot did in the server's log. What was read can't be taken back.

Do the same if someone may have copied the state folder.

## Running it

Each [release of Invid Desktop](https://github.com/Nuklez16/invid-desktop-app/releases) has `invid-bot` for 64-bit Linux (Debian 12 or as new) and Windows. It is one file and needs nothing installed. On Linux, make it executable:

```sh
install -m 755 invid-bot_<version>_linux-x64 ~/bin/invid-bot
```

It needs the server's address, a folder of its own and the token:

```sh
mkdir -m 700 ~/dice
(umask 077; cat > ~/dice-token)      # paste the token, then Enter and Ctrl-D
invid-bot --server voice.example.com --state ~/dice --token-file ~/dice-token
```

It says where it listens and that it is connected. The key that your code needs is now in `~/dice/api-key`. To see it work, download one of [the examples](../bots/examples/) and run it:

```sh
INVID_BOT_KEY_FILE=~/dice/api-key node bot.mjs
```

Then type `/ping` in a channel the bot can see.

### Trusting the server

A server with a certificate from a public authority is trusted without more. Many servers make their own instead, and `invid-bot` doesn't take such a certificate by itself. It stops and shows its fingerprint. Either:

- compare that fingerprint with the one the server's owner sees, and give it: `--fingerprint AA:BB:…`. This is the safer way; or
- add `--trust-first-use`, which takes the certificate the server shows the first time and keeps its fingerprint in the state folder.

After that no other certificate is taken, with either flag. If the server's owner changes it, `invid-bot` stops with exit code 5, and you give the new fingerprint.

### Settings

| Flag | |
| --- | --- |
| `--server <address>` | The voice server, as `host` or `host:port` |
| `--state <folder>` | Where the bot's keys are kept. One folder for each bot |
| `--token-file <file>` | A file with the token, which only your user may read |
| `--fingerprint <sha256>` | Trust the certificate with this fingerprint |
| `--trust-first-use` | Trust the certificate the server shows the first time |
| `--port <port>` | The local port, 7087 unless given |
| `--listen <ip>` | The local address, 127.0.0.1 unless given |
| `--allow-remote` | Lets `--listen` be an address that other computers can reach |
| `--allow-host <name>` | Lets programs use this name for the computer, beside `localhost` |
| `--config <file>` | Read settings from a file |
| `--verbose` | Also log each request and event by its ids, never what they say |

Each can be an environment variable instead, such as `INVID_BOT_SERVER` or `INVID_BOT_TOKEN_FILE`. The token itself can be in `INVID_BOT_TOKEN`. There is no flag for it, because other users can see a program's flags.

A settings file is JSON with the same names:

```json
{
  "server": "voice.example.com",
  "state": "/var/lib/invid-bot",
  "token_file": "/etc/invid-bot/token",
  "port": 7087
}
```

A flag counts before a variable, and a variable before the file.

### The state folder

It holds the bot's encryption keys and the API key, in files that on Linux only your user can read. On Windows that depends on the folder: see [On Windows](#on-windows). Whoever can read them can read what the bot can.

- Use a folder of its own for each bot. A second `invid-bot` on the same folder is refused, and so is Invid Desktop's folder.
- Don't copy it to another computer to run the bot twice.
- If you lose it, the bot starts with an empty one as a new device. It can have two devices, so remove the old one in **Server settings**, **Integrations**, **Bots**. The new device may not get the keys of older messages.

### Who can use the API

By default only programs on the same computer can reach it, and only with the key in `api-key`. Requests from web pages are refused.

`--allow-remote` with `--listen` opens it to other computers. That connection isn't encrypted, so anyone on the way can read the messages and the key, and with the key act as the bot. If your code runs elsewhere, an SSH tunnel to the local port is better: `ssh -L 7087:127.0.0.1:7087 you@computer`.

Programs have to call it by an IP address or `localhost`. For any other name, such as that of a container, the answer is 403 until you add it with `--allow-host bot`, without a port. That name takes no other access away: the key is still needed.

To change the key, stop `invid-bot`, delete `api-key` and start it again.

## As a service on Linux

Make a user for the bot, and put the token where only root can read it:

```sh
sudo install -m 755 invid-bot_<version>_linux-x64 /usr/local/bin/invid-bot
sudo useradd --system --home-dir /var/lib/invid-bot --shell /usr/sbin/nologin invid-bot
sudo install -d -m 700 /etc/invid-bot
sudo sh -c 'umask 077; cat > /etc/invid-bot/token'      # paste the token, then Enter and Ctrl-D
```

`/etc/systemd/system/invid-bot.service`:

```ini
[Unit]
Description=Invid bot
Wants=network-online.target
After=network-online.target

[Service]
User=invid-bot
StateDirectory=invid-bot
StateDirectoryMode=0700
LoadCredential=token:/etc/invid-bot/token
ExecStart=/usr/local/bin/invid-bot --server voice.example.com --state /var/lib/invid-bot --token-file %d/token
Restart=on-failure
RestartSec=10
RestartPreventExitStatus=2 3 4 5 6 7 9
UMask=0077
LimitCORE=0
NoNewPrivileges=yes
CapabilityBoundingSet=
ProtectKernelTunables=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
```

Then `sudo systemctl enable --now invid-bot`, and `journalctl -u invid-bot` shows its log. Run the bot's own code as the same user, so that it can read `/var/lib/invid-bot/api-key`. `LimitCORE=0` keeps a crash from leaving a dump of the program's memory, which could hold the token and the bot's keys. If you run it in another way on Linux, `ulimit -c 0` does the same.

`%d` needs systemd 250 or later, which Debian 12 has.

## On Windows

It is a program for a console: run it in Terminal and stop it with Ctrl-C.

Keep the token and the state folder where only your account can open them. A folder such as `C:\Bots` is not that: other accounts on the computer can read what you put there, and add files. Make one in your own profile and close it to everyone else. In PowerShell:

```powershell
$bots = "$env:LOCALAPPDATA\InvidBots"
mkdir $bots
icacls $bots /inheritance:r /grant:r "${env:USERDOMAIN}\${env:USERNAME}:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F"
notepad "$bots\dice-token.txt"      # paste the token and save
.\invid-bot.exe --server voice.example.com --state "$bots\dice" --token-file "$bots\dice-token.txt"
```

`icacls` leaves access to your account and to Windows itself (`S-1-5-18`), for everything made in the folder from then on. An administrator can still get in.

At each start `invid-bot` looks at who may open the token's file, the state folder and `api-key`, and writes a `WARNING` to its log if that is anyone but you, Windows and the administrators. It goes on all the same, so look for it the first time. The bot's encryption keys are also sealed for your Windows account. `api-key` isn't, because your own code has to read it.

Crash dumps, if you have turned them on in Windows, can hold the token and the keys. To run it when nobody is signed in, use Task Scheduler with your own account.

## When it stops

It reconnects by itself when the server restarts or the network drops, and doesn't give up: after a while it tries every 5 minutes. [`GET /v1/health`](../bots/api.md#the-bot-and-its-server) says since when it hasn't been connected. It ends only when asked to, or when trying again can't help, and says why.

| Exit code | |
| --- | --- |
| 0 | It was asked to stop |
| 1 | Something else went wrong |
| 2 | A flag, a setting or the token's file is wrong |
| 3 | The token doesn't work, or stopped working. Get a new one |
| 4 | The bot was deleted while it was connected |
| 5 | The server's certificate or identity isn't the one that was trusted |
| 6 | The state folder can't be used, or another `invid-bot` uses it |
| 7 | The bot has two devices already. Remove one in **Server settings**, **Integrations**, **Bots** |
| 8 | The local port can't be used, most likely because another program has it |
| 9 | The server refused the bot for another reason |

A bot that was deleted while it was away ends with 3, as the server doesn't know its token any more. After 8 different wrong tokens within 10 minutes a server refuses bots from that address for a while.

## If a command doesn't arrive

- The person needs **Use bot commands** in the channel, and the bot must be able to see it.
- The command has to be chosen as one. A message whose text happens to be `/ping` isn't a command, and `invid-bot` never takes it for one.
- The bot's computer must have the right time, within 5 minutes, and so must the person's. The log says when commands were left out for this.
- An edited message is never a command. Send a new one.
- What was sent while the bot was away isn't told when it returns. Your code can read it in the channel's history.
