//! The server rail: the column down the left of the window in both modes,
//! with Messages, All servers, every bookmark in its folders' order and a
//! button to add one. A click shows a server; it never connects, leaves or
//! joins anything. It belongs to the frame, like the title bar, so that the
//! messages and voice sides stay out of each other's files.
use crate::screens::voice::{
    VoiceScreen, bookmarks, menus, server_icon::ServerFace, session::ServerSignal,
    style::server_mark,
};
use crate::state::{AppState, Mode, StateEvent};
use crate::theme::{self, sp};
use crate::ui::{
    Icon, Keyboard as _, RailBadge,
    context_menu::{self, Side},
};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, IntoElement, MouseButton, Render, ScrollHandle,
    SharedString, Window, div, prelude::*,
};
use std::collections::HashMap;

/// The + button, for its menu.
const ADD: &str = "rail-add";

pub struct Rail {
    state: Entity<AppState>,
    /// None where this build cannot do voice: Messages stands alone.
    voice: Option<Entity<VoiceScreen>>,
    scroll: ScrollHandle,
    /// Each button's focus, by its key, so the focused one can be scrolled
    /// into view.
    focus: HashMap<SharedString, FocusHandle>,
    focused: Option<SharedString>,
}

impl Rail {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self {
            state,
            voice: None,
            scroll: ScrollHandle::new(),
            focus: HashMap::new(),
            focused: None,
        }
    }

    pub fn set_voice(&mut self, screen: Entity<VoiceScreen>, cx: &mut Context<Self>) {
        let session = screen.read(cx).session().clone();
        cx.observe(&screen, |_, _, cx| cx.notify()).detach();
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        self.voice = Some(screen);
        cx.notify();
    }

    /// A 44px button around `face`, its box: a layer of its own, as a
    /// border is painted over what is inside it, which would cut the marks
    /// at the corners. `lit` is what is on screen, with the accent bar at
    /// the window's edge.
    fn button(
        &mut self,
        key: SharedString,
        label: String,
        lit: bool,
        face: gpui::Div,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let handle = (self.focus.entry(key.clone()))
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        if handle.is_focused(window) {
            self.focused = Some(key.clone());
        }
        let selector = key.clone();
        div()
            .id(key.clone())
            .debug_selector(move || selector.to_string())
            .group(key.clone())
            .track_focus(&handle)
            .keyboard()
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(label))
            .aria_selected(lit)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(theme::CONTROL_LG)
            .rounded(theme::RADIUS_PANEL)
            .cursor_pointer()
            .child(
                face.absolute()
                    .inset_0()
                    .rounded(theme::RADIUS_PANEL)
                    .border_1(),
            )
            .when(lit, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(sp(-14.))
                        .top(sp(9.))
                        .w(sp(4.))
                        .h(sp(24.))
                        .rounded_r(sp(2.))
                        .bg(theme::ACCENT),
                )
            })
    }

    /// Something unread on a server that isn't on screen: a small light dot
    /// at the window's edge, where the bar of the one on screen is. It says
    /// no more than that; a red count is for mentions alone.
    fn unread_dot(address: &str) -> gpui::Div {
        let selector = format!("rail-unread-{address}");
        div()
            .debug_selector(move || selector)
            .absolute()
            .left(sp(-14.))
            .top(sp(17.))
            .w(sp(5.))
            .h(sp(8.))
            .rounded_r(sp(4.))
            .bg(theme::TEXT)
    }

    /// Messages and All servers: an icon with no box until pointed at.
    #[allow(clippy::too_many_arguments)]
    fn tab(
        &mut self,
        key: &'static str,
        icon: &'static str,
        label: String,
        title: &'static str,
        lit: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let face = if lit {
            div().bg(theme::OVERLAY).border_color(theme::CONTROL_HOVER)
        } else {
            div()
                .border_color(gpui::transparent_black())
                .group_hover(key, |s| s.bg(theme::RAISED))
        };
        self.button(key.into(), label, lit, face, window, cx)
            .tooltip(crate::ui::tooltip(title))
            .child(
                Icon::new(icon)
                    .size(sp(22.))
                    .color(if lit { theme::TEXT } else { theme::TEXT_3 })
                    .hover_color(key, theme::TEXT),
            )
    }

    fn server(
        &mut self,
        screen: &Entity<VoiceScreen>,
        address: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = screen.read(cx).session().read(cx);
        let name = session.name_of_server(&address);
        let signal: ServerSignal = session.server_signal(&address);
        let label = format!("{name}, {}", menus::state_words(session, &address));
        // Server settings are still that server's.
        let lit = (screen.read(cx)).shows(&address, cx) || screen.read(cx).manages(&address, cx);
        let key: SharedString = format!("rail-server-{address}").into();
        let open = context_menu::opened(&key, cx);
        let dot = (signal.unread && !lit).then(|| Self::unread_dot(&address));
        // An icon fills the button, under its border: the border still says
        // when it is pointed at or on screen, and the marks go over both.
        let shown_as = ServerFace::new(name.clone(), 44., 18.)
            .icon(session.icon_of(&address))
            .surface(gpui::transparent_black().into())
            .selector(format!("rail-face-{address}"));
        let (shown, asked, keyed) = (screen.clone(), screen.clone(), screen.clone());
        let (to_show, to_ask, to_key) = (address.clone(), address.clone(), address);
        let opener = key.clone();
        let face = if lit {
            div().bg(theme::OVERLAY).border_color(theme::CONTROL_HOVER)
        } else {
            div()
                .bg(theme::SURFACE)
                .border_color(theme::BORDER)
                .group_hover(key.clone(), |s| {
                    s.bg(theme::RAISED).border_color(theme::CONTROL_HOVER)
                })
        };
        let face = face.child(div().absolute().inset(gpui::px(-1.)).child(shown_as));
        self.button(key.clone(), label.clone(), lit, face, window, cx)
            // The initials'.
            .text_color(if lit { theme::TEXT } else { theme::TEXT_2 })
            .hover(|s| s.text_color(theme::TEXT))
            .when(!open, |d| d.tooltip(crate::ui::tooltip(label)))
            .child(context_menu::place(key))
            .children(server_mark(&signal, theme::CANVAS))
            .children(dot)
            .when(signal.mentions > 0, |d| d.child(RailBadge(signal.mentions)))
            .on_click(cx.listener(move |_, _, _, cx| {
                shown.update(cx, |s, cx| s.go_to_server(&to_show, cx));
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, _, window, cx| {
                    let items = menus::server_items(asked.read(cx), &asked, &to_ask, cx);
                    let key = opener.clone();
                    context_menu::open_beside_button(key, Side::Beside, items, false, window, cx);
                }),
            )
            .on_key_down(cx.listener(move |_, e: &gpui::KeyDownEvent, window, cx| {
                if context_menu::asked_by_key(e) {
                    let items = menus::server_items(keyed.read(cx), &keyed, &to_key, cx);
                    let key = format!("rail-server-{to_key}").into();
                    context_menu::open_beside_button(key, Side::Beside, items, true, window, cx);
                    cx.stop_propagation();
                }
            }))
            .into_any_element()
    }

    fn add(
        &mut self,
        screen: Entity<VoiceScreen>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const LABEL: &str = "Add a server or folder";
        let open = context_menu::opened(ADD, cx);
        let face = div()
            .border_dashed()
            .border_color(theme::CONTROL_BORDER)
            .when(open, |d| d.bg(theme::RAISED))
            .group_hover(ADD, |s| {
                s.bg(theme::RAISED).border_color(theme::CONTROL_HOVER)
            });
        self.button(ADD.into(), LABEL.into(), false, face, window, cx)
            .aria_expanded(open)
            .when(!open, |d| d.tooltip(crate::ui::tooltip(LABEL)))
            .child(context_menu::place(ADD))
            .child(
                Icon::new("add")
                    .size(sp(22.))
                    .color(theme::TEXT_3)
                    .hover_color(ADD, theme::TEXT),
            )
            .on_click(cx.listener(move |_, event, window, cx| {
                let screen = screen.clone();
                let items = |_: &mut Window, cx: &mut gpui::App| {
                    menus::add_items(screen.read(cx), &screen, cx)
                };
                context_menu::press(ADD, Side::Beside, event, items, window, cx);
                cx.notify();
            }))
            .into_any_element()
    }
}

fn rule() -> AnyElement {
    div()
        .flex_none()
        .w(sp(28.))
        .h(sp(1.))
        .bg(theme::CONTROL_BORDER)
        .into_any_element()
}

impl Render for Rail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let (mode, unread) = (state.mode, state.messages_unread);
        let was = self.focused.take();
        let mut keys: Vec<SharedString> = vec!["rail-messages".into()];
        let label = match unread {
            0 => "Messages".to_owned(),
            1 => "Messages, 1 unread conversation".to_owned(),
            n => format!("Messages, {n} unread conversations"),
        };
        let messages = self
            .tab(
                "rail-messages",
                "chat_bubble",
                label,
                "Messages (Ctrl+1)",
                mode == Mode::Messages,
                window,
                cx,
            )
            .when(unread > 0, |d| d.child(RailBadge(unread)))
            .on_click(cx.listener(|rail, _, _, cx| {
                // As the brand does: back to the conversation list.
                rail.state.update(cx, |s, cx| {
                    s.set_mode(Mode::Messages, cx);
                    cx.emit(StateEvent::Home);
                })
            }));
        let mut rows = vec![messages.into_any_element()];
        if let Some(screen) = self
            .voice
            .clone()
            .filter(|_| state_has_voice(&self.state, cx))
        {
            let lit = mode == Mode::Voice && screen.read(cx).browse.open;
            let open = screen.clone();
            keys.push("rail-browse".into());
            rows.push(
                self.tab(
                    "rail-browse",
                    "grid_view",
                    "All servers".into(),
                    "All servers (Ctrl+2 opens Voice where you left it)",
                    lit,
                    window,
                    cx,
                )
                .on_click(cx.listener(move |_, _, window, cx| {
                    open.update(cx, |s, cx| s.open_browse(window, cx));
                }))
                .into_any_element(),
            );
            let session = screen.read(cx).session().read(cx);
            let groups: Vec<Vec<String>> = (bookmarks::groups(session).into_iter())
                .map(|(_, items)| {
                    (items.into_iter())
                        .filter_map(|i| session.saved.get(i))
                        .map(|s| s.address.clone())
                        .collect()
                })
                .collect();
            for group in groups {
                keys.push("".into());
                rows.push(rule());
                for address in group {
                    keys.push(format!("rail-server-{address}").into());
                    rows.push(self.server(&screen, address, window, cx));
                }
            }
            keys.push(ADD.into());
            rows.push(self.add(screen, window, cx));
        }
        self.focus.retain(|key, _| keys.contains(key));
        // The focused button is brought into view once, when it gets there.
        if self.focused != was
            && let Some(at) = (self.focused.as_ref()).and_then(|f| keys.iter().position(|k| k == f))
        {
            self.scroll.scroll_to_item(at);
        }
        div()
            .id("rail")
            .role(gpui::Role::Navigation)
            .aria_label("Messages and servers")
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(sp(8.))
            .w(theme::RAIL_WIDTH)
            .h_full()
            .py(sp(12.))
            .border_r_1()
            .border_color(theme::BORDER)
            .bg(theme::CANVAS)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows)
    }
}

fn state_has_voice(state: &Entity<AppState>, cx: &gpui::App) -> bool {
    state.read(cx).voice.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        root::Root,
        screens::voice::{
            fixtures::{self, COMMS, CUP, HOME, PRACTICE, SCRIMS, WORK},
            session::{ServerState, VoiceSession},
        },
        state::VoiceSignal,
    };
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use invid_core::{bookmark_layout::Spot, discovery::Failure, session::Error, session::Update};

    struct Frame {
        state: Entity<AppState>,
        screen: Entity<VoiceScreen>,
        session: Entity<VoiceSession>,
    }

    /// The whole window, signed in, on one of the design's states.
    fn open<'a>(name: &str, cx: &'a mut TestAppContext) -> (Frame, &'a mut VisualTestContext) {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| fixtures::session(name, cx));
        let state = cx.new(|_| AppState {
            signed_in: true,
            mode: Mode::Voice,
            voice: Some(VoiceSignal::Idle),
            ..Default::default()
        });
        let mut screen = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let made = cx.new(|cx| {
                let mut s = VoiceScreen::new(session.clone(), window, cx);
                s.follow_app(state.clone(), cx);
                s
            });
            screen = Some(made.clone());
            let messages = cx.new(|_| gpui::EmptyView).into();
            let mut root = Root::new(state.clone(), messages, None, cx);
            root.set_voice(made.into(), cx);
            root
        });
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        cx.run_until_parked();
        let screen = screen.unwrap();
        (
            Frame {
                state,
                screen,
                session,
            },
            cx,
        )
    }

    fn click(at: &str, cx: &mut VisualTestContext) {
        let at: &'static str = Box::leak(at.to_owned().into_boxed_str());
        let bounds = cx.debug_bounds(at).unwrap_or_else(|| panic!("{at}"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    fn menu_open(cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| context_menu::is_open(window, cx))
    }

    /// Everything a click could change about the connections.
    fn links(frame: &Frame, cx: &mut VisualTestContext) -> (Vec<(String, ServerSignal)>, usize) {
        frame.session.read_with(cx, |s, _| {
            let all = [COMMS, CUP, SCRIMS, PRACTICE, HOME, WORK];
            let signals = all.map(|a| (a.to_owned(), s.server_signal(a))).to_vec();
            (signals, s.connections().count())
        })
    }

    /// What was sent that connects, leaves or joins.
    fn acts(frame: &Frame, cx: &mut VisualTestContext) -> Vec<String> {
        frame.session.read_with(cx, |s, _| {
            let sent = s.connections().flat_map(|l| l.sent.borrow().clone());
            (sent.filter(|k| matches!(*k, "join" | "leave" | "move")))
                .map(str::to_owned)
                .chain(s.joins.borrow().clone())
                .collect()
        })
    }

    #[gpui::test]
    fn showing_a_server_changes_no_connection_and_no_voice(cx: &mut TestAppContext) {
        let (frame, cx) = open("rail", cx);
        let before = links(&frame, cx);
        let viewed =
            |cx: &mut VisualTestContext| frame.session.read_with(cx, |s, _| s.viewed_address());
        for address in [CUP, SCRIMS, PRACTICE, HOME, WORK, COMMS] {
            click(&format!("rail-server-{address}"), cx);
            assert_eq!(viewed(cx), address);
        }
        // From All servers: a row's name, and a channel in an opened row.
        for address in [HOME, CUP] {
            click("rail-browse", cx);
            assert!(frame.screen.read_with(cx, |s, _| s.browse.open));
            click(&format!("browse-name-{address}"), cx);
            assert_eq!(viewed(cx), address);
            assert!(!frame.screen.read_with(cx, |s, _| s.browse.open));
        }
        for address in [HOME, CUP] {
            frame.screen.update(cx, |s, _| {
                s.browse.opened.insert(address.into());
            });
            click("rail-browse", cx);
            click(&format!("browse-channel-{address}-1"), cx);
            assert_eq!(viewed(cx), address);
        }
        // And one in the sidebar of a server that isn't connected.
        click(&format!("rail-server-{HOME}"), cx);
        click("vlast-0", cx);
        frame.session.read_with(cx, |s, _| {
            assert_eq!(s.wanted_here().unwrap().name, "Lounge");
            assert!(s.flow.is_none());
        });
        assert_eq!(links(&frame, cx), before);
        assert_eq!(acts(&frame, cx), [""; 0]);
    }

    #[gpui::test]
    fn a_rail_button_opens_voice_from_messages(cx: &mut TestAppContext) {
        let (frame, cx) = open("rail", cx);
        click("rail-messages", cx);
        let mode = |cx: &mut VisualTestContext| frame.state.read_with(cx, |s, _| s.mode);
        assert_eq!(mode(cx), Mode::Messages);
        click(&format!("rail-server-{CUP}"), cx);
        assert_eq!(mode(cx), Mode::Voice);
        assert!(frame.screen.read_with(cx, |s, cx| s.shows(CUP, cx)));
        click("rail-messages", cx);
        assert!(!frame.screen.read_with(cx, |s, cx| s.shows(CUP, cx)));
        click("rail-browse", cx);
        assert_eq!(mode(cx), Mode::Voice);
        // Signed out, there is no rail.
        frame.state.update(cx, |s, cx| {
            s.signed_in = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("rail-messages").is_none());
    }

    #[gpui::test]
    fn the_rail_follows_the_bookmarks_order(cx: &mut TestAppContext) {
        let (frame, cx) = open("rail", cx);
        let order = |cx: &mut VisualTestContext| {
            let mut all: Vec<(f32, &str)> = [COMMS, CUP, SCRIMS, PRACTICE, HOME, WORK]
                .into_iter()
                .map(|a| {
                    let key: &'static str = Box::leak(format!("rail-server-{a}").into_boxed_str());
                    (cx.debug_bounds(key).unwrap().top().as_f32(), a)
                })
                .collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            all.into_iter().map(|(_, a)| a).collect::<Vec<_>>()
        };
        assert_eq!(order(cx), [COMMS, CUP, SCRIMS, PRACTICE, HOME, WORK]);
        frame.session.update(cx, |s, cx| {
            let all = s.addresses();
            let mut layout = s.bookmarks.layout.clone();
            // Out of its folder: with the loose ones, after them.
            layout.move_bookmark(COMMS, Spot::End(None), &all);
            s.save_layout(layout, cx);
        });
        cx.run_until_parked();
        assert_eq!(order(cx), [CUP, SCRIMS, PRACTICE, HOME, WORK, COMMS]);
    }

    #[gpui::test]
    fn each_state_marks_its_own_server(cx: &mut TestAppContext) {
        let (frame, cx) = open("rail", cx);
        let words = |cx: &mut VisualTestContext, address: &str| {
            frame
                .session
                .read_with(cx, |s, _| menus::state_words(s, address))
        };
        assert_eq!(words(cx, COMMS), "connected, in voice");
        assert_eq!(words(cx, CUP), "connected, 3 unread mentions");
        assert_eq!(words(cx, SCRIMS), "reconnecting");
        assert_eq!(words(cx, PRACTICE), "needs password");
        assert_eq!(words(cx, HOME), "not connected");
        assert_eq!(words(cx, WORK), "connected, unread messages");
        frame.session.read_with(cx, |s, _| {
            let state = |a| s.server_signal(a).state;
            assert_eq!(state(COMMS), ServerState::Connected);
            assert_eq!(state(SCRIMS), ServerState::Waiting);
            assert_eq!(state(PRACTICE), ServerState::Needs);
            assert_eq!(state(HOME), ServerState::Off);
            // Only the server that isn't connected goes without a mark.
            for a in [COMMS, CUP, SCRIMS, PRACTICE, WORK] {
                assert!(server_mark(&s.server_signal(a), theme::CANVAS).is_some());
            }
            assert!(server_mark(&s.server_signal(HOME), theme::CANVAS).is_none());
        });
        // One of them ends: no other changes.
        for (error, says) in [
            (
                Error::Discovery(Failure::Untrusted([1; 32])),
                "not trusted yet",
            ),
            (
                Error::Discovery(Failure::Changed([1; 32])),
                "certificate changed",
            ),
            (Error::Kicked("x".into()), "connection lost"),
        ] {
            let (frame, cx) = open("rail", cx);
            let before = links(&frame, cx).0;
            frame.session.update(cx, |s, cx| {
                s.apply(WORK, Some(Update::Ended(error)), cx);
            });
            let after = links(&frame, cx).0;
            assert_eq!(after[..5], before[..5]);
            assert_ne!(after[5], before[5]);
            let said = frame
                .session
                .read_with(cx, |s, _| menus::state_words(s, WORK));
            assert_eq!(said, says);
        }
    }

    #[gpui::test]
    fn unread_messages_are_a_dot_and_mentions_a_count(cx: &mut TestAppContext) {
        let (frame, cx) = open("rail", cx);
        let dots = |at: &str, cx: &mut VisualTestContext| {
            let all = [COMMS, CUP, SCRIMS, PRACTICE, HOME, WORK];
            all.into_iter()
                .filter(|a| {
                    let key: &'static str = Box::leak(format!("{at}{a}").into_boxed_str());
                    cx.debug_bounds(key).is_some()
                })
                .collect::<Vec<_>>()
        };
        // One with mentions has the dot as well as its count.
        assert_eq!(dots("rail-unread-", cx), [CUP, WORK]);
        let signal = |cx: &mut VisualTestContext, a: &str| {
            frame.session.read_with(cx, |s, _| s.server_signal(a))
        };
        assert_eq!(
            (signal(cx, CUP).mentions, signal(cx, WORK).mentions),
            (3, 0)
        );
        // At the window's edge, level with its button's middle.
        let button = cx.debug_bounds("rail-server-work.example").unwrap();
        let dot = cx.debug_bounds("rail-unread-work.example").unwrap();
        assert!(dot.left() >= gpui::px(-0.5) && dot.right() < button.left());
        assert!((dot.center().y - button.center().y).as_f32().abs() <= 1.);
        // The bar takes its place on screen, and gives it back.
        click(&format!("rail-server-{WORK}"), cx);
        assert_eq!(dots("rail-unread-", cx), [CUP]);
        // All servers: only the one without a count has a dot there.
        click("rail-browse", cx);
        assert_eq!(dots("rail-unread-", cx), [CUP, WORK]);
        assert_eq!(dots("browse-unread-", cx), [WORK]);
        // Read: gone from both.
        frame.session.update(cx, |s, cx| {
            s.fixture_view(WORK).unwrap().text.badges = Default::default();
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(dots("rail-unread-", cx), [CUP]);
        assert_eq!(dots("browse-unread-", cx), [""; 0]);
    }

    #[gpui::test]
    fn a_server_with_an_icon_shows_it_in_place_of_its_initials(cx: &mut TestAppContext) {
        let (frame, cx) = open("rail-icons", cx);
        let at = |key: String, cx: &mut VisualTestContext| {
            cx.debug_bounds(Box::leak(key.into_boxed_str()))
        };
        let faces = |place: &str, cx: &mut VisualTestContext| {
            [COMMS, CUP, SCRIMS, PRACTICE, HOME, WORK].map(|a| {
                let icon = at(format!("{place}{a}-icon"), cx).is_some();
                let initials = at(format!("{place}{a}-initials"), cx).is_some();
                assert_ne!(icon, initials, "{a}");
                icon
            })
        };
        // Lost ones keep theirs; the ones without have their initials.
        let with = [true, true, true, false, false, true];
        assert_eq!(faces("rail-face-", cx), with);
        // It fills the button.
        let button = at(format!("rail-server-{CUP}"), cx).unwrap();
        assert_eq!(at(format!("rail-face-{CUP}-icon"), cx).unwrap(), button);
        // The marks are the same, and so are the words.
        assert!(at(format!("rail-unread-{WORK}"), cx).is_some());
        frame.session.read_with(cx, |s, _| {
            let words = |a| menus::state_words(s, a);
            assert_eq!(words(COMMS), "connected, in voice");
            assert_eq!(words(CUP), "connected, 3 unread mentions");
            assert_eq!(words(SCRIMS), "connection lost");
        });
        click("rail-browse", cx);
        assert_eq!(faces("browse-face-", cx), with);
        // Its icon was removed.
        frame.session.update(cx, |s, cx| {
            let mut view = s.fixture_view(CUP).unwrap().clone();
            view.community.server.icon = None;
            s.apply(CUP, Some(Update::Ready(view)), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            faces("rail-face-", cx),
            [true, false, true, false, false, true]
        );
    }

    #[gpui::test]
    fn pressing_a_menu_button_again_closes_its_menu(cx: &mut TestAppContext) {
        let (_, cx) = open("rail", cx);
        for key in [ADD, "vserver-menu"] {
            click(key, cx);
            assert!(menu_open(cx), "{key}");
            click(key, cx);
            assert!(!menu_open(cx), "{key}");
        }
        click("rail-browse", cx);
        let more = format!("browse-more-{HOME}");
        click(&more, cx);
        assert!(menu_open(cx));
        click(&more, cx);
        assert!(!menu_open(cx));
    }

    #[gpui::test]
    fn escape_closes_the_menu_first_and_the_button_has_the_keyboard_again(cx: &mut TestAppContext) {
        let (frame, cx) = open("rail", cx);
        click(ADD, cx);
        cx.simulate_keystrokes("escape");
        assert!(!menu_open(cx));
        assert!(!frame.screen.read_with(cx, |s, _| s.manager.open));
        click(ADD, cx);
        cx.simulate_keystrokes("up enter");
        cx.run_until_parked();
        assert!(frame.screen.read_with(cx, |s, _| s.manager.open));
        click(ADD, cx);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!menu_open(cx));
        assert!(frame.screen.read_with(cx, |s, _| s.manager.open));
        // From the keyboard: the menu key opens it, Escape goes back.
        click(&format!("rail-server-{CUP}"), cx);
        let on = cx.update(|window, cx| window.focused(cx));
        cx.simulate_keystrokes("shift-f10");
        cx.run_until_parked();
        assert!(menu_open(cx));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!menu_open(cx));
        assert_eq!(cx.update(|window, cx| window.focused(cx)), on);
    }

    #[gpui::test]
    fn the_rows_fit_the_smallest_window_at_every_scale(cx: &mut TestAppContext) {
        let (_, cx) = open("browse", cx);
        click("rail-browse", cx);
        cx.simulate_resize(gpui::size(gpui::px(940.), gpui::px(600.)));
        for percent in (80..=150).step_by(10) {
            cx.update(|window, cx| {
                crate::state::UiScale::set(percent as f32 / 100., cx);
                window.refresh();
            });
            cx.run_until_parked();
            for at in ["browse-more-", "browse-name-"] {
                let key: &'static str = Box::leak(format!("{at}{COMMS}").into_boxed_str());
                let b = cx.debug_bounds(key).unwrap();
                assert!(b.right().as_f32() <= 940., "{key} {b:?} at {percent}%");
                assert!(
                    at != "browse-name-" || b.size.width > gpui::px(100.),
                    "{percent}%"
                );
            }
        }
    }

    #[gpui::test]
    fn voice_is_named_where_no_server_is_on_screen(cx: &mut TestAppContext) {
        let (frame, cx) = open("rail", cx);
        let named = |cx: &mut VisualTestContext| {
            let bar = frame.screen.read_with(cx, |s, _| s.bar().clone());
            bar.read_with(cx, |b, _| b.covered())
        };
        assert!(!named(cx));
        click("rail-browse", cx);
        assert!(named(cx));
        click(&format!("rail-server-{COMMS}"), cx);
        assert!(!named(cx));
        click("rail-messages", cx);
        assert!(named(cx));
    }
}
