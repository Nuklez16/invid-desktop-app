# Invid Desktop 1.2.9 — Fedora GNOME Wayland

Tested on 19 December 2026. **Partial validation: live account connectivity is
blocked; this is not a full feature pass.**

## Environment and inputs

The [latest automated rerun](https://github.com/Nuklez16/invid-desktop-app/actions/runs/50464377585)
used a fresh Fedora 45 guest under QEMU/KVM, GNOME/Mutter 51.2, kernel
7.2.11-300.fc45, PipeWire 1.6.12, and xdg-desktop-portal-gnome 51.0. SELinux
remained Enforcing. The app used the real Wayland session with `DISPLAY` unset.

The installed RPM was the published 1.2.9 release, SHA-256
`11f06d5275e04d6d05a1f1feb5b96388781eedced60956dd4ea3ad41da1e7d8a`.
The runner received HTTP 403 and `cf-mitigated: challenge` from the R2 download
endpoint, so it installed the identical checksum-verified GitHub release asset.
The R2 delivery check did not pass.

## Passed

- 414 native Rust tests, including protected profile persistence and the
  existing updater integration tests with disposable Tauri-signed fixtures.
- All seven isolated protocol suites: admission/session lifecycle; voice and
  device state; messages/files/history/search; permissions/moderation;
  community management; share transport/codecs; two-peer reconnect/restart.
- Released RPM installation and payload integrity, native Wayland startup,
  named setup controls, profile creation with an unlocked GNOME keyring,
  keyboard mode switching, and second-instance activation.
- PipeWire virtual input/output device setup. This is distinct from app audio
  settings and microphone-loopback UI checks, which require live sign-in.
- GNOME screen-sharing consent, changing 576×360 I420 frames from the guest's
  1280×800 display, and clean capture shutdown.
- GNOME global-shortcut consent and background key press/release delivery.
- Unicode clipboard paste, copy, cut, and undo, plus external clipboard copy of
  physically typed text. Eleven desktop checks passed in total.

## Clipboard test-driver fix

The [stricter clipboard run](https://github.com/Nuklez16/invid-desktop-app/actions/runs/50459234811)
replaced clipboard contents between operations and exposed a test-driver race.
QMP acknowledged queued key chords before the guest had received every press
and release. Assertions sometimes ran before Ctrl+C arrived; later clipboard
seeds could also replace text before Ctrl+V arrived. A signed-out Wayland trace
confirmed that GNOME accepted the app's clipboard requests when delivered.
Waiting for the full key sequence resolved both Unicode and typed-text checks
without changing production app code.

## Blocked or untested

The supplied account's live login returned “Could not reach Invid. Check your
connection and try again.” An unauthenticated request inside the same Fedora
guest confirmed HTTP 403 with `cf-mitigated: challenge` at
`https://invid.au/mobile/auth/login` (Ray ID `a6c500e14d8facf4-MSP`). The same
empty request from the development host returned the expected JSON HTTP 400.
The latest runner's updater-download Ray ID was `a6c4fa463c04acf4-MSP`.

After the owner solved the browser challenge in the interactive VM, the full
suite was rerun in a fresh guest with the same passing counts above. A separate
check in the original interactive VM at 08:28 UTC still received HTTP 403 with
`cf-mitigated: challenge` from both the account API (Ray ID
`a6c508312a1d8015-IAD`) and update feed (Ray ID `a6c50831a8ad826c-IAD`).
That check used ordinary native HTTP requests without browser cookies. Its UI
login attempt did not complete because the app-activation helper timed out;
the fresh guest's UI login failure is the completed UI result. No screenshots
were captured during the interactive recheck. Temporary GitHub account secrets
were removed after the automated rerun.

No signed-in screenshots, account data, or tokens
were exported. Account-dependent checks remain unexecuted: inbox and friends,
all settings tabs, remembered login, appearance persistence, autostart,
diagnostics, app speaker/microphone tests, manual update check, compose/cancel,
and sign-out persistence. Notification delivery and lock/unlock are also
unverified.

Physical microphones, Bluetooth devices, hardware GPU encoders, real monitor
layouts, and hardware suspend/resume require a separate hardware pass.

## Changes made

This branch adds and fixes the QA harness. It does not change production app
behavior. Harness fixes include normal GDM/PAM login for keyring unlocking,
starting the guest audio services, closing remote-control connections,
preventing clipboard helper processes from retaining SSH output pipes,
selecting GNOME's actual consent controls, checking aspect-preserving capture
dimensions, waiting for complete virtual-keyboard chords, and supplying fixtures
through the established Tauri signer.

Production signing credentials and R2 write credentials were not used by QA.
The original workspace checkout and published release artifacts are unchanged.
