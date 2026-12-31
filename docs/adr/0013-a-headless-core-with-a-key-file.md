# A headless core, with its keys in a file

A bot is a real encrypted member: it holds its own device keys and text keys, and runs the app's core. It runs on servers without a desktop, where there is no keyring to seal those keys with, and no PipeWire, PulseAudio, X11 or D-Bus library to link to.

## Decision

**One Cargo feature, `desktop`, on by default.** It is what the core has always been. Without it the core is headless. `invid-devices`, `invid-engine` and `invid-capture` have a feature of the same name. The devices crate then puts one module in place of its sound, video and keyring (`headless.rs`), which says there are none. The engine and the core call it as they call the real ones, so their voice code is compiled but can't start, and has few cases of its own.

**Keys may be sealed with a key file, if the program asks for it by name** (`KeyStore::File`). The profile's files, their formats and names stay the same; only what seals them differs. The key is 32 random bytes, used with XChaCha20-Poly1305 and each file's own domain as associated data.

**Neither way opens the other's profile.** The app refuses a folder with a key file, and a program with a key file refuses the app's own data folder, even an empty one: the app sets itself up only where there is none. The sealed data starts with a different version, and a profile without its key file is an error rather than a reason to make a new key. There is no fallback from the keyring to a file: the app on a desktop without a keyring still refuses voice.

**The key file has to be private.** It is written in full before it gets its name, with mode 600, and refused if anyone else can open it, if another user owns it, or if it is a link. The folder may be reached through one, as systemd's `DynamicUser=` needs. On Windows the key inside is sealed with DPAPI for the current user, which needs no desktop.

## Considered options

- **A passphrase for the key.** Something would have to give it at every start, and on a server that is another file or an environment variable beside the key.
- **The bot's token as the key.** A new token, made after a leak, would make everything sealed unreadable.
- **An access list on the file on Windows.** It would need unsafe code of its own and protect less: DPAPI also makes a copy useless elsewhere.
- **Leaving voice and sharing out of the core by feature.** The session, the view and its commands are one, and voice runs through about 27 files. Stand-ins at the devices keep one code path, at the cost of a larger program.
- **A process-wide choice of key store** instead of one for each profile. Less to pass along, but a program with two profiles, or a forgotten call, could seal with the wrong one.

## Consequences

- Anyone who can read the key file can read the bot's messages and sign as its device. It is trusted as the bot's token file is, and the guide has to say so.
- Voice doesn't work with a key file, also not in a desktop build: the engine's voice opens credentials with the system's protection only.
- A lost key file can't be replaced. The bot starts with a new folder and device, and its old device is removed on the server.
- CI has to build the core twice, or the headless one would stop building unnoticed.
