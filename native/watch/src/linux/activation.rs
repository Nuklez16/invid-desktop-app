//! Raising the player's window on Wayland, where a program may not bring
//! its own window forward: KWin and GNOME only do it with an xdg-activation
//! token, which the compositor gives the window the person is using (the
//! app's, when they press Show player). The app asks for one
//! ([`activation_token`]) and passes it to the player in
//! `Command::Show`, which spends it on its window ([`activate`]).
//!
//! Both work on the Wayland connection a toolkit already has (GPUI's in the
//! app, GTK's in the player), through their window and display handles.
//! On X11, or without the protocol, they do nothing.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_surface::WlSurface},
};
use wayland_protocols::xdg::activation::v1::client::{
    xdg_activation_token_v1::{self, XdgActivationTokenV1},
    xdg_activation_v1::XdgActivationV1,
};

#[derive(Default)]
struct State {
    token: Option<String>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: <XdgActivationV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationTokenV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_activation_token_v1::Event::Done { token } = event {
            state.token = Some(token);
        }
    }
}

/// The window's surface and the compositor's activation, on a queue of our
/// own beside the toolkit's.
struct Activation {
    queue: EventQueue<State>,
    activation: XdgActivationV1,
    surface: WlSurface,
}

impl Activation {
    fn of(window: &(impl HasWindowHandle + HasDisplayHandle)) -> Option<Self> {
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (
            window.display_handle().ok()?.as_raw(),
            window.window_handle().ok()?.as_raw(),
        ) else {
            return None;
        };
        // SAFETY: the toolkit's display and surface outlive this call, the
        // only time they are used here. The guest backend leaves the
        // connection open when dropped, and every object made here is
        // destroyed before then (but the registry, which can't be).
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }
                .ok()?;
        let surface = WlSurface::from_id(&connection, id).ok()?;
        let (globals, queue) = registry_queue_init::<State>(&connection).ok()?;
        let activation = globals
            .bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ())
            .ok()?;
        Some(Self {
            queue,
            activation,
            surface,
        })
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        self.activation.destroy();
        let _ = self.queue.flush();
    }
}

/// A token for raising another program's window, granted (by KWin) when
/// `window` is the one in use. `None` on X11, or when the compositor
/// doesn't offer xdg-activation.
pub fn activation_token(window: &(impl HasWindowHandle + HasDisplayHandle)) -> Option<String> {
    let mut on = Activation::of(window)?;
    let token = on.activation.get_activation_token(&on.queue.handle(), ());
    token.set_surface(&on.surface);
    token.commit();
    let mut state = State::default();
    // The compositor answers the commit before the round trip's reply.
    for _ in 0..3 {
        if state.token.is_some() || on.queue.roundtrip(&mut state).is_err() {
            break;
        }
    }
    token.destroy();
    state.token
}

/// Raises `window` with a token from [`activation_token`]. Whether the
/// window was on Wayland with xdg-activation to ask.
pub fn activate(window: &(impl HasWindowHandle + HasDisplayHandle), token: &str) -> bool {
    let Some(mut on) = Activation::of(window) else {
        return false;
    };
    on.activation.activate(token.to_string(), &on.surface);
    on.queue.roundtrip(&mut State::default()).is_ok()
}
