//! The personal player: a link from the chat, played with Play for this
//! person alone, in the provider's own player (`player.rs`). It plays
//! inside its message, where the card's picture was, with the provider's
//! own controls. It follows nobody and nothing of it goes to the voice
//! server, so it works on every server and in text channels.
//!
//! The chat's list drops a message that scrolls away, so the player isn't
//! the message's: the chat keeps this one, which knows the message it plays
//! in, and draws it there while that message is on screen. Out of sight it
//! plays on, and the chat shows a bar for it ([`Personal::out_of_sight`]).
//!
//! There is one player. Play on another link replaces what plays. Joining
//! Watch together closes it, and so do another channel, leaving the server
//! and closing the window to the tray.

use super::{
    model::{self, Remedy},
    pane::{self, Pane, Video},
    player::{self, Owner, Web, raise_token},
    session::VoiceSession,
    together,
};
use crate::{
    theme,
    ui::{
        Button, IconButton,
        toast::{self, Toast},
    },
};
use gpui::{
    AnyElement, Context, Entity, IntoElement, SharedString, Subscription, Task, Window, canvas,
    div, prelude::*, px,
};
use invid_core::watch::{Media, Provider};
use invid_watch::{Can, Command as Play, Event, Load};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

/// How long after a change of this app's what the player tells may still be
/// from before it.
const SETTLING: Duration = Duration::from_millis(1200);

/// How long YouTube's video may be out of sight before it is paused.
const UNSEEN: Duration = Duration::from_millis(1000);

/// The least height of the box while it says why it can't play, at 100%.
const REASON_HEIGHT: f32 = 160.;

/// The message a link plays in.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    server: Option<String>,
    channel: String,
    message: u64,
}

/// What plays, and what is known of it.
struct Now {
    media: Media,
    title: SharedString,
    place: Place,
    /// The player has it.
    loaded: bool,
    /// The player has it up. Before that it says it isn't playing.
    ready: bool,
    can: Can,
    playing: bool,
    /// Where it last said it was, to go on from there.
    ms: u64,
    /// When this app last told the player to do something.
    asked: Instant,
    /// The player's box is too small for this provider: it is stopped and
    /// hidden until there is room.
    cramped: bool,
    /// The player's error code: it doesn't play here.
    error: Option<String>,
}

impl Now {
    /// What the player says of itself, unless it may be from before this
    /// app's last change.
    fn told(&mut self, playing: bool, ms: Option<u64>) {
        if !self.ready || self.cramped || self.asked.elapsed() < SETTLING {
            return;
        }
        self.playing = playing;
        self.ms = ms.unwrap_or(self.ms);
    }
}

pub struct Personal {
    session: Entity<VoiceSession>,
    web: Web,
    now: Option<Now>,
    /// Its box was in sight in the frame being drawn.
    sight: Rc<Cell<bool>>,
    /// It wasn't in the last one.
    out: bool,
    /// Checks that a YouTube video is on screen while it plays.
    _seen: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

impl Personal {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.observe(&session, |this: &mut Self, _, cx| this.follow(cx)),
            cx.observe_global::<crate::state::ClosedToTray>(|this, cx| this.close(cx)),
            // Turned off, there is no Play either.
            cx.observe_global::<crate::link_previews::LinkPreviews>(|this, cx| {
                if !crate::link_previews::enabled(cx) {
                    this.close(cx);
                }
            }),
        ];
        Self {
            session,
            web: Web::new(model::PLAY_NEEDS_WEBVIEW2),
            now: None,
            sight: Default::default(),
            out: false,
            _seen: None,
            _subscriptions: subscriptions,
        }
    }

    /// The message it plays in, and what.
    pub fn plays(&self) -> Option<(u64, &Media)> {
        (self.now.as_ref()).map(|now| (now.place.message, &now.media))
    }

    /// Whether it is message `id`'s.
    pub fn plays_in(&self, id: u64) -> bool {
        self.plays().is_some_and(|(message, _)| message == id)
    }

    /// Closes it when its channel isn't the one on screen any more, the
    /// server was left, or Watch together was joined. A server that can't
    /// be reached for a moment changes nothing.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(now) = &self.now else { return };
        let session = self.session.read(cx);
        // Looking at another server is leaving the message it plays in.
        let left = !session.here() || Some(session.viewed_address()) != now.place.server;
        let elsewhere = session.voice_view().is_some_and(together::watching)
            || (session.connected_view().is_some()
                && session.shown().as_ref() != Some(&now.place.channel));
        if left || elsewhere {
            self.close(cx);
        }
    }

    /// Plays `media` in `message` of the channel on screen, in place of
    /// anything it had. `title` is the link's as far as the chat knows it;
    /// without one the provider is asked. Watch together has the one player
    /// there is while it is open, so it has to be left first.
    pub fn play(
        &mut self,
        media: Media,
        title: Option<String>,
        message: u64,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.read(cx);
        let (Some(_), Some(channel)) = (session.connected_view(), session.shown()) else {
            return;
        };
        if session.voice_view().is_some_and(together::watching) {
            toast::show(
                Toast::info(
                    "Watch together is open",
                    "Leave Watch together, then press Play again.",
                ),
                cx,
            );
            return;
        }
        let place = Place {
            server: Some(session.viewed_address()),
            channel,
            message,
        };
        if title.is_none() {
            self.read_title(media.clone(), cx);
        }
        let title = title.unwrap_or_else(|| media.short_url().to_owned());
        self.now = Some(Now {
            media,
            title: title.into(),
            place,
            loaded: false,
            ready: false,
            can: Can::default(),
            playing: true,
            ms: 0,
            asked: Instant::now(),
            cramped: false,
            error: None,
        });
        // The next frame says whether it is.
        self.sight.set(true);
        self.out = false;
        self.web.dismissed = false;
        self.web.unavailable = None;
        if self.web.muted {
            // Most players have a volume of their own, and so no button
            // here that would bring the sound back.
            self.web.change_mute();
        }
        if self.web.running() {
            self.web.run(Play::Title(self.window_title()));
        }
        self.load(cx);
        self._seen = self.keep_in_sight(cx);
        cx.notify();
    }

    /// YouTube's rules: a video that isn't on screen may not play. Once its
    /// box has been out of sight, or the window minimised, for a moment, it
    /// is paused, and stays so until the person presses play. Under a menu
    /// or dialog it plays on. Nothing to do where the player is a window of
    /// its own, or for the other services.
    fn keep_in_sight(&self, cx: &mut Context<Self>) -> Option<Task<()>> {
        let provider = self.now.as_ref()?.media.provider;
        (player::embedded() && provider == Provider::YouTube).then(|| {
            cx.spawn(async move |this, cx| {
                let mut unseen = 0;
                loop {
                    cx.background_executor().timer(UNSEEN / 2).await;
                    let alive = this.update(cx, |t, cx| {
                        // While there is no player, or why it can't play
                        // is in its place, nothing plays unseen.
                        let plays = t.web.running() && t.cant_play().is_none();
                        let seen = !plays || t.web.painted(cx).is_some() && !t.web.minimized();
                        unseen = if seen { 0 } else { unseen + 1 };
                        if unseen >= 2 {
                            t.pause(cx);
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
        })
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.now.as_mut().filter(|now| now.playing) else {
            return;
        };
        now.playing = false;
        now.asked = Instant::now();
        if now.loaded {
            self.web.run(Play::Pause(now.ms));
        }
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

    /// The title of what plays.
    pub fn title(&self) -> SharedString {
        (self.now.as_ref()).map_or_else(Default::default, |now| now.title.clone())
    }

    /// Linux: the player window's title.
    fn window_title(&self) -> String {
        format!("{} · Invid", self.title())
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
            start_ms: now.ms,
            playing: now.playing,
        }));
    }

    /// Stop: the player goes, and the card has its picture back.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.web.end();
        self._seen = None;
        // Nothing on screen would leave full screen once it is gone.
        player::leave_full_later(self, cx);
        if self.now.take().is_some() {
            cx.notify();
        }
    }

    /// Filling the window.
    pub fn full(&self) -> bool {
        self.web.full.on()
    }

    /// Whether the app has a mute for it: not where the provider's player
    /// has a volume of its own to use.
    fn mutes(&self) -> bool {
        (self.now.as_ref()).is_some_and(|now| now.can.mute && !now.can.volume)
            && self.web.running()
            && self.cant_play().is_none()
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.web.change_mute();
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
    pub(super) fn cant_play(&self) -> Option<model::CantPlay> {
        let now = self.now.as_ref()?;
        model::personal_cant_play(
            self.web.unavailable.as_deref(),
            now.error.as_deref(),
            now.cramped.then(|| now.media.provider.label()),
        )
    }

    /// Readies the player's place for a frame, before anything is drawn.
    pub fn prepare(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.out = !self.sight.replace(false);
        if self.web.prepare(window) {
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = this.update(cx, |t, cx| t.load(cx));
            });
        }
        if self.now.is_none() {
            return;
        }
        player::follow_frame(window, cx);
        // It scrolled out of sight or back in this frame: the bar comes or
        // goes in the next.
        let this = cx.entity().downgrade();
        window.defer(cx, move |_, cx| {
            let _ = this.update(cx, |t, cx| {
                if t.now.is_some() && t.out == t.sight.get() {
                    cx.notify();
                }
            });
        });
    }

    /// While it plays in a message that isn't in sight: "Playing", or
    /// "Paused" where the player tells, and what.
    pub fn out_of_sight(&self) -> Option<(&'static str, SharedString)> {
        let now = self.now.as_ref().filter(|_| self.out)?;
        let playing = now.playing && self.cant_play().is_none() && !self.web.dismissed;
        Some((
            if playing { "Playing" } else { "Paused" },
            now.title.clone(),
        ))
    }

    /// How wide its message's card is with it, inside the card's padding,
    /// at 100%.
    pub fn width(&self) -> f32 {
        self.shape().0
    }

    fn shape(&self) -> (f32, f32) {
        let media = self.now.as_ref().map(|now| &now.media);
        media.map_or((0., 0.), |media| {
            invid_watch::inline_size(media.provider.key(), &media.media_id)
        })
    }

    /// The player in its message, as wide as its shape or the card. A
    /// video keeps its shape in a narrower one. The sound players are as
    /// high as they are made, whatever the interface scale, and Twitch's
    /// is never lower than it asks for.
    pub fn inline(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let provider = self.now.as_ref()?.media.provider.key();
        let (width, height) = self.shape();
        let least = invid_watch::least_size(provider).1;
        let reason = self.cant_play().is_some();
        let video = self.player_area(cx);
        let note = matches!(video, Video::Note(_));
        let (Video::Frame(video) | Video::Note(video)) = video;
        let sight = self.sight.clone();
        let watch = canvas(
            move |bounds, window, _| {
                if !window.content_mask().bounds.intersect(&bounds).is_empty() {
                    sight.set(true);
                }
            },
            |_, _, _, _| {},
        );
        Some(
            div()
                .debug_selector(|| "vplayer".into())
                .relative()
                .w(theme::sp(width))
                .max_w_full()
                .map(|d| {
                    // A reason in its place needs some room of its own.
                    let reason =
                        |d: gpui::Div| d.when(reason, |d| d.min_h(theme::sp(REASON_HEIGHT)));
                    if note {
                        d.h(theme::sp(model::NOTE_HEIGHT))
                    } else if invid_watch::sound_only(provider) {
                        reason(d.h(px(height)))
                    } else {
                        let shape = div().w_full().aspect_ratio(width / height);
                        // With a reason too it is as high as the player asks
                        // for: whether there is room again is told from it.
                        d.child(reason(div().w_full()).child(shape))
                            .when(least > invid_watch::least_size("").1, |d| {
                                d.min_h(px(least))
                            })
                    }
                })
                .rounded(theme::RADIUS_CONTROL)
                .overflow_hidden()
                .bg(theme::VIDEO_BACKDROP)
                .child(watch.absolute().inset_0())
                .child(div().absolute().inset_0().child(video))
                .into_any_element(),
        )
    }

    /// Filling the window: a pane over everything, with the title and the
    /// Stop its message has otherwise.
    pub fn full_view(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = self.now.as_ref().filter(|_| self.full())?;
        let (title, service) = (now.title.clone(), now.media.provider.label());
        let video = self.player_area(cx);
        let pane = Pane::new(
            "personal-player",
            "Player",
            "play_arrow",
            title,
            format!("{service} · Only for you"),
            video,
        )
        .full(true)
        .control(div().flex_1())
        .controls(self.controls(cx))
        .action(self.stop_button("personal-stop", cx));
        Some(player::full_view(pane, window))
    }

    fn player_area(&mut self, cx: &mut Context<Self>) -> Video {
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
            Video::Frame(pane::notice(&state, true, button))
        } else {
            self.web.place(false, "personal-show", show)
        };
        player::measured(video, provider, cx)
    }

    /// What the provider's own controls don't do: the whole of a preview
    /// in the service, mute where the player has no volume, and full screen.
    pub fn controls(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut controls = Vec::new();
        let Some(now) = &self.now else {
            return controls;
        };
        if now.media.preview_only() {
            let url = now.media.url.clone();
            let label = format!("Open in {}", now.media.provider.label());
            controls.push(
                div()
                    .flex_none()
                    .debug_selector(|| "personal-open".into())
                    .child(
                        Button::new("personal-open", label)
                            .small()
                            .icon("open_in_new")
                            .icon_size(theme::sp(16.))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .into_any_element(),
            );
        }
        controls.extend(self.mute_button("personal-mute", cx));
        controls.extend(player::full_button("personal-full", self.full(), cx));
        controls
    }

    /// Stop.
    pub fn stop_button(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_none()
            .debug_selector(move || id.into())
            .child(
                Button::new(id, "Stop")
                    .small()
                    .icon("stop")
                    .icon_size(theme::sp(16.))
                    .title("Stop the player")
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .into_any_element()
    }

    /// Mute, where the app has it ([`Personal::mutes`]).
    pub fn mute_button(&self, id: &'static str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (icon, label) = if self.web.muted {
            ("volume_off", "Unmute the player")
        } else {
            ("volume_up", "Mute the player")
        };
        self.mutes().then(|| {
            div()
                .flex_none()
                .debug_selector(move || id.into())
                .child(
                    IconButton::new(id, icon, label)
                        .pressed(self.web.muted)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                )
                .into_any_element()
        })
    }

    #[cfg(test)]
    pub fn area_for_test(&self, cx: &gpui::App) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.web.painted(cx)
    }

    #[cfg(test)]
    pub fn seen_for_test(&self) -> gpui::Bounds<gpui::Pixels> {
        self.web.seen.get()
    }

    /// As if this app's last change were long ago.
    #[cfg(test)]
    pub fn settle_for_test(&mut self) {
        if let Some(now) = self.now.as_mut() {
            now.asked = Instant::now() - SETTLING;
        }
    }

    #[cfg(test)]
    pub fn running_for_test(&self) -> bool {
        self.web.running()
    }

    #[cfg(test)]
    pub fn layer_for_test(&self) -> Option<&crate::ui::layers::Layer> {
        self.web.full.layer()
    }

    #[cfg(test)]
    pub fn told_for_test(&self) -> Vec<Play> {
        match self.web.player.borrow().as_ref() {
            Some(player::Player::Recorded(sent)) => sent.clone(),
            _ => Vec::new(),
        }
    }

    /// As if the player had said what it can do, or an error, for previews.
    #[cfg(any(test, feature = "preview"))]
    pub fn heard_for_preview(&mut self, can: Can, error: Option<&str>, cx: &mut Context<Self>) {
        if let Some(now) = self.now.as_mut() {
            now.can = can;
            now.ready = true;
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
            self.web.run(Play::OwnControls(true));
            if self.web.muted {
                self.web.run(Play::Volume(0));
            }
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
        let before = (now.can, now.playing);
        match event {
            // Stopped by this app for want of room, not by the person.
            Event::UserPlay(_) | Event::UserPause(_) if now.cramped => {}
            Event::Can(can) => now.can = can,
            Event::Ready => {
                now.ready = true;
                now.asked = Instant::now();
            }
            Event::Time { ms, playing, .. } => now.told(playing, Some(ms)),
            Event::State { playing, .. } => now.told(playing, None),
            Event::UserPlay(_) => now.playing = true,
            Event::UserPause(_) | Event::Ended => now.playing = false,
            Event::Error(code) => now.error = Some(code),
            Event::Closed(_) => now.loaded = false,
            // It shows its own play button.
            Event::Blocked => now.playing = false,
            Event::Loaded | Event::Rates(_) | Event::UserSeek(_) | Event::Escape => {}
        }
        // It tells the time twice a second, which nothing here shows.
        if before != (now.can, now.playing) || self.cant_play().is_some() || !self.web.running() {
            cx.notify();
        }
    }

    fn window_size(&self) -> (u32, u32) {
        (self.now.as_ref()).map_or(invid_watch::WINDOW, |now| {
            invid_watch::window_size(now.media.provider.key(), &now.media.media_id)
        })
    }

    /// A player that takes no commands is emptied, and loads again.
    fn cramp(&mut self, cramped: bool, cx: &mut Context<Self>) {
        let Some(now) = self.now.as_mut().filter(|now| now.cramped != cramped) else {
            return;
        };
        now.cramped = cramped;
        if now.loaded && now.can.play {
            if now.playing {
                now.asked = Instant::now();
                self.web.run(if cramped {
                    Play::Pause(now.ms)
                } else {
                    Play::Play(now.ms)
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
    use super::super::{model::Phase, player::Player, together::NoPlayer};
    use super::*;
    use gpui::TestAppContext;
    use invid_core::watch::parse;

    const LIVE: &str = "https://www.twitch.tv/some_body";
    const VIDEO: &str = "https://youtu.be/M7lc1UVf-VE";
    const SPOTIFY: &str = "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC";

    const ALL: Can = Can {
        play: true,
        seek: true,
        time: true,
        volume: true,
        mute: true,
    };

    fn play(personal: &Entity<Personal>, link: &str, cx: &mut TestAppContext) {
        let media = parse(link).unwrap();
        personal.update(cx, |p, cx| p.play(media, Some("A title".into()), 7, cx));
    }

    /// As after its first frame: on Windows the player waits for the app's
    /// window, which it is laid over.
    fn has_window(personal: &Entity<Personal>, cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| gpui::Empty).into();
        personal.update(cx, |p, _| p.web.window = Some(window));
    }

    /// The player with `link` loaded, its page up and `can` told.
    fn playing(
        link: &str,
        can: Can,
        cx: &mut TestAppContext,
    ) -> (Entity<Personal>, Entity<VoiceSession>) {
        cx.update(crate::ui::init);
        cx.update(|cx| cx.set_global(NoPlayer));
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        let personal = cx.new(|cx| Personal::new(session.clone(), cx));
        has_window(&personal, cx);
        play(&personal, link, cx);
        for event in [Event::Loaded, Event::Can(can), Event::Ready] {
            tell(&personal, event, cx);
        }
        (personal, session)
    }

    fn tell(personal: &Entity<Personal>, event: Event, cx: &mut TestAppContext) {
        personal.update(cx, |p, cx| p.heard(event, cx));
    }

    /// As if this app's last change were long ago.
    fn settle(personal: &Entity<Personal>, cx: &mut TestAppContext) {
        personal.update(cx, |p, _| {
            p.now.as_mut().unwrap().asked = Instant::now() - SETTLING;
        });
    }

    fn told(personal: &Entity<Personal>, cx: &mut TestAppContext) -> Vec<Play> {
        personal.read_with(cx, |p, _| match p.web.player.borrow().as_ref() {
            Some(Player::Recorded(sent)) => sent.clone(),
            _ => panic!("no player"),
        })
    }

    /// The last item given to the player: its provider, start and state.
    fn loaded(personal: &Entity<Personal>, cx: &mut TestAppContext) -> (String, u64, bool) {
        let sent = told(personal, cx);
        let load = sent.iter().rev().find_map(|command| match command {
            Play::Load(load) => Some((load.provider.clone(), load.start_ms, load.playing)),
            _ => None,
        });
        load.expect("an item")
    }

    fn is_open(personal: &Entity<Personal>, cx: &mut TestAppContext) -> bool {
        let (open, running) = personal.read_with(cx, |p, _| (p.plays().is_some(), p.web.running()));
        assert_eq!(open, running);
        open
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
        let (personal, _) = playing(LIVE, ALL, cx);
        assert_eq!(
            told(&personal, cx),
            [
                Play::OwnControls(true),
                Play::Load(Load {
                    provider: "twitch".into(),
                    media_id: "channel/some_body".into(),
                    url: LIVE.into(),
                    start_ms: 0,
                    playing: true,
                }),
            ]
        );
    }

    #[gpui::test]
    fn play_on_another_link_replaces_it_in_the_same_player(cx: &mut TestAppContext) {
        let (personal, _) = playing(
            SPOTIFY,
            Can {
                volume: false,
                ..ALL
            },
            cx,
        );
        // Muted here, where the next player has a volume of its own.
        personal.update(cx, |p, cx| p.toggle_mute(cx));
        tell(&personal, Event::Error("load".into()), cx);
        assert!(personal.read_with(cx, |p, _| p.cant_play().is_some()));
        play(&personal, VIDEO, cx);
        assert!(personal.read_with(cx, |p, _| p.cant_play().is_none()));
        let sent = told(&personal, cx);
        assert_eq!(
            sent[2..5],
            [
                Play::Volume(0),
                Play::Volume(100),
                Play::Title("A title · Invid".into())
            ]
        );
        assert_eq!(loaded(&personal, cx), ("youtube".into(), 0, true));
    }

    #[gpui::test]
    fn it_goes_on_from_where_it_was_after_an_error_or_a_closed_window(cx: &mut TestAppContext) {
        let (personal, _) = playing(VIDEO, ALL, cx);
        settle(&personal, cx);
        tell(&personal, time(30_000, true), cx);
        // Nothing plays while there is an error, or no player: the place
        // stays, however long that is.
        tell(&personal, Event::Error("unreachable".into()), cx);
        settle(&personal, cx);
        std::thread::sleep(Duration::from_millis(30));
        personal.update(cx, |p, cx| p.show_player(None, cx));
        assert_eq!(loaded(&personal, cx), ("youtube".into(), 30_000, true));
        tell(&personal, Event::Ready, cx);
        settle(&personal, cx);
        tell(&personal, time(45_000, true), cx);
        tell(&personal, Event::Closed(None), cx);
        assert!(personal.read_with(cx, |p, _| p.plays().is_some() && !p.web.running()));
        std::thread::sleep(Duration::from_millis(30));
        personal.update(cx, |p, cx| p.show_player(None, cx));
        tell(&personal, Event::Loaded, cx);
        assert_eq!(loaded(&personal, cx), ("youtube".into(), 45_000, true));
        // One that couldn't start says why, and plays no louder for it.
        tell(&personal, Event::Closed(Some("no display".into())), cx);
        let words = personal.read_with(cx, |p, _| p.cant_play().unwrap().words);
        assert_eq!(words, "The player couldn't start: no display");
    }

    #[gpui::test]
    fn a_player_that_comes_late_is_for_who_still_wants_it(cx: &mut TestAppContext) {
        use super::super::player::SlowPlayer;
        cx.update(crate::ui::init);
        let made = Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|cx| cx.set_global(SlowPlayer(made.clone())));
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        let personal = cx.new(|cx| Personal::new(session.clone(), cx));
        has_window(&personal, cx);
        let press = |link: &str, cx: &mut TestAppContext| {
            play(&personal, link, cx);
            cx.run_until_parked();
        };
        let come = |cx: &mut TestAppContext| {
            let next: futures_channel::oneshot::Sender<()> = made.borrow_mut().remove(0);
            next.send(()).unwrap();
            cx.run_until_parked();
        };
        let running = |cx: &mut TestAppContext| personal.read_with(cx, |p, _| p.web.running());
        // Play on another link meanwhile: one player, for the last.
        press(VIDEO, cx);
        press(LIVE, cx);
        assert_eq!(made.borrow().len(), 1);
        assert!(!running(cx));
        come(cx);
        assert!(running(cx));
        tell(&personal, Event::Loaded, cx);
        assert_eq!(loaded(&personal, cx).0, "twitch");
        // Stopped meanwhile, and played again: the late one isn't it.
        personal.update(cx, |p, cx| p.close(cx));
        press(VIDEO, cx);
        personal.update(cx, |p, cx| p.close(cx));
        press(SPOTIFY, cx);
        assert_eq!(made.borrow().len(), 2);
        come(cx);
        assert!(!running(cx));
        come(cx);
        assert!(running(cx));
        tell(&personal, Event::Loaded, cx);
        assert_eq!(loaded(&personal, cx).0, "spotify");
        // The server left meanwhile: nothing starts.
        personal.update(cx, |p, cx| p.close(cx));
        press(VIDEO, cx);
        session.update(cx, |s, cx| {
            s.end_all(cx);
            cx.notify();
        });
        cx.run_until_parked();
        come(cx);
        assert!(!running(cx) && personal.read_with(cx, |p, _| p.plays().is_none()));
    }

    #[gpui::test]
    fn a_new_player_is_as_muted_as_the_one_before(cx: &mut TestAppContext) {
        let (personal, _) = playing(
            SPOTIFY,
            Can {
                volume: false,
                ..ALL
            },
            cx,
        );
        personal.update(cx, |p, cx| p.toggle_mute(cx));
        tell(&personal, Event::Closed(None), cx);
        personal.update(cx, |p, cx| p.show_player(None, cx));
        tell(&personal, Event::Loaded, cx);
        let told = told(&personal, cx);
        assert!(told.contains(&Play::Volume(0)), "{told:?}");
    }

    #[gpui::test]
    fn what_is_playing_is_the_players_to_say(cx: &mut TestAppContext) {
        let (personal, _) = playing(VIDEO, ALL, cx);
        let is_playing = |cx: &mut TestAppContext| {
            personal.read_with(cx, |p, _| p.now.as_ref().unwrap().playing)
        };
        // Starting up, it isn't playing yet: that isn't a pause.
        tell(&personal, time(0, false), cx);
        assert!(is_playing(cx));
        settle(&personal, cx);
        tell(&personal, time(20_000, false), cx);
        assert!(!is_playing(cx));
        tell(&personal, Event::UserPlay(20_000), cx);
        assert!(is_playing(cx));
        tell(&personal, Event::Ended, cx);
        assert!(!is_playing(cx));
        tell(&personal, Event::UserPlay(0), cx);
        tell(&personal, Event::Blocked, cx);
        assert!(!is_playing(cx));
    }

    #[gpui::test]
    fn the_app_mutes_only_what_has_no_volume_of_its_own(cx: &mut TestAppContext) {
        let (personal, _) = playing(
            SPOTIFY,
            Can {
                volume: false,
                ..ALL
            },
            cx,
        );
        let mutes = |cx: &mut TestAppContext| personal.read_with(cx, |p, _| p.mutes());
        assert!(mutes(cx));
        personal.update(cx, |p, cx| p.toggle_mute(cx));
        assert_eq!(told(&personal, cx).last(), Some(&Play::Volume(0)));
        personal.update(cx, |p, cx| p.toggle_mute(cx));
        assert_eq!(told(&personal, cx).last(), Some(&Play::Volume(100)));
        tell(&personal, Event::Can(ALL), cx);
        assert!(!mutes(cx));
        tell(&personal, Event::Can(Can::default()), cx);
        assert!(!mutes(cx));
    }

    #[gpui::test]
    fn too_little_room_stops_it_and_room_starts_it_again(cx: &mut TestAppContext) {
        let (personal, _) = playing(LIVE, ALL, cx);
        let last = |cx: &mut TestAppContext| told(&personal, cx).last().cloned();
        settle(&personal, cx);
        tell(&personal, time(9_000, true), cx);
        personal.update(cx, |p, cx| p.cramp(true, cx));
        assert_eq!(last(cx), Some(Play::Pause(9_000)));
        // The pause is the app's: it goes on by itself.
        tell(&personal, Event::UserPause(9_000), cx);
        personal.update(cx, |p, cx| p.cramp(false, cx));
        assert_eq!(last(cx), Some(Play::Play(9_000)));
        // A clip can't be paused: it goes, and comes back.
        tell(&personal, Event::Can(Can::default()), cx);
        personal.update(cx, |p, cx| p.cramp(true, cx));
        assert_eq!(last(cx), Some(Play::Stop(true)));
        personal.update(cx, |p, cx| p.cramp(false, cx));
        assert!(matches!(last(cx), Some(Play::Load(load)) if load.playing));
    }

    #[gpui::test]
    fn leaving_the_channel_or_the_server_or_closing_to_the_tray_ends_it(cx: &mut TestAppContext) {
        let (personal, session) = playing(VIDEO, ALL, cx);
        cx.update(|cx| cx.set_global(crate::state::ClosedToTray));
        assert!(!is_open(&personal, cx));
        play(&personal, VIDEO, cx);
        // Won back after a moment: it plays on.
        let phase = |phase: Option<Phase>, cx: &mut TestAppContext| {
            session.update(cx, |s, cx| {
                let live = s.live_mut().unwrap();
                let before = std::mem::replace(&mut live.phase, phase);
                cx.notify();
                before
            })
        };
        let connected = phase(Some(Phase::Reconnecting(Default::default())), cx);
        assert!(is_open(&personal, cx));
        phase(connected, cx);
        assert!(is_open(&personal, cx));
        // Another channel.
        let other = session.read_with(cx, |s, _| {
            let shown = s.shown();
            let view = s.connected_view().unwrap();
            let mut ids = view.channels.iter().filter_map(model::channel);
            ids.find(|c| Some(c.id) != shown.as_deref())
                .map(|c| c.id.to_owned())
        });
        session.update(cx, |s, cx| s.select(other.expect("another channel"), cx));
        assert!(!is_open(&personal, cx));
        // Another server, in the same frame.
        play(&personal, VIDEO, cx);
        session.update(cx, |s, cx| {
            let index = s.viewed();
            let other = (0..s.saved.len())
                .find(|i| Some(*i) != index)
                .expect("another server");
            s.move_live_for_test(other);
            cx.notify();
        });
        assert!(!is_open(&personal, cx));
        play(&personal, VIDEO, cx);
        session.update(cx, |s, cx| {
            s.end_all(cx);
            cx.notify();
        });
        assert!(!is_open(&personal, cx));
    }
}
