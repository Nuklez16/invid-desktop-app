# Windows x64 updates

Invid Desktop 0.1.1 adds a signed startup updater. That legacy Windows app checks `https://updates.invid.au/windows-x64/latest.json` before opening the login pane. Native releases use `stable-v1.json`; the legacy feed stays unchanged. When a newer version is available, it downloads and verifies the installer, shows progress, and reopens after installation. If the check fails or the feed is unavailable, the installed app opens normally. Users on 0.1.0 need to install an updater-enabled version manually once.

## Connect the update domain

In the Cloudflare account that manages the `invid.au` zone, create a dedicated R2 bucket named `invid-desktop-updates`. In **R2 → invid-desktop-updates → Settings → Custom Domains**, add `updates.invid.au` and select **Connect Domain**. Cloudflare creates the DNS record and provisions TLS. The bucket is public through this hostname and should contain only desktop update artifacts.

The feed lives at `windows-x64/latest.json`. Each installer uses a versioned path under `windows-x64/` that includes its SHA-256 hash. Keep the manifest uncached and allow anonymous HTTPS access to both paths. See the [Cloudflare custom domain instructions](https://developers.cloudflare.com/r2/buckets/public-buckets/#connect-a-bucket-to-a-custom-domain).

## Configure GitHub Actions

Store `TAURI_SIGNING_PRIVATE_KEY` only as a secret in the `production-signing` environment. Allow only the master branch, require Nuklez16 as the sole reviewer, permit owner self-review, and disable administrator bypass. Both signing jobs remain on hosted runners; unsigned candidate jobs have no signing credentials.

Keep the bucket-scoped R2 read/write credentials on the release host, as described under [Workflows and feeds](#workflows-and-feeds). GitHub Actions does not publish and does not need R2 credentials.

The workflows set no `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, so the configured key has no password. If the key is ever replaced with a password-protected one, add that secret and pass it as `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` next to `TAURI_SIGNING_PRIVATE_KEY` in the **Sign and verify the tested installer** step of `windows-release.yml`. Otherwise signing fails in CI.

Keep a secure backup of the updater signing key. The public verification key is pinned in the app (`native/update/src/lib.rs`); 1.0.0 carried the same key in its Tauri configuration. Future updates must be signed with the matching private key to reach existing installations. Updater signing verifies the downloaded package in the app. Windows Authenticode publisher signing is a separate setup. See [Tauri updater signing](https://v2.tauri.app/plugin/updater/#signing-updates).

### Signed versions

1.0.0's Tauri updater (`requireSignedVersion: true`) and the native updater (`invid-update`) both read the version recorded in the signature's trusted comment, which the signature covers, and refuse any update where it doesn't match the `version` in the feed. A signature without a recorded version is refused too. Signatures made before the Tauri CLI started recording the version have none. In practice:

- A signed installer can't be served under a different version number. That rules out a rollback that publishes an old build as a new version: rebuild and re-sign it at the new version instead.
- An installer signed by an older CLI, before signed versions existed, can't be re-published. Rebuild it with the current CLI.
- The publish script already refuses older versions and any different installer for a version already published (see Publish below).

The updater downloads over HTTPS with rustls. The app installs aws-lc-rs as the process-wide provider, so the download offers the post-quantum X25519MLKEM768 key exchange and uses it if `updates.invid.au` does. It still accepts a classical one ([ADR 0004](../adr/0004-voice-tls-is-1-3-post-quantum-only.md)). Either way, the minisign signature is what authenticates the installer.

## Publish

Use [Releasing the desktop](../native/release.md) for the authoritative commands and required checks.

1. Run `python3 -B scripts/release/bump.py X.Y.Z`, review the generated notes, and open the `develop` to `master` release PR.
2. Run `python3 -B scripts/release/desktop.py --pr N --watch` on the Linux release host. It dispatches unsigned Windows and Linux candidates on `develop`, retains their run IDs, and waits for the owner's merge.
3. In another terminal, run `python3 -B scripts/release/desktop.py --pr N --merge`. Inspect the displayed head and checks and type the PR number.
4. The signing workflows on `master` receive `candidate_run`. Their provenance jobs require successful owner-dispatched candidates and exact git tree equality before passing the same package bytes to signing. Linux install checks still run. Use `--approve-signing` with the PR number and type the displayed run IDs to approve the `production-signing` environment.
5. After the signed installed-upgrade rehearsals and all host checks pass, run `python3 -B scripts/release/desktop.py --pr N --publish`.

### Workflows and feeds

**Windows x64 installer** (`windows-release.yml`) produces the native installer and ZIP. **Linux x64 packages** (`linux-release.yml`) produces AppImage, DEB and RPM packages. Both are dispatch-only and neither publishes. A push to `master` runs CI; it does not start a release build.

Native clients use `windows-x64/stable-v1.json` and `linux-x64/stable-v1.json`. Linux entries are `linux-x86_64-appimage`, `linux-x86_64-deb` and `linux-x86_64-rpm`. The three legacy `latest.json` bridge feeds are checked byte-for-byte and preserved.

The release host needs the AWS CLI and an owner-readable release env file (`INVID_RELEASE_ENV`, default `/root/.config/invid/release.env`) containing `R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID` and `R2_SECRET_ACCESS_KEY`. The file is parsed as data, never sourced. R2 credentials remain on the host; the updater signing key belongs only to `production-signing`.

`desktop.py --publish` invokes `scripts/publish-local.sh <run-id> <verified-directory>` after every gate passes. This low-level helper accepts only successful signing runs on the current master revision and compares downloaded artifacts to the rehearsed files. The GitHub release is published first, followed by Linux and Windows feeds. Public files are downloaded and verified again. No workflow has a publishing job.

## Installers

From 1.2.1 one file installs, updates and uninstalls the native app: `Invid.Desktop_<version>_x64-setup.exe`, Invid's own setup program (`native/setup`). It replaced the NSIS installer of 1.1.0 to 1.2.0 and keeps its file name, its updater signature and every rule below, so installed 1.0.0 and 1.2.0 apps update through it unchanged. The **Windows x64 installer** workflow uploads it with its `.sha256` (and, once signed, `.sig`) as `invid-desktop-windows-x64`, and the app alone as a ZIP. Neither is Authenticode-signed, so SmartScreen warns about an unknown publisher until publisher signing is set up.

### The file

`build-release.ps1` checks the app and the setup program (64-bit, a window and no console, an icon), then runs `invid-setup-pack <invid-setup.exe> <app> <output>`. That appends the app, compressed with xz (the x86 filter and LZMA2 at level 9e), and a trailer: the program's, the compressed app's and the app's lengths, a SHA-256 of everything before the trailer and a SHA-256 of the app. Pack unpacks the result and compares it before writing it. The 1.2.0 app packs to 12.35 MB, against 13.39 MB for its NSIS package; the setup program comes on top.

Setup checks the trailer and the digest before it looks at anything else, and checks the app's digest again as it unpacks it into the stage. A file without a trailer that ends where the program ends is the uninstaller (`uninstall.exe` is the program alone). Anything else, such as a cut-short download, is refused with code 13.

The program carries the app icon and version details from `native/setup/build.rs`. GPUI embeds its manifest (`asInvoker`, per-monitor DPI awareness) into every MSVC program that links it, so Windows does not elevate an exe named "setup" or "uninstall"; adding a second manifest would clash. MinGW cross builds do not get GPUI's manifest.

### Command line

Flags are read in any case and unknown ones are ignored, as NSIS did.

| Flags | From | What setup does |
| --- | --- | --- |
| none | a person | The window: options, then install, update or reinstall |
| `/P /UPDATE /R` | the 1.2.0 app's updater | Progress only, then start the app. Without a window (when one can't open) it updates silently |
| `/P /UPDATE /R /ARGS ...` | 1.0.0's Tauri updater | The same; everything after `/ARGS` is the app's and ignored |
| `/S`, `/S /UPDATE` | tests | No window at all |
| `/D=<folder>` | last, unquoted, spaces allowed | The folder for a new install |
| `/UNINSTALL` | | Uninstall, as `uninstall.exe` does |

`/UPDATE` waits up to ten seconds for the app that started setup to exit. `/R` starts the app once the update finished.

### Rules and exit codes

The checks run before anything changes. An existing installation is updated in its own folder; a new install goes to `%LOCALAPPDATA%\Invid Desktop` or the folder picked in the window, which must be new, empty, or hold only `.invid-bridge-recovery`.

| Code | When |
| --- | --- |
| 0 | Done |
| 1 | The window was closed, or no window could open for an install or uninstall |
| 2 | Uninstall: no native installation for this account, the uninstaller is not the registered one, or the app could not be removed |
| 10 | Not a 64-bit system, or a setup older than the native minimum (1.1.0) |
| 11 | A newer native version is installed |
| 12 | 1.0.0 is installed without a prepared handoff in its profile |
| 13 | This setup file is damaged |
| 14 | A step failed and everything was put back |
| 15 | A step failed and putting it back failed too: the stage keeps the files for recovery |
| 16, 17 | Setup could not check for the app, or it is running (the uninstaller too) |
| 18 | `.invid-install-stage` exists: another setup is running, or an interrupted one needs recovery (the uninstaller too) |
| 20 | An all-users (HKLM) install, in either registry view |
| 21 | The registered `InstallLocation` is not a plain folder on a drive (quotes are stripped first) |
| 22 | The registered binary, the folder, `invid-desktop-app.exe` or `uninstall.exe` is missing, not a plain file or folder, or a reparse point; or the registration could not be read |
| 23 | The native marker is set on a version older than 1.1.0 |
| 24 | 1.0.0 is installed and `.invid-bridge-recovery` already exists |
| 25 | No installation, but leftovers: other values in the uninstall key, the marker, a sign-in entry, 1.0.0's own key, or `/UPDATE` |
| 26 | No installation, and the folder or a profile is in the way, or a new profile would be made without a person (`/S` or an update) |

A profile is never created, changed or deleted by setup. A new install starts the app with `--first-install`, which makes the profile, only after a person installed in the window. When the account has no installation but a native profile (`native-profile-v1.sealed` or `native-first-run-v1.sealed` in `%APPDATA%\au.invid.desktop`), as uninstalling leaves it, setup installs again, silently too, and starts the app without that flag so it opens the profile. 1.0.0's key is tolerated then; a profile with only 1.0.0's handoff is still refused.

### Install

1. Refuse while any `invid-desktop-app.exe` runs (a process snapshot, not `tasklist`).
2. Make the folder for a new install, then `.invid-install-stage` in it, on the same volume. The stage is the reservation: a second setup at the same time gets 18.
3. Unpack the app to `new-app.exe` and the program to `new-uninstall.exe`, and check the app's digest.
4. For an update, move `invid-desktop-app.exe` and `uninstall.exe` to `previous-app.exe` and `previous-uninstall.exe`; then move the new files in. Renames never replace a file.
5. For a new install, write `DisplayName`, `InstallLocation` (quoted), `MainBinaryName`, `UninstallString` (`"<folder>\uninstall.exe"`) as strings and `NoModify`, `NoRepair` as DWORD 1 under `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Invid Desktop`. Then `InvidNative` (DWORD 1) and `DisplayVersion`.
6. After 1.0.0, the stage becomes `.invid-bridge-recovery`, keeping 1.0.0's binaries; otherwise it is removed.
7. A new install gets the Start menu shortcut. From the window, an install or reinstall also adds or removes the desktop shortcut and the sign-in entry the app's own setting writes (`HKCU\...\Run`, `"<exe>" --hidden`, and `StartupApproved\Run` when that key exists). An update or `/S` leaves both alone.

If a step from 3 to 5 fails, setup undoes the steps already done, newest first, and exits with 14, or with 15 when undoing failed. Setup started elevated starts the app through Explorer, as the signed-in user.

### Uninstall

`uninstall.exe` checks it is the one in the registered folder of a native install, copies itself to `%TEMP%\invid-uninstall-<id>` and runs the copy, which reports its exit code back to the original. The copy refuses as above, deletes `invid-desktop-app.exe`, the sign-in entry, the uninstall key and the shortcuts that point at the app, waits for the original to exit, deletes `uninstall.exe` and then the folder if it is empty. `.invid-bridge-recovery` and the profile stay. A hidden command prompt deletes the copy a few seconds later. `/S` uninstalls without the window.

### Tests

The engine's rules, command line, file format and a whole install, update, rollback and uninstall against a stand-in registry run with `cargo test -p invid-setup` on Linux and Windows. `native/packaging/windows/test-installed.ps1` runs on GitHub's disposable Windows machines, in the pull-request check (`ci.yml`, with the debug app) and in **Windows x64 installer**: it refuses silent fresh installs, installs 1.0.0, upgrades it, opens the profile, reinstalls, refuses a damaged and a cut-short setup file and an install while the app runs, uninstalls silently, and installs again for the same profile. `scripts/release/windows.ps1` rehearses the real updates from 1.0.0 and the previous stable release.

To build it on Windows:

```sh
cd native
cargo build --release -p invid-shell --bin invid-shell
cargo build --profile setup -p invid-setup
cd ..
pwsh native/packaging/windows/build-release.ps1 -Binary native/target/release/invid-shell.exe -Setup native/target/setup/invid-setup.exe
```

`build-release.ps1` puts the installer in `windows-artifact/` and the ZIP in `zip-artifact/`, each with its `.sha256`; it expects `RUNNER_TEMP` to name a scratch folder.

### Invid.au Setup (1.0.0)

1.0.0 shipped a second, Tauri-based setup (`setup/src-tauri`) that drove that version's NSIS installer. It was removed with the bridge (its source is at git tag `v1.0.0`); 1.2.1's installer replaced it.
