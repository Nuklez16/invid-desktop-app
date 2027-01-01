//! A person's profile card, opened from their name in a conversation, a
//! channel's chat or the voice sidebar. What it needs from the signed-in
//! account comes through `Directory`, so this file knows no screen.
use crate::{
    theme::{self, sp},
    ui::{
        Avatar, StatusLine, Tag,
        context_menu::{self, Item},
        tag,
    },
};
use gpui::{App, FontWeight, Global, ObjectFit, RenderImage, Window, div, img, prelude::*};
use invid_core::{discovery::Discovery, profile_preview::Preview, text::AuthorKind};
use std::{rc::Rc, sync::Arc};

/// Opens a person's profile page in the browser.
pub type OpenProfile = Rc<dyn Fn(u64, &App)>;
/// The names of the signed-in person's friends among the given (sorted)
/// ids, for the card of the person with the first id.
pub type MutualFriends = Rc<dyn Fn(u64, &[u64], &App) -> Option<Vec<String>>>;

/// Where cards look people up, set once at start-up.
pub struct Directory {
    pub discovery: Arc<Discovery>,
    /// Opens the person's profile page in the browser.
    pub open_profile: OpenProfile,
    /// The names of the signed-in person's friends among `friends` (sorted
    /// ids from the card's person), or `None` when that person is oneself
    /// or nobody is signed in.
    pub mutual_friends: MutualFriends,
}

impl Global for Directory {}

/// The card the pointer is resting on, to be read before it is clicked.
#[derive(Default)]
struct Resting(Option<gpui::Task<()>>);

impl Global for Resting {}

/// A voice server numbers its bots and webhooks from here, above accounts.
const NOT_AN_ACCOUNT: u64 = 1 << 52;

/// The pointer entered (or left) a name that opens a card: after a short
/// rest its card is read, so a click opens it at once. Passing over a list
/// reads nothing.
pub fn hover(id: u64, name: &str, hovered: bool, cx: &mut App) {
    // Nobody at Invid.au has a bot's or a webhook's number.
    if !hovered || id == 0 || id >= NOT_AN_ACCOUNT {
        cx.default_global::<Resting>().0 = None;
        return;
    }
    let Some(discovery) = cx.try_global::<Directory>().map(|d| d.discovery.clone()) else {
        return;
    };
    let name = name.to_owned();
    let wait = cx
        .background_executor()
        .timer(std::time::Duration::from_millis(150));
    let task = cx.spawn(async move |_| {
        wait.await;
        discovery.preload_profile(id, name);
    });
    cx.default_global::<Resting>().0 = Some(task);
}

/// Whose card to show, and what the caller knows of them.
#[derive(Clone, Default)]
pub struct Person {
    pub id: u64,
    /// Their account name, which finds their profile.
    pub name: String,
    /// What they are called on the voice server the card opens on, shown
    /// with the account name under it.
    pub nickname: Option<String>,
    pub status: Option<String>,
    /// Their custom status there.
    pub custom: Option<StatusLine>,
    pub avatar: Option<Arc<RenderImage>>,
    /// Set for a bot, which has a card of its own.
    pub bot: Option<Bot>,
}

/// What a bot's card says besides its name and whether it is online.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bot {
    /// Its roles' names, highest first.
    pub roles: Vec<String>,
    /// Who made it, when this person may know.
    pub made_by: Option<String>,
    /// Its commands' names, without the slash.
    pub commands: Vec<String>,
}

/// Opens a person's card where `click` was, or closes it when a click on
/// the same name opened it: the card is a menu its opener toggles
/// (CLAUDE.md). `opener` is the clicked element's id, so another of the
/// person's names opens the card again where it was clicked.
pub fn show(
    opener: impl Into<gpui::SharedString>,
    person: Person,
    click: &gpui::ClickEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let opener = gpui::SharedString::from(format!("profile-card-{}", opener.into()));
    if !context_menu::toggle(opener.clone(), click, window, cx) {
        return;
    }
    let at = click.position();
    if let Some(items) = person.bot_items() {
        context_menu::open_card(at, items, window, cx);
        context_menu::opened_by(opener, cx);
        return;
    }
    let card = Arc::new(person);
    let lookup = cx.try_global::<Directory>().map(|dir| {
        let job = dir.discovery.profile_preview(card.id, card.name.clone());
        (job, dir.mutual_friends.clone())
    });
    let menu = context_menu::open_card(at, card.items(None, None, cx), window, cx);
    context_menu::opened_by(opener, cx);
    if let Some((job, mutual_friends)) = lookup {
        menu.update(cx, |_, cx| {
            cx.spawn(async move |menu, cx| {
                let Some(preview) = job.await else { return };
                let _ = menu.update(cx, |menu, cx| {
                    let mutual = mutual_friends(card.id, &preview.friends, cx);
                    let items = card.items(Some(preview), mutual, cx);
                    menu.replace_items(items, cx);
                });
            })
            .detach();
        });
    }
}

/// The most of a bot's commands its card lists.
const COMMANDS_SHOWN: usize = 12;

impl Person {
    /// A bot's card. Nothing of it is looked up: it has no profile.
    pub fn bot_items(&self) -> Option<Vec<Item>> {
        let bot = self.bot.clone()?;
        let name = self.nickname.as_ref().unwrap_or(&self.name).clone();
        let (status, picture) = (self.status.clone(), self.avatar.clone());
        let mut commands = (bot.commands.iter().take(COMMANDS_SHOWN))
            .map(|c| format!("/{c}"))
            .collect::<Vec<_>>()
            .join("  ");
        if let more @ 1.. = bot.commands.len().saturating_sub(COMMANDS_SHOWN) {
            commands.push_str(&format!("  and {more} more"));
        }
        let facts: Vec<(&str, String)> = [
            ("Roles", bot.roles.join(", ")),
            ("Made by", bot.made_by.unwrap_or_default()),
            ("Commands", commands),
        ]
        .into_iter()
        .filter(|(_, words)| !words.is_empty())
        .collect();
        let label = [
            tag::spoken(&name, AuthorKind::Bot),
            status.clone().unwrap_or_default(),
        ]
        .into_iter()
        .chain(facts.iter().map(|(what, words)| format!("{what}: {words}")))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
        Some(vec![Item::custom(move |_, _| {
            let mut avatar = Avatar::new(name.clone()).size(sp(48.)).round(true);
            if let Some(picture) = &picture {
                avatar = avatar.picture(picture.clone());
            }
            div()
                .id("bot-card")
                .debug_selector(|| "bot-card".into())
                .role(gpui::Role::Group)
                .aria_label(label.clone())
                .w(sp(252.))
                .flex()
                .flex_col()
                .gap(sp(10.))
                .p(sp(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(12.))
                        .child(avatar)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(sp(6.))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .text_size(sp(18.))
                                                .font_weight(FontWeight::BOLD)
                                                .truncate()
                                                .child(name.clone()),
                                        )
                                        .children(Tag::for_author(AuthorKind::Bot)),
                                )
                                .when_some(status.clone(), |d, status| {
                                    d.child(
                                        div()
                                            .text_size(theme::TEXT_META)
                                            .text_color(theme::TEXT_3)
                                            .child(status),
                                    )
                                }),
                        ),
                )
                .children(facts.iter().map(|(what, words)| {
                    div()
                        .flex()
                        .flex_col()
                        .text_size(theme::TEXT_CONTROL)
                        .child(
                            div()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_3)
                                .child(what.to_string()),
                        )
                        .child(div().text_color(theme::TEXT_2).child(words.clone()))
                }))
                .into_any_element()
        })])
    }

    fn items(&self, preview: Option<Preview>, mutual: Option<Vec<String>>, cx: &App) -> Vec<Item> {
        let cover = preview
            .as_ref()
            .and_then(|p| p.cover.as_ref())
            .and_then(|image| crate::video_frame(image.width, image.height, image.bgra()));
        let picture = self.avatar.clone().or_else(|| {
            preview
                .as_ref()
                .and_then(|p| p.avatar.as_ref())
                .and_then(|image| crate::video_frame(image.width, image.height, image.bgra()))
        });
        let account = self.nickname.is_some().then(|| self.name.clone());
        let name = self.nickname.as_ref().unwrap_or(&self.name).clone();
        let (status, custom) = (self.status.clone(), self.custom.clone());
        let mut items = vec![Item::custom(move |_, _| {
            let mut avatar = Avatar::new(name.clone()).size(sp(56.)).round(true);
            if let Some(picture) = &picture {
                avatar = avatar.picture(picture.clone());
            }
            div()
                .w(sp(252.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .relative()
                        .h(sp(88.))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(theme::RADIUS_CONTROL)
                                .overflow_hidden()
                                .bg(theme::ACCENT_TINT)
                                .when_some(cover.clone(), |d, picture| {
                                    d.child(img(picture).size_full().object_fit(ObjectFit::Cover))
                                }),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(sp(12.))
                                .bottom(sp(-16.))
                                .p(sp(3.))
                                .rounded_full()
                                .bg(theme::SURFACE)
                                .child(avatar),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(3.))
                        .pt(sp(22.))
                        .px(sp(12.))
                        .pb(sp(8.))
                        .child(
                            div()
                                .text_size(sp(18.))
                                .font_weight(FontWeight::BOLD)
                                .truncate()
                                .child(name.clone()),
                        )
                        .when_some(account.clone(), |d, account| {
                            d.child(
                                div()
                                    .text_size(theme::TEXT_CONTROL)
                                    .text_color(theme::TEXT_2)
                                    .truncate()
                                    .child(account),
                            )
                        })
                        .when_some(custom.clone(), |d, custom| {
                            d.child(
                                custom
                                    .wrapped()
                                    .text_size(theme::TEXT_CONTROL)
                                    .text_color(theme::TEXT),
                            )
                        })
                        .when_some(status.clone(), |d, status| {
                            d.child(
                                div()
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .truncate()
                                    .child(status),
                            )
                        })
                        .when_some(
                            mutual.as_ref().filter(|friends| !friends.is_empty()),
                            |d, friends| {
                                let names = friends
                                    .iter()
                                    .take(3)
                                    .cloned()
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                let more = friends.len().saturating_sub(3);
                                let names = if more == 0 {
                                    names
                                } else {
                                    format!("{names} +{more}")
                                };
                                d.child(
                                    div()
                                        .mt(sp(5.))
                                        .text_size(theme::TEXT_META)
                                        .text_color(theme::TEXT_2)
                                        .child(if friends.len() == 1 {
                                            "1 mutual friend".into()
                                        } else {
                                            format!("{} mutual friends", friends.len())
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(theme::TEXT_META)
                                        .text_color(theme::TEXT_3)
                                        .truncate()
                                        .child(names),
                                )
                            },
                        ),
                )
                .into_any_element()
        })];
        if let Some(preview) = preview.filter(|p| !p.connections.is_empty()) {
            items.push(Item::Separator);
            for connection in preview.connections {
                items.push(
                    Item::action(
                        format!("{} · {}", connection.platform, connection.handle),
                        move |_, cx| cx.open_url(&connection.url),
                    )
                    .icon("link"),
                );
            }
        }
        if let Some(open_profile) = cx.try_global::<Directory>().map(|d| d.open_profile.clone()) {
            let id = self.id;
            items.push(Item::Separator);
            items.push(
                Item::action("View profile", move |_, cx| open_profile(id, cx)).icon("open_in_new"),
            );
        }
        items
    }
}
