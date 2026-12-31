//! Link previews in channel chat (docs/user/link-previews.md): the card
//! made while a link is typed, shown above the message box with an × to
//! send without it; the card a pending message waits for (two seconds at
//! most); and the card under a message's text, before its attachments, with
//! Play on a link a provider's player can play (docs/user/play-links.md).
//! The setting off (`crate::link_previews`) stops all of it.
use super::super::pane::Press;
use super::*;
use invid_core::{
    link_preview::{self, Card},
    text::{LinkPreview, PREVIEW},
    watch::{self, Media},
};

/// How long after the last change to the box a card is fetched.
pub(super) const DEBOUNCE: Duration = Duration::from_millis(600);
/// How long a message sent before its card is ready waits for it.
pub(super) const WAIT: Duration = Duration::from_secs(2);

/// A card as the composer and pending rows hold it: what the core made,
/// and its picture decoded here.
#[derive(Clone)]
pub(super) struct Made {
    pub(super) card: Card,
    pub(super) image: Option<Arc<RenderImage>>,
}

impl Made {
    fn shown(&self) -> LinkPreview {
        LinkPreview {
            url: self.card.url.clone(),
            title: self.card.title.clone(),
            description: self.card.description.clone(),
            site: self.card.site.clone(),
            image: self.card.image.as_ref().map(|i| (i.width, i.height)),
        }
    }
}

#[derive(Clone, Default)]
enum Fetch {
    /// Waiting for typing to pause.
    #[default]
    Idle,
    Loading,
    Ready(Made),
    /// The link said nothing to show.
    Nothing,
}

/// The card for the link being written.
#[derive(Default)]
pub(super) struct Composing {
    /// The link it is for: the first in the box, kept while it stays.
    link: Option<String>,
    fetch: Fetch,
    /// Links to send without a card, until the box is emptied.
    without: std::collections::HashSet<String>,
    debounce: Option<Task<()>>,
}

/// What a pending message does about its card.
#[derive(Clone, Default)]
pub(super) enum DraftPreview {
    #[default]
    None,
    /// Sent before its card was ready: waits for it, up to [`WAIT`].
    Waiting(String),
    Ready(Made),
}

impl DraftPreview {
    pub(super) fn waiting(&self) -> bool {
        matches!(self, Self::Waiting(_))
    }
    pub(super) fn card(&self) -> Option<Card> {
        match self {
            Self::Ready(made) => Some(made.card.clone()),
            _ => None,
        }
    }
    pub(super) fn made(&self) -> Option<&Made> {
        match self {
            Self::Ready(made) => Some(made),
            _ => None,
        }
    }
}

/// For tests and previews: the cards links make, after a delay, in place
/// of the core.
#[cfg(any(test, feature = "preview"))]
pub struct CardsForTest {
    pub cards: HashMap<String, Card>,
    pub delay: Duration,
    /// Links asked for, in order.
    pub asked: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

#[cfg(any(test, feature = "preview"))]
impl gpui::Global for CardsForTest {}

impl Chat {
    /// Cards are made here: the setting is on, the server carries them,
    /// and this person may attach in the channel.
    pub(super) fn previews_allowed(&self, cx: &App) -> bool {
        crate::link_previews::enabled(cx)
            && self
                .session
                .read(cx)
                .connected_view()
                .is_some_and(|v| v.community.server.has("link.preview") && v.text.can_attach)
    }

    /// The box changed: the card follows its first link, fetched once
    /// typing pauses. A link already carded stays while it is there.
    pub(super) fn preview_typed(&mut self, cx: &mut Context<Self>) {
        let value = self.composer.read(cx).value().to_owned();
        if value.trim().is_empty() {
            self.composing = Composing::default();
            return;
        }
        if matches!(self.write, Write::Edit(_)) || !self.previews_allowed(cx) {
            self.composing.link = None;
            self.composing.fetch = Fetch::Idle;
            self.composing.debounce = None;
            return;
        }
        let links = link_preview::body_links(&value);
        let keep = (self.composing.link.as_ref()).is_some_and(|l| links.contains(l));
        if keep {
            // Not fetched yet: wait for typing to pause again.
            if matches!(self.composing.fetch, Fetch::Idle) {
                self.arm_preview(cx);
            }
            return;
        }
        let next = links
            .into_iter()
            .find(|l| !self.composing.without.contains(l));
        self.composing.link = next;
        self.composing.fetch = Fetch::Idle;
        self.composing.debounce = None;
        if self.composing.link.is_some() {
            self.arm_preview(cx);
        }
    }

    fn arm_preview(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.composing.link.clone() else {
            return;
        };
        let timer = cx.background_executor().timer(DEBOUNCE);
        self.composing.debounce = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |chat, cx| {
                if chat.composing.link.as_ref() == Some(&link)
                    && matches!(chat.composing.fetch, Fetch::Idle)
                {
                    chat.composing.fetch = Fetch::Loading;
                    chat.fetch_preview(link, cx);
                }
            });
        }));
    }

    /// Asks for a card; the composer and any message waiting for it get it.
    fn fetch_preview(&mut self, link: String, cx: &mut Context<Self>) {
        #[cfg(any(test, feature = "preview"))]
        let canned = cx.try_global::<CardsForTest>().map(|t| {
            t.asked.borrow_mut().push(link.clone());
            (t.cards.get(&link).cloned(), t.delay)
        });
        #[cfg(not(any(test, feature = "preview")))]
        let canned: Option<(Option<Card>, Duration)> = None;
        let job = match canned {
            Some((card, delay)) => {
                let timer = cx.background_executor().timer(delay);
                Box::pin(async move {
                    timer.await;
                    card
                })
            }
            None => self.session.read(cx).link_preview(link.clone()),
        };
        let still = cx.reduce_motion();
        cx.spawn(async move |this, cx| {
            let card = job.await;
            let made = match card {
                Some(card) => {
                    let jpeg = card.image.as_ref().map(|i| i.jpeg.clone());
                    let image = match jpeg {
                        Some(jpeg) => {
                            cx.background_executor()
                                .spawn(async move { media::decode(&jpeg, "image/jpeg", still) })
                                .await
                        }
                        None => None,
                    };
                    Some(Made { card, image })
                }
                None => None,
            };
            let _ = this.update(cx, |chat, cx| chat.preview_made(&link, made, cx));
        })
        .detach();
    }

    fn preview_made(&mut self, link: &str, made: Option<Made>, cx: &mut Context<Self>) {
        if self.composing.link.as_deref() == Some(link)
            && matches!(self.composing.fetch, Fetch::Loading)
        {
            self.composing.fetch = match &made {
                Some(m) => Fetch::Ready(m.clone()),
                None => Fetch::Nothing,
            };
        }
        self.drafts_previewed(link, made, cx);
    }

    /// Messages waiting for `link`'s card get it, or go without.
    fn drafts_previewed(&mut self, link: &str, made: Option<Made>, cx: &mut Context<Self>) {
        let mut changed = false;
        for out in self.outbox.values_mut() {
            for p in out.items_mut() {
                if matches!(&p.draft.preview, DraftPreview::Waiting(l) if l == link) {
                    p.draft.preview = match &made {
                        Some(m) => DraftPreview::Ready(m.clone()),
                        None => DraftPreview::None,
                    };
                    changed = true;
                }
            }
        }
        if changed {
            self.sync(cx);
        }
        cx.notify();
    }

    /// × on the composer's card: this link goes without one.
    pub(super) fn send_without_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(link) = self.composing.link.take() {
            self.composing.without.insert(link);
        }
        self.composing.fetch = Fetch::Idle;
        self.composing.debounce = None;
        // A later link in the box may have one instead.
        self.preview_typed(cx);
        cx.notify();
    }

    /// Enter: the card for a message about to be sent. One still being
    /// made is waited for, briefly, while the message shows pending.
    pub(super) fn take_preview(&mut self, body: &str, cx: &mut Context<Self>) -> DraftPreview {
        let composing = std::mem::take(&mut self.composing);
        let Some(link) = composing.link.filter(|_| self.previews_allowed(cx)) else {
            return DraftPreview::None;
        };
        if !link_preview::body_links(body).contains(&link) {
            return DraftPreview::None;
        }
        match composing.fetch {
            Fetch::Ready(made) => DraftPreview::Ready(made),
            Fetch::Nothing => DraftPreview::None,
            fetch => {
                if matches!(fetch, Fetch::Idle) {
                    self.fetch_preview(link.clone(), cx);
                }
                let timer = cx.background_executor().timer(WAIT);
                let waited = link.clone();
                cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |chat, cx| chat.drafts_previewed(&waited, None, cx));
                })
                .detach();
                DraftPreview::Waiting(link)
            }
        }
    }

    /// The composer's card, with its ×: a new message's, or the one of
    /// the message being edited until × takes it away.
    pub(super) fn composer_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !crate::link_previews::enabled(cx) {
            return None;
        }
        let (shown, picture, label) = match self.write {
            Write::Edit(id) => {
                if self.edit_preview_removed {
                    return None;
                }
                let m = self.messages.iter().find(|m| m.id == id)?;
                let p = m.preview.clone()?;
                let picture = p
                    .image
                    .and_then(|_| self.picture((id, PREVIEW), "image/jpeg", cx));
                (p, picture, "Remove preview")
            }
            _ => match &self.composing.fetch {
                Fetch::Ready(made) => (made.shown(), made.image.clone(), "Send without preview"),
                _ => return None,
            },
        };
        let card = card("vcompose-card", 0, &shown, picture, true, true, None);
        Some(
            div()
                .flex()
                .px(theme::sp(12.))
                .pt(theme::sp(10.))
                .child(
                    div()
                        .id("vcompose-preview")
                        .relative()
                        .min_w_0()
                        .child(card)
                        .child(
                            div()
                                .absolute()
                                .top(theme::sp(4.))
                                .right(theme::sp(4.))
                                .debug_selector(|| "vcompose-preview-remove".into())
                                .child(
                                    IconButton::new("vcompose-preview-remove", "close", label)
                                        .icon_size(theme::sp(14.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if matches!(this.write, Write::Edit(_)) {
                                                this.edit_preview_removed = true;
                                                cx.notify();
                                            } else {
                                                this.send_without_preview(cx);
                                            }
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Text put in the message box, not being typed.
    #[cfg(feature = "preview")]
    pub fn fixture_draft(&mut self, body: &str, cx: &mut Context<Self>) {
        self.composer.update(cx, |f, cx| f.set_value(body, cx));
    }

    /// The preview's state with a link typed and its card made.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_composer_card(
        &mut self,
        body: &str,
        card: Card,
        image: Option<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer.update(cx, |f, cx| f.set_value(body, cx));
        window.focus(&self.composer.focus_handle(cx), cx);
        self.composing.link = Some(card.url.clone());
        self.composing.fetch = Fetch::Ready(Made { card, image });
        self.composing.debounce = None;
        cx.notify();
    }

    /// What goes under a message's text for its links: its card, and Play
    /// for a link that plays, on the card if that is the card's link, else
    /// in a slim row. Nothing is fetched for the row. While the link plays
    /// here, its player is where the card's picture was, or under the row.
    pub(super) fn message_card(
        &mut self,
        m: &Message,
        view: &View,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !crate::link_previews::enabled(cx) {
            return None;
        }
        let plays = playable(m);
        let Some(p) = m.preview.as_ref().filter(|_| m.command.is_none()) else {
            return plays.map(|media| self.play_row(m.id, media, view, cx));
        };
        let on_card = plays.is_some() && watch::parse(&p.url) == plays;
        let (carded, row) = if on_card {
            (plays, None)
        } else {
            (
                None,
                plays.map(|media| self.play_row(m.id, media, view, cx)),
            )
        };
        let mut shown = p.clone();
        let playing = carded.is_some() && self.personal.read(cx).plays_in(m.id);
        let key = (m.id, PREVIEW);
        let picture = p.image.and_then(|_| self.picture(key, "image/jpeg", cx));
        if playing || matches!(self.pictures.get(&key), Some(Picture::Failed)) {
            shown.image = None;
        }
        let title = Some(p.title.clone());
        let press = (carded.clone()).map(|media| self.play_press(m.id, media, title.clone(), cx));
        let buttons = carded.map(|media| self.play_buttons(m.id, media, title, view, cx));
        let player = (playing)
            .then(|| self.personal.update(cx, |p, cx| p.inline(cx)))
            .flatten();
        let wide = self.personal.read(cx).width().max(WIDE.0) - WIDE.0;
        Some(
            div()
                .mt(theme::sp(6.))
                .child(
                    card("vcard", m.id as usize, &shown, picture, false, false, press)
                        // Twitch's player is wider than a picture.
                        .when(playing, |d| d.max_w(theme::sp(CARD_WIDTH + wide)))
                        .children(player)
                        .children(buttons),
                )
                .children(row)
                .into_any_element(),
        )
    }

    /// A message's link that plays, without a card: the service's name and
    /// Play, from the link's text alone. While it plays here its title is
    /// known, and its player is between the two.
    fn play_row(&self, id: u64, media: Media, view: &View, cx: &mut Context<Self>) -> AnyElement {
        let service = media.provider.label();
        let playing = self.personal.read(cx).plays_in(id);
        let title = playing.then(|| self.personal.read(cx).title());
        let player = (playing)
            .then(|| self.personal.update(cx, |p, cx| p.inline(cx)))
            .flatten();
        div()
            .id(("vplay-row", id as usize))
            .debug_selector(|| "vplay-row".into())
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!("{service} link")))
            .flex()
            .mt(theme::sp(6.))
            .map(|d| {
                if playing {
                    d.flex_col().gap(theme::sp(8.))
                } else {
                    d.items_center().gap(theme::sp(12.))
                }
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .max_w_full()
                    .gap(theme::sp(8.))
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(div().flex_none().child(service))
                    .children(title.map(|title| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::TEXT_2)
                            .child(title)
                    })),
            )
            .children(player)
            .child(self.play_buttons(id, media, None, view, cx))
            .into_any_element()
    }

    /// Plays `media` in message `id`, for this person alone.
    fn play_press(
        &self,
        id: u64,
        media: Media,
        title: Option<String>,
        cx: &mut Context<Self>,
    ) -> (SharedString, Press) {
        let says = format!("Play {}, only for you", called(&media, &title));
        let press = cx.listener(move |this, _: &ClickEvent, _, cx| {
            let (media, title) = (media.clone(), title.clone());
            this.personal
                .update(cx, |p, cx| p.play(media, title, id, cx));
        });
        (says.into(), Box::new(press))
    }

    /// Play, or while it plays in this message Stop and what the player's
    /// own controls don't do; and Watch together where `/watch` with the
    /// link would be taken up. `title` is the card's.
    fn play_buttons(
        &self,
        id: u64,
        media: Media,
        title: Option<String>,
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let together = media.together_on(&view.community.server) && can_watch(view);
        let what = called(&media, &title);
        let (url, known) = (media.url.clone(), title.clone());
        let button = |key: &'static str, at: &'static str, icon, label, says: SharedString| {
            (
                div().flex_none().debug_selector(move || at.into()),
                Button::new((key, id as usize), label)
                    .small()
                    .icon(icon)
                    .icon_size(theme::sp(16.))
                    .title(says),
            )
        };
        let mut row = div().flex().flex_wrap().items_center().gap(theme::sp(8.));
        let playing = self.personal.read(cx).plays_in(id);
        // One button: it keeps the keyboard as it changes.
        row = if playing {
            let says = format!("Stop {what}").into();
            let (at, stop) = button("vplay", "vplay-stop", "stop", "Stop", says);
            let personal = self.personal.clone();
            row.child(at.child(stop.on_click(move |_, _, cx| {
                personal.update(cx, |p, cx| p.close(cx));
            })))
        } else {
            let (says, press) = self.play_press(id, media, title, cx);
            let (at, play) = button("vplay", "vplay", "play_arrow", "Play", says);
            row.child(at.child(play.on_click(press)))
        };
        if together {
            let (at, watch) = button(
                "vplay-together",
                "vplay-together",
                "smart_display",
                "Watch together",
                format!("Watch {what} together with your voice channel").into(),
            );
            row = row.child(at.child(watch.on_click(cx.listener(move |this, _, _, cx| {
                this.watch_link(&url, known.clone(), cx);
            }))));
        }
        if playing {
            row = row.children(self.personal.update(cx, |p, cx| p.controls(cx)));
        }
        row.into_any_element()
    }

    /// The player came to a message or left one: the row is measured again,
    /// as one out of sight wouldn't be.
    pub(super) fn player_changed(&mut self, cx: &mut Context<Self>) {
        let now = self.personal.read(cx).plays().map(|(message, _)| message);
        let before = std::mem::replace(&mut self.played_in, now);
        if before != now {
            for ix in [before, now]
                .into_iter()
                .flatten()
                .filter_map(|id| self.item_of(id))
            {
                self.list.remeasure_items(ix..ix + 1);
            }
        }
        cx.notify();
    }

    /// The list's item of message `id`; the first is the start row.
    pub(super) fn item_of(&self, id: u64) -> Option<usize> {
        (self.messages.iter())
            .position(|m| m.id == id)
            .map(|i| i + 1)
    }

    /// Once the channel's messages are in: ends the player whose message was
    /// deleted, or edited to something else. One further back than what is
    /// loaded plays on.
    pub(super) fn keep_player(&mut self, cx: &mut Context<Self>) {
        let Some((id, media)) = self.personal.read(cx).plays() else {
            return;
        };
        let session = self.session.read(cx);
        let Some(text) = session.connected_view().map(|v| &v.text) else {
            return;
        };
        if text.loading || text.channel != session.shown() {
            return;
        }
        let keep = match self.messages.iter().find(|m| m.id == id) {
            Some(m) => playable(m).as_ref() == Some(media),
            None => text.has_before && self.messages.first().is_some_and(|m| id < m.id),
        };
        if !keep {
            self.personal.update(cx, |p, cx| p.close(cx));
        }
    }

    /// Above the message box while the player's message is out of sight.
    pub(super) fn player_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (state, title) = self.personal.read(cx).out_of_sight()?;
        let id = self.personal.read(cx).plays()?.0;
        let there = self.item_of(id).is_some();
        let (mute, stop) = self.personal.update(cx, |p, cx| {
            (
                p.mute_button("vplayer-bar-mute", cx),
                p.stop_button("vplayer-bar-stop", cx),
            )
        });
        let words = SharedString::from(format!("{state} · {title}"));
        let icon = if state == "Paused" {
            "pause"
        } else {
            "play_arrow"
        };
        Some(
            div()
                .id("vplayer-bar")
                .debug_selector(|| "vplayer-bar".into())
                .role(gpui::Role::Group)
                .aria_label(words.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::sp(8.))
                .mx(theme::sp(16.))
                .py(theme::sp(4.))
                .pl(theme::sp(12.))
                .pr(theme::sp(4.))
                .rounded(theme::RADIUS_CONTROL)
                .bg(theme::RAISED)
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_2)
                .child(Icon::new(icon).size(theme::sp(18.)).color(theme::ACCENT))
                .child(div().flex_1().min_w_0().truncate().child(words))
                .children(mute)
                .when(there, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .debug_selector(|| "vplayer-bar-jump".into())
                            .child(
                                Button::new("vplayer-bar-jump", "Jump to message")
                                    .small()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.chat_hidden {
                                            this.panes.update(cx, |p, cx| p.choose_chat(true, cx));
                                        }
                                        if let Some(ix) = this.item_of(id) {
                                            // At the top: rows below that were
                                            // never drawn have no height yet.
                                            this.list.scroll_to(gpui::ListOffset {
                                                item_ix: ix,
                                                offset_in_item: gpui::px(0.),
                                            });
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                })
                .child(stop)
                .into_any_element(),
        )
    }

    /// A pending message's card, as its sent one will look.
    pub(super) fn pending_card(&self, id: u64, preview: &DraftPreview) -> Option<AnyElement> {
        let made = preview.made()?;
        Some(
            div()
                .mt(theme::sp(6.))
                .opacity(0.6)
                .child(card(
                    "vpending-card",
                    id as usize,
                    &made.shown(),
                    made.image.clone(),
                    false,
                    false,
                    None,
                ))
                .into_any_element(),
        )
    }

    /// Right-click's Remove preview: the message edited to the same text
    /// without its card.
    pub(super) fn remove_preview(&mut self, m: &Message, cx: &mut Context<Self>) {
        let (Some(channel), Content::Text { body, .. }) = (self.shown.clone(), &m.content) else {
            return;
        };
        self.session.read(cx).send(Command::RemovePreview {
            channel,
            id: m.id,
            body: body.clone(),
        });
    }
}

/// The link of `m` that Play is for: its card's if that plays, else the
/// first in its text that does, where a card's link would be looked for.
pub(super) fn playable(m: &Message) -> Option<Media> {
    // A command shows its record, not the words beside it.
    if m.command.is_some() {
        return None;
    }
    let (Content::Text { body, .. } | Content::Unencrypted(body)) = &m.content else {
        return None;
    };
    let carded = m.preview.as_ref().and_then(|p| watch::parse(&p.url));
    carded.or_else(|| {
        // Most messages have no link: not taken apart for one each frame.
        let links = body.contains('.').then(|| link_preview::body_links(body));
        links?.iter().find_map(|link| watch::parse(link))
    })
}

/// A link that plays, for the tooltips and names of its buttons: `title` is
/// its card's.
fn called(media: &Media, title: &Option<String>) -> String {
    (title.clone()).unwrap_or_else(|| format!("this {} link", media.provider.label()))
}

/// The largest wide picture, and the small one beside the text.
const WIDE: (f32, f32) = (400., 225.);
const SMALL: f32 = 80.;
const CARD_WIDTH: f32 = 432.;

/// Whether a picture shows across the card under its text (wide ones) or
/// small beside it.
fn wide((w, h): (u32, u32)) -> bool {
    w >= 300 && w as f32 >= h as f32 * 1.3
}

/// The play button in the middle of a picture that plays.
fn play_mark() -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(theme::sp(48.))
                .rounded(theme::RADIUS_PILL)
                .bg(theme::SCRIM)
                .child(
                    Icon::new("play_arrow")
                        .size(theme::sp(32.))
                        .color(theme::WHITE),
                ),
        )
}

/// A link card, as Discord draws one: a bar down its left, the site, the
/// title (opens the link), up to three lines of description, and its
/// picture beside or under them. Its picture's box keeps its size while
/// the picture loads. `compact` cards are smaller. With `play`, a wide
/// picture has a play button over it and plays instead of opening the link.
pub(super) fn card(
    name: &'static str,
    n: usize,
    p: &LinkPreview,
    picture: Option<Arc<RenderImage>>,
    compact: bool,
    room_for_close: bool,
    play: Option<(SharedString, Press)>,
) -> gpui::Stateful<gpui::Div> {
    let part = |what: &str| (SharedString::from(format!("{name}-{what}")), n);
    let url = lines::safe_url(&p.url);
    let open = move |url: Option<String>| {
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            if let Some(url) = &url {
                cx.open_url(url);
            }
        }
    };
    let scale = if compact { 0.75 } else { 1. };
    let image = p.image.map(|size| {
        // A compact card keeps its picture small, beside the text.
        let wide = wide(size) && !compact;
        let (w, h) = if wide {
            media::fit(size.0 as f32, size.1 as f32, WIDE.0 * scale, WIDE.1 * scale)
        } else {
            media::fit(size.0 as f32, size.1 as f32, SMALL * scale, SMALL * scale)
        };
        let play = play.filter(|_| wide);
        let (label, plays, press) = match play {
            Some((label, press)) => (label, true, press),
            None => {
                let press: Press = Box::new(open(url.clone()));
                (format!("Open {}", p.title).into(), false, press)
            }
        };
        let frame = div()
            .id(part("picture"))
            .debug_selector(move || format!("{name}-picture"))
            .relative()
            .flex_none()
            .w(theme::sp(w))
            .h(theme::sp(h))
            .rounded(theme::RADIUS_CONTROL)
            .overflow_hidden()
            .bg(theme::RAISED)
            .cursor_pointer()
            .role(if plays {
                gpui::Role::Button
            } else {
                gpui::Role::Link
            })
            .aria_label(label)
            .on_click(press)
            .when_some(picture, |d, p| {
                d.child(img(p).size_full().object_fit(gpui::ObjectFit::Cover))
            })
            .when(plays, |d| d.child(play_mark()));
        (wide, frame)
    });
    let title = div()
        .id(part("title"))
        .text_size(if compact {
            theme::TEXT_CONTROL
        } else {
            theme::TEXT_BODY
        })
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::ACCENT_TEXT)
        .line_height(gpui::relative(1.35))
        .line_clamp(2)
        .text_ellipsis()
        .cursor_pointer()
        .role(gpui::Role::Link)
        .aria_label(SharedString::from(p.title.clone()))
        .hover(|s| s.underline())
        .on_click(open(url))
        .child(p.title.clone());
    let text = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(theme::sp(4.))
        .when_some(p.site.clone(), |d, site| {
            d.child(
                div()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .truncate()
                    .child(site),
            )
        })
        .child(title)
        .when_some(p.description.clone(), |d, words| {
            d.child(
                div()
                    .text_size(if compact {
                        theme::TEXT_META
                    } else {
                        theme::TEXT_CONTROL
                    })
                    .text_color(theme::TEXT_2)
                    .line_height(gpui::relative(1.4))
                    .line_clamp(if compact { 2 } else { 3 })
                    .text_ellipsis()
                    .child(words),
            )
        });
    let (beside, under) = match image {
        Some((true, frame)) => (None, Some(frame)),
        Some((false, frame)) => (Some(frame), None),
        None => (None, None),
    };
    div()
        .id((name, n))
        .debug_selector(move || name.to_owned())
        .role(gpui::Role::Article)
        .aria_label(SharedString::from(format!("Link preview: {}", p.title)))
        .flex()
        .flex_col()
        .gap(theme::sp(if compact { 8. } else { 12. }))
        .max_w(theme::sp(CARD_WIDTH * scale))
        .pl(theme::sp(if compact { 10. } else { 12. }))
        .pr(theme::sp(if compact { 10. } else { 16. }))
        .pt(theme::sp(if compact { 6. } else { 8. }))
        .pb(theme::sp(if compact { 10. } else { 16. }))
        .rounded(theme::RADIUS_CONTROL)
        .border_l_4()
        .border_color(theme::CONTROL_HOVER)
        .bg(theme::SURFACE)
        .child(
            div()
                .flex()
                .items_start()
                .gap(theme::sp(16.))
                // Room for the composer's ×, in the corner.
                .when(room_for_close, |d| d.pr(theme::sp(22.)))
                .child(text)
                .children(beside),
        )
        .children(under)
}
