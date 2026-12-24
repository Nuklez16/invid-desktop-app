//! What the overlay asks of a Linux desktop beyond GPUI: whether it can sit
//! over other windows at all, and on X11, clicks going through it, staying
//! on top and where the main screen is. The X11 parts use a connection of
//! their own, as `crate::idle` does.
use gpui::{Bounds, Pixels, Window, point, px, size};
use std::sync::{Mutex, OnceLock};
use x11rb::{
    connection::Connection,
    protocol::{
        randr,
        shape::{self, SK, SO},
        xproto::{self, ClipOrdering, ConfigureWindowAux, ConnectionExt, StackMode},
    },
    rust_connection::RustConnection,
};

/// Whether the Wayland compositor has the layer shell (`zwlr_layer_shell_v1`),
/// the only way an app can put a window above others there. Asked once:
/// what a compositor offers doesn't change while it runs.
pub fn layer_shell() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| {
        use wayland_client::{
            Connection, Dispatch, QueueHandle,
            globals::{GlobalListContents, registry_queue_init},
            protocol::wl_registry::{Event, WlRegistry},
        };
        struct Globals;
        impl Dispatch<WlRegistry, GlobalListContents> for Globals {
            fn event(
                _: &mut Self,
                _: &WlRegistry,
                _: Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
        let Ok(connection) = Connection::connect_to_env() else {
            return false;
        };
        registry_queue_init::<Globals>(&connection).is_ok_and(|(globals, _)| {
            globals.contents().with_list(|all| {
                all.iter()
                    .any(|g| g.interface.as_str() == "zwlr_layer_shell_v1")
            })
        })
    })
}

/// Runs `ask` on the X server's connection and default screen. A failure
/// drops the connection, so the next call opens a new one.
fn x11<T>(
    ask: impl FnOnce(&RustConnection, usize) -> Result<T, Box<dyn std::error::Error>>,
) -> Option<T> {
    static OPEN: Mutex<Option<(RustConnection, usize)>> = Mutex::new(None);
    let mut open = OPEN.lock().ok()?;
    if open.is_none() {
        *open = x11rb::connect(None).ok();
    }
    let (conn, screen) = open.as_ref()?;
    let answer = ask(conn, *screen);
    if answer.is_err() {
        *open = None;
    }
    answer.ok()
}

/// Whether a compositor runs on the X11 desktop. Without one a transparent
/// window is a black box.
pub fn composited() -> bool {
    x11(|conn, screen| {
        let name = format!("_NET_WM_CM_S{screen}");
        let atom = conn.intern_atom(false, name.as_bytes())?.reply()?.atom;
        Ok(conn.get_selection_owner(atom)?.reply()?.owner != x11rb::NONE)
    })
    .unwrap_or(false)
}

/// The primary monitor in GPUI's coordinates, whose one X11 display is all
/// the monitors together, `all`.
pub fn primary_monitor(all: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    x11(|conn, screen| {
        let root = &conn.setup().roots[screen];
        let monitors = randr::get_monitors(conn, root.root, true)?
            .reply()?
            .monitors;
        let scale = all.size.width.as_f32() / f32::from(root.width_in_pixels);
        Ok(monitors
            .iter()
            .find(|m| m.primary)
            .or(monitors.first())
            .map(|m| {
                let at = |n: f32| px(n * scale);
                Bounds::new(
                    point(at(m.x.into()), at(m.y.into())),
                    size(at(m.width.into()), at(m.height.into())),
                )
            }))
    })
    .flatten()
}

/// A GPUI window's X11 id.
pub fn window_id(window: &Window) -> Option<u32> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        _ => None,
    }
}

/// Gives an X11 window no area that takes the mouse, so clicks reach what
/// is below it.
pub fn click_through(window: xproto::Window) -> bool {
    x11(|conn, _| {
        shape::rectangles(
            conn,
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        )?
        .check()?;
        Ok(())
    })
    .is_some()
}

/// Puts an X11 window back above the others. Nothing happens if it is there.
pub fn raise(window: xproto::Window) {
    x11(|conn, _| {
        conn.configure_window(
            window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        )?
        .check()?;
        Ok(())
    });
}
