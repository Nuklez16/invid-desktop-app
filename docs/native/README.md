# Desktop migration evidence

See the [1.0.0 bridge and 1.1.0 native upgrade path](bridge.md).

[Tracker #63](https://github.com/Nuklez16/invid-desktop-app/issues/63). On 14 December 2026 the fetched develop tip bd349467d1a550376d13c4a772c5ca5569639afe (0.6.8) was an ancestor of master and v0.7.0 at 8e298bdfcbd13c4a93a9a91e5f280e1e603fcc75. Fast-forwarding brought in Linux voice, capture and playback. The original checkout's uncommitted bookmark and signature work is excluded.

## Feature and visual parity matrix

All replacements below are pending acceptance. Match the existing design (1.0.0's, at git tag `v1.0.0`) and [preview captures](reference/) before retiring the corresponding screen. Numbers identify PNG names. The source inventory below also covers components without captures.

| 0.7 surface | Reference or fixture | Native replacement and verification |
|---|---|---|
| Setup, startup, retry, download, reinstall | setup.spec, 01-options through 09-update-install | GPUI setup, retry and Debian interrupted unpack tested. Other installers and production signing pending |
| Login, two-factor, refresh, logout | 01-login, desktop.spec | GPUI forms and Rust session owner. Replay mock /mobile requests including 401 and cancellation |
| Title bar, account, mode switch, presence, tray | 16-tray-menu, 20-account-menu | Native window, single instance, idle status, tray commands, badges and autostart |
| Inbox, thread, people, pin, mute, archive, edit, delete, reactions | 02-thread, 10–12 menus, 17-message-keyboard | Virtualised GPUI lists with keyboard actions, focus restoration and polling |
| Friends, requests, block, compose, mentions, emoji, spelling | 03-friends, 04-compose, 13-menu-spelling | Native text input and IME, suggestions, personal dictionary and picker |
| Photos, GIFs, gallery, drag and drop, downloads | 13-attach, 14-drop, 15-menu-photo | Validated media decoding, Rust transfers and OS save/open |
| Notifications, unread, sound and taskbar | 05-notifications | Private system alerts, unread counts and system bell. Protected packs and audio preview tested. Windows taskbar adapter checked separately. Runtime test pending |
| Settings, shortcuts, away, security, diagnostics | 18-dialog-short-window, 19-settings-messages | Seven GPUI tabs, scale, reduced motion and redacted diagnostics tested on Xvfb. F6 traversal tested on Xvfb. Offscreen list review pending |
| Saved servers, trust, resume, cancellation | voice-startup-server, voice-connection.spec | Direct pinned TLS, generation ownership, retry policy and explicit identity change refusal |
| Channel tree, categories, members, context menus, drag, log | voice-modes and voice-polish specs | Virtualised GPUI panes with stable selection and permission checks |
| Roles, overrides, bans, timeout, poke, multi-device | voice-community.spec | Typed Protocol 2 commands with refusal handling |
| Channel chat, replies, threads, history, pins, search, uploads, reactions, read markers | voice-text.spec | Core encrypted store, safe rich text and virtualised history |
| Voice bar, device monitoring, volumes, activation, hotkeys | voice.spec | Reuse engine, WASAPI and PulseAudio, consent-based GlobalShortcuts portal. Test press and release |
| Stage, stream audio, capture chooser and share controls | voice.spec, smoke-linux-share.sh | Retain Windows Graphics Capture and PipeWire portal. Test clipped GPUI surface, H.264 fallback and negotiated hardware AV1 |
| Transport and encryption | engine/tests, e2ee tests | Retain Quinn, rustls hybrid TLS, SFrame, Opus, nnnoiseless, AEC3 and OpenMLS. Keep draft PQ suite review in [existing assessment](../openmls-review.md) |

## Data and upgrade hazards

The [API table](../architecture.md) remains authoritative for the website. Keep the HTTP scope and TLS policies separate. Use the existing 10 s request and probe intervals and 20 s probe timeout in connection.ts as regression fixtures. No new wire format is selected.

Local storage includes invid.session (refresh token and user), invid.details, invid.prefs, invid.spell.words, invid.voice.servers (up to 20 bookmarks with pin and serverId, no password), invid.voice.resume, invid.voice.prefs, per-server notifications and collapsed categories. Preserve account and server boundaries. IndexedDB invid-e2ee holds meta, devices, epochs and pins. The non-extractable wrap-key requires testing an authenticated export within the original origin using the existing decrypt operations. Preserve legacy account promotion. Rewrap directly into protected storage, verify decryption and identity before committing a versioned import marker, retain the source on interruption and refuse replacement identities. Check native DPAPI and Linux keyring records separately.

App updater checks at startup with an eight-second timeout. Preserve configured public keys, signed version policy, updates.invid.au and platform feeds. Test actual signed NSIS, AppImage, DEB and RPM transitions including package manager ownership and rollback. Windows ZIP also needs a standalone build. No signed migration has run.

## Baseline limits

Debian 13 x64, i5-6500, no desktop session. Node 24.22.1. Built both Vite previews and ran npm run test:unit (217 passed). Playwright desktop.spec.ts and setup.spec.ts passed 32 tests with SCREENSHOT_DIR set, a private loopback network and mock API. These are browser visual references only. Voice browser tests encountered missing Tauri transformCallback during native session setup. Keep the failure visible and use an installed native harness for real Protocol 2 tests.

Windows 10/11, Ubuntu and Fedora KDE Wayland remain unvalidated. Distribution versions depend on actual packaging and compositor tests. No production desktop performance comparison yet. Use a clean signed installation on modern hardware, record driver and display versions, cold launch after boot and repeated warm launches to first interactive frame. Sum private and resident memory across the process tree, record CPU, GPU, frame times, tray reopen, connected, minimised, voice and share workloads. Compare identical synthetic workloads with and without each client. Measure physical loopback separately from DSP timings.

## 0.7.0 source index

* **.github/workflows** — ci.yml, linux-release.yml, windows-release.yml
* **scripts** — install-colrv1-emoji.sh, publish-linux-update.sh, publish-local.sh, publish-windows-update.sh, smoke-linux-share.sh, smoke-linux-video.sh, smoke-linux-voice.sh, smoke-linux.sh, tray-icons.py
* **src** — main.tsx, vite-env.d.ts
* **src-tauri** — build.rs
* **src-tauri/engine** — build.rs
* **src-tauri/engine/devices/src** — lib.rs, protection.rs, protection_linux.rs, pulse.rs, video.rs, video_linux.rs, wasapi_audio.rs
* **src-tauri/engine/devices/tests** — keyring.rs, sound_server.rs, video_codec.rs
* **src-tauri/engine/src** — audio.rs, groups.rs, identity.rs, lib.rs, media.rs, monitor.rs, room.rs, session.rs, share.rs, text.rs, transport.rs, voice.rs
* **src-tauri/engine/tests** — communications.rs, e2e_rotation.rs, e2e_server.rs, e2e_text.rs
* **src-tauri/engine/tests/e2e** — server.ts
* **src-tauri/src** — downloads.rs, fonts.rs, images.rs, lib.rs, links.rs, main.rs, native_session.rs, portal.rs, portal_shortcuts.rs, smoke.rs, tray_activity.rs, tunnel.rs, video_codec.rs, video_overlay.rs
* **src-tauri/src/capture** — app_audio.rs, audio.rs, convert.rs, feed.rs, mod.rs, portal.rs, publish.rs, session.rs, session_linux.rs, sources.rs, video.rs
* **src/app** — App.tsx, Boot.tsx, Settings.tsx, TitleBar.tsx, native.ts, notify.ts, platform.ts, prefs.ts, presence.ts, updater.ts
* **src/components** — confirm.tsx, contextMenu.tsx, glyphs.tsx, layers.ts, scrollPlace.ts, spellcheck.tsx, time.ts, toast.tsx, ui.tsx, window.tsx
* **src/features/auth** — Login.tsx
* **src/features/friends** — Friends.tsx
* **src/features/messages** — Compose.tsx, Messages.tsx, Thread.tsx
* **src/features/voice** — BansDialog.tsx, ChannelComposer.tsx, ChannelHeader.tsx, ChannelInfo.tsx, ChannelMessages.tsx, ChannelPane.tsx, ChannelPermissions.tsx, Chat.tsx, ClientInfo.tsx, ConnectionPane.tsx, Connections.tsx, DeveloperStats.tsx, FilesDialog.tsx, MembersPanel.tsx, MentionPicker.tsx, PinsPanel.tsx, PokePopup.tsx, RolesDialog.tsx, ScreenShareMenu.tsx, SearchPanel.tsx, ThreadPanel.tsx, VoiceBar.tsx, VoiceMain.tsx, VoiceSettings.tsx, VoiceSidebar.tsx, copyDiagnostics.ts, dialogs.tsx, menus.ts, useChannelDrag.tsx, useConversation.tsx, useMemberDrag.tsx, useVoiceUi.ts, util.ts
* **src/services** — diagnostics.test.ts, diagnostics.ts
* **src/services/api** — auth.ts, client.ts, messages.ts, social.ts
* **src/services/spell** — index.ts, spell.worker.ts, words.test.ts, words.ts
* **src/services/voice** — activation.test.ts, activation.ts, audioDevices.ts, away.ts, bookmarks.ts, capture.ts, captureWire.test.ts, captureWire.ts, channelList.test.ts, channelList.ts, client.ts, connection.ts, developerStats.test.ts, developerStats.ts, deviceReset.test.ts, deviceReset.ts, deviceSelection.test.ts, deviceSelection.ts, events.ts, fileTypes.test.ts, fileTypes.ts, gate.ts, gate.worklet.ts, hotkeyActions.ts, hotkeys.ts, incoming.ts, keys.test.ts, keys.ts, levels.ts, links.test.ts, links.ts, logCount.test.ts, logCount.ts, media.ts, mentions.test.ts, mentions.ts, nativeConnection.ts, nativeShare.ts, nativeText.test.ts, nativeText.ts, notifications.test.ts, notifications.ts, notifier.ts, openFailure.test.ts, openFailure.ts, paging.test.ts, paging.ts, pendingAlerts.test.ts, pendingAlerts.ts, permissions.test.ts, permissions.ts, pokes.ts, prefs.test.ts, prefs.ts, reconnect.test.ts, reconnect.ts, resume.test.ts, resume.ts, rnnoise.ts, screenShare.ts, search.test.ts, search.ts, serverLog.ts, sounds.ts, state.ts, stats.ts, text.ts, threads.ts, transfers.ts, tunnel.ts, types.ts, uploadFailure.test.ts, uploadFailure.ts, userList.test.ts, userList.ts, videoCodec.ts
* **src/services/voice/e2ee** — codec.ts, commit.test.ts, commit.ts, device.test.ts, device.ts, files.test.ts, files.ts, index.ts, keys.test.ts, keys.ts, message.test.ts, message.ts, nativeDevice.ts, poke.test.ts, poke.ts, primitives.ts, store.test.ts, store.ts, types.ts, wrap.test.ts, wrap.ts
* **src/setup** — Setup.tsx, main.tsx, native.ts
* **src/smoke** — main.ts, share.ts, video.ts, voice.ts
* **src/tray** — TrayMenu.tsx, main.tsx
* **tests/e2e** — desktop.spec.ts, setup.spec.ts, voice-community.spec.ts, voice-connection.spec.ts, voice-modes.spec.ts, voice-polish.spec.ts, voice-sweep.spec.ts, voice-text.spec.ts, voice.spec.ts, voiceServer.ts

**Prefs** — muted, sound, soundFocused, desktop, flash, spellcheck

**VoicePrefs** — inputId, outputId, noiseSuppression, echoCancellation, autoGainControl, transmit, sensitivity, autoSensitivity, voiceReleaseMs, voiceReleaseVersion, pttReleaseMs, outputVolume, soundPack, soundVolume, soundsOff, mentionSound, mentionVolume, hotkeys, globalHotkeys, userVolume, mutedUsers, rememberMute, muted, deafened, autoAwayMinutes, awayMutes, awayMessage, showLog, showUsers, membersGroup, developerStats, logHidden, logMuted, shareHeight, shareFps, shareAudio

**Tauri commands** — open_site, links::open_external, images::load_image, downloads::save_download, downloads::show_download, set_unread, set_voice_activity, quit_app, request_quit, system_idle_ms, tray_menu, restart_after_update, voice_tunnel_open, voice_tunnel_close, native_session::voice_native_open, native_session::voice_identity, native_session::voice_native_send, native_session::voice_native_text, native_session::voice_native_devices, native_session::voice_monitor_start, native_session::voice_monitor, portal_shortcuts::shortcuts_portal_bind, portal_shortcuts::shortcuts_portal_release, native_session::voice_native_surface, video_codec::voice_video_codec, show_window, capture::capture_sources, capture::capture_start, capture::capture_stop

**Plugins** — single instance, HTTP, notification, global shortcut, autostart and updater.

## Native validation workspace

Use Rust 1.100.1 from native/rust-toolchain.toml. From native run cargo test --workspace --locked and cargo clippy --workspace --all-targets --locked -- -D warnings. The old engine stays independently locked to keep the Tauri build stable. The new workspace contains session policy and a GPUI surface experiment. Neither replaces the production runtime.

The core reads bounded 0.7 bookmark and resume JSON, retaining saved pins and server IDs. Unknown fields, oversized input, duplicate addresses or competing startup flags require investigation. It does not read browser profiles or grant trust. Reconnect deadlines retain the 2, 5, 10 and 30 second schedule and fifteen counted failures. Each attempt has a unique ownership token. Authentication and trust failures must be terminal. The transport still needs to consume this policy.

GPUI and gpui_platform are exactly 0.3.0 from revision 531fd5df2f7fb9c6f8406f885c5254dfa5755ba9, with no patches. Build the surface example with cargo build --locked --example surface. Linux needs the XKB Common X11 development library in addition to the existing build environment. Run target/debug/examples/surface under the desired display server. Expect red, green and blue bars with a moving white marker that stops near the right edge after 60 updates. Close the test window when done.

[Headless Sway](probes/sway.png) with pixman and software Vulkan and [Xvfb](probes/xvfb.png) reached the final frame on Debian 13. Both are synthetic display tests at 640 by 360, without an encoder or decoder. The example transfers an owned BGRA buffer to RenderImage and retires old atlas entries. Its synthetic frame generator runs in render for the experiment only. The production decoder must run independently. GPUI 0.3.0 exposes Window::paint_surface for Apple targets only. Test D3D and DMA-BUF import separately before deciding whether to patch GPUI. Atlas upload cost, hardware support, accessibility and physical presentation timing remain unmeasured.

An earlier voice Playwright run failed 26 cases with missing transformCallback and left 32 unexecuted. See the 15 December browser reruns below for current coverage. See [#64](https://github.com/Nuklez16/invid-desktop-app/issues/64). On the native path, cargo test --locked --features testing -- --test-threads=1 in native/engine (then src-tauri/engine) passed 27 tests with the sibling 0.5.4 server and a private loopback namespace. One measurement was ignored by that invocation. Deferred functionality is tracked in #65 and platform work in #62.

The bookmark decoder accepts colon-separated or compact SHA-256 hex. Explicit null trust fields are quarantined as invalid input. The additional pre-pass identity guard checks both the saved entry and requested destination for certificate or identity changes and refuses another address claiming a known server ID. It must run after TLS validation. The native transport has not been connected to this guard.

### Native account and device registration checkpoint

From the GPUI list, select a saved server and click Connect. This explicitly uses the imported account and may rotate its refresh token, update the server's device record and replace a previous connection for that device. Use disposable test accounts during development. The core holds the QUIC connection open until disconnect, window exit or transport failure. Click Disconnect to close it. There is no channel join, messaging or media in this view yet. Selecting a different server or pressing Escape cancels the waiting operation. A server write already accepted cannot be undone by cancellation.

Sign in with a username, password and any requested email or authenticator code. Remember me is opt-in. The account must be disconnected before changing it. A server password prompt names the destination and never saves the password. Secret fields use a masked single-line GPUI input handler. Cursor editing, international IME and accessibility still need platform validation. The first connection to a server and account makes this computer's device there, so a fresh install needs no import. The fixed website origin receives website credentials. The discovered server receives a scoped voice pass only after the saved identity and certificate checks. The core binds admission and the QUIC handshake to that certificate and checks the account and device challenge. A missing device or failed unseal stops registration.

An untrusted or changed certificate opens a prompt with the address and SHA-256 fingerprint. Trust and connect checks that the server still presents that certificate, saves it with the identity served under it, then connects. A rebuilt server (new certificate and new server ID) is accepted this way unless another saved server holds that ID. Without the explicit trust, a changed ID is refused. Delete or Remove server removes the selected saved server in any state and disconnects first when connected. Device and archive keys are kept. Changed lists are written to native-servers-v1.sealed in their own OS-protected domain. The imported profile is never rewritten, and a damaged list is an error instead of a return to older trust. On 15 December 2026 the prompt was driven in the GPUI window under Xvfb against a local `invid-control` that was then replaced, on the same address, by one with a new certificate and a new server ID: the prompt appeared with the new fingerprint, Trust and connect went on to sign-in, and after restarting the application the server was reached without a prompt. It has not been tried against a production server.

Add server (also on the empty "Welcome to Invid" screen) asks for an address, then an optional display name. Addresses are read as in 1.0.0: `example.com`, `example.com:9000`, `[::1]:9987` or `203.0.113.5`, port 9987 when omitted, and a pasted scheme or path is dropped. The same checks as for a saved list apply (valid host, at most 20 servers, no second entry for the same host and port), and problems are shown beside the field. The server is saved unpinned and selected; connecting to it opens the certificate prompt described above, and trusting it saves the pin and identity. A server added here reaches the account only once it has that identity, because the account list is keyed by server ID: with sync on, it is uploaded when its certificate is trusted. Adding needs no open session. The GPUI window has not been seen in this change (no display on the build host); the address rules, limits and storage are covered by unit tests.

Account sync of saved servers is turned on or off for the signed-in account. It is off until chosen. Only server ID, name and address are sent to /mobile/voice/bookmarks. Certificate pins, passwords and connect on startup stay on the computer, so a server arriving from another device is asked about on first connect. The core compares the saved list, the last synced list and the website's list, runs about once a minute while no session is open, and reports a server changed on two devices instead of overwriting it. The choice and last synced list are kept in native-servers-sync-v1.sealed. The round trip is covered against a fixture site only. It has not been run against the live website.

### Encrypted voice

Clicking a voice channel joins it. The core asks the server with `channel.join`, then hands the registered connection to the existing engine (`invid_engine::session::attach`), which keeps MLS, media keys, Opus and the audio devices. There is no plaintext path: nothing is captured or played until every member has confirmed the same group and the server has issued the grant. The status line says "Securing voice…" until then and "Voice secured · end-to-end encrypted" only after the engine reports it.

The core gives the engine a roster only when every member's device is in the server's signed device list and its signing key matches a pin kept on this computer (`core/src/pins.rs`). Pins are trust on first use, as in 1.0.0: imported pins are honoured, new ones are written to native-pins-v1.sealed before they are relied on, and a new device, or new keys for a known device, are trusted as they arrive and pinned again. Nobody is blocked for changed keys and there are no security codes to compare. A roster naming an unlisted device waits up to five seconds for the list, then the device leaves the channel.

Mute, deafen and leave appear as buttons while in a channel; mute, deafen and disconnect can also be bound in Settings, Hotkeys. People are listed under their voice channel with speaking, muted and deafened marks. Being moved or removed, voice taken by another device of the same account, a refused join (full, forbidden, cooldown) and a failed group each show a reason. A kick, ban, replacement by the same device or server shutdown ends the session with its own message. Voice settings, screen sharing, device selection and moderation are all in this shell: see Settings (Voice audio, Voice sounds, Hotkeys, Away, Notifications, Security) and the sections below.

A session that was open and is then lost (the network, or the server restarting) is reopened by the core: after 2, 5, 10 and then every 30 seconds, up to 15 attempts, each with a fresh sign-in, voice pass, ticket and device proof. The status line shows the attempt. If the device was in a voice channel it asks to join it again, and the server decides as for any join; the MLS group is always a new one. A failure before the first session, a refusal (password, ban, full identity or certificate change), a kick and replacement by the same device are never retried.

Evidence on Debian 13 x64, 15 December 2026: `core/examples/voice_probe.rs`, driven by the server repository's `native/control/tests/voice.mjs`, runs two cores with protected test identities against the Rust `invid-control`. A device alone forms a group of one; the second joins and both report the same confirmed group; mute reaches the other person; the leaver's group ends at once and the one who stays forms a new group; a missing channel is refused without ending the session. In a second run the server is stopped and started again on the same port while a client is in a channel: the client signs in again by itself and returns to the channel with a newly confirmed group. That host has no sound card, so no microphone or speaker was used there, and two GPUI windows have not yet been run in a call. Encrypted audio itself was checked with the engine's own suite: `INVID_VOICE_NATIVE=<invid-control> cargo test --locked --features testing --test e2e_server` in `native/engine` (then `src-tauri/engine`) runs two engines through the Rust server with a generated microphone signal, and each hears the other; a corrupt key package releases only its sender while the rest still talk. Text, moderation and leaving a server are skipped in that mode until the Rust server has them. Physical audio, Windows and a call between two real accounts are still to be checked.

The first refresh reads the 1.0.0 handoff. Subsequent rotations atomically replace native-session-v1.sealed using a separate OS-protected domain. The access token stays in memory. A protected empty record takes precedence over the handoff after logout or a refused refresh. Preserve both files during recovery. The immutable handoff may contain an obsolete refresh token. A crash between remote rotation and local persistence can require sign-in again. Never discard the device or archive keys to resolve a login error.

Run the ignored core tests only in an isolated keyring or disposable Windows account. The account fixture exercises two-factor sign-in, both remember settings, offline sign-out, concurrent refresh, a rejected access token, network failure, expiry and damaged state without calling the live website. The session_probe example is for the voice server repository's protected-session.sh integration fixture. The issuer there is synthetic.

Registration starts read-only, virtualised channel and online member lists. The same account appears once across multiple devices. The core resolves Protocol 2 hello fields and subsequent ordered sidebar events before displaying any rows. Missing categories, duplicate channel IDs and absent view rights reject the snapshot. Changing servers clears it. The core coalesces channel, category and permission updates. It hides inconsistent views and closes the connection if the updates do not converge within three seconds. No voice controls are available yet.

### Push to talk

In Audio settings choose Push to talk, then record a function key or a letter with Ctrl, Alt or Super. Backspace clears the key. The release delay ranges from zero to one second. Wayland uses GlobalShortcuts and shows the desktop's assigned trigger. X11 and Windows use global-hotkey. A failed registration shows a focus-only warning. The previous app's imported push-to-talk setting still starts muted.

The shortcut state travels separately from the bounded command queue. Linux tests cover recording, release limits and revocation with the queue full. On each desktop, check permission denial, a conflicting key, press and release while another app has focus, focus loss in local mode, mute, switching channels and reconnecting while holding the key. Verify with a second listener that revocation stops transmission and that reconnecting requires a fresh press.

### Audio meter

On 15 December 2026, Xvfb with software Vulkan showed the GPUI welcome and Audio screens. Recording F8 persisted the shortcut and reported a system-wide X11 binding. In an isolated PipeWire session, a generated tone routed to a virtual microphone raised the local loopback meter from 0% to 66%. The in-call meter reads the active gate through a local atomic slot. Closing Settings drops the subscription and stops any local test. Check physical devices, the call meter, Windows and Wayland separately.

### Device changes

While Settings is open or voice is joining or joined, a background worker checks endpoints every two seconds. A failed enumeration preserves the last good list. A list change reapplies the saved choices and allows the engine to retry a failed default. In Xvfb, adding a PipeWire sink called HotPlug, selecting it, unloading it and adding it again showed HotPlug, System default (chosen device not found), then HotPlug without reopening Settings. Repeat during a real call with both a microphone and speakers on Windows and Linux.

### Sensitivity and share audio

Settings exposes automatic sensitivity and the manual voice threshold from −70 through 0 dB in 1 dB steps. Mute all share audio and the entries for current sharers affect shared sound only. Those choices stay in memory until exit. A shell test checks the threshold, automatic mode and the separation of voice mute and share mute. Check with two simultaneous shares and a live microphone.

### Channel history and search

Scrolling to the top of a channel requests the previous 50 records. Live records take precedence over history. Ctrl+F puts the keyboard in the channel's search box, and Enter there lists the results in the Search panel. Mark channel as read sends the latest displayed list's last ID and follows read events across devices. The protected text fixture now loads 53 deleted records from a separate test channel across two pages, verifies their order and checks the stored read marker before running the encrypted exchange, newcomer history and rekey checks. Verify keyboard navigation and scroll position on a desktop.

### Channel mentions

The native sender uses the existing signed v2 plaintext only for tagged bodies. User and role tokens, @everyone and @here follow the old client's ordering and boundaries. The receiver checks the signed targets against server metadata. Typing @ at a word boundary offers up to five matching online members. The protected fixture sends a tagged message, verifies it live and from the archive, and checks that SQLite holds an empty body and the intended user ID in mention metadata.

### Channel message actions

Click a message to choose Reply, react, or, for your own messages, delete or edit verified single-line text with an empty composer. Deleting a message asks first, in a channel and in a direct message, and Shift skips the question; an edit emptied of its text offers to delete the message. Channel managers can pin and unpin. Reply previews use verified text and follow edits to loaded originals. Show pins loads up to 50 messages independently of the current page and refreshes on pin events. The composer clears a matching draft only on write success in the same open channel. The protected test rejects a 4,001-character draft and checks the next write succeeds. Edits use fresh MLS content with the original signed UID and attachment descriptors. The protected three-client test checks a reply preview, manager pinning, the other reader’s pins list and unpin update, a verified edit, a reaction, a newcomer reading the edited archive and deletion reaching the other client.

### Invid.au inbox controls

A 403 or 404 while opening or paging through an Invid.au conversation closes that thread and ends its polling. Escape returns to the inbox. The fixture tests distinguish these responses from a transient failure and a signed-out session.

In the inbox, choose a message and click Reply. Escape cancels the reply. Shift+Enter inserts a line break. Sending, composing and editing retain the draft until success. Group threads list participants and direct conversations blocked by you offer Unblock. These controls need a signed-in display check.

New message lists friends. Enter searches Invid.au for the typed username. Click a result to add it, Tab to switch between recipients and the draft, and click a recipient to remove them. Up to 20 names are allowed. Unit tests cover duplicate names, the recipient limit and retaining the draft.

Type @ and part of a name to pick a recipient or participant. Emoji opens the same 16 choices as the old inbox. A GPUI editor test checks the replacement range after an emoji and line break, and leaves email addresses unchanged.

### Voice-server threads

Threads and Archived threads list the current channel’s conversations. New thread takes a server-visible name in an empty composer. Select a message first to attach a thread to it. The desktop resolves channel grants against the parent while using the thread ID for encryption.

The protected fixture loads a saved read marker at 17 and advances it to 53. It then creates a thread on a message after the parent reaches epoch 2. Another client opens the thread and verifies a live message. SQLite shows an empty body, a separate thread epoch 1, and key wraps for the two readers only. A third registered device denied access to the parent sees no override for it and gets no wrap. The desktop consumes roles, overrides, presence, history and read markers received during registration.

The creator can archive or reopen an unlocked thread. Channel managers can also lock and unlock it. The fixture checks that a second reader sees all four changes. The GPUI controls and Back to channel still need a display check.

### Encrypted channel attachments

Attach media or drop up to four images, videos or sounds into channel chat. The desktop checks file signatures, encrypts each file with an independent AES-256-GCM key and IV, and sends ciphertext over HTTPS pinned to the session certificate. The server receives generic names. Keys and original names travel inside the signed, encrypted message. The local per-file ceiling is 64 MiB to bound in-memory encryption. Server limits still apply.

Select a verified message and use Save. The dialog suggests a generic media filename. The client checks signed IDs, sizes, media kinds and the authentication tag before saving, and never overwrites a file. The protected test sends a PNG, edits the caption and downloads the original bytes at a second client. SQLite contains a generic name and type and an empty message body. Unit tests reject tampering, mismatched file signatures, unsafe IDs and existing destinations. File dialogs and dropping files still need desktop validation.

### Message activity

The protected text fixture checks own messages, an ordinary unread message, a verified mention, clearing its badge through read.mark and a mention in a background thread. Only a signed message matching its public mention metadata can trigger an alert. The core applies imported per-server and per-channel levels and mutes, role and group suppression and app-wide Do Not Disturb. It keeps the latest 999 unread live records per channel in memory. Initial read markers can also supply a mention count.

### Desktop activation and alerts

Xvfb covered a second launch activating the existing instance and changing the startup preference. Check XDG login and Windows startup on real desktops. Voice server alerts name the server and channel and show "author: text"; they come with an optional system bell and window attention. Tests cover per-channel deduplication and the persistent mute toggle. Check notification delivery, sound and focus on both platforms.

### Inbox media and spelling

The authenticated photo gallery and existing conversation composer support JPEG, PNG, WebP and GIF. Select or drop up to four images of 10 MiB each. Saving refuses overwrite. Thirty targeted inbox tests passed. Check signed-in uploads, animation, file dialogs and downloads on both desktops.

Spelling uses the legacy Australian dictionary offline with Spellbook. Right-click for suggestions. Direct messages and voice channel chat share one speller (`shell/src/spelling.rs`), which also checks poll questions and channel topics and descriptions. Only explicitly added words and the enabled preference persist locally. Legacy personal words are not imported yet. Four spelling tests passed. Verify underline placement and corrections on a display.

### Account, tray and Settings

The header shows the inbox unread count and an Account menu. Opening the app with a remembered account starts list polling. The active thread stops marking reads when the window loses focus. The website receives a boolean heartbeat roughly once a minute and an early update on returning from idle. Activity currently uses window input on both platforms. System-wide Windows idle, activity before opening a hidden startup window, and real website presence remain to verify or complete.

A launch with `--hidden` (at sign-in) runs the account, inbox, notifications and voice session before any window, and the window shows them once it is opened from the tray, a notification or a second launch. Linux can't keep a window hidden, so none is made until then; while the tray icon shows, closing the last window doesn't quit. Check for updates in the tray checks without opening the window. When there is an update it opens the update card, downloads and verifies it while the app goes on, installs it, stops the session, lets go of the profile and restarts. The app comes back as a normal window, in the same server and channel. A failed download, check or install leaves the app running and says so. When there is nothing new, a system notification says so.

A private Linux StatusNotifier watcher exercised Open, Mute, Unmute and Quit, including late watcher registration and a hidden launch with no window yet. Check tray minimize and restore on real desktops. Tab and Shift+Tab move among Audio, Appearance, Sound, Shortcuts, Security, Away and Diagnostics. Clipboard diagnostics use an explicit list of fields without addresses, account names, device IDs or message contents.

The Server log keeps the latest 200 entries per connection, and an automatic reconnect to the same server carries them on with the drop, the attempts and the reconnect in between. On a server that lists `member.gone` it says how people went (disconnected, lost connection, left the server, kicked or banned and by whom) and who moved them. The protected three-client moderation fixture covered connections, signed pokes, mute and disconnect. Check filters, unread count, clear and mute controls on a display.

Server Log Settings (Settings › Notifications) saves it on this computer as well: `core/src/moderation/kept.rs` appends each line, encrypted, to `native-server-logs-v1/`, one file for each server and account, on a thread of its own. The file key is sealed like the profile's other private files. A line cut short by a crash is dropped and the ones before it stay. Lines past the chosen age go at start, when the choice changes and hourly; each file keeps its newest 20,000. On Connection, the default, saves nothing and deletes the folder. Desktop 1.9.0 ignores both the folder and the setting and keeps them, so nothing is lost or deleted while it is used.

### Startup recovery

A normal launch with missing data checks every legacy root before offering explicit profile creation. With an existing root, Retry only reopens the installed profile. Hidden startup and explicit profile paths fail closed. The Xvfb profile test verified ordinary Enter cannot create a profile, Ctrl+Enter creates a protected one, and a retry after restoring the handoff imports it byte for byte. It also covered relaunch after process termination and switching autostart on and off. The test matches both PID and window title to distinguish the startup window from the main one. Installed updater rollback still needs separate validation.

### Away

The Account menu sets or clears Away. Settings imports the original timeout and mute preference. Xvfb covered tab navigation and both saved preferences. A protected second client observed Away, mute, deafen and restoration. Unit tests cover manual status, idle thresholds and keeping temporary mute through reconnects without losing the previous mute choice. Verify a real reconnect during speech. Activity follows key presses, clicks and local speech in Invid. Custom away messages and Windows system-wide idle remain outstanding.

### Channel actions

Right-click a channel to open its chat, join or leave voice, or copy its ID. Members with channel management permission can move a channel up or down or drag it onto another row of the same kind and category. The core preserves other groups’ positions in the supplied list, rejects stale snapshots and waits for server updates. Unit tests exercised both directions and rejected moves across groups. The protected moderation test verified an admin move on a second client, a stale request and refusal for an ordinary member. Check drag targets and menu placement on each desktop. The context menu also opens the editing controls below.

### Repeatable Linux checks

Run `scripts/test-native-desktop.sh` from the desktop checkout. It expects the sibling voice server or an absolute `INVID_VOICE_SERVER_DIR`, Rust, Node, D-Bus, GNOME Keyring and the desktop build libraries. It verifies the compressed and unpacked Cisco OpenH264 2.7.0 downloads in temporary storage. Set `INVID_OPENH264` to reuse a local copy of the same verified library. The desktop suite uses the shared Cargo target and deletes its disposable profile on exit.

On 15 December the locked workspace passed formatting, strict Clippy and 161 tests. All 12 protected core tests passed in isolation. The Rust server passed the session, voice and reconnect, encrypted text, moderation and synthetic share fixtures. Separately, `scripts/test-native-profile.sh` exercised Xvfb startup and Settings, and `scripts/check-native-runtime.sh` checked both target dependency graphs. The latter does not compile Windows code. `python3 scripts/test-linux-packages.py` passed the detached-signature test on copies of the 1.0.0 Linux packages with a disposable key. Production signing remains outstanding.

### Tray and launcher counts

The tray reflects unread conversations even when a minimized window stops repainting. A private StatusNotifier host observed count 7 in the tooltip, a changed icon and restoration at zero. The same D-Bus sender advertised count and visibility to compatible Linux launchers. The native desktop file must match the URI `application://au.invid.desktop.desktop`. Verify an installed dock, Windows tray and login behavior. The Windows taskbar overlay uses the same count independently of repaints. The adapter passed strict Clippy for x86_64-pc-windows-msvc and a Linux bitmap test verified transparency, symmetry and mask alignment. The stage and taskbar explicitly request the raw window handle from GPUI. On Windows, verify count changes while minimized, clearing at zero, recovery after Explorer restarts and the stage parent window. A Linux cross-build linked the full executable. Windows runtime coverage remains open.

The tray icon follows voice again, as 1.0.0's did (`shell/src/tray/activity.rs`, ported with its tests). Outside a voice channel it keeps the taskbar picture (`tray.rgba`, `tray-unread.rgba`). In a secured channel it shows, in this order, deafened, muted (by you, an admin, the push-to-mute key, or a channel you may not speak in), speaking, or in voice. Muted and deafened keep the unread dot; in voice and speaking leave it to the tooltip, which reads "Invid Desktop — Speaking — 2 unread messages" on Windows and Linux. Leaving the channel, disconnecting, reconnecting or losing the connection goes back to the taskbar picture. The voice session sets the state in a shared number whenever it changes, window or not; the tray reads it on its 250 ms refresh and makes a new icon only for a new picture, so the icon follows speech up to 250 ms late. Not yet observed in a live voice session on either system.

### Channel and category management

A member with channel management permission can create a voice channel, text channel or category. Right-click to rename, change a channel topic or description, move it between categories or change a category icon. The protected three-client test exercised creation, rename, topic and icon changes, observation from another client and refusal for a stale snapshot or an ordinary member. Verify dialogs, keyboard input and focus on a display.

### Appearance and sound

On Xvfb, changing scale to 125% and enabling reduced motion survived restart. A left step then selected 110%. Check the layout on physical displays at every scale.

Sound supports the 19 voice events, quiet settings and separate mentions. Settings, Voice sounds picks a pack, imports event files such as `mic_muted.wav` or `connected.mp3`, and turns each event on or off. Imported clips are bounded to ten seconds and the pack to 20 MiB. The protected keyring test covered round trips and refusal to overwrite corrupt data. Missing clips fall back to tones. Linux speech uses local espeak-ng or espeak when available. Windows uses the local WinRT speech synthesizer and falls back to tones on failure. The isolated speech module passed a type check for x86_64-pc-windows-msvc. Playback is pending.

A private PipeWire sink recorded a signed-out preview with peak amplitude 3539 out of 32767. The settings file reflected a 70% level and a disabled connection cue. Check bridge packs on real devices. Removing a local import (its Remove button) switches to tones first. The protected test verified removal, preservation of original files and refusal to remove a damaged pack or a bridge ID.

### Windows development installer

The NSIS installer and its compile check (`test-compile.sh`) were replaced in 1.2.1 by the native setup program, `native/setup`. Its rules carry over from the NSIS source, and `native/packaging/windows/test-installed.ps1` exercises it on disposable Windows guests. See [Installers](../deployment/windows-updates.md#installers).

### Linux development packages

From the repository root, use a trusted, locally built Linux x86-64 shell and an empty output directory. Debian needs dpkg-dev on a matching build host. RPM needs rpmbuild and its ELF dependency generator. The AppImage builder uses the existing bundler plugin and the first 944632 bytes of the 1.0.0 AppImage as its runtime. Set `INVID_APPIMAGE_PLUGIN` and `INVID_BRIDGE_IMAGE` for alternate local paths. Both inputs are checksum checked before use.

```bash
out=$(mktemp -d)
shell=native/target/debug/invid-shell
native/packaging/linux/build-deb.sh "$shell" "$out"
native/packaging/rpm/build.sh "$shell" "$out"
native/packaging/appimage/build.sh "$shell" "$out/Invid.Desktop-dev_amd64.AppImage"
native/packaging/test-linux.sh "$shell" "$out"
python3 scripts/test-linux-packages.py --native-dir "$out"
```

The extracted binaries matched byte for byte. Debian and RPM guard fixtures accepted a fresh install, the bridge and a reinstall, and rejected older builds and downgrades. The RPM check also passed with 1.0.0 metadata in a private RPM database. The AppImage builder rejected a bad runtime checksum. The extracted AppRun passed `scripts/test-native-profile.sh` using the absolute `INVID_TEST_SHELL` override. Temporary signatures passed verification under the disposable key and failed under the production public key.

These are unsigned development artifacts. The local debug binary requires glibc 2.39 and host graphics and audio libraries. Test a compatible build on the oldest target systems, mounted AppImage startup, package-manager upgrades and recovery on disposable installations before release. The package guards check versions only. The app still authenticates the handoff.

### Debian upgrade and rollback

On Linux with chroot privileges, run `native/packaging/linux/test-upgrade.sh BRIDGE.deb NATIVE.deb` with trusted local 1.0.0 and development packages. To exercise GPUI too, export `INVID_TEST_SHELL_RUNNER="$PWD/scripts/test-native-profile.sh"` and the native link environment first.

On 15 December the private dpkg root restored the installed 1.0.0 binary byte for byte after unpacking a truncated upgrade. A retry resumed from unpacked state with a separate configure call. Reinstall succeeded, downgrade was refused, and uninstall preserved the fixture handoff. The installed binary passed protected import, recovery and restart under Xvfb. The test uses the host libraries to launch GPUI and ignores missing package dependencies inside the disposable root. Clean-distribution dependency resolution, power loss and the other installers need separate checks.

### Studio stereo

Studio requests two-channel capture and preserves left and right through processing, Opus, SFrame and playout. Other profiles still send mono. Changing the channel count reopens the input and discards queued samples while retaining the SFrame sender. The server grant still controls bitrate and the 5 or 10 ms frame size.

On Linux, `cargo test --manifest-path native/engine/Cargo.toml --locked --lib --test communications` (then under `src-tauri/engine`) exercised DSP, rates of 16, 64 and 128 kbps, and an encrypted mono to stereo to mono transition at both frame sizes. The receiver rejected tampered media. A private PipeWire monitor captured a right-channel tone with silence on the left. The WASAPI adapter passed a Windows GNU cross-check. Test physical microphones, speaker separation, echo cancellation and switching profiles on a two-machine call.

### Keyboard traversal and text entry

F6 and Shift+F6 enter control navigation. Tab and Shift+Tab then follow the rendered controls. Enter or Space activates a button and Escape returns to the panel or editor. Outside traversal, existing Tab shortcuts still work. The focus handler defers to active input-method composition.

The isolated Xvfb profile test confirmed visible forward and reverse focus, scrolling to Autostart, keyboard activation and typing into the next sign-in field. Audio rows have dedicated focus handles. Virtualized lists register only their rendered rows. Check offscreen reachability, screen readers and keyboard input under Wayland and Windows.

An empty IME preedit now clears the composition state so Enter and Escape work after cancellation. Prompt tests replace a Japanese preedit beside an emoji using UTF-16 ranges. Backspace removes a whole grapheme, including combining accents, flags, skin-tone and joiner sequences, Indic conjuncts and Hangul. Physical IME candidate positioning and assistive technology remain unverified.

### Channel administration and files

Right-click a channel or use Shift+F10 or Menu on a focused row. The native client manages role overrides, the default channel, user and bitrate limits, slow mode and screen sharing. Destructive actions request confirmation. Channel files use the existing encrypted history epoch and a signature from the uploader’s pinned device. Downloads require verified metadata and a valid authentication tag. Saving uses a new destination and refuses overwrites. The client caps encrypted transfers at 64 MiB and respects lower server limits.

The protected three-client moderation probe verified defaults, permissions, limits, file upload and download, and removal of files, channels and categories. It rejected a record without encrypted metadata and a mismatched uploader without writing a file. Exercise the native dialogs and confirmation controls on the target desktops.

### Windows GNU cross-build

On 15 December 2026 the complete desktop workspace passed Windows GNU Clippy with warnings denied. MinGW linked the GPUI shell including the stage, Windows Graphics Capture, WASAPI, tray, taskbar and speech code. Linux cannot validate D3D rendering, actual capture or MSVC linking. Run the Windows workflow and `scripts/test-gpui-windows.ps1` on a disposable Windows machine.

GPUI 0.3.0 writes empty Windows shaders on non-Windows debug builds without `GPUI_SHADERS_DIR`. For a Linux cross-check, use `native/packaging/windows/check-cross-build.sh` with that variable set to the 16 verified shader objects. The script checks SHA-256 before building and checks each DXBC object inside the resulting executable. It requires Rust 1.100.1 with x86_64-pc-windows-gnu and MinGW-w64. For a Windows-hosted build let GPUI invoke the installed SDK directly.

The cross-check used the locked gpui_renderer_d3d11 0.3.0 shaders.hlsl (SHA-256 `2ad091dc17a94084f160656f1bedd7fb76dbe0691e6a2908bd952cd94695b8e2`). Microsoft.Windows.SDK.CPP 10.0.26100.3916 was verified against NuGet's SHA-512 before extracting the x64 compiler and DLL. Their SHA-256 values were `a5cc32564a657c19244e406a0648f0ed952472eabd3b0ca27b12b9c817f81f64` for fxc.exe and `4cbc59bd615e4936cf7de09f2aaee7d39feda11decb754c0ddd369585c05f4d5` for d3dcompiler_47.dll. In an isolated Wine 10 prefix, each module in the hash list was compiled with `fxc /nologo /O3 /T vs_4_1 /E MODULE_vertex /Fo MODULE_vs.cso shaders.hlsl` and the corresponding `ps_4_1`, `MODULE_fragment`, `MODULE_ps.cso` invocation.

NSIS 3.11 compiled a development installer with the cross-built shell. `python3 scripts/test-linux-packages.py --windows-setup PATH_x64-setup.exe` signed a temporary copy with a disposable key. The updater rejected a truncated payload, wrong version and the test signature under the production key. The original package was unsigned and never installed or published.

### Accessible names

Under Xvfb the AT-SPI cache originally showed two anonymous setup buttons. After adding names to keyboard controls, `scripts/test-native-accessibility.sh` verified that the actual app process exports Create profile and Quit as named push buttons. Using a private session bus and the AT-SPI registry, the test creates a local profile, opens the voice screen and its connect dialog by keyboard, and checks that typed passwords stay out of the accessibility cache. It uses xmodmap on the private Xvfb display. Compose, apostrophe and e in the username field looked the same as é typed directly, after typing and deleting a second composed character. Text fields expose their names but not their contents to AT-SPI. It requires the AT-SPI 2 launcher and registry in /usr/libexec or `INVID_ATSPI_LIBEXEC`. The profile regression also passed with the new labels. Sign-in prompts use a password role for protected fields and omit their values from the accessibility tree. Verify a complete screen-reader session and candidate positioning with native input methods on each target desktop.

### Linux ScreenCast portal

Build `cargo build --locked -p invid-capture --example portal_probe` in `native/` with the usual linker flags. As an unprivileged user with render-node access, run `scripts/smoke-linux-share.sh "$PWD/native/target/debug/examples/portal_probe"` from the repository root. This uses the harness's private Sway display, session bus, ScreenCast portal and PipeWire server. It requires swaybg and swaymsg. The probe checks the I420 header, frame size and luma as the compositor changes from white to black. The GLES2 run passed at 640×360 on Linux. The portal selected only HEADLESS-1 automatically. Interactive consent, the live stage and Windows capture still require desktop checks.

### Returning device after a Linux server upgrade

With the sibling 1.0.0 server and its relay built, set `INVID_NATIVE_CANDIDATE` to the absolute path of the extracted Linux `invid-voice` executable. This ran `scripts/test-voice-preview.sh --grep 'returning device decrypts'`, a browser harness removed with the 1.0.0 bridge. Leave `INVID_LEGACY_PACKAGE` unset for this path. The latter variable selects the separate 0.5.4 to 1.0.0 bridge test.

On 15 December 2026 two browser profiles with the protected native engine exchanged encrypted text and an image. The fixture restarted the same data directory with the Debian 12 build of 1.1.0-dev. A returning 1.0.0 client decrypted both items. The certificate, server ID and both device bundles remained identical. This caught a missing empty list in the staged protocol 2 greeting. The native session probe requires the authorized channel snapshot after device proof when the greeting contains an empty list. All five protected native integration tests passed again with the updated server.

### Browser reruns on 15 December 2026

The Linux preview ran 230 frontend unit tests and 34 desktop and setup browser cases successfully. The voice suite ran with Chromium, the protected preview engine and private test profiles. Across the initial run and targeted reruns, all 59 voice cases passed, including the optional 1.0.0 to native upgrade fixture. The reruns cover every failed or previously unexecuted case. The browser tests now answer sync consent and voice transfer prompts, check bookmarks under the signed-in account, and wait for the retry counter to advance between manual attempts. They cover the legacy client used for migration. GPUI desktop validation remains separate.

### Release channel verification on 15 December 2026

For Linux, Windows and the voice server, the public `latest.json` and `stable-v1.json` pairs were byte-identical at 1.0.0. Verified the signatures and content hashes of the four archived desktop packages against the live feeds. The server's pinned key verified its feed, and the two archived server packages matched its sizes and hashes. Both GitHub releases also remained at v1.0.0.

The Linux and Windows workflows now package GPUI and sign tested master artifacts. Installed clients use the stable feed at startup and can check manually in Diagnostics. The [paired release procedure](paired-release.md) requires signed, installed bridge upgrades before publication.

On 15 December the local Linux protected suites passed session, voice, encrypted text, moderation and screen sharing against the Rust server. All 13 protected core tests passed with an isolated keyring. The returning-device test used the published 1.0.0 server archive and the Debian 12 sysroot build of 1.1.0. The 1.0.0 client decrypted the original message and picture.

[Server CI](https://github.com/Nuklez16/invid-voice-server/actions/runs/49496958247) passed the native and Node tests and the Ubuntu 22.04 private-root package rehearsal. [Windows server checks](https://github.com/Nuklez16/invid-voice-server/actions/runs/49496282249) covered the native workspace and the earlier bridge packages. The subsequent [1.1.0 guest matrix](https://github.com/Nuklez16/invid-voice-server/actions/runs/49522659541) passed Windows Service and Tray and Debian 12 and 13 systemd installations and rollback.

### MSVC and GPUI on Windows Server 2025

[Hosted run 49500854593](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49500854593) passed all five test jobs on 15 December 2026. Both signing and publication were disabled. The Windows Server 2025 job built the native GPUI shell with MSVC, ran direct discovery checks and started it with a synthetic DPAPI handoff. Windows UI Automation expanded, collapsed and reopened Account, then invoked Quit Invid. The process exited with code zero. After removing the handoff the probe repeated the checks using the imported native profile. Both launches verified a responsive window, unchanged protected bytes and absence of WebView2 and WebKitGTK modules.

This uncovered two test issues and an app issue. A window close can minimize to tray, Windows PowerShell could lose the exit code, and the expandable Account control needed handlers for accessibility actions. The test retains the process handle and checks explicit Quit on each launch. The installed bridge jobs passed on Windows Server 2022 and 2025. Native NSIS installation subsequently passed in [the optimized Windows build](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49524538284). Windows 11, interactive input methods and physical capture and call tests remain outstanding.

### 1.1.0 installed updater and recovery

An isolated AppImage rehearsal used disposable signing keys and loopback TLS. The installed 1.1.0 build rejected a truncated download, an unexpected key and changed bytes. A signed test 1.1.1 build installed and reopened the same sealed profile. An unstartable signed payload restored the earlier executable byte for byte and Continue reopened the unchanged profile. The rehearsal exposed an incorrect inner executable name, fixed in `74917d6`. Windows GNU cross-compilation passed. Production-key and installed cross-platform checks remain separate.

The returning-device test also passed with the Linux archive from [hosted server package run 49519730300](https://github.com/Nuklez16/invid-voice-server/actions/runs/49519730300). Its SHA-256 was `0541ef8e092cef3e52340558ca2144d4ba95828b30663e17c45723c5cc1e403b`.

### Unsigned package tests on 15 December 2026

The [Windows release build](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49524538284) installed over the published 1.0.0 bridge. The installer strips the registry path's surrounding quotes before NSIS validates the drive. The test checked the original directory, exact payload, protected profile, GPUI launch, reinstall and retained bridge executable.

The [Linux build](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49524537093) passed extraction, rollback and Fedora checks. A quoting error in the Ubuntu version check stopped that job after installing the bridge. The [repeat installation checks](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49528324729) passed with the same unsigned payloads on Ubuntu 24.04 and Fedora 43. Debian 13 also ran the optimized DEB payload and AppImage and retained the sealed profile. Ubuntu 22.04 remains the build host. Its earlier Xvfb run displayed a blank window, so runtime compatibility on that distribution remains open.

These results cover development builds. Master signing requires new builds and a separate installed upgrade matrix.

### Published 1.1.0 on 16 December 2026

The first signed rehearsal caught a group-writable 1.0.0 profile directory under umask 002. The Linux importer now checks ownership, authenticates the sealed handoff and removes group write access through the directory descriptor before acquiring the normal lock. It rejects unsafe or already migrated directories. The [final signed desktop matrix](https://github.com/Nuklez16/invid-desktop-app/actions/runs/49599569147) verified that the sealed bytes survived the upgrade. See the [release checklist](../release-1.1.0-checklist.md) for signed server tests, published tags and feed checks.
