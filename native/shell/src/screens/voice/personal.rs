//! The personal player: a link from the chat, played with Play for this
//! person alone. It is a pane above the chat like a screen share or Watch
//! together, in the provider's own player (`player.rs`), but follows nobody:
//! nothing of it goes to the voice server, so it works on every server and
//! in text channels.
//!
//! There is one player. Play on another link replaces what plays, joining
//! Watch together closes it, and so do leaving the server and closing the
//! window to the tray.

use super::{
    model::{self, Remedy},
    pane::{self, Others, Pane, SmallTile, Swap, Video},
    player::{self, Owner, Web, embedded, raise_token},
    session::VoiceSession,
    together::{self, clock},
};
use crate::{
    theme,
    ui::{Button, IconButton, slider::Slider},
};
use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ScrollHandle, SharedString, Subscription,
    Window, div, prelude::*,
};
use invid_core::watch::Media;
use invid_watch::{Can, Command as Play, Event, Load};
use std::time::{Duration, Instant};

/// The height of the small tile's player, as Watch together's.
const SMALL_PLAYER: f32 = 200.;

/// How long after a change of this app's what the player tells may still be
/// from before it.
const SETTLING: Duration = Duration::from_millis(1200);

/// Where the player last said it was.
#[derive(Clone, Copy, Debug)]
struct Heard {
    ms: u64,
    duration: u64,
    at: Instant,
}

/// What plays, and what is known of it.
struct Now {
    media: Media,
    title: SharedString,
    /// The player has it.
    loaded: bool,
    /// The player has it up. Before that it says it isn't playing.
    ready: bool,
    can: Can,
    playing: bool,
    buffering: bool,
    ended: bool,
    heard: Option<Heard>,
    /// When this app last told the player to do something.
    asked: Instant,
    /// The player's box is too small for this provider: it is stopped and
    /// hidden until there is room.
    cramped: bool,
    /// The player's error code: it doesn't play here.
    error: Option<String>,
}

impl Now {
    /// Where playback is, or none from a player that doesn't tell.
    fn position(&self) -> Option<u64> {
        let heard = self.heard?;
        let on = if self.playing && !self.buffering && !self.cramped {
            heard.at.elapsed().as_millis() as u64
        } else {
            0
        };
        let at = heard.ms + on;
        Some(if heard.duration > 0 {
            at.min(heard.duration)
        } else {
            at
        })
    }

    /// What the player says of itself, unless it may be from before this
    /// app's last change.
    fn told(&mut self, playing: bool, buffering: bool, place: Option<(u64, u64)>) {
        if !self.ready || self.cramped || self.asked.elapsed() < SETTLING {
            return;
        }
        // Played again from its end in the player itself.
        self.ended &= !playing;
        self.playing = playing;
        self.buffering = buffering;
        if let Some((ms, duration)) = place {
            self.heard = Some(Heard {
                ms,
                duration,
                at: Instant::now(),
            });
        }
    }
}

pub struct Personal {
    session: Entity<VoiceSession>,
    web: Web,
    now: Option<Now>,
    /// The server whose chat the link was in.
    server: Option<String>,
    _subscriptions: [Subscription; 2],
}

impl Personal {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.observe(&session, |this: &mut Self, _, cx| this.follow(cx)),
            cx.observe_global::<crate::state::ClosedToTray>(|this, cx| this.close(cx)),
        ];
        Self {
            session,
            web: Web::new(model::PLAY_NEEDS_WEBVIEW2),
            now: None,
            server: None,
            _subscriptions: subscriptions,
        }
    }

    /// Whether it has something, playing or not.
    pub fn is_open(&self) -> bool {
        self.now.is_some()
    }

    /// Closes it when the server was left, or Watch together was joined. A
    /// server that can't be reached for a moment changes nothing.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.now.is_none() {
            return;
        }
        let session = self.session.read(cx);
        let left = session.live.is_none() || session.live_address() != self.server;
        if left || session.connected_view().is_some_and(together::watching) {
            self.close(cx);
        }
    }

    /// Plays `media`, in place of anything it had. `title` is the link's as
    /// far as the chat knows it; without one the provider is asked.
    pub fn play(&mut self, media: Media, title: Option<String>, cx: &mut Context<Self>) {
        self.server = self.session.read(cx).live_address();
        if title.is_none() {
            self.read_title(media.clone(), cx);
        }
        let title = title.unwrap_or_else(|| media.short_url().to_owned());
        self.now = Some(Now {
            media,
            title: title.into(),
            loaded: false,
            ready: false,
            can: Can::default(),
            playing: true,
            buffering: false,
            ended: false,
            heard: None,
            asked: Instant::now(),
            cramped: false,
            error: None,
        });
        self.web.dismissed = false;
        self.web.unavailable = None;
        if self.web.running() {
            self.web.run(Play::Title(self.window_title()));
        }
        self.load(cx);
        cx.notify();
    }

    fn read_title(&self, media: Media, cx: &mut Context<Self>) {
        let title = self.session.read(cx).media_title(media.clone());
        cx.spawn(async move |this, cx| {
            let Some(title) = title.await else { return };
            let _ = this.update(cx, |this, cx| {
                if let Some(now) = this.now.as_mut().filter(|n| n.media == media) {
                    now.title = title.into();
                    this.web.run(Play::Title(this.window_title()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Linux: the player window's title.
    fn window_title(&self) -> String {
        (self.now.as_ref()).map_or_else(String::new, |now| format!("{} · Invid", now.title))
    }

    /// Gives the player what is to play, from where it was; starts the
    /// player first if there is none.
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.now.is_none() {
            return;
        }
        if !self.web.running() {
            if self.web.may_start() {
                player::start(self, self.window_title(), cx);
            }
            return;
        }
        let Some(now) = (self.now.as_mut()).filter(|now| self.web.page_up && !now.cramped) else {
            return;
        };
        now.loaded = true;
        now.ready = false;
        now.asked = Instant::now();
        self.web.run(Play::Load(Load {
            provider: now.media.provider.key().into(),
            media_id: now.media.media_id.clone(),
            url: now.media.url.clone(),
            start_ms: now.position().unwrap_or(0),
            playing: now.playing,
        }));
        self.web.run(Play::Volume(self.web.heard_volume()));
    }

    /// Close: the player goes.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.web.end();
        // Its pane goes with it, so nothing on screen would leave full
        // screen: from the tray or a server that was left, neither would
        // the panes.
        player::leave_full_later(self, cx);
        if self.now.take().is_some() {
            cx.notify();
        }
    }

    /// Filling the window.
    pub fn full(&self) -> bool {
        self.web.full.on()
    }

    /// Back above the chat, and the window as it was before.
    pub fn leave_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        player::leave_full(self, window, cx);
    }

    /// The least height of the player's box, in logical pixels, where its
    /// provider asks for more than most.
    pub fn least_height(&self) -> f32 {
        (self.now.as_ref())
            .and_then(|now| player::needs(now.media.provider.key()))
            .map_or(0., |(_, height)| height)
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.now.as_mut() else { return };
        let at = if std::mem::take(&mut now.ended) {
            0
        } else {
            now.position().unwrap_or(0)
        };
        now.playing = !now.playing;
        self.moved(at);
        let playing = self.now.as_ref().is_some_and(|n| n.playing);
        self.web.run(if playing {
            Play::Play(at)
        } else {
            Play::Pause(at)
        });
        cx.notify();
    }

    fn seek(&mut self, ms: u64, cx: &mut Context<Self>) {
        if let Some(now) = self.now.as_mut() {
            now.ended = false;
        }
        self.moved(ms);
        self.web.run(Play::Seek(ms));
        cx.notify();
    }

    /// This app is telling the player to be at `ms`.
    fn moved(&mut self, ms: u64) {
        let Some(now) = self.now.as_mut() else { return };
        now.asked = Instant::now();
        if let Some(heard) = now.heard.as_mut() {
            heard.ms = ms;
            heard.at = Instant::now();
        }
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let slider = self.now.as_ref().is_some_and(|now| now.can.volume);
        if !slider && self.web.volume == 0 {
            // Turned down to nothing for another player, without a slider
            // to turn it up on this one.
            self.web.change_volume(100);
        } else {
            self.web.change_mute();
        }
        cx.notify();
    }

    /// Show player, or Try again.
    fn show_player(&mut self, token: Option<String>, cx: &mut Context<Self>) {
        let running = self.web.show(token);
        let failed = (self.now.as_mut()).is_some_and(|now| now.error.take().is_some());
        if !running || failed {
            self.load(cx);
        }
        cx.notify();
    }

    /// Why there is no video to show, if there is none.
    fn cant_play(&self) -> Option<model::CantPlay> {
        let now = self.now.as_ref()?;
        model::personal_cant_play(
            self.web.unavailable.as_deref(),
            now.error.as_deref(),
            now.cramped.then(|| now.media.provider.label()),
        )
    }

    /// The player has a window of its own, so its pane holds only the box
    /// that says so.
    pub fn in_own_window(&self) -> bool {
        !embedded() && self.is_open() && self.cant_play().is_none()
    }

    /// Readies the player's place for a frame, before anything is drawn.
    pub fn prepare(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.web.prepare(window) {
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = this.update(cx, |t, cx| t.load(cx));
            });
        }
    }

    /// Its pane, `width` wide inside, in 100% pixels, with `others` in its
    /// side column.
    pub fn pane(&mut self, mut others: Others, width: f32, cx: &mut Context<Self>) -> Option<Pane> {
        let now = self.now.as_ref()?;
        let title = now.title.clone();
        let service = now.media.provider.label();
        let part = if now.media.preview_only() {
            " preview"
        } else {
            ""
        };
        let subtitle = format!("{service}{part} · Only for you");
        // The whole of it is at the service.
        let whole = now.media.preview_only().then(|| now.media.url.clone());
        let mut video = self.player_area(false, cx);
        let buttons = [others.button.take(), others.chat.take()];
        let side = others.side(None, &ScrollHandle::new());
        if matches!(side, Some((pane::Side::Instead, _))) {
            // Nothing is laid out for the web view to follow, so it hides;
            // it is kept, and its sound carries on.
            video = Video::Frame(div().into_any_element());
        }
        let controls = self.controls(width, buttons, cx);
        let mut pane = Pane::new(
            "personal-player",
            "Player",
            "play_arrow",
            title,
            subtitle,
            video,
        )
        .side(side)
        .controls(controls)
        .full(self.full());
        if let Some(url) = whole {
            let label = format!("Open in {service}");
            pane = pane.action(
                div().debug_selector(|| "personal-open".into()).child(
                    Button::new("personal-open", label)
                        .small()
                        .icon("open_in_new")
                        .icon_size(theme::sp(16.))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                ),
            );
        }
        Some(
            pane.action(
                div().debug_selector(|| "personal-close".into()).child(
                    Button::new("personal-close", "Close")
                        .small()
                        .title("Close the player")
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                ),
            ),
        )
    }

    /// It as a small tile, as Watch together's is.
    pub fn small_tile(&mut self, swap: Swap, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = self.now.as_ref()?;
        let (name, tip) = (now.media.provider.label(), now.title.clone());
        let mutes = now.can.mute;
        let (video, extra) = if embedded() || self.cant_play().is_some() {
            let (Video::Frame(player) | Video::Note(player)) = self.player_area(true, cx);
            (Some((SMALL_PLAYER, player)), None)
        } else {
            let show = IconButton::new("tile-show-personal", "open_in_new", "Show player")
                .icon_size(theme::sp(18.))
                .on_click(
                    cx.listener(|this, _, window, cx| this.show_player(raise_token(window), cx)),
                );
            (None, Some(show.into_any_element()))
        };
        let tile = SmallTile {
            key: "personal".into(),
            icon: "play_arrow",
            name: name.into(),
            tip: Some(tip),
            video,
            extra,
            muted: self.web.muted,
            swap,
            on_mute: mutes.then(|| -> pane::Press {
                Box::new(cx.listener(|this, _, _, cx| this.toggle_mute(cx)))
            }),
            leave: "Close the player".into(),
            on_leave: Box::new(cx.listener(|this, _, _, cx| this.close(cx))),
        };
        Some(tile.build())
    }

    fn player_area(&mut self, small: bool, cx: &mut Context<Self>) -> Video {
        let show = cx
            .listener(|this, _, window: &mut Window, cx| this.show_player(raise_token(window), cx));
        let provider = (self.now.as_ref()).map_or("", |now| now.media.provider.key());
        let video = if let Some(state) = self.cant_play() {
            let button = (state.remedy == Some(Remedy::TryAgain)).then(|| {
                pane::remedy_button(
                    "personal-retry",
                    Remedy::TryAgain,
                    "Try again to play it",
                    show,
                )
            });
            Video::Frame(pane::notice(&state, small, button))
        } else {
            self.web.place(small, "personal-show", show)
        };
        player::measured(video, provider, cx)
    }

    /// The controls row: only what this provider's player lets the app do.
    /// The rest the person does in the player itself.
    fn controls(
        &self,
        width: f32,
        buttons: [Option<AnyElement>; 2],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(now) = self.now.as_ref() else {
            return Vec::new();
        };
        // None while there is no player to tell, or it couldn't load this.
        let works = self.web.running() && self.cant_play().is_none();
        let can = if works { now.can } else { Can::default() };
        let mut controls = Vec::new();
        if can.play {
            let (icon, label) = if now.playing {
                ("pause", "Pause")
            } else {
                ("play_arrow", "Play")
            };
            controls.push(
                div()
                    .flex_none()
                    .debug_selector(|| "personal-play".into())
                    .child(
                        IconButton::new("personal-play", icon, label)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
                    )
                    .into_any_element(),
            );
        }
        let duration = now.heard.map_or(0, |h| h.duration);
        let position = now.position().unwrap_or(0);
        if can.time {
            // Live streams and items still loading have no length to seek in.
            let (at, end) = if duration == 0 {
                (0., 1.)
            } else {
                (position as f32 / 1000., duration as f32 / 1000.)
            };
            let this = cx.entity().downgrade();
            let seek = Slider::new("personal-seek", at, 0., end)
                .label("Position")
                .disabled(!can.seek || duration == 0)
                .on_change(move |seconds, _, cx| {
                    let _ = this.update(cx, |t, cx| t.seek((seconds * 1000.) as u64, cx));
                });
            controls.push(
                div()
                    .debug_selector(|| "personal-seek".into())
                    .flex_1()
                    .min_w(theme::sp(if width < model::SLIDER_FROM {
                        20.
                    } else {
                        40.
                    }))
                    .child(seek)
                    .into_any_element(),
            );
            if width >= model::TIME_FROM {
                let end = if duration == 0 {
                    "–".into()
                } else {
                    clock(duration)
                };
                controls
                    .push(pane::words(format!("{} / {end}", clock(position))).into_any_element());
            }
        } else {
            // Why there is little or nothing to press here.
            let words = if !now.ready || !works {
                ""
            } else if can.play {
                "Live"
            } else {
                "Use the player's own controls"
            };
            controls.push(pane::words(words).flex_1().into_any_element());
        }
        if can.mute {
            let (toggled, changed) = (cx.entity().downgrade(), cx.entity().downgrade());
            controls.push(
                div()
                    .flex_none()
                    .debug_selector(|| "personal-volume".into())
                    .child(
                        pane::Volume::new(
                            "personal-volume",
                            self.web.muted,
                            self.web.volume as f32,
                            100.,
                        )
                        .slider(can.volume && width >= model::SLIDER_FROM)
                        .on_toggle(move |_, cx| {
                            let _ = toggled.update(cx, |t, cx| t.toggle_mute(cx));
                        })
                        .on_change(move |value, _, cx| {
                            let _ = changed.update(cx, |t, cx| {
                                t.web.change_volume(value.round() as u8);
                                cx.notify();
                            });
                        }),
                    )
                    .into_any_element(),
            );
        }
        controls.extend(buttons.into_iter().flatten());
        controls.extend(player::full_button("personal-full", self.full(), cx));
        controls
    }

    /// As if the player had said what it can do and where it is, or an
    /// error, for previews.
    #[cfg(any(test, feature = "preview"))]
    pub fn heard_for_preview(
        &mut self,
        can: Can,
        place: Option<(u64, u64)>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if let Some(now) = self.now.as_mut() {
            now.can = can;
            now.ready = true;
            now.playing = false;
            now.heard = place.map(|(ms, duration)| Heard {
                ms,
                duration,
                at: Instant::now(),
            });
            now.error = error.map(Into::into);
        }
        cx.notify();
    }
}

impl Owner for Personal {
    fn web(&mut self) -> &mut Web {
        &mut self.web
    }

    fn heard(&mut self, event: Event, cx: &mut Context<Self>) {
        if event == Event::Loaded {
            self.web.page_up = true;
            self.load(cx);
            return;
        }
        if let Event::Closed(why) = &event {
            let why = why.as_deref();
            (self.web).closed(why.map(|why| player::couldnt_start("The player", why)));
        }
        // What a player says before it has this link is of the one before.
        let Some(now) = self.now.as_mut().filter(|now| now.loaded) else {
            cx.notify();
            return;
        };
        match event {
            // Stopped by this app for want of room, not by the person.
            Event::UserPlay(_) | Event::UserPause(_) if now.cramped => {}
            Event::Can(can) => now.can = can,
            Event::Ready => {
                now.ready = true;
                now.asked = Instant::now();
            }
            Event::Time {
                ms,
                playing,
                buffering,
                duration,
            } => now.told(playing, buffering, Some((ms, duration))),
            Event::State { playing, buffering } => now.told(playing, buffering, None),
            Event::UserPlay(_) => {
                now.playing = true;
                now.ended = false;
            }
            Event::UserPause(_) => now.playing = false,
            Event::Ended => {
                now.playing = false;
                now.ended = true;
            }
            Event::Error(code) => {
                now.error = Some(code);
            }
            Event::Closed(_) => now.loaded = false,
            Event::Loaded | Event::Rates(_) | Event::UserSeek(_) => {}
        }
        cx.notify();
    }

    fn showing(&self, cx: &App) -> bool {
        // While its server isn't the one on screen, or can't be reached,
        // its pane isn't drawn.
        self.is_open() && self.session.read(cx).connected_view().is_some()
    }

    /// A player that takes no commands is emptied, and loads again.
    fn cramp(&mut self, cramped: bool, cx: &mut Context<Self>) {
        let Some(now) = self.now.as_mut().filter(|now| now.cramped != cramped) else {
            return;
        };
        let at = now.position().unwrap_or(0);
        now.cramped = cramped;
        if now.loaded && now.can.play {
            if now.playing {
                self.moved(at);
                self.web.run(if cramped {
                    Play::Pause(at)
                } else {
                    Play::Play(at)
                });
            }
        } else if cramped {
            now.loaded = false;
            now.ready = false;
            self.web.run(Play::Stop(true));
        } else {
            self.load(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        fixtures::BEN,
        model::Live,
        panes::Panes,
        player::Player,
        together::tests::{EMBEDDED, click, frame, open_panes, widen},
    };
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, px, size};
    use invid_core::watch::parse;

    const LIVE: &str = "https://www.twitch.tv/some_body";
    const VIDEO: &str = "https://youtu.be/M7lc1UVf-VE";
    const CLIP: &str = "https://clips.twitch.tv/BoldOtter";

    const ALL: Can = Can {
        play: true,
        seek: true,
        time: true,
        volume: true,
        mute: true,
    };

    fn play(panes: &Entity<Panes>, link: &str, cx: &mut VisualTestContext) {
        let media = parse(link).unwrap();
        panes.update(cx, |p, cx| p.play(media, Some("A title".into()), cx));
        frame(cx);
    }

    /// The player with `link` open in a wide pane as on Windows, its page
    /// up and `can` told.
    fn playing<'a>(
        link: &str,
        can: Can,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<Panes>,
        Entity<Personal>,
        Entity<VoiceSession>,
        &'a mut VisualTestContext,
    ) {
        EMBEDDED.set(true);
        let (panes, session, cx) = open_panes("voice-server", cx);
        let personal = panes.read_with(cx, |p, _| p.personal.clone());
        play(&panes, link, cx);
        widen(948., cx);
        for event in [Event::Loaded, Event::Can(can), Event::Ready] {
            tell(&personal, event, cx);
        }
        (panes, personal, session, cx)
    }

    fn tell(personal: &Entity<Personal>, event: Event, cx: &mut VisualTestContext) {
        personal.update(cx, |p, cx| p.heard(event, cx));
        frame(cx);
    }

    /// As if this app's last change were long ago.
    fn settle(personal: &Entity<Personal>, cx: &mut VisualTestContext) {
        personal.update(cx, |p, _| {
            p.now.as_mut().unwrap().asked = Instant::now() - SETTLING;
        });
    }

    fn told(personal: &Entity<Personal>, cx: &mut VisualTestContext) -> Vec<Play> {
        personal.read_with(cx, |p, _| match p.web.player.borrow().as_ref() {
            Some(Player::Recorded(sent)) => sent.clone(),
            _ => panic!("no player"),
        })
    }

    fn shown(cx: &mut VisualTestContext) -> [bool; 3] {
        ["personal-play", "personal-seek", "personal-volume"]
            .map(|at| cx.debug_bounds(at).is_some())
    }

    fn time(ms: u64, playing: bool) -> Event {
        Event::Time {
            ms,
            playing,
            buffering: false,
            duration: 60_000,
        }
    }

    #[gpui::test]
    fn the_link_goes_to_the_player_once_its_page_is_up(cx: &mut TestAppContext) {
        let (_, personal, _, cx) = playing(LIVE, ALL, cx);
        assert_eq!(
            told(&personal, cx),
            [
                Play::Load(Load {
                    provider: "twitch".into(),
                    media_id: "channel/some_body".into(),
                    url: LIVE.into(),
                    start_ms: 0,
                    playing: true,
                }),
                Play::Volume(100),
            ]
        );
        // Its box has a place for the web view.
        let area = personal.read_with(cx, |p, _| *p.web.area.borrow());
        assert_eq!(area.expect("the video").size.width, px(948.));
    }

    #[gpui::test]
    fn only_what_the_player_can_do_has_a_control(cx: &mut TestAppContext) {
        let (_, personal, _, cx) = playing(CLIP, Can::default(), cx);
        assert_eq!(shown(cx), [false, false, false]);
        let live = Can {
            seek: false,
            time: false,
            ..ALL
        };
        tell(&personal, Event::Can(live), cx);
        assert_eq!(shown(cx), [true, false, true]);
        tell(&personal, Event::Can(ALL), cx);
        assert_eq!(shown(cx), [true, true, true]);
    }

    #[gpui::test]
    fn play_pause_and_seek_go_to_the_player(cx: &mut TestAppContext) {
        let (_, personal, _, cx) = playing(VIDEO, ALL, cx);
        let is_playing = |cx: &mut VisualTestContext| {
            personal.read_with(cx, |p, _| p.now.as_ref().unwrap().playing)
        };
        // Starting up, it isn't playing yet: that isn't a pause.
        tell(&personal, time(0, false), cx);
        assert!(is_playing(cx));
        settle(&personal, cx);
        tell(&personal, time(20_000, false), cx);
        assert!(!is_playing(cx));
        click("personal-play", cx);
        assert_eq!(told(&personal, cx).last(), Some(&Play::Play(20_000)));
        assert!(is_playing(cx));
        // What it said just before the press doesn't undo it.
        tell(&personal, time(20_000, false), cx);
        assert!(is_playing(cx));
        personal.update(cx, |p, cx| p.seek(5_000, cx));
        assert_eq!(told(&personal, cx).last(), Some(&Play::Seek(5_000)));
        // Ended: Play starts it again.
        tell(&personal, Event::Ended, cx);
        assert!(!is_playing(cx));
        click("personal-play", cx);
        assert_eq!(told(&personal, cx).last(), Some(&Play::Play(0)));
        personal.update(cx, |p, cx| p.toggle_mute(cx));
        assert_eq!(told(&personal, cx).last(), Some(&Play::Volume(0)));
    }

    #[gpui::test]
    fn play_on_another_link_replaces_it_in_the_same_player(cx: &mut TestAppContext) {
        let (panes, personal, _, cx) = playing(LIVE, ALL, cx);
        tell(&personal, Event::Error("load".into()), cx);
        assert!(cx.debug_bounds("pane-notice").is_some());
        play(&panes, VIDEO, cx);
        assert!(cx.debug_bounds("pane-notice").is_none());
        let sent = told(&personal, cx);
        assert_eq!(sent[2], Play::Title("A title · Invid".into()));
        assert!(matches!(&sent[3], Play::Load(l) if l.provider == "youtube"));
    }

    #[gpui::test]
    fn an_error_is_said_and_tried_again(cx: &mut TestAppContext) {
        let (_, personal, _, cx) = playing(VIDEO, ALL, cx);
        settle(&personal, cx);
        tell(&personal, time(30_000, false), cx);
        tell(&personal, Event::Error("unreachable".into()), cx);
        // No place for the web view, which would cover the words.
        assert!(personal.read_with(cx, |p, _| p.web.area.borrow().is_none()));
        assert_eq!(shown(cx), [false; 3]);
        click("personal-retry", cx);
        assert!(cx.debug_bounds("pane-notice").is_none());
        // From where it was.
        let sent = told(&personal, cx);
        assert!(matches!(&sent[sent.len() - 2], Play::Load(l) if l.start_ms == 30_000));
    }

    #[gpui::test]
    fn a_closed_window_offers_show_player(cx: &mut TestAppContext) {
        let (_, personal, _, cx) = playing(VIDEO, ALL, cx);
        EMBEDDED.set(false);
        if embedded() {
            return;
        }
        frame(cx);
        assert!(personal.read_with(cx, |p, _| p.in_own_window()));
        tell(&personal, Event::Closed(None), cx);
        assert!(personal.read_with(cx, |p, _| p.is_open() && !p.web.running()));
        assert_eq!(shown(cx), [false; 3]);
        personal.update(cx, |p, cx| p.show_player(None, cx));
        assert!(personal.read_with(cx, |p, _| p.web.running()));
        // One that couldn't start says why.
        tell(&personal, Event::Closed(Some("no display".into())), cx);
        assert_eq!(
            personal
                .read_with(cx, |p, _| p.web.unavailable.clone())
                .as_deref(),
            Some("The player couldn't start: no display")
        );
        assert!(cx.debug_bounds("personal-retry").is_some());
    }

    #[gpui::test]
    fn it_is_a_small_tile_beside_a_share(cx: &mut TestAppContext) {
        EMBEDDED.set(true);
        let (panes, _, cx) = open_panes("both-share-large", cx);
        // Watch together left, ben's share still open.
        let personal = panes.read_with(cx, |p, _| p.personal.clone());
        let session = personal.read_with(cx, |p, _| p.session.clone());
        session.update(cx, |s, cx| {
            let view = s.live.as_mut().unwrap().view.as_mut().unwrap();
            view.voice.watch.session = None;
            cx.notify();
        });
        frame(cx);
        play(&panes, VIDEO, cx);
        widen(948., cx);
        assert!(cx.debug_bounds("personal-close").is_some());
        assert!(cx.debug_bounds("tile-share-2").is_some());
        click("tile-swap-share-2", cx);
        let tile = cx.debug_bounds("tile-personal").expect("the small one");
        assert_eq!(tile.size, size(px(300.), px(238.)));
        // Until the player says it can be muted: no button for it.
        assert!(cx.debug_bounds("tile-mute-personal").is_none());
        for event in [Event::Loaded, Event::Can(ALL)] {
            tell(&personal, event, cx);
        }
        click("tile-mute-personal", cx);
        assert_eq!(told(&personal, cx).last(), Some(&Play::Volume(0)));
        click("tile-swap-personal", cx);
        assert!(cx.debug_bounds("personal-close").is_some());
        click("tile-swap-share-2", cx);
        click("tile-leave-personal", cx);
        assert!(personal.read_with(cx, |p, _| !p.is_open() && !p.web.running()));
        panes.update(cx, |p, cx| p.open(Live::Share(BEN), cx));
    }

    #[gpui::test]
    fn twitch_waits_while_its_box_is_too_small(cx: &mut TestAppContext) {
        let (_, personal, _, cx) = playing(LIVE, ALL, cx);
        let last = |cx: &mut VisualTestContext| told(&personal, cx).last().cloned();
        // The pane gives it the height, so only a narrow one is too small.
        let window = |width: f32, cx: &mut VisualTestContext| {
            cx.simulate_resize(size(px(width), px(800.)));
            frame(cx);
            frame(cx);
        };
        assert!(personal.read_with(cx, |p, _| !p.now.as_ref().unwrap().cramped));
        window(420., cx);
        assert_eq!(last(cx), Some(Play::Pause(0)));
        assert!(cx.debug_bounds("pane-notice").is_some());
        assert!(cx.debug_bounds("personal-retry").is_none());
        assert_eq!(shown(cx), [false; 3]);
        // The pause is the app's: it goes on by itself.
        tell(&personal, Event::UserPause(0), cx);
        window(1280., cx);
        assert_eq!(last(cx), Some(Play::Play(0)));
        assert!(cx.debug_bounds("pane-notice").is_none());
        // A clip can't be paused: it goes, and comes back.
        tell(&personal, Event::Can(Can::default()), cx);
        window(420., cx);
        assert_eq!(last(cx), Some(Play::Stop(true)));
        window(1280., cx);
        let sent = told(&personal, cx);
        assert!(matches!(&sent[sent.len() - 2], Play::Load(l) if l.playing));
    }

    #[gpui::test]
    fn it_fills_the_window_and_leaves_it(cx: &mut TestAppContext) {
        let (panes, personal, _, cx) = playing(LIVE, ALL, cx);
        let full = |cx: &mut VisualTestContext| personal.read_with(cx, |p, _| p.full());
        let shown = |cx: &mut VisualTestContext| {
            frame(cx);
            personal.read_with(cx, |p, _| p.web.area.borrow().unwrap().size)
        };
        let before = shown(cx);
        let count = told(&personal, cx).len();
        click("personal-full", cx);
        assert!(full(cx) && panes.read_with(cx, |p, cx| p.covered(cx)));
        assert!(shown(cx).height > before.height);
        // Its own layer doesn't hide the player.
        cx.update(|window, cx| {
            let own = personal.read(cx).web.full.layer();
            assert!(!crate::ui::layers::others_open(window, cx, own));
        });
        cx.update(|window, cx| assert!(crate::ui::layers::escape(window, cx)));
        assert!(!full(cx));
        assert_eq!(shown(cx), before);
        click("personal-full", cx);
        click("personal-full", cx);
        assert!(!full(cx));
        // The player was told nothing of it.
        assert_eq!(told(&personal, cx).len(), count);
        // Closed while full, as to the tray, it takes full screen with it.
        click("personal-full", cx);
        cx.update(|_, cx| cx.set_global(crate::state::ClosedToTray));
        frame(cx);
        assert!(personal.read_with(cx, |p, _| !p.is_open() && !p.full()));
        cx.update(|window, cx| {
            assert!(!window.is_fullscreen());
            assert!(!crate::ui::layers::others_open(window, cx, None));
        });
    }

    #[gpui::test]
    fn a_spotify_preview_opens_whole_in_spotify(cx: &mut TestAppContext) {
        let link = "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC";
        let can = Can {
            volume: false,
            ..ALL
        };
        let (panes, personal, _, cx) = playing(link, can, cx);
        assert_eq!(shown(cx), [true, true, true]);
        // Volume at 0 from another player, and no slider here: the button
        // still brings the sound back.
        personal.update(cx, |p, cx| {
            p.web.change_volume(0);
            p.toggle_mute(cx);
        });
        assert_eq!(told(&personal, cx).last(), Some(&Play::Volume(100)));
        click("personal-open", cx);
        assert_eq!(cx.opened_url().as_deref(), Some(link));
        play(&panes, VIDEO, cx);
        assert!(cx.debug_bounds("personal-open").is_none());
    }

    #[gpui::test]
    fn leaving_the_server_or_closing_to_the_tray_ends_it(cx: &mut TestAppContext) {
        use super::super::model::Phase;
        let (panes, personal, session, cx) = playing(VIDEO, ALL, cx);
        cx.update(|_, cx| cx.set_global(crate::state::ClosedToTray));
        frame(cx);
        assert!(personal.read_with(cx, |p, _| !p.is_open() && !p.web.running()));
        play(&panes, VIDEO, cx);
        // Won back after a moment: it plays on.
        session.update(cx, |s, cx| {
            s.live.as_mut().unwrap().phase = Some(Phase::Reconnecting(Default::default()));
            cx.notify();
        });
        frame(cx);
        assert!(personal.read_with(cx, |p, cx| p.is_open() && !p.showing(cx)));
        session.update(cx, |s, cx| {
            s.live = None;
            cx.notify();
        });
        frame(cx);
        assert!(personal.read_with(cx, |p, _| !p.is_open() && !p.web.running()));
    }
}
