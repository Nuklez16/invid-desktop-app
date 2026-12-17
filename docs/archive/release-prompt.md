> Archived: use [the desktop release guide](../native/release.md).

# Release prompt: Invid Desktop (Windows and Linux)

For 1.1.0 use the [paired release procedure](../native/paired-release.md). The historical bridge instructions below apply only to earlier releases.

Paste this into Claude Code from `/srv/invid-desktop-app` on the release machine, with `$VERSION` filled in. It is how 0.6.5 was released. GitHub builds and signs. This machine publishes the update feeds with the keys in `/root/.config/invid/release.env` (see [windows-updates.md](windows-updates.md#publish-from-this-machine)).

````markdown
# Release Invid Desktop $VERSION (Windows and Linux)

Release desktop $VERSION from develop. Don't publish anything until every check passes on the release PR.
Stop and tell me if any step fails. Don't work around it. Never print the contents of release.env.

## 1. Preflight
- On develop, the working tree is clean and up to date with origin.
- The repo is public (`gh repo view --json visibility`). A private repo gets no free Actions minutes, so jobs never start, and its release pages are a 404 to the public.
- `/root/.config/invid/release.env` is mode 600 and has R2_ACCOUNT_ID, R2_ACCESS_KEY_ID and R2_SECRET_ACCESS_KEY set. Check that each is set without showing the values.
- Read the commits since the last tag (`git log v<previous>..develop`) for the notes.

## 2. Bump the version (7 places, nothing else)
- package.json
- package-lock.json (2 places)
- src-tauri/tauri.conf.json
- src-tauri/Cargo.toml
- setup/src-tauri/Cargo.toml
- src-tauri/Cargo.lock (the invid-desktop-app entry)
- setup/src-tauri/Cargo.lock (the invid-setup entry)

Commit "Release $VERSION: <one-line summary>" and push develop.

## 3. Release PR
- `gh pr create --base master --head develop --title "Desktop $VERSION"`
- To edit the PR, use `gh api -X PATCH repos/Nuklez16/invid-desktop-app/pulls/N`. `gh pr edit` fails with the Projects classic error.
- Wait for every check: frontend, native (Windows), native-linux, linux-x64, fedora and ubuntu. If a job "was not started" for billing, check the repo is still public. If a job fails on a package source outside our control (such as a 403 from a third-party apt repository), re-run it once before changing anything.
- Merge with a merge commit: `gh pr merge N --merge --subject "Merge desktop $VERSION (#N)"`.

## 4. Builds on master
The merge starts both builds. Don't start them again by hand.
- **Windows x64 installer:** the setup program (`Invid.Desktop_<version>_x64-setup.exe`) with its updater `.sig`, and the ZIP.
- **Linux x64 packages:** the AppImage, .deb and .rpm, each with its `.sig`. Also install tests on the latest Fedora and on Ubuntu 24.04.
- Watch both runs until they finish. Both must succeed.

## 5. Publish the update feeds from this machine
- `scripts/publish-local.sh <Windows run id>`: updates windows-x64/latest.json.
- `scripts/publish-local.sh <Linux run id>`: updates linux-x64/latest.json.
- The script accepts only a successful run of master's current commit. It refuses a version that is not newer than the one published.

## 6. Verify
- Fetch both feeds from https://updates.invid.au. Each must serve $VERSION.
- Download every package the feeds point to. Verify each signature against the updater public key in src-tauri/tauri.windows.conf.json (minisign, Ed25519; "ED" means the message is the file's BLAKE2b-512 hash).
- Check that each package is byte-for-byte the file in its run's artifact.

## 7. GitHub release
- `gh run download` the artifacts into a fresh folder under /var/tmp (not /tmp: it is small): invid-desktop-windows-x64, invid-desktop-windows-x64-setup and invid-desktop-linux-x64. Check each file against its .sha256.
- Collect the 5 files. Rename the Windows installer from "Invid Desktop_$VERSION_x64-setup.exe" to "Invid.Desktop_$VERSION_x64-setup.exe". Write every .sha256 again so it names the file as it downloads, and check them all with `sha256sum -c`. Don't upload the `.sig` files.
  - Invid.au-Setup-$VERSION.exe
  - Invid.Desktop_$VERSION_x64-setup.exe
  - Invid.Desktop-$VERSION-1.x86_64.rpm
  - Invid.Desktop_$VERSION_amd64.deb
  - Invid.Desktop_$VERSION_amd64.AppImage
- Write the notes with these sections:
  - **What's new**: user-facing changes in plain language;
  - **Install**: a table of the 5 files with the install command for each. Say that installs update themselves, and that the .deb and .rpm ask for an administrator password to update. Say what Linux voice needs (a keyring, PulseAudio or PipeWire, the desktop's ScreenCast portal for sharing). Mention the GNOME AppIndicator extension.
  - **Server**: supported Invid Voice Server versions, and that TCP and UDP must both be open on the app port. Don't link the server repo: it is private.
  - **Security**: MLS with a draft post-quantum hybrid suite. **No independent audit of it has been done yet.** Devices are trusted on first use, and server passwords and bans decide who joins.
  - **Checksums (SHA-256)**: one line per file.
- Create it with the full commit hash: `gh release create v$VERSION --target $(git rev-parse origin/master) --latest --title "Invid Desktop $VERSION" --notes-file <notes>` with all 10 assets.
- Check that:
  - `gh api repos/Nuklez16/invid-desktop-app/releases/latest` names v$VERSION;
  - the release page answers 200 when signed out;
  - a downloaded file passes `sha256sum -c` against its downloaded .sha256.
- Delete the scratch downloads.

## 8. Report
Give me:
- the release URL;
- the checksums;
- what each feed serves;
- any issues the release closed;
- what still needs a manual check on a real Windows or Linux machine.
````
