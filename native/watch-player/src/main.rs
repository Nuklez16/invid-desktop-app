//! invid-watch: Watch together's player window on Linux. The app starts it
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
    use wry::{WebViewBuilder, WebViewBuilderExtUnix};

    enum Input {
        Command(Command),
        Page(String),
        Gone,
    }

    let say = |event: &Event| {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", event.message());
        let _ = out.flush();
    };
    let mut title = "Watch together".to_string();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--title"
            && let Some(t) = args.next()
        {
            title = t;
        }
    }
    let page = match invid_watch::serve() {
        Ok(page) => page,
        Err(e) => {
            say(&Event::Closed(Some(e.to_string())));
            return;
        }
    };
    let event_loop = EventLoopBuilder::<Input>::with_user_event().build();
    let window = match WindowBuilder::new()
        .with_title(&title)
        .with_inner_size(LogicalSize::new(960.0, 540.0))
        .with_min_inner_size(LogicalSize::new(320.0, 180.0))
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
        .with_url(page)
        .with_autoplay(true)
        .with_background_color((0, 0, 0, 255))
        .with_ipc_handler(move |request| {
            let _ = page_proxy.send_event(Input::Page(request.body().clone()));
        })
        .build_gtk(vbox)
    {
        Ok(view) => view,
        Err(e) => {
            say(&Event::Closed(Some(e.to_string())));
            return;
        }
    };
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
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            WindowEvent::UserEvent(Input::Page(message)) => {
                if let Some(event) = Event::parse(&message) {
                    say(&event);
                }
            }
            WindowEvent::UserEvent(Input::Command(command)) => match command {
                Command::Title(t) => window.set_title(&t),
                Command::Show(_) => {
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                }
                Command::Quit(_) => *flow = ControlFlow::Exit,
                command => {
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
