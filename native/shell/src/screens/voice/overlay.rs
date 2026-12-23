//! The overlay: a small window over everything else, a game included, with
//! who is in this person's voice channel, who is talking, and who is muted
//! or deafened. Clicks go through it and it never takes the focus. It shows
//! only while the setting is on and this device is in a voice channel.
//!
//! The window is always as tall as its longest list and mostly empty: it is
//! transparent, and a window that grew from a bottom corner would have to
//! move, which GPUI can't do.
//!
//! On Windows it is a pop-up made click-through by
//! `invid_taskbar::click_through`. On X11 it is an override-redirect window
//! with an empty input shape, and needs a compositor. On Wayland it is a
//! layer shell surface, where the compositor has that; GNOME does not, and
//! then Settings says why there is no overlay.
use super::{session::VoiceSession, sidebar::SpeakingRing, stage, style};
use crate::{
    theme,
    ui::{Avatar, Icon, Toast, toast},
};
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, FontWeight, Global, IntoElement,
    Pixels, Render, Size, Subscription, Task, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions, div, point,
    prelude::*, px, size,
};
use invid_core::{
    session::View,
    voice_settings::{Overlay as Prefs, OverlayCorner, OverlaySize},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// Gap from the screen's edges.
const MARGIN: f32 = 16.;
/// The list at medium size: its width, a row and the gap below it, the
/// "+3 more" line, and the most rows.
const WIDTH: f32 = 240.;
const ROW: f32 = 36.;
const GAP: f32 = 4.;
const MORE: f32 = 24.;
const MOST: usize = 10;
/// With only talking people shown, how long someone stays after they stop,
/// so pauses between words don't make the list jump.
const LINGER: Duration = Duration::from_secs(1);
/// How often an open overlay checks its place on the screen.
const CHECK: Duration = Duration::from_secs(2);

/// Someone's microphone, as the overlay marks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mic {
    On,
    Muted,
    /// Muted by an admin (**Server mute**).
    ServerMuted,
}

/// One row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: u64,
    pub name: String,
    pub avatar: Option<String>,
    pub talking: bool,
    pub mic: Mic,
    pub deafened: bool,
    pub recording: bool,
    pub priority: bool,
    /// Whispering to this person, from whichever channel.
    pub whispering: bool,
}

/// Everyone in this device's voice channel, in the channel list's order;
/// nobody while in none.
pub fn people(view: &View) -> Vec<Person> {
    let voice = &view.voice;
    let Some(channel) = voice.channel.as_deref() else {
        return Vec::new();
    };
    let me = view.board.standing.me;
    view.members
        .iter()
        .filter(|m| m.channel_id.as_deref() == Some(channel) || super::whisper::from(view, m.id))
        .map(|m| Person {
            id: m.id,
            name: stage::name_of(view, m.id),
            avatar: m.avatar.clone(),
            talking: voice.speaking.contains(&m.id)
                || (m.id == me && voice.talking)
                || super::whisper::from(view, m.id),
            mic: if m.server_muted {
                Mic::ServerMuted
            } else if m.muted {
                Mic::Muted
            } else {
                Mic::On
            },
            deafened: m.deafened,
            recording: m.recording,
            priority: m.priority,
            whispering: super::whisper::from(view, m.id),
        })
        .collect()
}

/// The rows to draw, and how many people they leave out. With
/// `only_talking`, just those talking or who `lingers`, and whoever records,
/// which everyone is to see. When there are more than `most`, they have a row
/// before the others; the order never changes.
pub fn rows(
    mut people: Vec<Person>,
    only_talking: bool,
    lingers: impl Fn(u64) -> bool,
    most: usize,
) -> (Vec<Person>, usize) {
    if only_talking {
        people.retain(|p| p.talking || p.recording || lingers(p.id));
    }
    let left_out = people.len().saturating_sub(most);
    if left_out > 0 {
        let first = |p: &Person| p.talking || p.recording;
        let talking = people.iter().filter(|p| first(p)).count().min(most);
        let (mut talkers, mut others) = (talking, most - talking);
        people.retain(|p| {
            let room = if first(p) { &mut talkers } else { &mut others };
            let fits = *room > 0;
            *room = room.saturating_sub(1);
            fits
        });
    }
    (people, left_out)
}

/// How much larger than medium a size is drawn. The overlay has its own
/// sizes and leaves the interface scale alone.
fn factor(size: OverlaySize) -> f32 {
    match size {
        OverlaySize::Small => 0.8,
        OverlaySize::Medium => 1.,
        OverlaySize::Large => 1.3,
    }
}

fn window_size(of: OverlaySize) -> Size<Pixels> {
    let height = MOST as f32 * (ROW + GAP) + MORE;
    size(px(WIDTH * factor(of)), px(height * factor(of)))
}

fn at_right(corner: OverlayCorner) -> bool {
    matches!(corner, OverlayCorner::TopRight | OverlayCorner::BottomRight)
}

fn at_bottom(corner: OverlayCorner) -> bool {
    matches!(
        corner,
        OverlayCorner::BottomLeft | OverlayCorner::BottomRight
    )
}

/// Where the window goes in `screen`: `corner`, a margin in from the edges.
/// On a screen too small for it, it keeps to the top left.
pub fn placement(
    screen: Bounds<Pixels>,
    corner: OverlayCorner,
    size: Size<Pixels>,
) -> Bounds<Pixels> {
    let along = |far: bool, start: Pixels, room: Pixels, length: Pixels| {
        if far {
            (start + room - length - px(MARGIN)).max(start)
        } else {
            start + px(MARGIN)
        }
    };
    Bounds::new(
        point(
            along(
                at_right(corner),
                screen.origin.x,
                screen.size.width,
                size.width,
            ),
            along(
                at_bottom(corner),
                screen.origin.y,
                screen.size.height,
                size.height,
            ),
        ),
        size,
    )
}

/// Previews and tests: whether the desktop can show an overlay, whatever
/// this one can.
#[cfg(any(test, feature = "preview"))]
pub struct SupportForTest(pub Result<(), &'static str>);

#[cfg(any(test, feature = "preview"))]
impl Global for SupportForTest {}

/// Why there is no overlay on a Wayland desktop without the layer shell.
pub const NO_LAYER_SHELL: &str = "The overlay isn't available here: your desktop doesn't let apps keep a window over others under Wayland. GNOME is one that doesn't.";

/// Whether this desktop can show an overlay, or why not, for the person.
pub fn support(cx: &App) -> Result<(), &'static str> {
    #[cfg(any(test, feature = "preview"))]
    if let Some(test) = cx.try_global::<SupportForTest>() {
        return test.0;
    }
    if cfg!(windows) {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    match cx.compositor_name() {
        "Wayland" if super::overlay_linux::layer_shell() => return Ok(()),
        "Wayland" => {
            return Err(NO_LAYER_SHELL);
        }
        "X11" if super::overlay_linux::composited() => return Ok(()),
        "X11" => {
            return Err(
                "The overlay isn't available here: your desktop has no compositor running, so it can't show see-through windows.",
            );
        }
        _ => {}
    }
    let _ = cx;
    Err("The overlay isn't available on this system.")
}

/// Why the overlay can't show, if it can't: the desktop, or its window
/// didn't open.
pub fn problem(cx: &App) -> Option<&'static str> {
    support(cx).err().or_else(|| {
        cx.try_global::<Current>()
            .is_some_and(|c| c.0.read(cx).failed)
            .then_some("The overlay's window couldn't be opened. Turn it off and on to try again.")
    })
}

impl VoiceSession {
    /// Uses changed overlay settings, already saved.
    pub fn set_overlay(&mut self, overlay: Prefs, cx: &mut Context<Self>) {
        if self.overlay != overlay {
            self.overlay = overlay;
            cx.notify();
        }
    }

    /// The hotkey: turns the overlay's setting on or off.
    pub fn toggle_overlay(&mut self, cx: &mut Context<Self>) {
        if let Err(why) = support(cx) {
            toast::show(Toast::info("No overlay", why), cx);
            return;
        }
        let mut overlay = self.overlay;
        overlay.on = !overlay.on;
        if let Some(profile) = self.profile() {
            let mut settings = profile.voice_settings();
            settings.overlay = overlay;
            let _ = profile.save_voice_settings(&settings);
        }
        self.set_overlay(overlay, cx);
    }
}

/// Opens and closes the overlay's window as the session and settings change.
pub struct Overlay {
    session: Entity<VoiceSession>,
    showing: Option<Showing>,
    /// Numbers the windows opened, so a late one isn't taken for the next.
    opened: u64,
    /// The last window didn't open; not tried again until it is next wanted.
    failed: bool,
    /// The app's window closed: there is no overlay without it.
    shut: bool,
    _session: Subscription,
}

struct Showing {
    number: u64,
    corner: OverlayCorner,
    size: OverlaySize,
    /// Where it was put; None where the compositor places it.
    bounds: Option<Bounds<Pixels>>,
    /// None while opening.
    window: Option<WindowHandle<OverlayView>>,
}

struct Current(Entity<Overlay>);
impl Global for Current {}

/// Follows `session` for as long as the app runs.
pub fn start(session: &Entity<VoiceSession>, cx: &mut App) {
    let overlay = cx.new(|cx| Overlay {
        session: session.clone(),
        showing: None,
        opened: 0,
        failed: false,
        shut: false,
        _session: cx.observe(session, |this: &mut Overlay, _, cx| this.sync(cx)),
    });
    overlay.update(cx, |o, cx| o.sync(cx));
    cx.set_global(Current(overlay));
}

/// A window closed. If the app's own window, `main`, is no longer open
/// (hidden to the tray, it still is), the overlay closes too, for good.
/// Returns whether nothing but the overlay is open now.
pub fn window_closed(main: Option<AnyWindowHandle>, cx: &mut App) -> bool {
    let open = cx.windows();
    if main.is_some_and(|main| !open.contains(&main)) {
        // Later: this may be the overlay closing its own window.
        cx.defer(|cx| {
            if let Some(overlay) = cx.try_global::<Current>().map(|c| c.0.clone()) {
                overlay.update(cx, |o, cx| {
                    o.shut = true;
                    o.sync(cx);
                });
            }
        });
    }
    open.iter().all(|w| w.downcast::<OverlayView>().is_some())
}

/// The screen the overlay goes on: the main one, without the taskbar where
/// the system says. None on Wayland, where the compositor chooses.
fn screen(cx: &App) -> Option<Bounds<Pixels>> {
    let display = cx.primary_display()?;
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "X11"
        && let Some(monitor) = super::overlay_linux::primary_monitor(display.bounds())
    {
        return Some(monitor);
    }
    Some(display.visible_bounds())
}

/// The window's kind: above every other window.
fn kind(corner: OverlayCorner, cx: &App) -> WindowKind {
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "Wayland" {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        let side = if at_right(corner) {
            Anchor::RIGHT
        } else {
            Anchor::LEFT
        };
        let end = if at_bottom(corner) {
            Anchor::BOTTOM
        } else {
            Anchor::TOP
        };
        let margin = px(MARGIN);
        return WindowKind::LayerShell(LayerShellOptions {
            namespace: "invid-overlay".into(),
            layer: Layer::Overlay,
            anchor: side | end,
            margin: Some((margin, margin, margin, margin)),
            keyboard_interactivity: KeyboardInteractivity::None,
            ..Default::default()
        });
    }
    let _ = (corner, cx);
    WindowKind::PopUp
}

/// Lets clicks through the window; false if they would stop at it.
fn click_through(window: &Window, cx: &App) -> bool {
    #[cfg(any(test, feature = "preview"))]
    if cx.has_global::<SupportForTest>() {
        return true;
    }
    #[cfg(windows)]
    {
        let _ = cx;
        raw_window_handle::HasWindowHandle::window_handle(window)
            .is_ok_and(invid_taskbar::click_through)
    }
    #[cfg(target_os = "linux")]
    {
        if cx.compositor_name() == "Wayland" {
            window.set_input_region(Some(&[]));
            return true;
        }
        super::overlay_linux::window_id(window).is_some_and(super::overlay_linux::click_through)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (window, cx);
        false
    }
}

impl Overlay {
    /// Brings the window in line with the session and the settings.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let prefs = session.overlay;
        let in_channel = session
            .connected_view()
            .is_some_and(|v| v.voice.channel.is_some());
        if self.shut || !prefs.on || !in_channel {
            self.failed = false;
            self.close(cx);
            return;
        }
        if (self.showing.as_ref()).is_some_and(|s| s.corner != prefs.corner || s.size != prefs.size)
        {
            self.close(cx);
        }
        if self.showing.is_none() && !self.failed && support(cx).is_ok() {
            self.open(prefs, cx);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        // One still opening is closed once it has (`open`).
        if let Some(window) = self.showing.take().and_then(|s| s.window) {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
    }

    fn open(&mut self, prefs: Prefs, cx: &mut Context<Self>) {
        let size = window_size(prefs.size);
        let bounds = screen(cx).map(|s| placement(s, prefs.corner, size));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(
                bounds.unwrap_or(Bounds::new(point(px(0.), px(0.)), size)),
            )),
            titlebar: Some(TitlebarOptions {
                title: Some("Invid overlay".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            focus: false,
            show: true,
            kind: kind(prefs.corner, cx),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        self.opened += 1;
        let number = self.opened;
        self.showing = Some(Showing {
            number,
            corner: prefs.corner,
            size: prefs.size,
            bounds,
            window: None,
        });
        let session = self.session.clone();
        let opening = cx.open_window(options, move |window, cx| {
            let through = click_through(window, cx);
            cx.new(|cx| OverlayView::new(session, through, cx))
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            let kept = this.update(cx, |this, cx| this.opened(number, opened, cx));
            if !matches!(kept, Ok(true)) {
                return;
            }
            let timer = cx.background_executor().clone();
            loop {
                timer.timer(CHECK).await;
                let kept = this.update(cx, |this, cx| this.check(number, cx));
                if !matches!(kept, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Window `number` opened, or didn't. Whether it stays.
    fn opened(
        &mut self,
        number: u64,
        opened: gpui::Result<WindowHandle<OverlayView>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let wanted = self.showing.as_mut().filter(|s| s.number == number);
        let failed = match opened {
            Ok(window) => {
                // A window in the way of the mouse is worse than none.
                let through = window.read(cx).is_ok_and(|v| v.through);
                if through && let Some(showing) = wanted {
                    showing.window = Some(window);
                    return true;
                }
                let _ = window.update(cx, |_, window, _| window.remove_window());
                if through {
                    return false;
                }
                "clicks would stop at it".to_string()
            }
            Err(error) => error.to_string(),
        };
        eprintln!("Cannot show the overlay: {failed}");
        if self.showing.as_ref().is_some_and(|s| s.number == number) {
            self.showing = None;
            self.failed = true;
            // Settings says so.
            self.session.update(cx, |_, cx| cx.notify());
        }
        false
    }

    /// Keeps window `number` in its corner when the screen changes (a game
    /// may change its resolution), and above windows opened since. False
    /// once it is gone.
    fn check(&mut self, number: u64, cx: &mut Context<Self>) -> bool {
        let Some(showing) = self.showing.as_ref().filter(|s| s.number == number) else {
            return false;
        };
        let Some(window) = showing.window else {
            return false;
        };
        let bounds = screen(cx).map(|s| placement(s, showing.corner, window_size(showing.size)));
        if bounds != showing.bounds {
            self.close(cx);
            self.sync(cx);
            return false;
        }
        #[cfg(target_os = "linux")]
        if cx.compositor_name() == "X11" {
            let id = window.update(cx, |_, window, _| super::overlay_linux::window_id(window));
            if let Ok(Some(id)) = id {
                super::overlay_linux::raise(id);
            }
        }
        #[cfg(windows)]
        let _ = window.update(cx, |_, window, _| {
            if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) {
                invid_taskbar::raise(handle);
            }
        });
        let _ = window;
        true
    }
}

/// The window's view: the list, in the window's own corner.
pub struct OverlayView {
    session: Entity<VoiceSession>,
    /// Clicks go through its window.
    through: bool,
    prefs: Prefs,
    rows: Vec<Person>,
    left_out: usize,
    /// When each person was last heard, for `LINGER`.
    heard: HashMap<u64, Instant>,
    linger: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl OverlayView {
    pub fn new(session: Entity<VoiceSession>, through: bool, cx: &mut Context<Self>) -> Self {
        let pictures = session.read(cx).pictures.clone();
        let subscriptions = [
            cx.observe(&session, |this: &mut Self, _, cx| this.refresh(cx)),
            cx.observe(&pictures, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            session,
            through,
            prefs: Prefs::default(),
            rows: Vec::new(),
            left_out: 0,
            heard: HashMap::new(),
            linger: None,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    /// Takes what the session has now, and draws again only if the list or
    /// its look changed: a session changes far more often than that.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let prefs = session.overlay;
        let everyone = session.connected_view().map(people).unwrap_or_default();
        let now = Instant::now();
        self.heard
            .retain(|_, at| now.saturating_duration_since(*at) < LINGER);
        for person in everyone.iter().filter(|p| p.talking) {
            self.heard.insert(person.id, now);
        }
        // Someone who stopped goes when their time is up.
        self.linger = (everyone.iter())
            .filter(|p| prefs.only_talking && !p.talking)
            .filter_map(|p| self.heard.get(&p.id))
            .min()
            .map(|at| LINGER.saturating_sub(now.saturating_duration_since(*at)))
            .map(|left| {
                let timer = cx.background_executor().timer(left);
                cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |this, cx| this.refresh(cx));
                })
            });
        let (rows, left_out) = rows(
            everyone,
            prefs.only_talking,
            |id| self.heard.contains_key(&id),
            MOST,
        );
        if (&rows, left_out, prefs) != (&self.rows, self.left_out, self.prefs) {
            (self.rows, self.left_out, self.prefs) = (rows, left_out, prefs);
            cx.notify();
        }
    }
}

impl Render for OverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(theme::REM * factor(self.prefs.size)));
        let pictures = self.session.read(cx).pictures.clone();
        let list: Vec<_> = (self.rows.iter())
            .map(|person| {
                let picture = pictures.update(cx, |p, cx| p.avatar(person.avatar.as_deref(), cx));
                row(person, picture)
            })
            .collect();
        let right = at_right(self.prefs.corner);
        div()
            .id("voverlay")
            .size_full()
            .flex()
            .flex_col()
            .gap(theme::sp(GAP))
            .when(right, |d| d.items_end())
            .when(!right, |d| d.items_start())
            .when(at_bottom(self.prefs.corner), |d| d.justify_end())
            .font_family("Invid Inter")
            .opacity(f32::from(self.prefs.opacity) / 100.)
            .children(list)
            .when(self.left_out > 0, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(theme::sp(MORE - GAP))
                        .px(theme::sp(8.))
                        .rounded(theme::RADIUS_CONTROL)
                        .bg(theme::SUNKEN)
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_2)
                        .child(format!("+{} more", self.left_out)),
                )
            })
    }
}

/// A person: their picture, ringed while they talk, name, and what is off,
/// marked as in the channel list.
fn row(
    person: &Person,
    picture: Option<std::sync::Arc<gpui::RenderImage>>,
) -> impl IntoElement + use<> {
    let mut avatar = Avatar::new(person.name.clone())
        .size(theme::sp(24.))
        .round(true);
    if let Some(picture) = picture {
        avatar = avatar.picture(picture);
    }
    div()
        .id(("voverlay-person", person.id))
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sp(8.))
        .max_w_full()
        .h(theme::sp(ROW))
        .px(theme::sp(8.))
        .rounded(theme::RADIUS_CONTROL)
        .bg(theme::SUNKEN)
        .text_size(theme::TEXT_CONTROL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(if person.talking {
            theme::TEXT
        } else {
            theme::TEXT_2
        })
        .child(
            div()
                .relative()
                .flex_none()
                .size(theme::sp(24.))
                .child(avatar)
                .child(SpeakingRing {
                    in_channel: true,
                    speaking: person.talking,
                }),
        )
        .child(div().min_w_0().truncate().child(person.name.clone()))
        .when(person.recording, |d| d.child(super::recording::mark(14.)))
        .when(person.whispering, |d| d.child(super::whisper::mark(14.)))
        .when(person.priority, |d| {
            d.child(super::recording::priority_mark(14.))
        })
        .when(person.mic != Mic::On, |d| {
            let colour = if person.mic == Mic::ServerMuted {
                theme::DANGER_TEXT
            } else {
                theme::TEXT_3
            };
            d.child(style::off_icon(
                "mic",
                14.,
                theme::colour(colour),
                theme::SUNKEN,
            ))
        })
        .when(person.deafened, |d| {
            d.child(
                Icon::new("volume_off")
                    .size(theme::sp(14.))
                    .color(theme::TEXT_3),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::voice::fixtures;
    use gpui::TestAppContext;

    fn person(id: u64, talking: bool) -> Person {
        Person {
            id,
            name: format!("p{id}"),
            avatar: None,
            talking,
            mic: Mic::On,
            deafened: false,
            recording: false,
            priority: false,
            whispering: false,
        }
    }

    fn ids(rows: &[Person]) -> Vec<u64> {
        rows.iter().map(|p| p.id).collect()
    }

    #[test]
    fn it_lists_your_channel_in_the_channel_lists_order() {
        let mut view = fixtures::overlay_view();
        let all = people(&view);
        // Not eli, who is in another channel, nor fay, who is in none.
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["ana", "ben", "cara", "dana", "gus"]);
        // Ana is heard; ben, this person, is talking himself.
        let talking: Vec<bool> = all.iter().map(|p| p.talking).collect();
        assert_eq!(talking, [true, true, false, false, false]);
        assert_eq!(
            (all[2].mic, all[3].mic, all[4].mic),
            (Mic::Muted, Mic::Muted, Mic::ServerMuted)
        );
        assert!(all[3].deafened && !all[2].deafened);
        assert!(all.iter().all(|p| !p.whispering));
        // Eli whispers from his channel: he is there while he does.
        view.voice.whisper.from = vec![5];
        let all = people(&view);
        let eli = all.iter().find(|p| p.name == "eli").expect("eli");
        assert!(eli.whispering && eli.talking);
        assert_eq!(all.iter().filter(|p| p.whispering).count(), 1);
        view.voice.channel = None;
        assert!(people(&view).is_empty());
    }

    #[test]
    fn only_talking_leaves_out_the_quiet_once_they_have_been_quiet_a_while() {
        let all = || vec![person(1, false), person(2, true), person(3, false)];
        assert_eq!(ids(&rows(all(), false, |_| false, 10).0), [1, 2, 3]);
        assert_eq!(ids(&rows(all(), true, |_| false, 10).0), [2]);
        assert_eq!(ids(&rows(all(), true, |id| id == 3, 10).0), [2, 3]);
        // Whoever records is always there to be seen.
        let recorder = Person {
            recording: true,
            ..person(1, false)
        };
        let some = vec![recorder.clone(), person(2, true), person(3, false)];
        assert_eq!(ids(&rows(some.clone(), true, |_| false, 10).0), [1, 2]);
        let some = [vec![person(5, false)], some].concat();
        assert_eq!(ids(&rows(some, false, |_| false, 2).0), [1, 2]);
        let (nobody, left_out) = rows(vec![person(1, false)], true, |_| false, 10);
        assert!(nobody.is_empty() && left_out == 0);
    }

    #[test]
    fn a_full_channel_keeps_whoever_talks_in_order() {
        let all = |talkers: &[u64]| (1..=6).map(|i| person(i, talkers.contains(&i))).collect();
        let (shown, left_out) = rows(all(&[]), false, |_| false, 3);
        assert_eq!((ids(&shown), left_out), (vec![1, 2, 3], 3));
        let (shown, left_out) = rows(all(&[2, 6]), false, |_| false, 3);
        assert_eq!((ids(&shown), left_out), (vec![1, 2, 6], 3));
        let (shown, left_out) = rows(all(&[2, 3, 4, 5, 6]), false, |_| false, 3);
        assert_eq!((ids(&shown), left_out), (vec![2, 3, 4], 3));
        assert_eq!(rows(all(&[1]), false, |_| false, 6).1, 0);
    }

    #[test]
    fn it_sits_in_each_corner_of_its_screen() {
        // A second screen to the left, so coordinates start below zero.
        let screen = Bounds::new(point(px(-1920.), px(0.)), size(px(1920.), px(1040.)));
        let of = size(px(240.), px(424.));
        let at = |corner| placement(screen, corner, of).origin;
        assert_eq!(at(OverlayCorner::TopLeft), point(px(-1904.), px(16.)));
        assert_eq!(at(OverlayCorner::TopRight), point(px(-256.), px(16.)));
        assert_eq!(at(OverlayCorner::BottomLeft), point(px(-1904.), px(600.)));
        assert_eq!(at(OverlayCorner::BottomRight), point(px(-256.), px(600.)));
        assert_eq!(window_size(OverlaySize::Medium), of);
        assert!(window_size(OverlaySize::Small).height < of.height);
        assert!(window_size(OverlaySize::Large).width > of.width);
        // Too small a screen: its start stays on it.
        let tiny = Bounds::new(point(px(0.), px(0.)), size(px(200.), px(200.)));
        assert_eq!(
            placement(tiny, OverlayCorner::BottomRight, of).origin,
            point(px(0.), px(0.))
        );
    }

    fn overlays(cx: &mut TestAppContext) -> Vec<WindowHandle<OverlayView>> {
        cx.run_until_parked();
        cx.update(|cx| cx.windows().iter().filter_map(|w| w.downcast()).collect())
    }

    #[gpui::test]
    fn it_is_open_only_while_on_and_in_a_channel(cx: &mut TestAppContext) {
        let session = cx.update(|cx| {
            cx.set_global(SupportForTest(Ok(())));
            let session = fixtures::overlay_session(Prefs::default(), cx);
            start(&session, cx);
            session
        });
        assert!(overlays(cx).is_empty());
        // The hotkey turns it on, and off again.
        session.update(cx, |s, cx| s.toggle_overlay(cx));
        assert_eq!(overlays(cx).len(), 1);
        session.update(cx, |s, cx| s.toggle_overlay(cx));
        assert!(overlays(cx).is_empty());
        session.update(cx, |s, cx| s.toggle_overlay(cx));
        let first = overlays(cx)[0];
        // Another corner is another window; opacity isn't.
        session.update(cx, |s, cx| {
            let mut prefs = s.overlay;
            prefs.opacity = 50;
            s.set_overlay(prefs, cx);
        });
        assert_eq!(overlays(cx), [first]);
        session.update(cx, |s, cx| {
            let mut prefs = s.overlay;
            prefs.corner = OverlayCorner::BottomRight;
            s.set_overlay(prefs, cx);
        });
        let moved = overlays(cx);
        assert!(moved.len() == 1 && moved[0] != first);
        // Leaving the channel closes it; coming back opens it.
        let channel = |channel: Option<&str>, cx: &mut TestAppContext| {
            let channel = channel.map(str::to_owned);
            session.update(cx, |s, cx| {
                let view = s.live.as_mut().and_then(|l| l.view.as_mut());
                view.expect("a view").voice.channel = channel;
                cx.notify();
            });
        };
        channel(None, cx);
        assert!(overlays(cx).is_empty());
        channel(Some("lobby"), cx);
        assert_eq!(overlays(cx).len(), 1);
    }

    #[gpui::test]
    fn it_goes_with_the_apps_window_and_never_keeps_the_app_running(cx: &mut TestAppContext) {
        let main = cx.add_window(|_, _| gpui::EmptyView);
        let other = cx.add_window(|_, _| gpui::EmptyView);
        // What main.rs does as windows close.
        let alone = std::rc::Rc::new(std::cell::Cell::new(false));
        let session = cx.update(|cx| {
            let alone = alone.clone();
            cx.on_window_closed(move |cx, _| alone.set(window_closed(Some(main.into()), cx)))
                .detach();
            cx.set_global(SupportForTest(Ok(())));
            let on = Prefs {
                on: true,
                ..Default::default()
            };
            let session = fixtures::overlay_session(on, cx);
            start(&session, cx);
            session
        });
        assert_eq!(overlays(cx).len(), 1);
        let close = |window: WindowHandle<gpui::EmptyView>, cx: &mut TestAppContext| {
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
        };
        // Another window closing (picture-in-picture) leaves it.
        close(other, cx);
        assert_eq!(overlays(cx).len(), 1);
        assert!(!alone.get());
        close(main, cx);
        assert!(alone.get());
        assert!(overlays(cx).is_empty());
        session.update(cx, |_, cx| cx.notify());
        assert!(overlays(cx).is_empty());
    }

    #[gpui::test]
    fn turned_off_before_its_window_opened_it_stays_closed(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(SupportForTest(Ok(())));
            let on = Prefs {
                on: true,
                ..Default::default()
            };
            let session = fixtures::overlay_session(on, cx);
            start(&session, cx);
            session.update(cx, |s, cx| s.set_overlay(Prefs::default(), cx));
        });
        assert!(overlays(cx).is_empty());
    }

    #[gpui::test]
    fn where_it_cant_show_nothing_opens_and_settings_say_why(cx: &mut TestAppContext) {
        let session = cx.update(|cx| {
            cx.set_global(SupportForTest(Err("Not here.")));
            let on = Prefs {
                on: true,
                ..Default::default()
            };
            let session = fixtures::overlay_session(on, cx);
            start(&session, cx);
            session
        });
        assert!(overlays(cx).is_empty());
        assert_eq!(cx.update(|cx| problem(cx)), Some("Not here."));
        // The hotkey says so too, and leaves the setting alone.
        session.update(cx, |s, cx| s.toggle_overlay(cx));
        assert!(session.read_with(cx, |s, _| s.overlay.on));
        assert!(cx.update(|cx| toast::showing(cx)).is_some());
    }

    #[gpui::test]
    fn someone_who_stops_talking_lingers_a_second(cx: &mut TestAppContext) {
        let prefs = Prefs {
            only_talking: true,
            ..Default::default()
        };
        let session = cx.update(|cx| fixtures::overlay_session(prefs, cx));
        let view = cx.update(|cx| cx.new(|cx| OverlayView::new(session.clone(), true, cx)));
        let shown = |cx: &mut TestAppContext| view.read_with(cx, |v, _| ids(&v.rows));
        assert_eq!(shown(cx), [fixtures::ANA, fixtures::BEN]);
        session.update(cx, |s, cx| {
            let voice = &mut s.live.as_mut().unwrap().view.as_mut().unwrap().voice;
            voice.speaking.clear();
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(shown(cx), [fixtures::ANA, fixtures::BEN]);
        view.update(cx, |v, cx| {
            let past = Instant::now().checked_sub(LINGER).expect("a past");
            v.heard.insert(fixtures::ANA, past);
            v.refresh(cx);
        });
        assert_eq!(shown(cx), [fixtures::BEN]);
    }
}
