//! What webhooks' and bots' messages have besides text: the embed cards
//! (`invid_core::text::Embed`), drawn as Discord draws them, the picture a
//! webhook gives itself, and the question before a link whose text hides
//! its address is opened.
//!
//! Every link here asks first except addresses written out in a text: a
//! title or a name says nothing of where it leads. No picture is ever
//! fetched from its address; one that wasn't delivered is a link to it.
use super::*;
use crate::ui::{Dialog, dialog::dialog_text, focus, tooltip};
use invid_core::text::{
    Embed,
    embed::{EmbedField, EmbedPicture, picture_index},
};
use std::ops::Range;

/// The widest card.
const WIDTH: f32 = 520.;
/// The largest picture under the text, and the one beside it.
const IMAGE: (f32, f32) = (400., 300.);
const THUMBNAIL: f32 = 80.;
/// The least either side of a picture is drawn.
const LEAST: f32 = 16.;
/// The most fields side by side.
const COLUMNS: usize = 3;
/// How far from now a time still reads as a message's does, without a year.
const RECENT: i64 = 180 * 24 * 60 * 60;

/// The fields of each line: neighbours that are inline together, up to
/// three, and any other alone.
fn field_rows(fields: &[EmbedField]) -> Vec<Range<usize>> {
    let mut rows: Vec<Range<usize>> = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        match rows.last_mut() {
            Some(row) if field.inline && fields[row.start].inline && row.len() < COLUMNS => {
                row.end = i + 1;
            }
            _ => rows.push(i..i + 1),
        }
    }
    rows
}

/// An embed's time, in seconds: as a message's, with the year when it is
/// long ago or far ahead.
fn embed_time(at: i64) -> String {
    let now = (super::super::session::now_ms() / 1000) as i64;
    if (now - at).abs() < RECENT {
        invid_core::local_time::message_time(at)
    } else {
        invid_core::local_time::date_time(at)
    }
}

/// A picture that was delivered: where it is, itself once it is here, and
/// its size in pixels if that is known.
struct Delivered {
    key: Key,
    picture: Option<Arc<RenderImage>>,
    size: Option<(f32, f32)>,
}

impl Chat {
    /// Picture `n` of `m`, unless it wasn't delivered or can't be shown.
    fn delivered(&mut self, m: &Message, n: usize, cx: &mut Context<Self>) -> Option<Delivered> {
        let slot = m.pictures.get(n).filter(|p| p.id.is_some())?;
        let key = (m.id, picture_index(n));
        // Large only where it is drawn large or opens in the viewer.
        let large = (m.embeds.iter())
            .flat_map(|e| [&e.image, &e.thumbnail])
            .any(|p| p.as_ref().is_some_and(|p| p.slot == Some(n)));
        let picture = if large {
            self.picture(key, &slot.mime, cx)
        } else {
            self.picture_as(key, &slot.mime, cx, media::decode_icon)
        };
        if matches!(self.pictures.get(&key), Some(Picture::Failed)) {
            return None;
        }
        let known = slot.size.map(|(w, h)| (w as f32, h as f32));
        let size = known.or_else(|| {
            let size = picture.as_ref()?.size(0);
            Some((size.width.0 as f32, size.height.0 as f32))
        });
        Some(Delivered { key, picture, size })
    }

    /// The picture beside a message: what a webhook gave itself for it, else
    /// its author's.
    pub(super) fn author_picture(
        &mut self,
        m: &Message,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        match m.shown_picture.and_then(|n| self.delivered(m, n, cx)) {
            Some(own) => own.picture,
            None => self.avatar(m.author_avatar.as_deref(), cx),
        }
    }

    /// The cards under a message's text.
    pub(super) fn embed_cards(
        &mut self,
        m: &Message,
        view: &View,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // After the body's, in the selection's order.
        let mut part = markup::MAX_BLOCKS;
        (m.embeds.iter().enumerate())
            .map(|(i, e)| self.embed_card(m, i, e, &mut part, view, cx))
            .collect()
    }

    fn embed_card(
        &mut self,
        m: &Message,
        i: usize,
        e: &Embed,
        part: &mut usize,
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let element = (m.id as usize).wrapping_mul(16) + i;
        let author = e.author.as_ref().map(|a| {
            let icon = self.small_icon(m, a.icon.as_ref(), 24., cx);
            let name = div()
                .id(("vembed-author", element))
                .min_w_0()
                .text_size(theme::TEXT_CONTROL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::TEXT)
                .line_height(gpui::relative(1.35))
                .map(|d| self.leads(d, &a.name, a.url.as_ref(), cx))
                .child(a.name.clone());
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .children(icon)
                .child(name)
        });
        let title = e.title.as_ref().map(|title| {
            div()
                .id(("vembed-title", element))
                .debug_selector(move || format!("vembed-title-{element}"))
                .text_size(theme::TEXT_BODY)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if e.url.is_some() {
                    theme::ACCENT_TEXT
                } else {
                    theme::TEXT
                })
                .line_height(gpui::relative(1.35))
                .map(|d| self.leads(d, title, e.url.as_ref(), cx))
                .child(title.clone())
        });
        let description =
            (e.description.as_ref()).map(|words| self.embed_text(m, words, part, view, cx));
        let mut rows = Vec::new();
        for row in field_rows(&e.fields) {
            let mut line = div().flex().gap(theme::sp(12.));
            for f in &e.fields[row] {
                let value = self.embed_text(m, &f.value, part, view, cx);
                line = line.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(theme::sp(2.))
                        .when(!f.name.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(theme::TEXT_CONTROL)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::TEXT)
                                    .line_height(gpui::relative(1.4))
                                    .child(f.name.clone()),
                            )
                        })
                        .child(value),
                );
            }
            rows.push(line);
        }
        let thumbnail = (e.thumbnail.as_ref()).map(|p| {
            let most = (THUMBNAIL, THUMBNAIL);
            self.embed_picture(m, ("vembed-thumbnail", element), "Thumbnail", p, most, cx)
        });
        let (thumbnail, thumbnail_link) = match thumbnail {
            Some(Ok(frame)) => (Some(frame), None),
            Some(Err(link)) => (None, link),
            None => (None, None),
        };
        let image = (e.image.as_ref()).map(|p| {
            match self.embed_picture(m, ("vembed-image", element), "Picture", p, IMAGE, cx) {
                Ok(frame) => Some(frame),
                Err(link) => link,
            }
        });
        let said = [
            e.footer.as_ref().map(|f| f.text.clone()),
            e.timestamp.map(embed_time),
        ];
        let said: Vec<String> = said.into_iter().flatten().collect();
        let footer_icon = e.footer.as_ref().and_then(|f| f.icon.as_ref());
        let footer = (!said.is_empty()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .children(self.small_icon(m, footer_icon, 20., cx))
                .child(
                    div()
                        .min_w_0()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .line_height(gpui::relative(1.4))
                        .child(said.join(" · ")),
                )
        });
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(theme::sp(8.))
            .children(author)
            .children(title)
            .children(description)
            .children(rows);
        div()
            .id(("vembed", element))
            .debug_selector(move || format!("vembed-{element}"))
            .role(gpui::Role::Article)
            .aria_label(SharedString::from(format!("Embed: {}", e.headline())))
            .mt(theme::sp(6.))
            .w_full()
            .max_w(theme::sp(WIDTH))
            .flex()
            .flex_col()
            .gap(theme::sp(12.))
            .pl(theme::sp(12.))
            .pr(theme::sp(16.))
            .pt(theme::sp(10.))
            .pb(theme::sp(14.))
            .rounded(theme::RADIUS_CONTROL)
            .border_l_4()
            .border_color(e.colour.map_or(theme::CONTROL_HOVER, gpui::rgb))
            .bg(theme::SURFACE)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(theme::sp(16.))
                    .child(text)
                    .children(thumbnail),
            )
            .children(thumbnail_link)
            .children(image.flatten())
            .children(footer)
            .into_any_element()
    }

    /// A text with formatting, masked links, mentions and emoji.
    fn embed_text(
        &mut self,
        m: &Message,
        words: &str,
        part: &mut usize,
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let first = *part;
        let is_custom = |n: &str| view.community.emojis.iter().any(|e| e.name == n);
        let mut parts = lines::formatted_with(words, m.kind.markup(), &is_custom);
        // The limits on embeds keep them well below this.
        parts.truncate(MESSAGE_PARTS.saturating_sub(first));
        *part += parts.len();
        // Spoilers are numbered from 0 in each text; what is shown of them is
        // kept by message.
        for p in &mut parts {
            if let lines::Part::Inline { runs, .. } = p {
                for (style, _) in runs {
                    style.spoiler = style.spoiler.map(|n| n + first * MESSAGE_PARTS);
                }
            }
        }
        let pieces: Vec<Piece> = lines::read_pieces(&parts).cloned().collect();
        let emoji = self.emoji_pictures(&pieces, view, cx);
        let this = cx.entity().downgrade();
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(4.))
            .text_size(theme::TEXT_CONTROL)
            .line_height(gpui::relative(1.45))
            .text_color(theme::TEXT_2)
            .whitespace_normal()
            .children(self.rich_blocks(m, first, &parts, false, view, &emoji, &this))
            .into_any_element()
    }

    /// Makes `d`, which shows `name`, a link to `url` if there is one.
    fn leads(
        &self,
        d: gpui::Stateful<gpui::Div>,
        name: &str,
        url: Option<&String>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let Some(url) = url.cloned() else {
            return d;
        };
        d.keyboard()
            .role(gpui::Role::Link)
            .aria_label(SharedString::from(name.to_owned()))
            .cursor_pointer()
            .hover(|s| s.underline())
            .tooltip(tooltip(markup::real_address(&url)))
            .on_click(cx.listener(move |this, _, _, cx| this.ask_link(&url, cx)))
    }

    /// The round picture before an author or a footer, while it is here.
    fn small_icon(
        &mut self,
        m: &Message,
        icon: Option<&EmbedPicture>,
        size: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picture = self.delivered(m, icon?.slot?, cx)?.picture?;
        Some(
            div()
                .flex_none()
                .size(theme::sp(size))
                .rounded(theme::RADIUS_PILL)
                .overflow_hidden()
                .child(
                    img(picture)
                        .size_full()
                        .rounded(theme::RADIUS_PILL)
                        .object_fit(gpui::ObjectFit::Cover),
                )
                .into_any_element(),
        )
    }

    /// A picture within `most`, its box kept while it loads, which opens in
    /// the viewer; or for one that wasn't delivered, the link to it.
    fn embed_picture(
        &mut self,
        m: &Message,
        (name, element): (&'static str, usize),
        what: &'static str,
        p: &EmbedPicture,
        most: (f32, f32),
        cx: &mut Context<Self>,
    ) -> Result<AnyElement, Option<AnyElement>> {
        let Some(delivered) = p.slot.and_then(|n| self.delivered(m, n, cx)) else {
            return Err(
                (p.url.as_ref()).map(|url| self.picture_link((name, element), what, url, cx))
            );
        };
        let (w, h) = match delivered.size {
            Some((w, h)) => media::fit(w, h, most.0, most.1),
            None => (most.0.min(320.), most.1.min(180.)),
        };
        // However thin it is, there is a box to see and click.
        let (w, h) = (w.max(LEAST), h.max(LEAST));
        let key = delivered.key;
        Ok(div()
            .id((name, element))
            .debug_selector(move || format!("{name}-{element}"))
            .keyboard()
            .flex_none()
            .w(theme::sp(w))
            .h(theme::sp(h))
            .rounded(theme::RADIUS_CONTROL)
            .overflow_hidden()
            .bg(theme::RAISED)
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(format!("Open {}", what.to_lowercase()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.lightbox = Some((vec![key], 0));
                cx.notify();
            }))
            .when_some(delivered.picture, |d, p| {
                d.child(img(p).size_full().object_fit(gpui::ObjectFit::Cover))
            })
            .into_any_element())
    }

    fn picture_link(
        &self,
        (name, element): (&'static str, usize),
        what: &'static str,
        url: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (address, url) = (markup::real_address(url), url.to_owned());
        div()
            .id((name, element))
            .debug_selector(move || format!("{name}-link-{element}"))
            .keyboard()
            .flex()
            .max_w_full()
            .items_center()
            .gap(theme::sp(6.))
            .rounded(theme::RADIUS_CONTROL)
            .text_size(theme::TEXT_META)
            .line_height(gpui::relative(1.4))
            .text_color(theme::ACCENT_TEXT)
            .cursor_pointer()
            .hover(|s| s.underline())
            .role(gpui::Role::Link)
            .aria_label(SharedString::from(format!("{what}: {address}")))
            .tooltip(tooltip(address.clone()))
            .on_click(cx.listener(move |this, _, _, cx| this.ask_link(&url, cx)))
            .child(Icon::new("image").size(theme::sp(16.)).color(theme::TEXT_3))
            .child(div().min_w_0().truncate().child(address))
            .into_any_element()
    }

    // ---- Links that hide their address -------------------------------------

    /// Asks before `url` opens in the browser.
    pub(super) fn ask_link(&mut self, url: &str, cx: &mut Context<Self>) {
        self.leaving = Some(markup::real_address(url));
        cx.notify();
    }

    /// The question, with the whole address as it will be opened.
    pub(super) fn link_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let url = self.leaving.clone()?;
        let open = focus::handle("vlink-open", window, cx);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.leaving = None;
            cx.notify();
        };
        Some(
            Dialog::new(
                "vlink",
                "Open this link?",
                cx.listener(move |this, _: &(), _, cx| close(this, cx))
                    .into_dismiss(),
            )
            .autofocus(&open)
            .child(dialog_text("It opens in your browser, at this address:"))
            .child(
                div()
                    .id("vlink-address")
                    .debug_selector(|| "vlink-address".into())
                    .mt(theme::sp(12.))
                    .px(theme::sp(12.))
                    .py(theme::sp(8.))
                    .rounded(theme::RADIUS_CONTROL)
                    .bg(theme::SUNKEN)
                    .text_size(theme::TEXT_CONTROL)
                    .text_color(theme::TEXT)
                    .whitespace_normal()
                    .child(url.clone()),
            )
            .footer(
                Button::new("vlink-cancel", "Cancel")
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
            )
            .footer(
                div().debug_selector(|| "vlink-open".into()).child(
                    Button::new("vlink-open", "Open link")
                        .primary()
                        .track_focus(&open)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.open_url(&url);
                            close(this, cx);
                        })),
                ),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_fields_stand_together_up_to_three_a_row() {
        let rows = |inline: &[bool]| {
            let fields: Vec<EmbedField> = (inline.iter())
                .map(|inline| EmbedField {
                    name: "n".into(),
                    value: "v".into(),
                    inline: *inline,
                })
                .collect();
            field_rows(&fields)
        };
        assert!(rows(&[]).is_empty());
        assert_eq!(rows(&[true; 4]), vec![0..3, 3..4]);
        assert_eq!(rows(&[false, false]), vec![0..1, 1..2]);
        assert_eq!(rows(&[true, true, false, true]), vec![0..2, 2..3, 3..4]);
    }

    #[test]
    fn a_time_long_ago_has_its_year() {
        assert!(embed_time(0).contains("19"));
        let now = (super::super::super::session::now_ms() / 1000) as i64;
        assert!(embed_time(now).starts_with("Today at"));
    }
}
