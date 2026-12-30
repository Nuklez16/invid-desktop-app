//! Going to one message: from a search result or a reply's original, in
//! this channel, another, or a thread. The core opens the place and loads
//! its history back to the message; then it is scrolled to and lit up for
//! a moment.
use super::*;
use invid_core::text::{Show, TextView};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

/// How long the message found stays lit.
const LIT: Duration = Duration::from_millis(2500);

/// Numbers every jump of this run, on whichever server.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// A message being gone to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Going {
    server: String,
    /// The channel chosen for it: a thread's channel, for a thread.
    place: String,
    show: Show,
}

/// Whether the text open is what `shown`, the channel chosen, stands for:
/// its own, or a thread of it.
pub(super) fn in_place(text: &TextView, shown: Option<&str>) -> bool {
    text.channel.as_deref() == shown || (shown.is_some() && text.parent.as_deref() == shown)
}

/// The place messages are read and written in, as the message box names it,
/// and whether this person may write there.
pub(super) fn place(view: &View) -> Option<(String, bool)> {
    let text = &view.text;
    let id = text.parent.as_deref().or(text.channel.as_deref())?;
    let channel = model::find_channel(&view.channels, id)?;
    Some(match &text.thread {
        Some(thread) => (
            thread.name.clone(),
            channel.allowed && (!thread.locked || text.can_manage),
        ),
        None if channel.voice => (channel.name.to_owned(), channel.allowed),
        None => (format!("#{}", channel.name), channel.allowed),
    })
}

impl Chat {
    /// Goes to message `id` of a channel, or of a thread of channel `parent`.
    pub(in crate::screens::voice) fn go_to(
        &mut self,
        channel: String,
        parent: Option<String>,
        id: u64,
        cx: &mut Context<Self>,
    ) {
        let show = Show {
            channel,
            parent,
            message: id,
            number: NEXT.fetch_add(1, Ordering::Relaxed),
        };
        let place = show.parent.clone().unwrap_or_else(|| show.channel.clone());
        if self.chat_hidden {
            self.panes.update(cx, |p, cx| p.choose_chat(true, cx));
        }
        self.going = Some(Going {
            server: self.session.read(cx).viewed_address(),
            place: place.clone(),
            show: show.clone(),
        });
        self.session.update(cx, |s, cx| {
            if s.shown().as_ref() != Some(&place) {
                s.select(place, cx);
            }
            s.send(Command::ShowText(show));
        });
        cx.notify();
    }

    /// Whether a message on its way opens its own place: the channel chosen
    /// is not opened meanwhile. One for somewhere since left is forgotten.
    pub(super) fn still_going(&mut self, shown: Option<&str>, server: &str) -> bool {
        self.going =
            (self.going.take()).filter(|g| g.server == server && Some(g.place.as_str()) == shown);
        self.going.is_some()
    }

    /// Once the core has loaded back to the message: shows it.
    pub(super) fn arrive(&mut self, cx: &mut Context<Self>) {
        let Some(going) = &self.going else { return };
        let session = self.session.read(cx);
        let Some(text) = session.connected_view().map(|v| &v.text) else {
            return;
        };
        if text.reached != going.show.number {
            return;
        }
        let (channel, id) = (going.show.channel.clone(), going.show.message);
        self.going = None;
        let found = (self.shown.as_ref() == Some(&channel))
            .then(|| self.item_of(id))
            .flatten();
        let Some(item) = found else {
            toast::show(
                Toast::info(
                    "Couldn't go to that message",
                    "It may have been deleted, or be too far back.",
                ),
                cx,
            );
            // A thread that is gone: its channel shows.
            cx.notify();
            return;
        };
        // At the top: rows below that were never drawn have no height yet.
        self.shift = Default::default();
        self.list.scroll_to(gpui::ListOffset {
            item_ix: item,
            offset_in_item: gpui::px(0.),
        });
        self.settle = 2;
        self.lit = Some(id);
        self.lit_until = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LIT).await;
            let _ = this.update(cx, |chat, cx| {
                chat.lit = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Lights the newest message, as if it had been gone to.
    #[cfg(any(test, feature = "preview"))]
    pub(in crate::screens::voice) fn light_for_test(&mut self, cx: &mut Context<Self>) {
        self.lit = self.messages.last().map(|m| m.id);
        cx.notify();
    }

    /// Over a thread's messages: its name, and the way back to its channel.
    pub(super) fn thread_bar(&self, view: &View, cx: &mut Context<Self>) -> Option<AnyElement> {
        let parent = view.text.parent.clone()?;
        let thread = view.text.thread.as_ref()?;
        let channel = model::find_channel(&view.channels, &parent)?
            .name
            .to_owned();
        let back = format!("Back to {channel}");
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::sp(8.))
                .py(theme::sp(6.))
                .pl(theme::sp(12.))
                .pr(theme::sp(16.))
                .border_b_1()
                .border_color(theme::BORDER)
                .child(div().debug_selector(|| "vthread-back".into()).child(
                    IconButton::new("vthread-back", "arrow_back", back).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let parent = parent.clone();
                            this.session.update(cx, |s, cx| s.select(parent, cx));
                        },
                    )),
                ))
                .child(Icon::new("forum").size(theme::sp(18.)).color(theme::TEXT_3))
                .child(
                    div()
                        .debug_selector(|| "vthread-name".into())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(thread.name.clone()),
                )
                .into_any_element(),
        )
    }
}
