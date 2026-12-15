//! The proof screen: the conversation of 02-thread.png as static layout, to
//! check fonts, weights, emoji, icons, the variable-height list, shadows and
//! spacing against 1.0.0. The sidebar and details pane are left empty; their
//! screens are still to be written.
use gpui::{
    AnyElement, AnyView, App, AppContext, Context, Entity, Focusable, FontWeight, IntoElement,
    ListAlignment, ListState, Render, SharedString, Window, div, list, prelude::*, px, relative,
};
use invid_shell::{
    theme,
    ui::{Avatar, FieldEvent, Icon, IconButton, IconButtonSize, Scrollbar, Spaced, TextField},
};

pub fn build(window: &mut Window, cx: &mut App) -> AnyView {
    let composer = cx.new(|cx| {
        TextField::new(cx)
            .chrome(invid_shell::ui::FieldChrome::Bare)
            .multiline(px(160.))
            .placeholder("Message the group")
            .label("Message the group")
    });
    window.focus(&composer.focus_handle(cx), cx);
    cx.new(|cx| {
        cx.subscribe(&composer, |_, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Focused | FieldEvent::Blurred) {
                cx.notify();
            }
        })
        .detach();
        Thread {
            items: ListState::new(ITEMS.len(), ListAlignment::Top, px(200.)),
            composer,
        }
    })
    .into()
}

enum Item {
    Intro,
    Divider(&'static str, bool),
    System(&'static str),
    Message(Message),
}

struct Message {
    author: &'static str,
    time: &'static str,
    me: bool,
    mention: bool,
    reply: Option<(&'static str, &'static str)>,
    /// A leading @name drawn as a mention, then the rest of the text.
    text: (Option<&'static str>, &'static str),
    reaction: Option<(&'static str, usize)>,
}

const fn message(author: &'static str, time: &'static str, text: &'static str) -> Message {
    Message {
        author,
        time,
        me: false,
        mention: false,
        reply: None,
        text: (None, text),
        reaction: None,
    }
}

const ITEMS: &[Item] = &[
    Item::Intro,
    Item::Divider("Today", false),
    Item::System("lockjaw created the group"),
    Item::Message(message(
        "lockjaw",
        "Today at 7:01 AM",
        "Bracket is up, we're on Nuke first.",
    )),
    Item::Message(Message {
        me: true,
        reaction: Some(("\u{1f525}", 1)),
        ..message("NuKleZ", "Today at 7:03 AM", "<img src=x onerror=alert(1)>")
    }),
    Item::Divider("New messages", true),
    Item::Message(Message {
        mention: true,
        text: (Some("@NuKleZ"), " who's free for the semi?"),
        ..message("sn0wman", "Today at 7:35 AM", "")
    }),
    Item::Message(Message {
        reply: Some(("sn0wman", "@NuKleZ who's free for the semi?")),
        ..message(
            "lockjaw",
            "Today at 7:36 AM",
            "Server is live, join when ready.",
        )
    }),
];

const TITLE: &str = "ANZ Open \u{2014} Div 1";

struct Thread {
    items: ListState,
    composer: Entity<TextField>,
}

fn group_avatar(size: f32) -> Avatar {
    Avatar::new(TITLE).icon("group").size(px(size))
}

fn head() -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(theme::PANE_HEAD)
        .pl(px(16.))
        .pr(px(8.))
        .border_b_1()
        .border_color(theme::BORDER)
        .child(group_avatar(32.))
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.3))
                        .truncate()
                        .child(TITLE),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .truncate()
                        .child("3 members"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .w(px(220.))
                        .h(theme::CONTROL_SM)
                        .mr(px(4.))
                        .px(px(8.))
                        .border_1()
                        .border_color(theme::CONTROL_BORDER)
                        .rounded(theme::RADIUS_CONTROL)
                        .bg(theme::SUNKEN)
                        .text_color(theme::TEXT_3)
                        .text_size(theme::TEXT_CONTROL)
                        .child(Icon::new("search").size(px(17.)).color(theme::TEXT_3))
                        .child("Search this chat"),
                )
                .child(IconButton::new("details", "info", "Details").active(true))
                .child(IconButton::new("more", "more_horiz", "More").outlined()),
        )
}

fn intro() -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .pt(px(8.))
        .px(px(20.))
        .pb(px(16.))
        .child(group_avatar(48.))
        .child(
            div()
                .text_size(px(18.))
                .font_weight(FontWeight::BOLD)
                .child(TITLE),
        )
        .child(
            div()
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_3)
                .child("This is the start of the group conversation."),
        )
        .into_any_element()
}

fn divider(label: &'static str, new: bool) -> AnyElement {
    let line = if new {
        theme::ACCENT_LINE
    } else {
        theme::BORDER
    };
    let rule = || div().flex_1().h(px(1.)).bg(line);
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .py(px(if new { 8. } else { 12. }))
        .px(px(20.))
        .child(rule())
        .child(
            Spaced::new(label)
                .uppercase()
                .weight(if new {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                })
                .size(theme::TEXT_OVERLINE)
                .line_height(theme::TEXT_OVERLINE * theme::OVERLINE_LINE_HEIGHT)
                .tracking(theme::OVERLINE_TRACKING)
                .color(if new {
                    theme::ACCENT_TEXT
                } else {
                    theme::TEXT_3
                }),
        )
        .child(rule())
        .into_any_element()
}

fn system(text: &'static str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        // 1.0.0's 4px margins; the divider before it gives the 12px that
        // CSS margin collapsing leaves between them.
        .pb(px(4.))
        .px(px(20.))
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(Icon::new("info").size(px(15.)).color(theme::TEXT_3))
        .child(text)
        .into_any_element()
}

fn render_message(index: usize, m: &Message) -> AnyElement {
    let body_line = theme::TEXT_BODY * 1.55;
    let text = div()
        .flex()
        .max_w_full()
        .text_color(theme::TEXT_2)
        .line_height(body_line)
        .when_some(m.text.0, |d, name| {
            d.child(
                div()
                    .px(px(3.))
                    .rounded(px(3.))
                    .bg(theme::WARN_TINT)
                    .text_color(theme::WARN)
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(17.))
                    .my(px(2.))
                    .child(name),
            )
        })
        .child(div().whitespace_normal().child(m.text.1));
    div()
        .id(("message", index))
        .flex()
        .items_start()
        .gap(px(12.))
        .pt(px(6.))
        .pb(px(2.))
        .px(px(20.))
        .when(m.mention, |d| {
            d.bg(theme::WARN_TINT)
                .shadow(theme::inset_left(theme::WARN))
        })
        .when(!m.mention, |d| d.hover(|s| s.bg(theme::SUNKEN)))
        .child(Avatar::new(m.author).size(theme::CONTROL).round(true))
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .items_start()
                .gap(px(6.))
                .min_w_0()
                .when_some(m.reply, |d, (who, what)| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .max_w_full()
                            .py(px(8.))
                            .px(px(12.))
                            .border_l_2()
                            .border_color(theme::CONTROL_HOVER)
                            .rounded_r(theme::RADIUS_CONTROL)
                            .bg(theme::SURFACE)
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(Icon::new("reply").size(px(15.)).color(theme::TEXT_3))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(theme::TEXT_2)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(who),
                            )
                            .child(div().min_w_0().truncate().child(what)),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_baseline()
                        .gap_x(px(8.))
                        .gap_y(px(4.))
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .when(m.me, |d| d.text_color(theme::ACCENT_TEXT))
                                .child(m.author),
                        )
                        .child(
                            div()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_3)
                                .child(m.time),
                        ),
                )
                .child(text)
                .when_some(m.reaction, |d, (emoji, count)| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .h(px(24.))
                            .px(px(6.))
                            .border_1()
                            .border_color(theme::CONTROL_BORDER)
                            .rounded(theme::RADIUS_CONTROL)
                            .bg(theme::SUNKEN)
                            .text_size(theme::TEXT_CONTROL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(emoji)
                            .child(SharedString::from(count.to_string())),
                    )
                }),
        )
        .into_any_element()
}

impl Thread {
    fn composer(&self, window: &Window, cx: &App) -> impl IntoElement {
        let focused = self.composer.read(cx).is_focused(window);
        div().flex_none().px(px(16.)).pb(px(16.)).child(
            div()
                .overflow_hidden()
                .border_1()
                .border_color(if focused {
                    theme::ACCENT
                } else {
                    theme::CONTROL_BORDER
                })
                .when(focused, |d| d.shadow(theme::focus_ring()))
                .rounded(theme::RADIUS_PANEL)
                .bg(theme::SUNKEN)
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(4.))
                        .p(px(4.))
                        .pl(px(12.))
                        .child(
                            IconButton::new("attach", "add_photo_alternate", "Add photos")
                                .size(IconButtonSize::Medium),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .py(px(8.))
                                .child(self.composer.clone()),
                        )
                        .child(
                            IconButton::new("emoji", "mood", "Emoji").size(IconButtonSize::Medium),
                        )
                        .child(
                            IconButton::new("send", "send", "Send").size(IconButtonSize::Medium),
                        ),
                ),
        )
    }
}

impl Render for Thread {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = || {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(theme::SIDEBAR_WIDTH)
                .h_full()
                .bg(theme::SUNKEN)
                .border_color(theme::BORDER)
        };
        let messages = list(self.items.clone(), |index, _, _| {
            div()
                .w_full()
                .child(match &ITEMS[index] {
                    Item::Intro => intro(),
                    Item::Divider(label, new) => divider(label, *new),
                    Item::System(text) => system(text),
                    Item::Message(m) => render_message(index, m),
                })
                .into_any_element()
        })
        .size_full();
        div().flex().size_full().child(pane().border_r_1()).child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .min_w_0()
                .bg(theme::CANVAS)
                .child(head())
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .pt(px(16.))
                                        .pb(px(12.))
                                        .child(messages)
                                        .child(Scrollbar::list("thread-scrollbar", &self.items)),
                                )
                                .child(self.composer(window, cx)),
                        )
                        .child(pane().w(theme::DETAILS_WIDTH).border_l_1()),
                ),
        )
    }
}
