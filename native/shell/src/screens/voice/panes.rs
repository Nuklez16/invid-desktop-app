//! What is open above the chat: the screen shares watched, Watch together
//! and the personal player, laid out as one pane. Exactly one is large, with the full
//! pane; the others are small tiles in its side column. This is the one
//! owner of that layout (`model::Layout`): it asks `Stage`, `Together` or
//! `Personal` for the large one's pane and hands it the others' tiles. They keep their
//! own state and media, so nothing restarts when the two change places,
//! and the server isn't told.
use super::{
    model::{self, ChatPart, ColumnPart, Holds, Live, Room},
    pane::{self, Others, Swap},
    personal::Personal,
    player,
    session::VoiceSession,
    stage::Stage,
    together::{self, Together},
};
use crate::{
    theme,
    ui::{
        IconButton,
        toast::{self, Toast},
    },
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, IntoElement, Pixels, Render,
    ScrollHandle, Subscription, Window, div, prelude::*,
};
use invid_core::{session::View, watch::Media};
use std::{cell::Cell, collections::HashMap, rc::Rc};

pub struct Panes {
    session: Entity<VoiceSession>,
    pub stage: Entity<Stage>,
    pub together: Entity<Together>,
    pub personal: Entity<Personal>,
    layout: model::Layout,
    /// Where the column doesn't fit beside the video, the person opened it
    /// for the small tiles.
    others_open: bool,
    others_focus: FocusHandle,
    column_scroll: ScrollHandle,
    /// The focus of each small tile's swap button.
    swap_focus: HashMap<Live, FocusHandle>,
    /// Whether the chat shows, as the person chose in a small window.
    /// Forgotten once the window is larger or nothing is open.
    chat_choice: Option<bool>,
    chat_focus: FocusHandle,
    /// Something arrived in the chat while it is hidden: a dot on its
    /// button.
    chat_news: bool,
    /// How the pane and the chat share the column in this frame.
    room: Room,
    /// What of the window's height isn't the column's, in 100% pixels: the
    /// title bar and the channel's header, and any notice under them.
    above: Rc<Cell<f32>>,
    /// The width inside the pane, in 100% pixels, when last laid out.
    content: Rc<Cell<Option<f32>>>,
    _observe: [Subscription; 3],
}

impl Panes {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        let stage = cx.new(|cx| Stage::new(session.clone(), cx));
        let together = cx.new(|cx| Together::new(session.clone(), cx));
        let personal = cx.new(|cx| Personal::new(session.clone(), cx));
        // They follow the session, so this redraws with it too.
        let observe = [
            cx.observe(&personal, |_, _, cx| cx.notify()),
            cx.observe(&stage, |_, _, cx| cx.notify()),
            cx.observe(&together, |_, _, cx| cx.notify()),
        ];
        Self {
            session,
            stage,
            together,
            personal,
            layout: Default::default(),
            others_open: false,
            others_focus: cx.focus_handle().tab_stop(true),
            column_scroll: ScrollHandle::new(),
            swap_focus: HashMap::new(),
            chat_choice: None,
            chat_focus: cx.focus_handle().tab_stop(true),
            chat_news: false,
            room: Room::default(),
            above: Rc::new(Cell::new(
                theme::design(theme::NAV_HEIGHT) + theme::design(theme::PANE_HEAD),
            )),
            content: Rc::new(Cell::new(None)),
            _observe: observe,
        }
    }

    /// What is open on this device: in a voice channel, the shares it
    /// watches and Watch together while it is one of its viewers; and the
    /// personal player, wherever the person is.
    fn open_now(&self, view: &View, cx: &App) -> Vec<Live> {
        let mut open = Vec::new();
        if view.voice.channel.is_some() {
            open.extend(
                (self.stage.read(cx).watched(view))
                    .into_iter()
                    .map(Live::Share),
            );
            open.extend(together::watching(view).then_some(Live::Together));
        }
        open.extend(self.personal.read(cx).is_open().then_some(Live::Personal));
        open
    }

    /// Play on a link in the chat, for this person alone, in place of what
    /// the personal player had. Watch together has the one player there is
    /// while it is open, so it has to be left first.
    pub fn play(&mut self, media: Media, title: Option<String>, cx: &mut Context<Self>) {
        let Some(view) = self.session.read(cx).connected_view() else {
            return;
        };
        if together::watching(view) {
            toast::show(
                Toast::info(
                    "Watch together is open",
                    "Leave Watch together, then press Play again.",
                ),
                cx,
            );
            return;
        }
        self.personal.update(cx, |p, cx| p.play(media, title, cx));
        self.make_large(Live::Personal, cx);
    }

    /// Takes in what is open now. What was opened or ended may have come
    /// from anywhere: a card, the chat's commands, the server.
    fn follow(&mut self, view: &View, cx: &App) {
        // Another became large: its video shows, not the column over it.
        if self.layout.follow(&self.open_now(view, cx)) {
            self.others_open = false;
            self.uncover();
        }
        let others = self.layout.others();
        self.others_open &= !others.is_empty();
        self.swap_focus.retain(|live, _| others.contains(live));
    }

    /// Makes `live` the large one, if it is open.
    pub fn make_large(&mut self, live: Live, cx: &mut Context<Self>) {
        if let Some(view) = self.session.read(cx).connected_view().cloned() {
            self.follow(&view, cx);
        }
        self.layout.make_large(live);
        self.others_open = false;
        self.uncover();
        cx.notify();
    }

    /// Opens what a card in the chat or a button in the channel list stands
    /// for, or makes it the large one if it is open already.
    pub fn open(&mut self, live: Live, cx: &mut Context<Self>) {
        let Some(view) = self.session.read(cx).connected_view() else {
            return;
        };
        if self.open_now(view, cx).contains(&live) {
            return self.make_large(live, cx);
        }
        match live {
            Live::Share(user) => self.stage.update(cx, |s, cx| s.open(user, cx)),
            Live::Together => self.together.update(cx, |t, cx| t.join(cx)),
            // Only Play opens it, with a link.
            Live::Personal => {}
        }
    }

    /// Show queue, after "ana added …" in the chat: the queue is only in
    /// the large pane, so Watch together becomes the large one.
    pub fn show_queue(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.layout.large() != Some(Live::Together) {
            self.make_large(Live::Together, cx);
        }
        self.uncover();
        let width = self.content_width(window);
        self.together.update(cx, |t, cx| t.show_queue(width, cx));
        cx.notify();
    }

    /// Where the chat has the video's place, the video back in it: what
    /// was just asked for shows there.
    fn uncover(&mut self) {
        if self.room.chat == ChatPart::Instead {
            self.chat_choice = None;
        }
    }

    /// Shows or hides the chat, where the window is small enough for its
    /// button. The media carry on either way.
    pub fn choose_chat(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.chat_choice = Some(shown);
        cx.notify();
    }

    /// Whether something arrived in the hidden chat, for this frame.
    pub fn set_chat_news(&mut self, news: bool) {
        self.chat_news = news;
    }

    /// The column's height, measured by the chat as it is laid out: kept as
    /// what of the window isn't the column's, which a resize doesn't change.
    pub fn column_measure(&self) -> impl Fn(Pixels, &mut Window, &mut App) + 'static {
        let above = self.above.clone();
        move |column, window, cx| {
            let now = (window.viewport_size().height - column) / theme::scaled(1., window);
            if (above.replace(now) - now).abs() > 0.5 {
                window.defer(cx, |window, _| window.refresh());
            }
        }
    }

    /// Takes in what is open and shares out the column, before a frame is
    /// drawn: how the chat shows, or nothing while nothing is open.
    pub fn arrange(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Room> {
        let view = self.session.read(cx).connected_view().cloned()?;
        self.follow(&view, cx);
        let Some(large) = self.layout.large() else {
            self.chat_choice = None;
            self.room = Room::default();
            return None;
        };
        let height = window.viewport_size().height / theme::scaled(1., window);
        if height >= model::SMALL_UNDER {
            self.chat_choice = None;
        }
        let width = self.content_width(window);
        let others = self.layout.others().len();
        let tiles = model::others_panel(width, self.others_open, others).open();
        let (note, queue) = match large {
            Live::Share(user) => (self.stage.read(cx).popped_out() == Some(user), false),
            Live::Together => {
                let together = self.together.read(cx);
                (
                    together.in_own_window(cx),
                    together.queue_panel(width, cx).open(),
                )
            }
            Live::Personal => (self.personal.read(cx).in_own_window(), false),
        };
        let holds = match (note && !tiles, queue) {
            (false, _) => Holds::Video,
            (true, false) => Holds::Note,
            (true, true) => Holds::NoteAndQueue,
        };
        let least = match large {
            Live::Share(_) => 0.,
            Live::Together => self.together.read(cx).least_height(cx),
            Live::Personal => self.personal.read(cx).least_height(),
        };
        self.room = model::room(
            height,
            height - self.above.get(),
            holds,
            least / f32::from(theme::scaled(1., window)),
            self.chat_choice,
        );
        Some(self.room)
    }

    /// Whether the large one is a player in full screen: its pane fills the
    /// window.
    fn player_full(&self, large: Live, cx: &App) -> bool {
        match large {
            Live::Share(_) => false,
            Live::Together => self.together.read(cx).full(),
            Live::Personal => self.personal.read(cx).full(),
        }
    }

    /// Whether a player covers the chat in full screen.
    pub fn covered(&self, cx: &App) -> bool {
        (self.layout.large()).is_some_and(|large| self.player_full(large, cx))
    }

    /// The button that hides and shows the chat, in a small window.
    fn chat_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hidden = self.room.chat == ChatPart::Hidden;
        let news = hidden && self.chat_news;
        let label = if hidden {
            "Show the chat"
        } else {
            "Hide the chat"
        };
        self.room.small.then(|| {
            let button = IconButton::new(
                "pane-chat",
                "chat_bubble",
                if news {
                    format!("{label}, something new in it")
                } else {
                    label.to_owned()
                },
            )
            .title(label)
            .active(hidden)
            .track_focus(&self.chat_focus)
            .when(news, |b| {
                b.child(
                    super::style::dot(8., theme::ACCENT)
                        .debug_selector(|| "pane-chat-dot".into())
                        .absolute()
                        .top(theme::sp(2.))
                        .right(theme::sp(2.)),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.choose_chat(hidden, cx)));
            div()
                .flex_none()
                .debug_selector(|| "pane-chat".into())
                .child(button)
                .into_any_element()
        })
    }

    /// The width inside the pane, in 100% pixels: as last measured, or
    /// before the pane was ever drawn, what the channel list and the
    /// pane's padding leave of the window.
    fn content_width(&self, window: &Window) -> f32 {
        self.content.get().unwrap_or_else(|| {
            window.viewport_size().width / theme::scaled(1., window)
                - theme::design(theme::SIDEBAR_WIDTH)
                - 2. * pane::PADDING
        })
    }

    /// A small tile's swap button. From the keyboard, the focus goes on to
    /// what brings the one it replaced back.
    fn swap(
        &mut self,
        live: Live,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.layout.large();
        self.make_large(live, cx);
        if matches!(event, ClickEvent::Keyboard(_)) {
            let beside = self.content_width(window) >= model::BESIDE_FROM;
            let focus = match before {
                Some(before) if beside => self.swap_handle(before, cx),
                _ => self.others_focus.clone(),
            };
            window.focus(&focus, cx);
        }
    }

    fn swap_handle(&mut self, live: Live, cx: &mut Context<Self>) -> FocusHandle {
        self.swap_focus
            .entry(live)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// The small tiles of the others, where they show, and the button that
    /// opens them where they don't fit beside the video.
    fn others(
        &mut self,
        view: &View,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Others {
        let small = self.layout.others();
        let covered = self.room.chat == ChatPart::Instead;
        let part = if covered {
            ColumnPart::Empty
        } else {
            model::others_panel(width, self.others_open, small.len())
        };
        let mut tiles = Vec::new();
        if part.open() {
            for live in &small {
                let live = *live;
                let swap = Swap {
                    press: Box::new(
                        cx.listener(move |this, e, window, cx| this.swap(live, e, window, cx)),
                    ),
                    focus: self.swap_handle(live, cx),
                };
                tiles.extend(match live {
                    Live::Share(user) => {
                        Some((self.stage).update(cx, |s, cx| s.small_tile(view, user, swap, cx)))
                    }
                    Live::Together => {
                        (self.together).update(cx, |t, cx| t.small_tile(view, swap, cx))
                    }
                    Live::Personal => (self.personal).update(cx, |p, cx| p.small_tile(swap, cx)),
                });
            }
        }
        let open = part == ColumnPart::Instead;
        let button = (open || part == ColumnPart::Closed).then(|| {
            let label = format!(
                "{} {} {}",
                if open { "Hide" } else { "Show" },
                small.len(),
                if small.len() == 1 { "other" } else { "others" },
            );
            pane::count_button(
                "pane-others-button",
                "filter_none",
                small.len(),
                label.clone(),
                label,
                open,
                &self.others_focus,
                cx.listener(move |this, _, _, cx| {
                    this.others_open = !open;
                    cx.notify();
                }),
                window,
            )
        });
        Others {
            tiles,
            button,
            chat: self.chat_button(cx),
            covered,
            instead: open,
            scroll: self.column_scroll.clone(),
        }
    }

    /// Full screen is only for the large one: when that ended, or
    /// something else was opened over it, full screen is left once this
    /// frame is drawn.
    fn settle_full(&self, large: Option<Live>, window: &mut Window, cx: &mut Context<Self>) {
        let share = self.stage.read(cx).full().map(Live::Share);
        let together = (self.together.read(cx).full()).then_some(Live::Together);
        let personal = (self.personal.read(cx).full()).then_some(Live::Personal);
        let stray = |full: Option<Live>| full.is_some() && full != large;
        if stray(share) {
            let stage = self.stage.clone();
            window.defer(cx, move |window, cx| {
                stage.update(cx, |s, cx| s.leave_full(window, cx))
            });
        }
        if stray(together) {
            let together = self.together.clone();
            window.defer(cx, move |window, cx| {
                together.update(cx, |t, cx| t.leave_full(window, cx))
            });
        }
        if stray(personal) {
            let personal = self.personal.clone();
            window.defer(cx, move |window, cx| {
                personal.update(cx, |p, cx| p.leave_full(window, cx))
            });
        }
    }
}

impl Render for Panes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.session.read(cx).connected_view().cloned();
        // While the server can't be reached the layout is kept: that says
        // nothing of what is open.
        self.arrange(window, cx);
        let large = view.as_ref().and_then(|_| self.layout.large());
        self.settle_full(large, window, cx);
        let watched = (view.as_ref())
            .filter(|v| v.voice.channel.is_some())
            .map(|v| self.stage.read(cx).watched(v))
            .unwrap_or_default();
        self.stage
            .update(cx, |s, cx| s.prepare(view.as_ref(), &watched, window, cx));
        self.together.update(cx, |t, cx| {
            t.prepare(large == Some(Live::Together), window, cx)
        });
        self.personal.update(cx, |p, cx| p.prepare(window, cx));
        let (Some(view), Some(large)) = (view, large) else {
            return div().into_any_element();
        };
        let width = self.content_width(window);
        // Full screen fills the window: no small tiles. (A share's is
        // drawn over all of this.)
        let full = self.player_full(large, cx);
        let others = if full {
            Others::default()
        } else {
            self.others(&view, width, window, cx)
        };
        let (pane, over): (_, Option<AnyElement>) = match large {
            Live::Share(user) => self.stage.update(cx, |s, cx| {
                let pane = s.pane(&view, user, false, others, width, window, cx);
                (Some(pane), s.full_view(&view, window, cx))
            }),
            Live::Together => self.together.update(cx, |t, cx| {
                let pane = t.pane(&view, others, width, window, cx);
                (pane, t.question(&view, cx))
            }),
            Live::Personal => {
                let pane = (self.personal).update(cx, |p, cx| p.pane(others, width, cx));
                (pane, None)
            }
        };
        let Some(pane) = pane else {
            return div().into_any_element();
        };
        let tight = width < model::SLIDER_FROM;
        let pane = pane.room(self.room).tight(tight).on_width({
            let content = self.content.clone();
            move |width, window, cx| {
                let fits = |w: f32| {
                    [model::BESIDE_FROM, model::TIME_FROM, model::SLIDER_FROM].map(|from| w >= from)
                };
                let before = content.replace(Some(width));
                if before.map(fits) != Some(fits(width)) {
                    // The column or a control may go elsewhere: draw again.
                    window.defer(cx, |window, _| window.refresh());
                }
            }
        });
        if full {
            return div()
                .child(player::full_view(pane, window))
                .children(over)
                .into_any_element();
        }
        pane.build().children(over).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        fixtures::{ANA, BEN},
        scenes::CARA,
        stage,
        together::tests::*,
    };
    use super::*;
    use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, px, size};
    use invid_core::watch::Op;
    use invid_watch::Command as Play;

    /// Changes the fixture's view, as the core would, and redraws.
    fn change(
        session: &Entity<VoiceSession>,
        cx: &mut VisualTestContext,
        f: impl FnOnce(&mut View),
    ) {
        session.update(cx, |s, cx| {
            f(s.live.as_mut().unwrap().view.as_mut().unwrap());
            cx.notify();
        });
        frame(cx);
    }

    fn large(panes: &Entity<Panes>, cx: &mut VisualTestContext) -> Option<Live> {
        panes.read_with(cx, |p, _| p.layout.large())
    }

    fn shares_asked(
        session: &Entity<VoiceSession>,
        cx: &mut VisualTestContext,
    ) -> Vec<(Option<u64>, bool, bool)> {
        session.read_with(cx, |s, _| s.shown_asked.borrow().clone())
    }

    fn at(selector: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} on screen"))
    }

    /// Both open in a wide pane, Watch together large, its player up.
    fn both(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Panes>,
        Entity<Together>,
        Entity<VoiceSession>,
        &mut VisualTestContext,
    ) {
        EMBEDDED.set(true);
        let (panes, session, cx) = open_panes("both-watch-large", cx);
        let together = panes.read_with(cx, |p, _| p.together.clone());
        page_up(&together, cx);
        widen(948., cx);
        assert_eq!(large(&panes, cx), Some(Live::Together));
        (panes, together, session, cx)
    }

    #[gpui::test]
    fn swapping_only_changes_the_layout(cx: &mut TestAppContext) {
        let (panes, together, session, cx) = both(cx);
        let before = told(&together, cx);
        assert!(before.iter().any(|c| matches!(c, Play::Load(_))));
        let full = area(&together, cx).expect("the large player");
        assert_eq!(full.size, size(px(640.), px(336.)));
        for _ in 0..5 {
            click("tile-swap-share-2", cx);
            assert_eq!(large(&panes, cx), Some(Live::Share(BEN)));
            // The player's place is the tile's box now.
            let small = area(&together, cx).expect("the small player");
            assert_eq!(small.size, size(px(298.), px(200.)));
            click("tile-swap-watch", cx);
            assert_eq!(large(&panes, cx), Some(Live::Together));
            assert_eq!(area(&together, cx), Some(full));
        }
        // The same player, told nothing; the server neither.
        assert_eq!(told(&together, cx), before);
        assert!(asked(&session, cx).is_empty());
        assert!(shares_asked(&session, cx).is_empty());
    }

    #[gpui::test]
    fn one_pane_is_laid_out_and_the_queue_is_watch_togethers(cx: &mut TestAppContext) {
        let (_, _, _, cx) = both(cx);
        // Watch together's pane, ben's screen as a tile over the queue.
        let tile = at("tile-share-2", cx);
        assert_eq!(tile.size, size(px(300.), px(207.)));
        assert!(cx.debug_bounds("tile-watch").is_none());
        let queue = at("watch-queue", cx);
        assert_eq!(queue.top() - tile.bottom(), px(8.));
        assert_eq!(queue.bottom() - tile.top(), px(336.));
        let button = at("watch-queue-button", cx);
        assert!(cx.debug_bounds("watch-leave").is_some());
        assert!(cx.debug_bounds("pane-others-button").is_none());
        click("tile-swap-share-2", cx);
        // Ben's pane, Watch together as a tile without its queue.
        assert_eq!(at("tile-watch", cx).size, size(px(300.), px(238.)));
        assert!(cx.debug_bounds("tile-share-2").is_none());
        assert!(cx.debug_bounds("watch-leave").is_none());
        assert!(cx.debug_bounds("watch-queue").is_none());
        assert!(cx.debug_bounds("watch-queue-button").is_none());
        click("tile-swap-watch", cx);
        // The pane is where it was.
        assert_eq!(at("watch-queue-button", cx), button);
    }

    #[gpui::test]
    fn opening_or_ending_changes_which_is_large(cx: &mut TestAppContext) {
        let (panes, _, session, cx) = both(cx);
        // Cara's share, opened last.
        change(&session, cx, |v| {
            v.voice.share.sharers.push(CARA);
            v.voice.share.tiles = [CARA].into_iter().collect();
        });
        assert_eq!(large(&panes, cx), Some(Live::Share(CARA)));
        assert!(cx.debug_bounds("tile-share-2").is_some());
        assert!(cx.debug_bounds("tile-watch").is_some());
        // It ends: Watch together was opened last of the rest.
        change(&session, cx, |v| {
            v.voice.share.sharers.retain(|u| *u != CARA);
            v.voice.share.tiles.clear();
        });
        assert_eq!(large(&panes, cx), Some(Live::Together));
        // Left: ben's is the only one.
        click("watch-leave", cx);
        assert_eq!(asked(&session, cx), [Op::Leave]);
        change(&session, cx, |v| {
            let watch = v.voice.watch.session.as_mut().unwrap();
            watch.viewers.retain(|u| *u != ANA);
        });
        assert_eq!(large(&panes, cx), Some(Live::Share(BEN)));
        assert!(cx.debug_bounds("pane-column").is_none());
    }

    #[gpui::test]
    fn pressing_what_is_open_already_makes_it_large(cx: &mut TestAppContext) {
        let (panes, _, session, cx) = both(cx);
        for live in [Live::Share(BEN), Live::Share(BEN), Live::Together] {
            panes.update(cx, |p, cx| p.open(live, cx));
            frame(cx);
            assert_eq!(large(&panes, cx), Some(live));
        }
        assert!(asked(&session, cx).is_empty());
        assert!(shares_asked(&session, cx).is_empty());
    }

    #[gpui::test]
    fn small_tiles_mute_and_leave(cx: &mut TestAppContext) {
        let (_, together, session, cx) = both(cx);
        click("tile-leave-share-2", cx);
        assert_eq!(shares_asked(&session, cx), [(None, false, false)]);
        click("tile-swap-share-2", cx);
        click("tile-mute-watch", cx);
        assert_eq!(told(&together, cx).last(), Some(&Play::Volume(0)));
        click("tile-mute-watch", cx);
        assert_eq!(told(&together, cx).last(), Some(&Play::Volume(100)));
        click("tile-leave-watch", cx);
        assert_eq!(asked(&session, cx), [Op::Leave]);
    }

    #[gpui::test]
    fn in_a_narrow_pane_a_button_opens_the_others(cx: &mut TestAppContext) {
        let (panes, together, _, cx) = both(cx);
        widen(608., cx);
        let video = area(&together, cx).expect("the video");
        assert_eq!(video.size.width, px(608.));
        assert!(cx.debug_bounds("pane-column").is_none());
        // The others alone, then the queue with them.
        click("pane-others-button", cx);
        assert_eq!(at("pane-column", cx), video);
        assert!(area(&together, cx).is_none());
        assert!(cx.debug_bounds("watch-queue").is_none());
        click("watch-queue-button", cx);
        assert!(cx.debug_bounds("tile-share-2").is_some());
        assert!(cx.debug_bounds("watch-queue").is_some());
        // The queue alone, then the video again.
        click("pane-others-button", cx);
        assert!(cx.debug_bounds("tile-share-2").is_none());
        assert_eq!(at("watch-queue", cx), video);
        assert!(area(&together, cx).is_none());
        click("watch-queue-button", cx);
        assert_eq!(area(&together, cx), Some(video));
        // A swap from the column shows the new large one's video.
        click("pane-others-button", cx);
        click("tile-swap-share-2", cx);
        assert_eq!(large(&panes, cx), Some(Live::Share(BEN)));
        assert!(cx.debug_bounds("pane-column").is_none());
        // The small player has no place until the column shows.
        assert!(area(&together, cx).is_none());
        click("pane-others-button", cx);
        assert_eq!(area(&together, cx).unwrap().size, size(px(298.), px(200.)));
    }

    #[gpui::test]
    fn a_player_scrolled_partly_out_of_the_column_hides(cx: &mut TestAppContext) {
        let (panes, together, session, cx) = both(cx);
        change(&session, cx, |v| {
            v.voice.share.sharers.push(CARA);
            v.voice.share.tiles = [CARA].into_iter().collect();
        });
        // Ben's tile, then the player's: 453px in a column of 336.
        assert!(area(&together, cx).is_none());
        panes.update(cx, |p, cx| {
            let end = p.column_scroll.max_offset().y;
            assert!(end > px(0.));
            p.column_scroll.set_offset(gpui::point(px(0.), -end));
            cx.notify();
        });
        frame(cx);
        assert!(area(&together, cx).is_some());
    }

    #[gpui::test]
    fn opening_something_else_leaves_full_screen(cx: &mut TestAppContext) {
        let (panes, _, session, cx) = both(cx);
        click("tile-swap-share-2", cx);
        let stage = panes.read_with(cx, |p, _| p.stage.clone());
        stage.update_in(cx, |s, window, cx| s.enter_full(BEN, window, cx));
        frame(cx);
        assert_eq!(stage.read_with(cx, |s, _| s.full()), Some(BEN));
        change(&session, cx, |v| {
            v.voice.share.sharers.push(CARA);
            v.voice.share.tiles = [CARA].into_iter().collect();
        });
        assert_eq!(stage.read_with(cx, |s, _| s.full()), None);
        assert_eq!(large(&panes, cx), Some(Live::Share(CARA)));
    }

    #[gpui::test]
    fn a_share_in_its_own_window_is_a_bar_alone_when_small(cx: &mut TestAppContext) {
        let (panes, _, _, cx) = both(cx);
        let stage = panes.read_with(cx, |p, _| p.stage.clone());
        stage.update_in(cx, |s, window, cx| s.pop_out(BEN, window, cx));
        frame(cx);
        assert_eq!(at("tile-share-2", cx).size.height, px(38.));
        click("tile-swap-share-2", cx);
        assert_eq!(stage.read_with(cx, |s, _| s.popped_out()), Some(BEN));
        assert_eq!(large(&panes, cx), Some(Live::Share(BEN)));
    }

    #[gpui::test]
    fn the_keyboard_swaps_back_and_forth(cx: &mut TestAppContext) {
        let (panes, _, _, cx) = both(cx);
        panes.update_in(cx, |p, window, cx| {
            let swap = p.swap_handle(Live::Share(BEN), cx);
            window.focus(&swap, cx);
        });
        frame(cx);
        press_enter(cx);
        assert_eq!(large(&panes, cx), Some(Live::Share(BEN)));
        press_enter(cx);
        assert_eq!(large(&panes, cx), Some(Live::Together));
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn with_a_player_window_the_small_tile_is_its_bar(cx: &mut TestAppContext) {
        let (panes, _, _, cx) = both(cx);
        EMBEDDED.set(false);
        frame(cx);
        // Ben's tile has room though the player's box is only a note.
        let column = at("pane-column", cx);
        assert_eq!(column.size.height, px(336.));
        click("tile-swap-share-2", cx);
        assert_eq!(large(&panes, cx), Some(Live::Share(BEN)));
        assert_eq!(at("tile-watch", cx).size.height, px(38.));
        click("tile-show-player", cx);
    }

    #[gpui::test]
    fn small_tiles_say_why_they_show_nothing(cx: &mut TestAppContext) {
        for embedded in [true, false] {
            let (_, together, session, cx) = both(cx);
            EMBEDDED.set(embedded);
            click("tile-swap-share-2", cx);
            together.update(cx, |t, cx| {
                t.cant_play_for_preview(None, Some("youtube-150"), cx)
            });
            frame(cx);
            // The box is there wherever the player is, with the words and
            // the button inside it.
            let tile = at("tile-watch", cx);
            assert_eq!(tile.size, size(px(300.), px(238.)));
            assert!(area(&together, cx).is_none());
            let words = at("pane-notice", cx);
            assert!(words.top() > tile.top() && words.left() > tile.left());
            click("watch-notice-skip", cx);
            assert_eq!(asked(&session, cx), [Op::Skip]);
        }
    }

    #[gpui::test]
    fn trying_a_share_again_keeps_its_place(cx: &mut TestAppContext) {
        const DEE: u64 = 9_000_010;
        let (panes, _, session, cx) = both(cx);
        change(&session, cx, |v| {
            v.voice.share.sharers.push(DEE);
            v.voice.share.tiles = [DEE].into_iter().collect();
        });
        assert_eq!(large(&panes, cx), Some(Live::Share(DEE)));
        // Waiting has no button.
        assert!(cx.debug_bounds("share-retry-9000010").is_none());
        // The process has one store of failures, and other tests' stages
        // clear it of people they don't show, which can happen between
        // the frame and the press: until a press has reached the button.
        for _ in 0..100 {
            stage::set_failure(DEE, Some("The video codec couldn't start."));
            frame(cx);
            if let Some(button) = cx.debug_bounds("share-retry-9000010") {
                cx.simulate_click(button.center(), gpui::Modifiers::none());
            }
            if !shares_asked(&session, cx).is_empty() {
                break;
            }
        }
        assert_eq!(
            shares_asked(&session, cx),
            [(Some(DEE), true, false), (Some(DEE), true, true)]
        );
        frame(cx);
        assert!(cx.debug_bounds("share-retry-9000010").is_none());
        // Stopped, not yet started: it stays the large one.
        change(&session, cx, |v| v.voice.share.tiles.clear());
        assert_eq!(large(&panes, cx), Some(Live::Share(DEE)));
        change(&session, cx, |v| {
            v.voice.share.tiles = [DEE].into_iter().collect()
        });
        assert_eq!(large(&panes, cx), Some(Live::Share(DEE)));
        // Left, it goes at once.
        let stage = panes.read_with(cx, |p, _| p.stage.clone());
        stage.update_in(cx, |s, window, cx| s.stop_watching(DEE, window, cx));
        change(&session, cx, |v| v.voice.share.tiles.clear());
        assert_eq!(large(&panes, cx), Some(Live::Together));
    }

    #[gpui::test]
    fn the_first_share_is_tried_again_as_the_first(cx: &mut TestAppContext) {
        let (panes, _, session, cx) = both(cx);
        let stage = panes.read_with(cx, |p, _| p.stage.clone());
        stage.update(cx, |s, cx| s.try_again(BEN, cx));
        assert_eq!(
            shares_asked(&session, cx),
            [(None, false, false), (Some(BEN), false, true)]
        );
    }
}
