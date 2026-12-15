//! Voice mode's states from fixture data (`screens::voice::fixtures`), with
//! the account row 1.0.0 drew under the voice bar.
use gpui::{
    AnyView, App, AppContext, Context, FontWeight, IntoElement, Render, Window, div, prelude::*, px,
};
use invid_shell::{
    screens::voice::{VoiceScreen, fixtures},
    theme,
    ui::{Avatar, Icon, Presence},
};

/// The account row ("ben, Online") at the foot of the sidebar.
struct Account;

impl Render for Account {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(56.))
            .px(px(14.))
            .border_t_1()
            .border_color(theme::BORDER)
            .bg(theme::CANVAS)
            .child(
                Avatar::new("ben")
                    .size(px(32.))
                    .round(true)
                    .presence(Some(Presence::Online)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("ben"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::TEXT_3)
                            .child("Online"),
                    ),
            )
            .child(Icon::new("expand_less").size(px(18.)).color(theme::TEXT_3))
    }
}

/// The voice screen for a fixture state, if `name` is one.
pub fn build(
    name: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<(AnyView, invid_shell::state::VoiceSignal)> {
    if !fixtures::STATES.contains(&name) {
        return None;
    }
    let session = fixtures::session(name, cx);
    let signal = invid_shell::screens::voice::session::signal(session.read(cx));
    let screen = cx.new(|cx| VoiceScreen::new(session, window, cx));
    let account = cx.new(|_| Account);
    screen.update(cx, |s, cx| {
        s.set_account(account.into(), cx);
        if name == "voice-switcher" {
            s.switcher = true;
        }
        if name == "voice-members" {
            s.chat().update(cx, |c, cx| {
                c.open_panel(invid_shell::screens::voice::screen::Panel::Users, cx)
            });
        }
    });
    Some((screen.into(), signal))
}
