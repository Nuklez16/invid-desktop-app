# Windows x64 updates

Invid Desktop 0.1.1 adds a signed startup updater. The Windows app checks `https://updates.invid.au/windows-x64/latest.json` before opening the login pane. When a newer version is available, it downloads and verifies the installer, shows progress, and reopens after installation. If the check fails or the feed is unavailable, the installed app opens normally. Users on 0.1.0 need to install an updater-enabled version manually once.

## Connect the update domain

In the Cloudflare account that manages the `invid.au` zone, create a dedicated R2 bucket named `invid-desktop-updates`. In **R2 → invid-desktop-updates → Settings → Custom Domains**, add `updates.invid.au` and select **Connect Domain**. Cloudflare creates the DNS record and provisions TLS. The bucket is public through this hostname and should contain only desktop update artifacts.

The feed lives at `windows-x64/latest.json`. Each installer uses a versioned path under `windows-x64/` that includes its SHA-256 hash. Keep the manifest uncached and allow anonymous HTTPS access to both paths. See the [Cloudflare custom domain instructions](https://developers.cloudflare.com/r2/buckets/public-buckets/#connect-a-bucket-to-a-custom-domain).

## Configure GitHub Actions

Create an R2 S3 API token with **Object Read & Write** access to this bucket only. Set these values in the private desktop repository’s GitHub Actions settings.

| Kind | Name | Value |
| --- | --- | --- |
| Variable or secret | `UPDATE_R2_ACCOUNT_ID` | Cloudflare account ID for the bucket |
| Secret | `UPDATE_R2_ACCESS_KEY_ID` | Bucket-scoped S3 access key ID |
| Secret | `UPDATE_R2_SECRET_ACCESS_KEY` | Bucket-scoped S3 secret access key |
| Secret | `TAURI_SIGNING_PRIVATE_KEY` | Tauri updater signing key, already configured |

The workflows set no `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, so the configured key has no password. If the key is ever replaced with a password-protected one, add that secret and pass it as `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` next to `TAURI_SIGNING_PRIVATE_KEY` in the **Build NSIS installer** step of both `windows-update.yml` and `windows-release.yml`. Otherwise signing fails in CI.

Keep a secure backup of the updater signing key. The public verification key is embedded in the Windows configuration. Future updates must be signed with the matching private key to reach existing installations. Updater signing verifies the downloaded package in the app. Windows Authenticode publisher signing is a separate setup. See [Tauri updater signing](https://v2.tauri.app/plugin/updater/#signing-updates).

### Signed versions

`src-tauri/tauri.windows.conf.json` sets `requireSignedVersion: true`. The updater then reads the version recorded in the signature's trusted comment, which the signature covers, and refuses any update where it doesn't match the `version` in `latest.json`. A signature without a recorded version is refused too. Signatures made before the Tauri CLI started recording the version have none. In practice:

- A signed installer can't be served under a different version number. That rules out a rollback that publishes an old build as a new version: rebuild and re-sign it at the new version instead.
- An installer signed by an older CLI, before signed versions existed, can't be re-published. Rebuild it with the current CLI.
- The publish script already refuses older versions and any different installer for a version already published (see Publish below).

The updater downloads over HTTPS with rustls. The app installs aws-lc-rs as the process-wide provider, so the download offers the post-quantum X25519MLKEM768 key exchange and uses it if `updates.invid.au` does. It still accepts a classical one ([ADR 0004](../adr/0004-voice-tls-is-1-3-post-quantum-only.md)). Either way, the minisign signature is what authenticates the installer.

## Publish

1. Bump the npm, Cargo and Tauri versions together (`package.json`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json` and `setup/src-tauri/Cargo.toml`; the setup's Tauri config reads `package.json`) and update the lockfiles. Merge the release to `master`.
2. Run **Windows x64 update** (`windows-update.yml`) from `master`. Before signing anything, it runs the unit tests (`npm run test:unit`) and the app crate's Rust tests on that commit. It then builds and signs the NSIS installer and publishes it to the feed, and nothing else: no Invid.au Setup and no silent-install check, so it is the quicker run when installed apps only need the new version. It does nothing when started from another branch. **Windows x64 installer** from `master` with **Publish this master build to the Windows update feed** enabled does the same and also builds Invid.au Setup. Builds triggered by a push to `master` also produce a signed artifact for review. **Windows x64 installer** runs the same tests before its build. The browser suite (`npm run test:e2e`) and the setup crate's tests run on every pull request (`ci.yml`), not in these workflows.
3. The publishing job verifies the installer checksum, uploads the installer, then publishes the manifest, reading each back through the R2 API. It then requests the public feed and raises a warning, without failing, if the hostname refuses the runner (bot protection can answer 403 to CI addresses). Publication rejects older versions and any different installer for an already published version.
4. Download `Invid.au-Setup-<version>.exe` from the `invid-desktop-windows-x64-setup` artifact of a **Windows x64 installer** run for new users (see [Installers](#installers)). Verify the first rollout on Windows with an older updater-enabled version installed.

### Linux

The Linux app updates the same way, from `linux-x64/latest.json` in the same bucket (`src-tauri/tauri.linux.conf.json`). **Linux x64 packages** signs the AppImage, .deb and .rpm with the same Tauri key (`TAURI_SIGNING_PRIVATE_KEY`). Its artifact carries a `.sig` beside each package. The feed lists them as `linux-x86_64-appimage`, `linux-x86_64-deb` and `linux-x86_64-rpm`, and the updater picks the kind it was installed as. There is no plain `linux-x86_64` entry, so a build that can't tell how it was installed gets no update rather than the wrong kind. A .deb or .rpm update runs `pkexec dpkg -i` or `pkexec rpm -U`, which asks for an administrator password. Then the app restarts into the new version (`restart_after_update`), which on Windows the installer does instead. Only `scripts/publish-local.sh` publishes this feed: no workflow does.

### Publish from this machine

The release machine publishes the feed itself, so GitHub only builds and signs. It needs the AWS CLI and the release env file, by default `/root/.config/invid/release.env` (or `INVID_RELEASE_ENV`), readable only by its owner, with `R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID` and `R2_SECRET_ACCESS_KEY`, the keys of an R2 API token limited to the bucket. R2 takes the S3 protocol, so the upload goes through the AWS CLI pointed at R2; nothing goes to Amazon. The same file holds the Invid Voice Server update key, which publishes to `voice-server/` in the same bucket.

1. Run **Windows x64 installer** from `master` with publishing off. A push to `master` already starts one.
2. `scripts/publish-local.sh <run id>`, once for the Windows run and once for the Linux run (**Linux x64 packages** on `master`, which goes to `linux-x64/`). It accepts only a successful run of the commit `master` is on now. It checks that commit out into a scratch worktree, so your checkout stays as it is, downloads the signed installer and runs `publish-windows-update.sh` with the keys from the env file, with all of that script's checks and read-backs.

The env file is read, never sourced. The workflow's own publish job still works when the `UPDATE_R2_*` secrets are set.

The feed publication and the GitHub release are separate. The feed can serve signed updates to installed apps without exposing the private source repository.

## Installers

Each run of the workflow produces two installers. Both are built from the same commit and carry the same app.

| Artifact | File | Use |
| --- | --- | --- |
| `invid-desktop-windows-x64-setup` | `Invid.au-Setup-<version>.exe` and its `.sha256` | **Give this to users** for a first install. The branded setup window from the owner's design. |
| `invid-desktop-windows-x64` | `Invid Desktop_<version>_x64-setup.exe`, `.sha256` and `.sig` | The NSIS installer. It is the update payload the feed serves and the in-app updater runs (`installMode: passive`). It still works as a plain wizard installer if setup cannot run. |

Neither is Authenticode-signed: the workflow signs only the updater signature (`.sig`), so Windows SmartScreen warns about an unknown publisher for both until publisher signing is set up.

### How Invid.au Setup works

Setup is a separate Tauri app in `setup/` (native crate `setup/src-tauri`, frontend `src/setup` with entry `setup/index.html`). It has no bundle; CI ships its release exe. It embeds the NSIS installer built earlier in the same job and only drives it, so the update path is unchanged.

1. `setup/src-tauri/build.rs` embeds the file in `INVID_SETUP_PAYLOAD` and fails the build when it is unset, missing, or not the `_<version>_x64-setup.exe` for `package.json`'s version. It also requires `INVID_SETUP_INSTALLED_BYTES`, and reads the product name, the NSIS manufacturer (the second part of the identifier, `invid`), the main binary name and the sign-in argument from `src-tauri/`.
2. The workflow step **Check a silent install and measure its size** runs the NSIS installer with `/S /D=<folder with a space>`. It checks the exit code, the installed exe, the uninstall key and the desktop shortcut, then reinstalls and uninstalls silently. The bytes it finds in the folder become `INVID_SETUP_INSTALLED_BYTES`.
3. On Windows, setup shows the version, the payload size and "Needs N MB of free space" from those values. The default folder is the template's per-user default, `%LOCALAPPDATA%\Invid Desktop`. Browse uses the native folder picker and, like the NSIS directory page, appends `Invid Desktop` to the folder picked. A folder on a drive without enough space, or one the account cannot write to, shows an inline error and blocks Install.
4. Install writes the payload to `%TEMP%` and runs `<payload> /S /D=<folder>` (raw arguments: `/D=` must be last and unquoted). It waits for the exit code. Progress is the installer process's bytes written (`GetProcessIoCounters`) against the measured installed size, capped at 99%. The file name is the newest file to change in the install folder. Setup finishes at 100% only when the exit code is 0, `<folder>\<MainBinaryName>` exists and the uninstall key's `InstallLocation` is that folder. Anything else shows the error state.
5. "Create a desktop shortcut" unticked: setup deletes `Desktop\Invid Desktop.lnk` afterwards, but only if the install created it. It does not pass `/NS`, which would also skip the Start menu shortcut.
6. "Open Invid.au when I sign in": setup builds the same `auto-launch` 0.6.1 entry `tauri-plugin-autostart` makes for the app's own setting, with name `Invid Desktop`, the installed exe and `--hidden`. It always writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` and its `StartupApproved\Run` value (`WindowsEnableMode::CurrentUser`), so the setting shows the right state. It never writes HKLM, even when setup runs as administrator. A machine-wide entry would start the app for every account on the PC, and neither the unelevated app nor the uninstaller could remove it. Before writing, setup removes any existing entry of that name. This includes an HKLM entry an earlier elevated setup left behind, which only an elevated setup has the rights to remove. Unticked, setup only removes.
7. With an existing install (the uninstall key below), the options say which version is installed, lock the folder to the installed one (installing elsewhere would leave a second copy) and label the button Update, or Reinstall for the same or a newer version. Launch starts the installed exe detached. If setup itself was run as administrator, it starts the exe through Explorer so the app does not run elevated.

Setup declares `asInvoker` in its manifest (`setup/src-tauri/setup.manifest`). Without it, Windows' installer detection would elevate an exe named "Setup", and the install could land in another account's profile. Setup's WebView profile lives in `%TEMP%\invid-setup-webview`. When setup exits, it starts a hidden `cmd.exe` that waits about three seconds for WebView2's processes to let go of the folder, then deletes it. An installer that a killed setup unpacked to `%TEMP%` is deleted by the next setup, once it is over an hour old. Setup needs the WebView2 runtime to open its own window. That is built into Windows 11 and current Windows 10. On a PC without it, use the NSIS installer, which downloads the runtime.

To build setup locally on Windows, build the NSIS installer, then run the following.

```sh
npm run build:setup
INVID_SETUP_PAYLOAD="src-tauri/target/release/bundle/nsis/Invid Desktop_<version>_x64-setup.exe" \
INVID_SETUP_INSTALLED_BYTES=<bytes> \
cargo build --manifest-path setup/src-tauri/Cargo.toml --release --features tauri/custom-protocol
```

To compile or test setup without a real installer, for example to work on its window on another system, point `INVID_SETUP_PAYLOAD` at any non-empty file named `<anything>_<version>_x64-setup.exe` (the version from `package.json`) and set `INVID_SETUP_INSTALLED_BYTES=1`. This is what the pull-request check does. Setup then shows its window, but Install is refused outside Windows. `npm run dev:setup` previews only the frontend.

### What the NSIS template does

Setup relies on the Tauri 2 NSIS template in tauri-bundler 2.11.0, the version `@tauri-apps/cli` 2.13.0 (package-lock) ships (`crates/tauri-bundler/src/bundle/windows/nsis/` at tag `tauri-cli-v2.13.0`). Recheck these facts when the CLI is upgraded:

| Behaviour | Source |
| --- | --- |
| `/S` silent is standard NSIS. The template reads `/P` passive, `/NS` no shortcuts and `/UPDATE`. | `installer.nsi` 311-324 |
| `/D=` sets `$INSTDIR` and takes precedence over the previous install location in the registry. | `installer.nsi` 332-335, 690-700 |
| The default folder for `currentUser` is `$LOCALAPPDATA\${PRODUCTNAME}`, or the previous install's folder from `HKCU\Software\${MANUFACTURER}\${PRODUCTNAME}`. | `installer.nsi` 350-354, 697-699 |
| The uninstall key is `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}`, with `DisplayVersion`, `InstallLocation` (quoted), `UninstallString`, `MainBinaryName` and `EstimatedSize`. | `installer.nsi` 77-80, 444, 453-475 |
| The installed exe is `$INSTDIR\${MAINBINARYNAME}.exe`: the Cargo package name (`invid-desktop-app`) unless `mainBinaryName` is set. | `installer.nsi` 410, `mod.rs` 601-603 |
| A silent install always creates the desktop shortcut and the Start menu shortcut. `/NS` skips both. | `installer.nsi` 484-493, `shortcuts.nsh` 42-46, 71-75 |
| A running app is closed with the Restart Manager without asking in silent mode. The install aborts if the app can't be closed (for example when it runs elevated). | `installer.nsi` 407, `process.nsh` 41-62 |
| The reinstall/uninstall page is not shown in silent mode, so a reinstall or update overwrites files in place. Downgrades only abort when `allowDowngrades` is false (the default is true). | `installer.nsi` 241-242, 362-387 |
| A missing WebView2 runtime is downloaded and installed silently. A failure aborts the install. | `webview2.nsh` 47-67 |
| The app starts after a silent install only with `/R`. Setup doesn't pass it and launches the app itself. | `installer.nsi` 509-520 |
| Uninstalling (not updating) deletes the `HKCU\…\Run` value named `${PRODUCTNAME}`, the sign-in entry. It doesn't touch HKLM, which is why setup never writes there. | `installer.nsi` 639-645 |
| Exit codes are NSIS's own: 0 finished, 1 cancelled by the user, 2 aborted by the script (any `Abort` above). | NSIS manual, "Error Levels" |

### Installer artwork

The NSIS installer uses `src-tauri/installer/header.bmp` (150x57) and `sidebar.bmp` (164x314): 24-bit bitmaps drawn from the brand mark on the panel colour with the accent rule. NSIS draws its own wizard, so the pages keep the Windows look; only these images, the icon and the per-user install mode are set in `tauri.conf.json`.
