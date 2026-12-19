# Fedora GNOME Wayland QA

This harness boots Fedora 45's pinned official Cloud image in QEMU, installs GNOME,
and tests the published Invid Desktop 1.2.9 RPM. GDM starts a genuine Wayland
session. The app has `DISPLAY` unset; Xvfb and XWayland are not used for app tests.
The report records the kernel, compositor, portal, PipeWire, SELinux state, image
and RPM checksums, and whether QEMU used KVM or TCG.

## Running

The repository owner can dispatch the existing Linux packages workflow:

```sh
gh workflow run linux-release.yml --ref test/fedora-gnome-wayland \
  -f fedora_gnome_qa=true
```

For live sign-in, configure temporary repository secrets
`INVID_FEDORA_QA_USERNAME` and `INVID_FEDORA_QA_PASSWORD`. Without them the report
marks live-account checks blocked. Remove both secrets when testing is complete.
The workflow does not use release signing or R2 write credentials and does not
publish packages.

`qa_ui_only=true` runs the RPM baseline without compiling protocol fixtures.
`qa_fixture_run=<run ID>` reuses this repository's `fedora-functional-fixtures`
artifact. Rebuild fixtures whenever production source changes; reuse is intended
only for changes to the VM or Python automation. The default builds fresh fixtures.

## Temporary remote control

Owner-requested interactive sessions use `qa_interactive=true`. Set a temporary
`INVID_FEDORA_REMOTE_PASSWORD` secret to a random alphanumeric value of at least
32 characters and deliver it privately to the user. The workflow opens Firefox
and Invid in a fresh guest and publishes only the connection URL and expiry in
`fedora-remote-connection`. It installs the RPM directly from GitHub Releases.

VNC and its web proxy bind to runner loopback. The public HTTPS tunnel requires
the password for HTTP and WebSocket access; WebSockets also require the session's
origin. The tunnel and VM close after 35 minutes or workflow cancellation. No
automated input, screenshots, browser logs, or account logs are exported during
the interactive session. Remove the temporary secret after the session ends.
Solving a challenge in Firefox does not transfer its cookies to the native app.

## Evidence and scope

The `fedora-gnome-wayland-report` artifact contains:

* `provenance.json`: pinned inputs, actual download source and VM accelerator.
* `features.json`: installed-app UI results and desktop environment metadata.
* `protocol-results.json`: separate outcomes for each native test suite.
* `isolated-functional-tests.log`: logs from synthetic, loopback-only peers.
* PNGs taken before any live account credentials are entered.

The RPM is checked against the published release checksum. If the R2 endpoint
rejects the runner's request, the harness records that failure and downloads the
identical checksum-verified GitHub release asset to continue desktop testing.
This fallback does not count as a successful R2 download.

The installed app is driven through AT-SPI and QEMU's virtual keyboard. Tests
cover setup, accessibility, clipboard editing, keyboard modes, single instance,
live login/logout, settings, local preference persistence, autostart entries,
diagnostics, virtual audio, and the update check. Portal probes exercise the app's
capture and shortcut implementations with GNOME's real consent dialogs.

The native unit and protocol fixtures run inside Fedora, compiled on the hosted
Ubuntu builder. They cover protected profiles, admission, sessions, text, files,
history, search, moderation, community administration, voice, share transport,
and reconnect/restart. Protocol success is not reported as GUI success.

`fixtures/` contains tiny synthetic payloads signed by the established Tauri
signer with a disposable key and version `1.2.9`. These are verifier test data,
not installable packages. Only the public key is retained; the private key was
deleted after fixture generation. The existing updater integration test checks
these fixtures using its supplied test key and confirms the production verifier
does not accept that key.

The headless guest cannot validate physical microphones, Bluetooth devices,
hardware GPU encoders, real monitor layouts, or physical suspend/resume. Live
message exchanges and destructive moderation are confined to synthetic peers;
the supplied website account is used for login and read-only UI checks.

## Isolation

Each run uses a fresh guest, SSH key and profile. VM control and SSH forwarding
bind to host loopback. Synthetic protocol fixtures have a separate D-Bus session,
keyring and XDG runtime. Credentials and private application logs stay outside
the uploaded report. Screenshots and accessibility dumps are disabled once live
credentials are entered. The host deletes its private VM directory in `finally`;
the hosted runner is disposable if a run is cancelled. Report artifacts expire
after seven days.
