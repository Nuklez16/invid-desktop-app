//! Every component, in its states, with live handlers so they can be tried.
use gpui::{
    AnyView, App, AppContext, Context, Entity, IntoElement, Render, ScrollHandle, SharedString,
    Window, div, prelude::*, px,
};
use invid_shell::{
    theme,
    ui::{
        Alert, Avatar, Busy, Button, Checkbox, Chip, Count, EmptyState, FieldChrome, IconButton,
        MenuRow, Popover, Presence, Scrollbar, Segmented, Select, Slider, Spinner, Switch, Tag,
        TextField, ToolBadge, alert::AlertKind, chips_box, display_title, menu_rule, overline,
        popover::menu_list, popover_surface,
    },
};

pub struct Gallery {
    fields: Vec<Entity<TextField>>,
    recipients: Entity<TextField>,
    switch: bool,
    check: bool,
    volume: f32,
    choice: usize,
    segment: usize,
    menu_open: bool,
    chips: Vec<SharedString>,
    scroll: ScrollHandle,
}

pub fn build(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Gallery::new(window, cx)).into()
}

impl Gallery {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |cx: &mut Context<Self>, make: fn(TextField) -> TextField| {
            let field = cx.new(|cx| make(TextField::new(cx)));
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            field
        };
        let filled = field(cx, |f| f.placeholder("Username").label("Username"));
        filled.update(cx, |f, cx| f.set_value("nuklez", cx));
        let secret = field(cx, |f| f.placeholder("Password").label("Password").secret());
        secret.update(cx, |f, cx| f.set_value("hunter22", cx));
        let disabled = field(cx, |f| f.placeholder("Disabled").label("Disabled"));
        disabled.update(cx, |f, cx| f.set_disabled(true, cx));
        let fields = vec![
            field(cx, |f| {
                f.placeholder("Search conversations").leading_icon("search")
            }),
            filled,
            secret,
            field(cx, |f| {
                f.chrome(FieldChrome::Large)
                    .placeholder("Large (log in)")
                    .label("Large")
            }),
            field(cx, |f| {
                f.multiline(invid_shell::theme::sp(120.))
                    .placeholder("Multi-line: Shift+Enter for a new line")
                    .label("Notes")
            }),
            disabled,
        ];
        let recipients = field(cx, |f| {
            f.chrome(FieldChrome::Bare).placeholder("Add people")
        });
        Self {
            fields,
            recipients,
            switch: true,
            check: true,
            volume: 70.,
            choice: 1,
            segment: 0,
            menu_open: false,
            chips: vec!["lockjaw".into(), "sn0wman".into()],
            scroll: ScrollHandle::new(),
        }
    }
}

fn section(title: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(16.))
        .border_1()
        .border_color(theme::BORDER)
        .rounded(theme::RADIUS_PANEL)
        .bg(theme::SURFACE)
        .child(overline(title))
}

fn row() -> gpui::Div {
    div().flex().flex_wrap().items_center().gap(px(10.))
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let buttons = section("Buttons")
            .child(
                row()
                    .child(Button::new("b-primary", "Primary").primary())
                    .child(Button::new("b-default", "Default"))
                    .child(Button::new("b-ghost", "Ghost").ghost())
                    .child(Button::new("b-danger", "Delete").danger(true))
                    .child(
                        Button::new("b-disabled", "Disabled")
                            .primary()
                            .disabled(true),
                    ),
            )
            .child(
                row()
                    .child(Button::new("b-small", "Small").small())
                    .child(Button::new("b-large", "Log in").primary().large())
                    .child(Button::new("b-icon", "Add friend").icon("person_add"))
                    .child(
                        Button::new("b-square", "")
                            .icon("edit_square")
                            .square()
                            .primary(),
                    ),
            )
            .child(
                row()
                    .child(IconButton::new("i-1", "info", "Info"))
                    .child(IconButton::new("i-2", "info", "Active").active(true))
                    .child(IconButton::new("i-3", "more_horiz", "More").outlined())
                    .child(IconButton::new("i-4", "mood", "Emoji").medium())
                    .child(
                        IconButton::new("i-5", "push_pin", "Pinned")
                            .fill(true)
                            .active(true),
                    ),
            );
        let fields = section("Text fields")
            .children(self.fields.iter().cloned())
            .child(
                chips_box(self.recipients.read(cx).is_focused(window))
                    .children(self.chips.iter().cloned().enumerate().map(|(i, name)| {
                        let me = me.clone();
                        Chip::new(("chip", i), name).on_remove(move |_, cx| {
                            me.update(cx, |g, cx| {
                                g.chips.remove(i);
                                cx.notify();
                            })
                        })
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .child(self.recipients.clone()),
                    ),
            );
        let controls = section("Controls")
            .child(
                Switch::new("switch", self.switch, "Notifications")
                    .hint("Show a notice for new messages")
                    .on_change({
                        let me = me.clone();
                        move |on, _, cx| {
                            me.update(cx, |g, cx| {
                                g.switch = on;
                                cx.notify();
                            })
                        }
                    }),
            )
            .child(Switch::new("switch-off", false, "Disabled switch").disabled(true))
            .child(
                Checkbox::new("check", self.check, "Remember me").on_change({
                    let me = me.clone();
                    move |on, _, cx| {
                        me.update(cx, |g, cx| {
                            g.check = on;
                            cx.notify();
                        })
                    }
                }),
            )
            .child(
                Slider::new("volume", self.volume, 0., 200.)
                    .step(5.)
                    .label("Volume")
                    .on_change({
                        let me = me.clone();
                        move |v, _, cx| {
                            me.update(cx, |g, cx| {
                                g.volume = v;
                                cx.notify();
                            })
                        }
                    }),
            )
            .child(
                Select::new(
                    "device",
                    ["System default", "USB headset", "Laptop speakers"],
                    self.choice,
                )
                .label("Output")
                .on_change({
                    let me = me.clone();
                    move |i, _, cx| {
                        me.update(cx, |g, cx| {
                            g.choice = i;
                            cx.notify();
                        })
                    }
                }),
            )
            .child(
                Segmented::new("quality", ["Smooth", "Balanced", "Sharp"], self.segment).on_change(
                    {
                        let me = me.clone();
                        move |i, _, cx| {
                            me.update(cx, |g, cx| {
                                g.segment = i;
                                cx.notify();
                            })
                        }
                    },
                ),
            );
        let open = self.menu_open;
        let toggle = me.clone();
        let close = me.clone();
        let popover = Popover::new(
            "gallery-popover",
            open,
            Button::new("open-popover", "Popover")
                .trailing(invid_shell::ui::Icon::new("expand_more"))
                .on_click(move |_, _, cx| {
                    toggle.update(cx, |g, cx| {
                        g.menu_open = !g.menu_open;
                        cx.notify();
                    })
                }),
            move |_, cx| {
                close.update(cx, |g, cx| {
                    g.menu_open = false;
                    cx.notify();
                })
            },
        )
        .content(
            popover_surface().w(px(220.)).child(
                menu_list()
                    .child(MenuRow::new("m1", "Mute").icon("notifications_off"))
                    .child(MenuRow::new("m2", "Pin").icon("push_pin").checked(true))
                    .child(menu_rule())
                    .child(
                        MenuRow::new("m3", "Leave conversation")
                            .icon("logout")
                            .danger(true),
                    ),
            ),
        );
        let people = section("People and status")
            .child(
                row()
                    .child(
                        Avatar::new("a1")
                            .size(px(36.))
                            .round(true)
                            .presence(Some(Presence::Online)),
                    )
                    .child(
                        Avatar::new("a2")
                            .size(px(36.))
                            .round(true)
                            .presence(Some(Presence::Idle)),
                    )
                    .child(
                        Avatar::new("a3")
                            .size(px(36.))
                            .round(true)
                            .presence(Some(Presence::Offline)),
                    )
                    .child(Avatar::new("a4").size(px(48.)).icon("group"))
                    .child(Avatar::new("a5").size(px(32.)).icon("group"))
                    .child(Count::new(1))
                    .child(Count::new(240))
                    .child(Count::new(7).muted(true))
                    .child(Tag::new("Webhook"))
                    .child(Tag::new("Bot"))
                    .child(
                        div()
                            .relative()
                            .size(px(36.))
                            .rounded(theme::RADIUS_CONTROL)
                            .bg(theme::RAISED)
                            .child(ToolBadge::new(3)),
                    )
                    .child(Spinner::new())
                    .child(popover),
            )
            .child(Busy::new("Signing in"))
            .child(Alert::new("info", "Calls are end-to-end encrypted.").kind(AlertKind::Info))
            .child(
                Alert::new("error", "That password is not right.")
                    .kind(AlertKind::Danger)
                    .title("Couldn't sign in"),
            )
            .child(EmptyState::new(
                "forum",
                "No conversations yet",
                "Start one with New message.",
            ));
        let titles = section("Type").child(display_title("Settings")).child(
            div().child("Inter 14px body, emoji \u{1f525}\u{1f44d}\u{1f3c6} and accents: \u{0142}\u{00e9}\u{00f1}\u{00fc}"),
        );
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("gallery")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p(px(24.))
                    .child(
                        div()
                            .flex()
                            .gap(px(16.))
                            .items_start()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.))
                                    .flex_1()
                                    .child(buttons)
                                    .child(fields),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.))
                                    .flex_1()
                                    .child(controls)
                                    .child(people)
                                    .child(titles),
                            ),
                    ),
            )
            .child(Scrollbar::new("gallery-scrollbar", &self.scroll))
    }
}
