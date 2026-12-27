//! The window's root view: the title bar, the server rail, the screen for the current mode,
//! and everything that floats over them (toasts, the right-click menu; the
//! screens draw their own dialogs and popovers through `deferred`). It also
//! owns the window frame: resize edges for a client-decorated window, and
//! the Escape that closes the newest layer.
use crate::rail::Rail;
use crate::screens::messages::screen::MessagesScreen;
use crate::screens::voice::VoiceScreen;
use crate::state::{AppState, Mode};
use crate::titlebar::TitleBar;
use crate::window_state::Tracker;
use crate::{theme, ui};
use gpui::{
    AnyView, App, Bounds, Context, CursorStyle, Decorations, Entity, FontWeight, HitboxBehavior,
    IntoElement, KeyDownEvent, MouseButton, Pixels, Point, Render, ResizeEdge, Size,
    TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowOptions, canvas, div, point,
    prelude::*, relative, size,
};

pub struct Root {
    state: Entity<AppState>,
    titlebar: Entity<TitleBar>,
    rail: Entity<Rail>,
    messages: AnyView,
    voice: Option<AnyView>,
    focus_messages: Option<ui::Handler>,
    focus_voice: Option<ui::Handler>,
    /// Holds the keyboard while nothing else does, as a page's body does,
    /// so Tab and the shortcuts work before anything is clicked.
    focus: gpui::FocusHandle,
    _tracker: Option<Entity<Tracker>>,
    _focus_lost: Option<gpui::Subscription>,
}

/// Options for the main window: frameless, 1280x800 unless a saved
/// placement says otherwise, never smaller than 940x600.
pub fn window_options(bounds: WindowBounds, app_id: Option<String>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        titlebar: Some(TitlebarOptions {
            title: Some("Invid".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_min_size: Some(size(
            gpui::px(theme::WINDOW_MIN.0),
            gpui::px(theme::WINDOW_MIN.1),
        )),
        window_decorations: Some(WindowDecorations::Client),
        app_id,
        ..Default::default()
    }
}

/// Outline a window made from [`window_options`] in the app's own border
/// colour on Windows 11, rather than the Windows accent (see
/// `invid_taskbar::border_color`). Call it once the window is open.
pub fn match_frame(window: &Window) {
    #[cfg(windows)]
    {
        use raw_window_handle::HasWindowHandle;
        let c = theme::BORDER;
        let channel = |v: f32| (v * 255.0).round() as u32;
        let rgb = (channel(c.r) << 16) | (channel(c.g) << 8) | channel(c.b);
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            invid_taskbar::border_color(handle, rgb);
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// The 1px line Windows 10 would draw along the top of the window, which
/// GPUI's hidden title bar takes away (see `invid_taskbar::top_line`);
/// nothing elsewhere, or when the window fills the screen.
pub fn top_line(window: &Window) -> Option<gpui::Div> {
    #[cfg(windows)]
    {
        if window.is_maximized() || window.is_fullscreen() {
            return None;
        }
        let rgb = invid_taskbar::top_line(window.is_window_active())?;
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(gpui::px(1.))
                .bg(gpui::rgb(rgb)),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

impl Root {
    /// `messages` is the screen for messages mode (and for voice mode until
    /// one is given with [`Root::set_voice`]).
    pub fn new(
        state: Entity<AppState>,
        messages: AnyView,
        tracker: Option<Entity<Tracker>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let titlebar = cx.new(|cx| TitleBar::new(state.clone(), cx));
        let rail = cx.new(|cx| Rail::new(state.clone(), cx));
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self::follow_settings(&messages, cx);
        Self {
            state,
            titlebar,
            rail,
            messages,
            voice: None,
            focus_messages: None,
            focus_voice: None,
            focus: cx.focus_handle(),
            _tracker: tracker,
            _focus_lost: None,
        }
    }

    pub fn set_voice(&mut self, view: AnyView, cx: &mut Context<Self>) {
        // The rail shows the voice screen's servers.
        if let Ok(screen) = view.clone().downcast::<VoiceScreen>() {
            self.rail.update(cx, |r, cx| r.set_voice(screen, cx));
        }
        self.voice = Some(view);
        cx.notify();
    }

    pub fn messages(&self) -> &AnyView {
        &self.messages
    }

    pub fn state(&self) -> &Entity<AppState> {
        &self.state
    }

    pub fn titlebar(&self) -> &Entity<TitleBar> {
        &self.titlebar
    }

    /// Settings belong to the messages screen, which opens them from the
    /// account row both modes share: draw again when they open or close.
    fn follow_settings(messages: &AnyView, cx: &mut Context<Self>) {
        if let Ok(screen) = messages.clone().downcast::<MessagesScreen>() {
            cx.observe(&screen, |_, _, cx| cx.notify()).detach();
        }
    }

    /// Settings opened in voice mode, shown over it as 1.0.0 did.
    fn voice_settings(&self, cx: &App) -> Option<AnyView> {
        if self.state.read(cx).mode != Mode::Voice || self.voice.is_none() {
            return None;
        }
        let screen = self.messages.clone().downcast::<MessagesScreen>().ok()?;
        screen.read(cx).settings_dialog().map(Into::into)
    }

    /// The screen showing now.
    pub fn content(&self, cx: &App) -> AnyView {
        match (self.state.read(cx).mode, &self.voice) {
            (Mode::Voice, Some(voice)) => voice.clone(),
            _ => self.messages.clone(),
        }
    }

    /// Puts the keyboard in voice mode: when the mode opens, and when what
    /// had the keyboard there goes away. Without somewhere to go, no
    /// shortcut would work until the next click.
    pub fn on_voice_shown(
        &mut self,
        run: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_voice = Some(std::rc::Rc::new(run));
        cx.subscribe_in(&self.state, window, |this, _, event, window, cx| {
            if matches!(event, crate::state::StateEvent::ModeChanged(Mode::Voice)) {
                this.focus_mode(window, cx);
            }
        })
        .detach();
        self._focus_lost = Some(cx.on_focus_lost(window, Self::focus_mode));
    }

    fn focus_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.focus.clone();
        let run = match self.state.read(cx).mode {
            Mode::Voice => self.focus_voice.clone(),
            Mode::Messages => None,
        };
        window.defer(cx, move |window, cx| match run {
            Some(run) => run(window, cx),
            None => window.focus(&body, cx),
        });
    }

    /// Called after Ctrl+1 shows messages mode, to put the keyboard there.
    pub fn on_messages_shortcut(&mut self, run: impl Fn(&mut Window, &mut App) + 'static) {
        self.focus_messages = Some(std::rc::Rc::new(run));
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key == "escape" && !key.modifiers.modified() && ui::layers::escape(window, cx) {
            cx.stop_propagation();
            return;
        }
        // Ctrl+1 and Ctrl+2 switch modes, as in 1.0.0 (Ctrl+2 only where
        // this build can do voice). Unlike 1.0.0, Ctrl+2 also works signed
        // out: the native voice panel never needed an Invid.au account.
        let m = key.modifiers;
        if (m.control || m.platform) && !m.alt && !m.shift && !event.is_held {
            let state = self.state.read(cx);
            let mode = match key.key.as_str() {
                "1" => Mode::Messages,
                "2" if state.voice.is_some() => Mode::Voice,
                _ => return,
            };
            cx.stop_propagation();
            self.state.update(cx, |s, cx| s.set_mode(mode, cx));
            if mode == Mode::Messages
                && let Some(run) = self.focus_messages.clone()
            {
                window.defer(cx, move |window, cx| run(window, cx));
            }
            return;
        }
        // Tab and Shift+Tab move among controls, as a browser did for 1.0.0.
        // Dialogs keep the keyboard inside themselves before this.
        if key.key == "tab" && !m.control && !m.alt && !m.platform {
            if m.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }
}

/// Which edge or corner of a window of `size` a point is on, within `band`.
pub fn resize_edge(
    position: Point<Pixels>,
    band: Pixels,
    size: Size<Pixels>,
) -> Option<ResizeEdge> {
    let left = position.x < band;
    let right = position.x > size.width - band;
    let top = position.y < band;
    let bottom = position.y > size.height - band;
    Some(match (top, bottom, left, right) {
        (true, _, true, _) => ResizeEdge::TopLeft,
        (true, _, _, true) => ResizeEdge::TopRight,
        (_, true, true, _) => ResizeEdge::BottomLeft,
        (_, true, _, true) => ResizeEdge::BottomRight,
        (true, ..) => ResizeEdge::Top,
        (_, true, ..) => ResizeEdge::Bottom,
        (.., true, _) => ResizeEdge::Left,
        (.., true) => ResizeEdge::Right,
        _ => return None,
    })
}

fn cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// The invisible band round a client-decorated window that resizes it.
fn resize_band(window: &Window) -> Option<impl IntoElement + use<>> {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return None;
    };
    if tiling.is_tiled() || window.is_maximized() || !window.is_resizable() || cfg!(windows) {
        return None;
    }
    Some(
        canvas(
            |bounds: Bounds<Pixels>, window, _| {
                // Only the edges block the page; the middle stays clickable.
                let band = theme::RESIZE_EDGE;
                let size = bounds.size;
                [
                    Bounds::new(
                        point(gpui::px(0.), gpui::px(0.)),
                        gpui::size(size.width, band),
                    ),
                    Bounds::new(
                        point(gpui::px(0.), size.height - band),
                        gpui::size(size.width, band),
                    ),
                    Bounds::new(
                        point(gpui::px(0.), gpui::px(0.)),
                        gpui::size(band, size.height),
                    ),
                    Bounds::new(
                        point(size.width - band, gpui::px(0.)),
                        gpui::size(band, size.height),
                    ),
                ]
                .map(|edge| window.insert_hitbox(edge, HitboxBehavior::BlockMouse))
            },
            |bounds, hitboxes, window, _| {
                let size = bounds.size;
                for hitbox in &hitboxes {
                    if let Some(edge) =
                        resize_edge(window.mouse_position(), theme::RESIZE_EDGE, size)
                    {
                        window.set_cursor_style(cursor(edge), hitbox);
                    }
                }
                let hits = hitboxes.clone();
                window.on_mouse_event(move |event: &gpui::MouseDownEvent, phase, window, _| {
                    if phase != gpui::DispatchPhase::Bubble || event.button != MouseButton::Left {
                        return;
                    }
                    if hits.iter().any(|h| h.is_hovered(window))
                        && let Some(edge) = resize_edge(event.position, theme::RESIZE_EDGE, size)
                    {
                        window.start_window_resize(edge);
                    }
                });
            },
        )
        .absolute()
        .size_full(),
    )
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(gpui::px(theme::REM * crate::state::UiScale::get(cx)));
        ui::layers::sweep(window, cx);
        ui::cover::new_frame(window, cx);
        crate::screens::voice::player::new_frame(window, cx);
        if window.focused(cx).is_none() {
            let body = self.focus.clone();
            window.defer(cx, move |window, cx| {
                if window.focused(cx).is_none() {
                    window.focus(&body, cx);
                }
            });
        }
        let content = self.content(cx);
        let signed_in = self.state.read(cx).signed_in;
        let settings = self.voice_settings(cx);
        let menu = ui::context_menu::render_host(window, cx);
        let toasts = ui::toast::render_host(window, cx);
        div()
            .id("root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme::CANVAS)
            .text_color(theme::TEXT)
            .font(theme::ui_font(FontWeight::NORMAL))
            .text_size(theme::TEXT_BODY)
            .line_height(relative(theme::LINE_HEIGHT))
            .on_key_down(cx.listener(Self::key_down))
            // Presence counts keyboard and mouse use anywhere in the window.
            .capture_key_down(|_, _, cx| crate::screens::messages::model::input(cx))
            .capture_any_mouse_down(|_, _, cx| crate::screens::messages::model::input(cx))
            .on_mouse_move(|_, _, cx| crate::screens::messages::model::input(cx))
            .child(div().absolute().size_0().track_focus(&self.focus))
            .child(self.titlebar.clone())
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    // Signed out there is only what the screen shows.
                    .children(signed_in.then(|| self.rail.clone()))
                    .child(div().flex().flex_1().min_w_0().h_full().child(content))
                    .children(settings),
            )
            .child(toasts)
            .children(menu)
            .children(top_line(window))
            .children(resize_band(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_win_over_edges_and_the_middle_is_not_an_edge() {
        let window = size(gpui::px(1280.), gpui::px(800.));
        let band = gpui::px(6.);
        let at = |x: f32, y: f32| resize_edge(point(gpui::px(x), gpui::px(y)), band, window);
        assert_eq!(at(2., 2.), Some(ResizeEdge::TopLeft));
        assert_eq!(at(1278., 798.), Some(ResizeEdge::BottomRight));
        assert_eq!(at(640., 1.), Some(ResizeEdge::Top));
        assert_eq!(at(1279., 400.), Some(ResizeEdge::Right));
        assert_eq!(at(640., 400.), None);
    }
}
