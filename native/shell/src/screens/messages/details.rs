//! The details panel beside a conversation (`Details` in Thread.tsx,
//! `.details` in messages.css): members, shared photos and actions. Under
//! 1100px it floats over the messages.
use super::{
    logic::{self, ThreadAction, ThreadFacts},
    model::{open_site, profile_path},
    presence,
    thread::ThreadView,
};
use crate::theme::sp;
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{Avatar, Button, IconButton, IconButtonSize, context_menu, overline},
};
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, ImageSource, IntoElement, MouseButton,
    SharedString, Window, div, img, prelude::*, relative,
};
use invid_core::inbox::Thread;

fn section() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(sp(4.))
        .p(sp(16.))
        .border_b_1()
        .border_color(theme::BORDER)
}

fn label(text: &'static str, count: Option<String>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(sp(8.))
        .min_h(sp(28.))
        .mb(sp(4.))
        .child(overline(text))
        .children(count.map(|c| {
            div()
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_3)
                .child(c)
        }))
}

pub fn panel(
    view: &mut ThreadView,
    thread: &Thread,
    photos: Vec<String>,
    facts: &ThreadFacts,
    floating: bool,
    _window: &mut Window,
    cx: &mut Context<ThreadView>,
) -> AnyElement {
    let me = view.me_id(cx);
    let pictures = view.pictures_entity(cx);
    let members: Vec<AnyElement> = thread
        .participants
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut a = Avatar::new(p.username.clone())
                .presence(Some(presence(p.presence)))
                .surface(theme::SUNKEN);
            if let Some(pic) = super::model::picture(&pictures, p.avatar.as_deref(), cx) {
                a = a.picture(pic);
            }
            let you = p.is_me || p.id == me;
            let profile = !you && p.username != logic::DELETED_USER;
            let (id, name) = (p.id, p.username.clone());
            div()
                .id(("member", i))
                .role(gpui::Role::ListItem)
                .aria_label(SharedString::from(p.username.clone()))
                .flex()
                .items_center()
                .gap(sp(10.))
                .py(sp(6.))
                .child(a)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(p.username.clone()),
                        )
                        .child(
                            div()
                                .text_size(theme::TEXT_META)
                                .line_height(sp(18.))
                                .text_color(theme::TEXT_3)
                                .child(if you {
                                    "You"
                                } else if p.owner {
                                    "Owner"
                                } else {
                                    "Member"
                                }),
                        ),
                )
                .when(profile, |d| {
                    d.child(
                        IconButton::new(("member-profile", i), "person", "View profile")
                            .on_click(move |_, _, cx| open_site(&profile_path(id), cx)),
                    )
                })
                .on_mouse_down(MouseButton::Right, move |e, window, cx| {
                    cx.stop_propagation();
                    let mut items = Vec::new();
                    if profile {
                        items.push(
                            context_menu::Item::action("View profile", move |_, cx| {
                                open_site(&profile_path(id), cx)
                            })
                            .icon("person"),
                        );
                    }
                    let copy = name.clone();
                    items.push(
                        context_menu::Item::action("Copy username", move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        })
                        .icon("content_copy"),
                    );
                    context_menu::open(e.position, items, window, cx);
                })
                .into_any_element()
        })
        .collect();
    let shown: Vec<String> = photos.into_iter().rev().take(9).collect();
    let media: AnyElement = if shown.is_empty() {
        div()
            .text_size(theme::TEXT_META)
            .text_color(theme::TEXT_3)
            .child("Photos shared in the messages you have loaded appear here.")
            .into_any_element()
    } else {
        // Three square tiles a row, 4px apart, filling the 268px column.
        let tile = (theme::design(theme::DETAILS_WIDTH) - 1. - 32. - 8.) / 3.;
        div()
            .flex()
            .flex_wrap()
            .gap(sp(4.))
            .children(shown.into_iter().enumerate().map(|(n, key)| {
                let base = div()
                    .id(("details-photo", n))
                    .keyboard()
                    .size(sp(tile))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme::BORDER)
                    .rounded(theme::RADIUS_CONTROL)
                    .bg(theme::SURFACE);
                match view.image_for(&key) {
                    Some(Some(image)) => {
                        let (k1, k2) = (key.clone(), key);
                        base.cursor(gpui::CursorStyle::PointingHand)
                            .role(gpui::Role::Image)
                            .aria_label("Shared photo")
                            .child(
                                img(ImageSource::Render(image))
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Cover),
                            )
                            .on_click(cx.listener(move |t, _, window, cx| {
                                t.details_photo(k1.clone(), None, window, cx)
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |t, e: &gpui::MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    t.details_photo(k2.clone(), Some(e.position), window, cx)
                                }),
                            )
                            .into_any_element()
                    }
                    _ => base.into_any_element(),
                }
            }))
            .into_any_element()
    };
    let actions = logic::details_actions(facts);
    let buttons: Vec<AnyElement> = actions
        .into_iter()
        .enumerate()
        .filter_map(|(n, e)| match e {
            logic::MenuEntry::Item {
                action,
                icon,
                label,
                danger,
                ..
            } => Some(
                Button::new(("details-action", n), label)
                    .ghost()
                    .block()
                    .justify_start()
                    .icon(icon)
                    .danger(danger)
                    .on_click(cx.listener(move |t, _, _, cx| t.details_action(action, cx)))
                    .into_any_element(),
            ),
            _ => None,
        })
        .collect();
    div()
        .id("details")
        .role(gpui::Role::Complementary)
        .aria_label("Conversation details")
        .flex()
        .flex_col()
        .flex_none()
        .w(theme::DETAILS_WIDTH)
        .min_w_0()
        .border_l_1()
        .border_color(theme::BORDER)
        .bg(theme::SUNKEN)
        .line_height(relative(theme::LINE_HEIGHT))
        .when(floating, |d| {
            d.absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .shadow(theme::shadow_pop())
                .occlude()
        })
        .when(!floating, |d| d.h_full())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(sp(56.))
                .pl(sp(16.))
                .pr(sp(12.))
                .border_b_1()
                .border_color(theme::BORDER)
                .child(div().font_weight(FontWeight::BOLD).child("Details"))
                .child(
                    IconButton::new("details-close", "close", "Close details")
                        .size(IconButtonSize::Medium)
                        .on_click(
                            cx.listener(|t, _, _, cx| t.details_action(ThreadAction::Details, cx)),
                        ),
                ),
        )
        .child(
            div()
                .id("details-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(
                    section()
                        .id("details-members")
                        .role(gpui::Role::List)
                        .aria_label("Members")
                        .child(label(
                            "Members",
                            Some(format!("{} members", thread.participants.len())),
                        ))
                        .children(members),
                )
                .child(section().child(label("Shared media", None)).child(media))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(2.))
                        .p(sp(16.))
                        .children(buttons),
                ),
        )
        .into_any_element()
}
