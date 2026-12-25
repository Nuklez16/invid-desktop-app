//! Link previews in channel chat (docs/user/link-previews.md): the card
//! made while a link is typed, shown above the message box with an × to
//! send without it; the card a pending message waits for (two seconds at
//! most); and the card under a message's text, before its attachments, with
//! Play on a link a provider's player can play (docs/user/play-links.md).
//! The setting off (`crate::link_previews`) stops all of it.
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
        let card = card("vcompose-card", 0, &shown, picture, true, true);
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
    /// in a slim row. Nothing is fetched for the row.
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
        let Some(p) = m.preview.as_ref() else {
            return plays.map(|media| self.play_row(m.id, media, view, cx));
        };
        let on_card = plays.is_some() && watch::parse(&p.url) == plays;
        let (actions, row) = match plays {
            Some(media) if on_card => {
                let title = Some(p.title.clone());
                (Some(self.play_buttons(m.id, media, title, view, cx)), None)
            }
            Some(media) => (None, Some(self.play_row(m.id, media, view, cx))),
            None => (None, None),
        };
        let key = (m.id, PREVIEW);
        let picture = p.image.and_then(|_| self.picture(key, "image/jpeg", cx));
        let failed = matches!(self.pictures.get(&key), Some(Picture::Failed));
        let shown = if failed {
            LinkPreview {
                image: None,
                ..p.clone()
            }
        } else {
            p.clone()
        };
        Some(
            div()
                .mt(theme::sp(6.))
                .child(
                    card("vcard", m.id as usize, &shown, picture, false, false).children(actions),
                )
                .children(row)
                .into_any_element(),
        )
    }

    /// A message's link that plays, without a card: the service's name and
    /// Play, from the link's text alone.
    fn play_row(&self, id: u64, media: Media, view: &View, cx: &mut Context<Self>) -> AnyElement {
        let service = media.provider.label();
        div()
            .id(("vplay-row", id as usize))
            .debug_selector(|| "vplay-row".into())
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!("{service} link")))
            .flex()
            .items_center()
            .gap(theme::sp(12.))
            .mt(theme::sp(6.))
            .child(
                div()
                    .flex_none()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(service),
            )
            .child(self.play_buttons(id, media, None, view, cx))
            .into_any_element()
    }

    /// Play, for this person alone, and Watch together where `/watch` with
    /// the link would be taken up. `title` is the card's.
    fn play_buttons(
        &self,
        id: u64,
        media: Media,
        title: Option<String>,
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let together = media.together_on(&view.community.server)
            && view.voice.channel.is_some()
            && view.voice.watch.can_start;
        let what =
            (title.clone()).unwrap_or_else(|| format!("this {} link", media.provider.label()));
        let (url, known) = (media.url.clone(), title.clone());
        let button = |key: &'static str, icon, label, says: String| {
            (
                div().flex_none().debug_selector(move || key.into()),
                Button::new((key, id as usize), label)
                    .small()
                    .icon(icon)
                    .icon_size(theme::sp(16.))
                    .title(says),
            )
        };
        let (play_at, play) = button(
            "vplay",
            "play_arrow",
            "Play",
            format!("Play {what}, only for you"),
        );
        let play = play.on_click(cx.listener(move |this, _, _, cx| {
            let (media, title) = (media.clone(), title.clone());
            this.panes.update(cx, |p, cx| p.play(media, title, cx));
        }));
        div()
            .flex()
            .flex_wrap()
            .gap(theme::sp(8.))
            .child(play_at.child(play))
            .when(together, |d| {
                let (at, watch) = button(
                    "vplay-together",
                    "smart_display",
                    "Watch together",
                    format!("Watch {what} together with your voice channel"),
                );
                d.child(at.child(watch.on_click(cx.listener(move |this, _, _, cx| {
                    this.watch_link(&url, known.clone(), cx);
                }))))
            })
            .into_any_element()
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

/// The largest wide picture, and the small one beside the text.
const WIDE: (f32, f32) = (400., 225.);
const SMALL: f32 = 80.;
const CARD_WIDTH: f32 = 432.;

/// Whether a picture shows across the card under its text (wide ones) or
/// small beside it.
fn wide((w, h): (u32, u32)) -> bool {
    w >= 300 && w as f32 >= h as f32 * 1.3
}

/// A link card, as Discord draws one: a bar down its left, the site, the
/// title (opens the link), up to three lines of description, and its
/// picture beside or under them. Its picture's box keeps its size while
/// the picture loads. `compact` cards are smaller.
pub(super) fn card(
    name: &'static str,
    n: usize,
    p: &LinkPreview,
    picture: Option<Arc<RenderImage>>,
    compact: bool,
    room_for_close: bool,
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
        let frame = div()
            .id(part("picture"))
            .flex_none()
            .w(theme::sp(w))
            .h(theme::sp(h))
            .rounded(theme::RADIUS_CONTROL)
            .overflow_hidden()
            .bg(theme::RAISED)
            .cursor_pointer()
            .role(gpui::Role::Link)
            .aria_label(SharedString::from(format!("Open {}", p.title)))
            .on_click(open(url.clone()))
            .when_some(picture, |d, p| {
                d.child(img(p).size_full().object_fit(gpui::ObjectFit::Cover))
            });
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
