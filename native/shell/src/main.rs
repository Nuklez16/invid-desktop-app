//! The Invid desktop app. Fresh setup must be requested explicitly.
#![forbid(unsafe_code)]
// A window only: without this, Windows opens a command window beside it.
#![windows_subsystem = "windows"]
mod advanced;
mod alerts;
mod focus;
mod integration;
mod settings;
mod startup;
mod tray;
mod update;
use gpui::{App, Context, Window, prelude::*};
use invid_core::{discovery::Discovery, migration::NativeProfile};
use std::{env, io, path::Path, process::ExitCode};

struct ServerList {
    display: settings::DisplayPreferences,
    alerts: alerts::Alerts,
    discovery: std::sync::Arc<Discovery>,
    sync_error: Option<invid_core::bookmarks_sync::SyncError>,
    sync_ok: bool,
    voice: Option<gpui::WeakEntity<invid_shell::screens::voice::session::VoiceSession>>,
    updates: Option<invid_update::Package>,
    manual_update: update::Manual,
    profile: std::sync::Arc<NativeProfile>,
}

impl ServerList {
    /// Bring the saved servers in line with the account's other devices.
    fn sync_servers(&mut self, cx: &mut Context<Self>) {
        use invid_core::bookmarks_sync::SyncError;
        let job = self.discovery.sync();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                // Known to be in step, or not to be now: the servers that stay
                // connected are opened either way.
                if !matches!(result, Err(SyncError::SignedOut))
                    && let Some(voice) = view.voice.as_ref().and_then(|voice| voice.upgrade())
                {
                    voice.update(cx, |voice, cx| voice.synced(cx));
                }
                view.sync_error = result.err().filter(|e| *e != SyncError::SignedOut);
                view.sync_ok = result.is_ok();
                cx.notify();
                cx.refresh_windows();
            });
        })
        .detach();
    }
}

fn main() -> ExitCode {
    if let Err(error) = update::acknowledge_restart() {
        eprintln!("Invid could not acknowledge the AppImage restart: {error}");
        return ExitCode::FAILURE;
    }
    let args: Vec<_> = env::args_os().skip(1).collect();
    // Resolve and unlock the profile before opening a window. Never use an
    // import error as a signal to create a replacement account.
    let hidden = args.len() == 1 && args[0] == integration::HIDDEN;
    let recovering = args.len() == 1 && args[0] == update::RECOVER;
    // An invite link opened from a browser or a message, which any page can
    // make the system start the app with. The app reads it as a stranger's.
    let link = match args.as_slice() {
        [arg] => integration::link_argument(arg),
        _ => None,
    };
    let plain = args.is_empty() || link.is_some();
    let (result, custom_root) = match args.as_slice() {
        _ if plain => (NativeProfile::open_installed(), None),
        [_] if hidden || recovering => (NativeProfile::open_installed(), None),
        [flag] if flag == "--first-install" => (NativeProfile::first_install(), None),
        [dir] if Path::new(dir).is_absolute() => {
            let dir = Path::new(dir);
            (NativeProfile::open(dir), Some(dir))
        }
        _ => {
            eprintln!(
                "Usage: invid-shell [--hidden | --first-install | <invite link> | <absolute profile directory>]"
            );
            return ExitCode::from(2);
        }
    };
    let fresh = result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        && plain
        && NativeProfile::can_offer_setup();
    let key_file = result.as_ref().is_err_and(invid_core::vault::has_key_file);
    let profile = match result {
        Ok(profile) => Some(profile),
        Err(e) => {
            let running = e.kind() == io::ErrorKind::WouldBlock;
            if running
                && let (Some(link), Some(root)) = (&link, integration::installed_root())
                && let Err(error) = integration::leave_link(&root, link)
            {
                eprintln!("Could not hand the invite link to the running app: {error}");
            }
            if running
                && (hidden
                    || custom_root
                        .map(Path::to_path_buf)
                        .or_else(integration::installed_root)
                        .is_some_and(|root| integration::activate_running(&root).is_ok()))
            {
                return ExitCode::SUCCESS;
            }
            if !fresh {
                eprintln!(
                    "{}",
                    if e.kind() == io::ErrorKind::WouldBlock {
                        "Another instance is using this profile."
                    } else if e.kind() == io::ErrorKind::AlreadyExists {
                        "Existing data detected. Reopen the native profile or upgrade through 1.0.0."
                    } else if key_file {
                        startup::KEY_FILE
                    } else {
                        "Cannot open the protected profile. Check the 1.0.0 handoff and unlock the original keyring."
                    }
                );
            }
            // An app that is busy updating opens the link once it is ready.
            if (!plain || running && link.is_some()) && !recovering {
                return ExitCode::FAILURE;
            }
            None
        }
    };
    invid_core::client_info::introduce(env!("CARGO_PKG_VERSION"), invid_shell::os::name());
    if let Some(computer) = invid_shell::os::computer() {
        invid_core::account_devices::introduce(&computer);
    }
    let installed = custom_root.is_none();
    let updates = update::Gate::new(installed, recovering, link);
    // Only the registered install, never a copy run from elsewhere.
    #[cfg(windows)]
    if updates.installed() {
        integration::register_links();
    }
    let gate = updates.clone();
    let worker = startup::Worker::default();
    let slot = worker.clone();
    gpui_platform::application()
        .with_assets(invid_shell::assets::Assets)
        .run(move |cx: &mut App| {
            cx.set_app_identity(integration::APP_ID, "Invid");
            // What the desktop's ScreenCast portal offers, for the
            // diagnostics report; nothing is shared or asked.
            #[cfg(target_os = "linux")]
            cx.background_spawn(invid_core::share::probe_portal())
                .detach();
            invid_shell::ui::init(cx);
            cx.set_global(update::Updates(gate.clone()));
            // GPUI would quit with the last window, such as the tray's menu
            // after a launch into the tray. The rule below decides instead.
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            cx.on_window_closed(|cx, _| {
                // With the tray icon showing, the app goes on without a
                // window. The overlay goes with the app's own window, and
                // never keeps the app running.
                let main = cx.try_global::<integration::MainWindow>().map(|m| m.0);
                let alone = invid_shell::screens::voice::overlay::window_closed(main, cx);
                if alone && !invid_shell::state::close_to_tray(cx) {
                    cx.quit();
                }
            })
            .detach();
            if let Some(profile) = profile {
                gate.begin(profile, hidden, None, slot, cx);
            } else {
                startup::show(slot, fresh, key_file, gate, cx);
            }
        });
    // The session ends properly first. After an update from the tray, the
    // profile is then let go so the restarted app can open it at once.
    let ran = worker.take().inspect(|worker| {
        worker.offline();
        worker.shutdown();
        if updates.restarting()
            && let Err(error) = worker.release_profile()
        {
            eprintln!("Invid could not let go of the profile for the restart: {error}");
        }
    });
    match updates.finish() {
        Some(Ok(())) => ExitCode::SUCCESS,
        Some(Err(error)) => {
            eprintln!("Invid could not restart after updating: {error}");
            ExitCode::FAILURE
        }
        None if ran.is_some() => ExitCode::SUCCESS,
        None => ExitCode::FAILURE,
    }
}

/// What runs with or without the window: the account and its inbox, the
/// voice session, saved-server sync, and what the tray and Settings ask of
/// them. A launch into the tray runs all of it before any window opens.
struct Running {
    state: gpui::Entity<invid_shell::state::AppState>,
    account: gpui::Entity<invid_shell::screens::messages::model::Account>,
    voice: gpui::Entity<invid_shell::screens::voice::VoiceSession>,
}

fn run_session(
    list: gpui::Entity<ServerList>,
    discovery: std::sync::Arc<Discovery>,
    profile: std::sync::Arc<NativeProfile>,
    cx: &mut App,
) -> Running {
    use invid_shell::screens::messages::{model, screen};
    let state = cx.new(|_| invid_shell::state::AppState {
        voice: Some(Default::default()),
        ..Default::default()
    });
    let account =
        cx.new(|cx| model::Account::new(discovery.clone(), profile.clone(), state.clone(), cx));
    let friends_of = account.downgrade();
    cx.set_global(invid_shell::ui::profile_card::Directory {
        discovery: discovery.clone(),
        open_profile: std::rc::Rc::new(|id, cx| model::open_site(&model::profile_path(id), cx)),
        mutual_friends: std::rc::Rc::new(move |id, friends, cx| {
            let messenger = friends_of.upgrade()?.read(cx).messenger.clone()?;
            let messenger = messenger.read(cx);
            (messenger.me.id != id).then(|| {
                messenger
                    .friends
                    .iter()
                    .filter(|person| friends.binary_search(&person.id).is_ok())
                    .map(|person| person.username.clone())
                    .collect()
            })
        }),
    });
    let sync_list = list.downgrade();
    cx.subscribe(&account, move |_, event, cx| {
        if *event == model::AccountEvent::SignedIn
            && let Some(list) = sync_list.upgrade()
        {
            list.update(cx, |list, cx| list.sync_servers(cx));
        }
    })
    .detach();
    invid_shell::screens::devices::follow(&account, discovery.clone(), cx);
    let voice = invid_shell::screens::voice::session(profile, discovery, &state, cx);
    // Bookmarks say who they sign in as, and sync only while signed in.
    let bookmarks = voice.downgrade();
    cx.observe(&account, move |account, cx| {
        let name = account.read(cx).user.as_ref().map(|u| u.username.clone());
        if let Some(voice) = bookmarks.upgrade() {
            voice.update(cx, |v, cx| v.set_account(name, cx));
        }
    })
    .detach();
    list.update(cx, |list, _| list.voice = Some(voice.downgrade()));
    // Settings and the tray share one mute.
    let quiet = list.downgrade();
    cx.set_global(model::PrefsHook(std::rc::Rc::new(move |prefs, cx| {
        if let Some(list) = quiet.upgrade() {
            list.update(cx, |v, cx| {
                if v.alerts.quiet != prefs.muted {
                    v.set_quiet(prefs.muted, cx);
                }
            });
        }
    })));
    if integration::autostart_available() {
        cx.set_global(screen::Autostart {
            get: std::rc::Rc::new(integration::autostart_enabled),
            set: std::rc::Rc::new(integration::set_autostart),
        });
    }
    // The tray carries the unread count, window or not.
    cx.observe(&state, |state, cx| {
        let count = state.read(cx).messages_unread as u64;
        tray::set_unread(cx, count);
    })
    .detach();
    // And the voice state, as 1.0.0's tray icon did: a store the tray reads
    // on its next refresh.
    cx.observe(&voice, |session, cx| {
        let shown = invid_shell::screens::voice::session::tray_voice(session.read(cx));
        tray::set_voice(cx, shown);
    })
    .detach();
    alerts::listen(cx);
    advanced::register(list, &voice, cx);
    Running {
        state,
        account,
        voice,
    }
}

/// The messages and voice screens in the window's frame, over what runs.
fn wire_messages(
    window: &mut Window,
    running: &Running,
    tracker: gpui::Entity<invid_shell::window_state::Tracker>,
    cx: &mut App,
) -> gpui::Entity<invid_shell::root::Root> {
    use invid_shell::screens::messages::screen;
    let (state, account) = (running.state.clone(), running.account.clone());
    // Voice mode is its own screen (`screens::voice`).
    let voice_screen =
        invid_shell::screens::voice::start(running.voice.clone(), &state, window, cx);
    let screen = cx.new(|cx| screen::MessagesScreen::new(account, state.clone(), window, cx));
    // The voice bar sits above the account row on the messages sidebar too,
    // and voice mode shows the same account row.
    let bar = voice_screen.read(cx).bar().clone();
    let voice_for_bar = voice_screen.downgrade();
    let bars = cx.observe(&screen, move |screen, cx| {
        let Some(sidebar) = screen.read(cx).sidebar().cloned() else {
            return;
        };
        if sidebar.read(cx).voice_bar.is_none() {
            let footer = sidebar.read(cx).account.clone();
            sidebar.update(cx, |s, cx| {
                s.voice_bar = Some(bar.clone().into());
                cx.notify();
            });
            if let Some(voice) = voice_for_bar.upgrade() {
                voice.update(cx, |v, cx| v.set_account(footer.into(), cx));
            }
        }
    });
    let quit = cx.subscribe(&screen, |_, event, cx| {
        if *event == screen::ScreenEvent::Quit {
            cx.quit();
        }
    });
    // The window title carries the unread count.
    let handle = window.window_handle();
    let titles = cx.observe(&state, move |state, cx| {
        let unread = state.read(cx).messages_unread;
        let title = if unread == 0 {
            "Invid".to_string()
        } else {
            format!("({unread}) Invid")
        };
        let _ = handle.update(cx, |_, window, _| {
            if window.window_title() != title {
                window.set_window_title(&title);
            }
        });
    });
    let root = cx.new(|cx| {
        let mut root =
            invid_shell::root::Root::new(state, screen.clone().into(), Some(tracker), cx);
        let voice = voice_screen.downgrade();
        root.set_voice(voice_screen.into(), cx);
        root.on_voice_shown(
            move |window, cx| {
                if let Some(voice) = voice.upgrade() {
                    voice.update(cx, |v, cx| v.take_focus(window, cx));
                }
            },
            window,
            cx,
        );
        let focus = screen.downgrade();
        root.on_messages_shortcut(move |window, cx| {
            if let Some(screen) = focus.upgrade() {
                screen::focus_messages(&screen, window, cx);
            }
        });
        root
    });
    let titlebar = root.read(cx).titlebar().clone();
    screen.update(cx, |s, cx| {
        s.attach(titlebar, cx);
        s.attach_voice(running.voice.clone(), cx);
    });
    quit.detach();
    titles.detach();
    bars.detach();
    root
}

/// Mute or unmute every notification from the tray menu.
fn set_muted(muted: bool, cx: &mut App) {
    use invid_shell::screens::messages::model::Current;
    if let Some(messenger) = cx.try_global::<Current>().and_then(|c| c.0.upgrade()) {
        messenger.update(cx, |m, cx| {
            let mut prefs = m.prefs;
            prefs.muted = muted;
            m.set_prefs(prefs, cx);
        });
    } else if let Some(hook) = cx
        .try_global::<invid_shell::screens::messages::model::PrefsHook>()
        .map(|h| h.0.clone())
    {
        let prefs = invid_core::settings::MessagePrefs {
            muted,
            ..Default::default()
        };
        hook(prefs, cx);
    }
}

fn launch(
    profile: NativeProfile,
    hidden: bool,
    setup: Option<gpui::AnyWindowHandle>,
    slot: startup::Worker,
    updates: Option<invid_update::Package>,
    cx: &mut App,
) {
    let profile = std::sync::Arc::new(profile);
    let Ok(discovery) = profile.discovery() else {
        eprintln!("Unable to start the network worker.");
        cx.quit();
        return;
    };
    let worker = std::sync::Arc::new(discovery);
    *slot.borrow_mut() = Some(worker.clone());
    let discovery = worker.clone();
    let display = settings::DisplayPreferences::load(profile.folder());
    cx.set_reduce_motion(display.reduce_motion());
    display.apply_scale(cx);
    let root = profile.folder().to_path_buf();
    let list = cx.new(|cx| {
        // The choice is read from the protected profile, then the list is
        // kept in step about once a minute.
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                if this
                    .update(cx, |view: &mut ServerList, cx| view.sync_servers(cx))
                    .is_err()
                {
                    return;
                }
                timer.timer(std::time::Duration::from_secs(60)).await;
            }
        })
        .detach();
        ServerList {
            display,
            alerts: alerts::Alerts::new(&profile),
            discovery: discovery.clone(),
            sync_error: None,
            sync_ok: false,
            voice: None,
            updates,
            manual_update: Default::default(),
            profile: profile.clone(),
        }
    });
    let running = run_session(list, discovery, profile.clone(), cx);
    let invited = running.voice.clone();
    // Window placement is kept beside the profile.
    let state_dir = Some(root.clone()).filter(|dir| dir.is_dir());
    let open = move |cx: &mut App| {
        let window_bounds = invid_shell::window_state::initial_bounds(state_dir.as_deref(), cx);
        let window = cx.open_window(
            invid_shell::root::window_options(window_bounds, Some(integration::APP_ID.into())),
            move |window, cx| {
                if let Some(setup) = setup {
                    cx.defer(move |cx| {
                        let _ = setup.update(cx, |_, window, _| window.remove_window());
                    });
                }
                window.set_window_title("Invid");
                invid_shell::root::match_frame(window);
                invid_shell::lock_keys::install(window, cx);
                let tracker = invid_shell::window_state::Tracker::new(window, cx, state_dir);
                let root = wire_messages(window, &running, tracker, cx);
                alerts::opened(window, cx);
                root
            },
        );
        cx.activate(true);
        window
    };
    let muted = alerts::load_quiet(&root).unwrap_or_else(|| profile.mute_notifications());
    let saved = profile.clone();
    let checks = updates.is_some();
    integration::open_on_launch(
        cx,
        root.clone(),
        hidden,
        muted,
        open,
        move |window, app| {
            // The inbox runs without a window too, and keeps the choice.
            use invid_shell::screens::messages::model::Current;
            let inbox = app.try_global::<Current>().and_then(|c| c.0.upgrade());
            if window.is_some() || inbox.is_some() {
                set_muted(!tray::notifications_muted(app), app);
            } else {
                let muted = !tray::notifications_muted(app);
                let mut prefs = saved.message_prefs();
                prefs.muted = muted;
                if saved.save_message_prefs(prefs).is_ok()
                    && alerts::save_quiet(&root, muted).is_ok()
                {
                    tray::set_notifications_muted(app, muted);
                } else {
                    eprintln!("Could not save the notification preference.");
                }
            }
        },
        checks.then_some(update::check_from_tray),
        move |link, app| match link {
            Ok(link) => invited.update(app, |voice, cx| voice.offer_link(link, cx)),
            Err(()) => {
                use invid_shell::{screens::voice::session::links, ui};
                ui::toast::show(
                    ui::Toast::danger("Couldn't open the invite", links::BROKEN),
                    app,
                );
            }
        },
    );
}
