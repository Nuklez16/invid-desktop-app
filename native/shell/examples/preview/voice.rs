//! Voice mode's states from fixture data (`screens::voice::fixtures`), with
//! the account row 1.0.0 drew under the voice bar.
use gpui::{
    AnyView, App, AppContext, Context, FontWeight, IntoElement, Render, Window, div, prelude::*,
};
use invid_shell::{
    screens::voice::{VoiceScreen, fixtures},
    theme,
    ui::{Avatar, Icon, Presence},
};

/// The account row ("ben, Online") at the foot of the sidebar, named for
/// whoever the state is signed in as.
struct Account(String);

impl Render for Account {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let name = self.0.clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(10.))
            .h(theme::sp(56.))
            .px(theme::sp(14.))
            .border_t_1()
            .border_color(theme::BORDER)
            .bg(theme::CANVAS)
            .child(
                Avatar::new(name.clone())
                    .size(theme::sp(32.))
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
                            .text_size(theme::sp(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(theme::sp(12.))
                            .text_color(theme::TEXT_3)
                            .child("Online"),
                    ),
            )
            .child(
                Icon::new("expand_less")
                    .size(theme::sp(18.))
                    .color(theme::TEXT_3),
            )
    }
}

/// The voice screen for a fixture state, if `name` is one.
pub fn build(
    name: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<(AnyView, invid_shell::state::VoiceSignal)> {
    if !fixtures::states().contains(&name) {
        return None;
    }
    let session = fixtures::session(name, cx);
    let signal = invid_shell::screens::voice::session::signal(session.read(cx));
    // Whoever the state is signed in as; ana for the ended vstates.
    let me = session.read(cx).connected_view().and_then(|v| {
        v.members
            .iter()
            .find(|m| m.id == v.board.standing.me)
            .map(|m| m.username.clone())
    });
    let screen = cx.new(|cx| VoiceScreen::new(session, window, cx));
    let account = cx.new(|_| {
        Account(me.unwrap_or_else(|| {
            if name.starts_with("vstate") || name == "voice-connect" {
                "ana".into()
            } else {
                "ben".into()
            }
        }))
    });
    screen.update(cx, |s, cx| {
        s.set_account(account.into(), cx);
        if name.starts_with("browse") {
            s.open_browse(window, cx);
        }
        if name == "browse" {
            let opened = &mut s.browse.opened;
            opened.insert(fixtures::COMMS.into());
            opened.insert(fixtures::HOME.into());
        }
        if name == "browse-no-match" {
            let search = s.browse.search.clone();
            search.update(cx, |f, cx| f.set_value("chess", cx));
        }
        if name.starts_with("voice-bookmarks") {
            s.open_bookmarks(window, cx);
        }
        if name == "voice-server" || name == "voice-share" {
            // Ben had just sent "in 5" (22: ana was about to answer): the
            // box keeps the focus.
            let chat = s.chat().clone();
            chat.update(cx, |c, cx| {
                c.focus_composer(window, cx);
                c.send_lit = name == "voice-server";
            });
        }
        if name == "voice-members" {
            s.chat().update(cx, |c, cx| {
                c.open_panel(invid_shell::screens::voice::screen::Panel::Users, cx)
            });
        }
    });
    let arranged = screen.clone();
    let state = name.to_owned();
    window.on_next_frame(move |window, cx| {
        invid_shell::screens::voice::scenes::arrange(&state, &arranged, window, cx)
    });
    Some((screen.into(), signal))
}
