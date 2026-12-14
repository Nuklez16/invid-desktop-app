//! 1.1.0 offline development shell. Fresh setup must be requested explicitly.
#![forbid(unsafe_code)]
use gpui::{
    App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
    uniform_list,
};
use invid_core::migration::NativeProfile;
use std::{env, io, path::Path, process::ExitCode};

struct ServerList {
    names: Vec<String>,
    unconfigured: bool,
}

impl Render for ServerList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0b0b0c))
            .text_color(rgb(0xf4f4f5))
            .p_4()
            .gap_3()
            .child(div().text_xl().child("Invid"))
            .child(div().text_sm().text_color(rgb(0xc3c3cb)).child(format!(
                "Saved servers ({})   ·   Offline preview",
                self.names.len()
            )))
            .when(self.names.is_empty(), |view| {
                view.child(if self.unconfigured {
                    "Welcome to Invid"
                } else {
                    "No saved servers"
                })
            })
            .child(
                uniform_list(
                    "saved-servers",
                    self.names.len(),
                    cx.processor(|view, range: std::ops::Range<usize>, _, _| {
                        range
                            .map(|index| {
                                div()
                                    .id(index)
                                    .px_3()
                                    .h_10()
                                    .flex()
                                    .items_center()
                                    .bg(rgb(0x1a1a1e))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(view.names[index].clone())
                            })
                            .collect()
                    }),
                )
                .flex_1(),
            )
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    // Resolve and unlock the profile before opening a window. Never use an
    // import error as a signal to create a replacement account.
    let result = match args.as_slice() {
        [] => NativeProfile::open_installed(),
        [flag] if flag == "--first-install" => NativeProfile::first_install(),
        [dir] if Path::new(dir).is_absolute() => NativeProfile::open(Path::new(dir)),
        _ => {
            eprintln!("Usage: invid-shell [--first-install | <absolute profile directory>]");
            return ExitCode::from(2);
        }
    };
    let profile = match result {
        Ok(profile) => profile,
        Err(e) => {
            eprintln!(
                "{}",
                if e.kind() == io::ErrorKind::WouldBlock {
                    "Another instance is using this profile."
                } else if e.kind() == io::ErrorKind::AlreadyExists {
                    "Existing data detected. Reopen the native profile or upgrade through 1.0.0."
                } else {
                    "Cannot open the protected profile. Check the 1.0.0 handoff and unlock the original keyring."
                }
            );
            return ExitCode::FAILURE;
        }
    };
    let unconfigured = profile.is_unconfigured();
    let names = profile.server_names().map(str::to_owned).collect();
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(480.), px(560.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("Invid");
                cx.new(|_| ServerList {
                    names,
                    unconfigured,
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    drop(profile);
    ExitCode::SUCCESS
}
