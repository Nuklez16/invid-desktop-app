//! invid-watch: the player window on Linux, for Watch together and for Play
//! on a link in the chat. The app starts it
//! and steers it over stdin (one `invid_watch::Command` as JSON a line); it
//! answers on stdout (one `invid_watch::Event` a line). It ends when stdin
//! closes, on `quit`, or when the person closes the window.

#[cfg(target_os = "linux")]
fn main() {
    use invid_watch::{Command, Event};
    use std::io::{BufRead, Write};
    use tao::{
        dpi::LogicalSize,
        event::{Event as WindowEvent, WindowEvent as Window},
        event_loop::{ControlFlow, EventLoopBuilder},
        platform::unix::WindowExtUnix,
        window::WindowBuilder,
    };
    use webkit2gtk::{LoadEvent, WebViewExt};
    use wry::{NewWindowResponse, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

    enum Input {
        Command(Command),
        Page(Event),
        Gone,
    }

    let say = |event: &Event| {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", event.message());
        let _ = out.flush();
    };
    let mut title = "Watch together".to_string();
    // The app's xdg-activation token, for the window to open in front of
    // the app on Wayland rather than behind it.
    let mut token = None;
    let mut size = invid_watch::WINDOW;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--title", Some(t)) => title = t,
            ("--activation-token", Some(t)) => token = Some(t),
            ("--size", Some(t)) => {
                let given = t.split_once('x');
                let given = given.and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                size = given.unwrap_or(size);
            }
            _ => {}
        }
    }
    let page = match invid_watch::serve() {
        Ok(page) => page,
        Err(e) => {
            say(&Event::Closed(Some(e.to_string())));
            return;
        }
    };
    let logical = |(w, h): (u32, u32)| LogicalSize::new(f64::from(w), f64::from(h));
    // Never too small for the provider, nor for more than a sound player.
    let least = |provider: &str, size: (u32, u32)| {
        let (width, height) = invid_watch::least_size(provider);
        LogicalSize::new(f64::from(width), f64::from(height).min(f64::from(size.1)))
    };
    let event_loop = EventLoopBuilder::<Input>::with_user_event().build();
    let window = match WindowBuilder::new()
        .with_title(&title)
        .with_inner_size(logical(size))
        .with_min_inner_size(least("", size))
        .build(&event_loop)
    {
        Ok(window) => window,
        Err(e) => {
            say(&Event::Closed(Some(e.to_string())));
            return;
        }
    };
    let page_proxy = event_loop.create_proxy();
    let Some(vbox) = window.default_vbox() else {
        say(&Event::Closed(Some("no window".into())));
        return;
    };
    let view = match WebViewBuilder::new()
        .with_url(&page.address)
        .with_autoplay(true)
        .with_background_color((0, 0, 0, 255))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler({
            let page = page.clone();
            move |request| {
                if let Some(event) = page.event(request.body()) {
                    let _ = page_proxy.send_event(Input::Page(event));
                }
            }
        })
        .build_gtk(vbox)
    {
        Ok(view) => view,
        Err(e) => {
            say(&Event::Closed(Some(e.to_string())));
            return;
        }
    };
    // The window shows the page and nothing else. wry's navigation handler is
    // also asked about the page's frames, and not told which it is; this
    // hears only of the page.
    view.webview().connect_load_changed(move |view, event| {
        if view.uri().is_none_or(|uri| page.allows(&uri)) {
            return;
        }
        match event {
            LoadEvent::Started | LoadEvent::Redirected => view.stop_loading(),
            LoadEvent::Committed => view.load_uri(&page.address),
            _ => {}
        }
    });
    let input = event_loop.create_proxy();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Ok(command) = serde_json::from_str::<Command>(&line)
                && input.send_event(Input::Command(command)).is_err()
            {
                return;
            }
        }
        let _ = input.send_event(Input::Gone);
    });
    // The window can be raised once the desktop has it, after its first
    // picture: shortly after start, and again when the page is up in case
    // that was too soon (a token spent already does nothing more).
    let mut raise_at = token
        .is_some()
        .then(|| std::time::Instant::now() + std::time::Duration::from_millis(300));
    let mut own_controls = false;
    event_loop.run(move |event, _, flow| {
        *flow = match raise_at {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        };
        let raise = |token: &Option<String>| {
            if let Some(token) = token {
                invid_watch::linux::activation::activate(&window, token);
            }
        };
        match event {
            WindowEvent::NewEvents(tao::event::StartCause::ResumeTimeReached { .. }) => {
                raise_at = None;
                *flow = ControlFlow::Wait;
                raise(&token);
            }
            WindowEvent::UserEvent(Input::Page(event)) => {
                if matches!(event, Event::Loaded) {
                    raise(&token.take());
                }
                say(&event);
            }
            WindowEvent::UserEvent(Input::Command(command)) => match command {
                Command::Title(t) => window.set_title(&t),
                Command::Show(token) => {
                    window.set_visible(true);
                    window.set_minimized(false);
                    // On Wayland only the app's token raises it (KWin
                    // leaves it behind the app otherwise).
                    let raised = token.is_some_and(|token| {
                        invid_watch::linux::activation::activate(&window, &token)
                    });
                    if !raised {
                        window.set_focus();
                    }
                }
                Command::Quit(_) => *flow = ControlFlow::Exit,
                command => {
                    if let Command::OwnControls(own) = command {
                        own_controls = own;
                    }
                    if let Command::Load(load) = &command {
                        // Another shape than what it was opened or last
                        // sized for; else it stays as the person left it.
                        let fits = if own_controls {
                            invid_watch::window_size(&load.provider, &load.media_id)
                        } else {
                            invid_watch::WINDOW
                        };
                        let least = least(&load.provider, fits);
                        window.set_min_inner_size(Some(least));
                        if fits != size {
                            size = fits;
                            window.set_inner_size(logical(fits));
                        }
                        // GTK keeps a smaller window as it is on some
                        // desktops.
                        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
                        if size.width < least.width || size.height < least.height {
                            window.set_inner_size(LogicalSize::new(
                                size.width.max(least.width),
                                size.height.max(least.height),
                            ));
                        }
                    }
                    if let Command::Volume(volume) = command {
                        view.webview().set_is_muted(volume == 0);
                    }
                    if let Some(script) = command.script() {
                        let _ = view.evaluate_script(&script);
                    }
                }
            },
            WindowEvent::UserEvent(Input::Gone) => *flow = ControlFlow::Exit,
            WindowEvent::WindowEvent {
                event: Window::CloseRequested,
                ..
            } => {
                say(&Event::Closed(None));
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

#[cfg(not(target_os = "linux"))]
fn main() {
    // Windows plays inside the app's own window (invid_watch::windows).
}
