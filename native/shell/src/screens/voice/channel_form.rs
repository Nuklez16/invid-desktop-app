//! Create or edit a channel or category (1.0.0's `ChannelDialog`): the kind,
//! a name led by the icon it will have, a category's icon, and a channel's
//! category, topic, description, slow mode, voice quality, user limit and
//! screen sharing. Editing sends only what changed, so a field a server
//! lacks is never touched.
use super::{
    model,
    screen::{NewKind, VoiceScreen, field_label},
};
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{Button, Dialog, FieldChrome, Icon, Select, Slider, Switch, TextField},
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder,
};
use invid_core::{
    community::ServerInfo,
    sidebar::{
        AFK_MINUTES_MAX, CATEGORY_ICONS, Change, ChannelAudio, ChannelEdit, Details, Kind,
        NumberField, Row, Setup, TextField as Field,
    },
};

/// Slow mode choices in seconds (the server takes 0 to 21,600).
pub const SLOWMODE_CHOICES: [u32; 14] = [
    0, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 21_600,
];

/// The best a share can be (`SHARE_BEST`).
pub const SHARE_BEST: &str = "Up to 1080p at 60 frames a second";

pub const USER_LIMIT_MAX: u32 = 99;

/// What the dialog makes or changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    New,
    Channel(String),
    Category(String),
}

pub struct ChannelForm {
    pub target: Target,
    pub kind: NewKind,
    pub icon: &'static str,
    pub category: Option<String>,
    pub slowmode: u32,
    pub kbps: u32,
    pub screenshare: bool,
    pub audio_mode: Option<ChannelAudio>,
    pub name: Entity<TextField>,
    pub topic: Entity<TextField>,
    pub description: Entity<TextField>,
    pub limit: Entity<TextField>,
    /// A voice channel's new password (`channel.password`); empty leaves
    /// it as it is.
    pub password: Entity<TextField>,
    /// The channel being edited has a password now.
    pub password_set: bool,
    /// "Remove password" was chosen: saving removes it.
    pub remove_password: bool,
    /// The AFK channel's timeout in minutes (`channel.afk`).
    pub afk: Entity<TextField>,
    _subscriptions: Vec<Subscription>,
}

/// A known category icon, or the folder for one this app doesn't know.
pub fn category_icon(icon: &str) -> &'static str {
    CATEGORY_ICONS
        .iter()
        .find(|&&(known, _)| known == icon)
        .map_or("folder", |&(known, _)| known)
}

/// Whether the server has an optional ability. The native server lists no
/// features and has them all.
pub fn supports(server: &ServerInfo, feature: &str) -> bool {
    server.features.is_empty() || server.has(feature)
}

/// The slow mode choices to offer: the list, and `current` if it is not one.
pub fn slowmode_choices(current: u32) -> Vec<u32> {
    let mut choices = SLOWMODE_CHOICES.to_vec();
    if !choices.contains(&current) {
        choices.push(current);
    }
    choices
}

/// The user limit typed, as 1.0.0 read it: a whole number from 0 to 99.
pub fn typed_limit(text: &str) -> u32 {
    let n = text.trim().parse::<f64>().unwrap_or(0.);
    if n.is_finite() {
        n.floor().clamp(0., f64::from(USER_LIMIT_MAX)) as u32
    } else {
        0
    }
}

/// The edits that turn `was` into the form's values, one request each.
pub struct Values<'a> {
    pub voice: bool,
    pub name: &'a str,
    pub topic: &'a str,
    pub description: Option<&'a str>,
    pub category: Option<Option<&'a str>>,
    pub slowmode: u32,
    pub kbps: u32,
    pub limit: Option<u32>,
    pub screenshare: bool,
    pub audio_mode: Option<ChannelAudio>,
    /// None leaves the password alone; `Some(None)` removes it and
    /// `Some(Some(..))` sets a new one.
    pub password: Option<Option<&'a str>>,
    /// The AFK channel's timeout, where the form offers it.
    pub afk_minutes: Option<u32>,
}

/// The AFK timeout typed: a whole number of minutes from 1 to 240.
pub fn typed_afk_minutes(text: &str) -> Result<u32, &'static str> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|m| (1..=AFK_MINUTES_MAX).contains(m))
        .ok_or("Enter a whole number of minutes from 1 to 240.")
}

/// Whether the form offers the AFK timeout: on the AFK channel, on a
/// server with `channel.afk`.
pub fn offers_afk(server: &ServerInfo, was: &Details) -> bool {
    server.has("channel.afk") && was.afk.is_some()
}

/// The password change the form asks for: what was typed replaces the
/// password; otherwise "Remove password" removes one that is set.
pub fn password_change(typed: &str, set: bool, remove: bool) -> Option<Option<&str>> {
    if !typed.is_empty() {
        Some(Some(typed))
    } else if set && remove {
        Some(None)
    } else {
        None
    }
}

pub fn edits(name: &str, was: &Details, now: &Values) -> Vec<ChannelEdit> {
    let mut out = Vec::new();
    if now.name.trim() != name {
        out.push(ChannelEdit::Text(Field::Name, now.name.trim().to_owned()));
    }
    if now.topic.trim() != was.topic {
        out.push(ChannelEdit::Text(Field::Topic, now.topic.trim().to_owned()));
    }
    if let Some(d) = now.description
        && d.trim() != was.description
    {
        out.push(ChannelEdit::Text(Field::Description, d.trim().to_owned()));
    }
    if let Some(category) = now.category
        && category != was.category.as_deref()
    {
        out.push(ChannelEdit::Category(category.map(str::to_owned)));
    }
    if now.slowmode != was.slowmode {
        out.push(ChannelEdit::Number(NumberField::SlowMode, now.slowmode));
    }
    if now.voice {
        if let (Some(old), Some(new)) = (was.audio_mode, now.audio_mode)
            && old != new
        {
            out.push(ChannelEdit::AudioMode(new));
        }
        if now.kbps * 1000 != was.bitrate {
            out.push(ChannelEdit::Number(NumberField::Bitrate, now.kbps));
        }
        if now.screenshare != was.screenshare {
            out.push(ChannelEdit::Screenshare(now.screenshare));
        }
        if let Some(limit) = now.limit
            && limit != was.user_limit
        {
            out.push(ChannelEdit::Number(NumberField::UserLimit, limit));
        }
        if let Some(password) = now.password {
            out.push(ChannelEdit::Password(password.map(str::to_owned)));
        }
        if let (Some(old), Some(new)) = (was.afk, now.afk_minutes)
            && old != new
        {
            out.push(ChannelEdit::AfkMinutes(new));
        }
    }
    out
}

/// Whether the form offers a password: a voice channel, not the default,
/// on a server with `channel.password`.
pub fn offers_password(server: &ServerInfo, voice: bool, default: bool) -> bool {
    server.has("channel.password") && voice && !default
}

fn find_channel<'a>(rows: &'a [Row], id: &str) -> Option<(bool, &'a str, &'a Details)> {
    rows.iter().find_map(|row| match row {
        Row::Voice {
            id: found,
            name,
            details,
            ..
        } if found == id => Some((true, name.as_str(), details)),
        Row::Text {
            id: found,
            name,
            details,
            ..
        } if found == id => Some((false, name.as_str(), details)),
        _ => None,
    })
}

fn categories(rows: &[Row]) -> Vec<(String, String)> {
    rows.iter()
        .filter_map(|row| match row {
            Row::Category { id, name, .. } => Some((id.clone(), name.clone())),
            _ => None,
        })
        .collect()
}

impl ChannelForm {
    /// For a new channel of `kind` (in `category`), or for editing one.
    pub fn new(
        target: Target,
        kind: NewKind,
        category: Option<String>,
        rows: &[Row],
        window: &mut Window,
        cx: &mut Context<VoiceScreen>,
    ) -> Self {
        let field = |cx: &mut Context<VoiceScreen>, label: &str, chrome| {
            let label = label.to_owned();
            cx.new(|cx| TextField::new(cx).chrome(chrome).label(label))
        };
        let name = field(cx, "Channel name", FieldChrome::Bare);
        let topic = field(cx, "Topic", FieldChrome::Large);
        let description = cx.new(|cx| {
            TextField::new(cx)
                .label("Description")
                .multiline(theme::sp(112.))
        });
        crate::spelling::attach(&topic, cx);
        crate::spelling::attach(&description, cx);
        let limit = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("User limit")
                .placeholder("No limit")
        });
        let password = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Password")
                .secret()
        });
        let afk = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Move here after (minutes)")
        });
        let password_set = match &target {
            Target::Channel(id) => find_channel(rows, id).is_some_and(|(_, _, d)| d.has_password),
            _ => false,
        };
        if password_set {
            password.update(cx, |f, cx| {
                f.set_placeholder("Type a new one to replace it".to_owned(), cx)
            });
        }
        let mut form = Self {
            target: target.clone(),
            kind,
            icon: "folder",
            category,
            slowmode: 0,
            kbps: 64,
            screenshare: true,
            audio_mode: rows
                .iter()
                .any(|r| matches!(r, Row::Voice { details, .. } if details.audio_mode.is_some()))
                .then_some(ChannelAudio::Voice),
            name,
            topic,
            description,
            limit,
            password,
            password_set,
            remove_password: false,
            afk,
            _subscriptions: Vec::new(),
        };
        match &target {
            Target::Channel(id) => {
                if let Some((voice, name, d)) = find_channel(rows, id) {
                    form.kind = if voice { NewKind::Voice } else { NewKind::Text };
                    form.category = d.category.clone();
                    form.slowmode = d.slowmode;
                    form.kbps = (d.bitrate / 1000).clamp(16, 128);
                    if d.bitrate == 0 {
                        form.kbps = 64;
                    }
                    form.screenshare = d.screenshare;
                    form.audio_mode = d.audio_mode;
                    let (name, topic, description) =
                        (name.to_owned(), d.topic.clone(), d.description.clone());
                    let limit = if d.user_limit > 0 && !d.is_default {
                        d.user_limit.to_string()
                    } else {
                        String::new()
                    };
                    form.name.update(cx, |f, cx| f.set_value(&name, cx));
                    form.topic.update(cx, |f, cx| f.set_value(&topic, cx));
                    form.description
                        .update(cx, |f, cx| f.set_value(&description, cx));
                    form.limit.update(cx, |f, cx| f.set_value(&limit, cx));
                    if let Some(minutes) = d.afk {
                        let minutes = minutes.to_string();
                        form.afk.update(cx, |f, cx| f.set_value(&minutes, cx));
                    }
                }
            }
            Target::Category(id) => {
                form.kind = NewKind::Category;
                if let Some((name, icon)) = rows.iter().find_map(|row| match row {
                    Row::Category {
                        id: found,
                        name,
                        icon,
                    } if found == id => Some((name.clone(), icon.clone())),
                    _ => None,
                }) {
                    form.icon = category_icon(&icon);
                    form.name.update(cx, |f, cx| f.set_value(&name, cx));
                }
            }
            Target::New => {}
        }
        let renders = |this: &mut VoiceScreen,
                       _: &Entity<TextField>,
                       _: &crate::ui::FieldEvent,
                       _: &mut Window,
                       cx: &mut Context<VoiceScreen>| {
            let _ = this;
            cx.notify();
        };
        form._subscriptions = vec![
            cx.subscribe_in(&form.name, window, renders),
            cx.subscribe_in(&form.limit, window, renders),
            cx.subscribe_in(&form.password, window, renders),
            cx.subscribe_in(&form.afk, window, renders),
        ];
        form
    }

    fn title(&self) -> &'static str {
        match (&self.target, self.kind) {
            (Target::Category(_), _) => "Edit category",
            (Target::Channel(_), NewKind::Voice) => "Edit voice channel",
            (Target::Channel(_), _) => "Edit text channel",
            (Target::New, NewKind::Category) => "Create category",
            (Target::New, _) => "Create channel",
        }
    }

    /// The requests to send, or why not.
    pub fn changes(
        &self,
        rows: &[Row],
        server: &ServerInfo,
        cx: &App,
    ) -> Result<Vec<Change>, &'static str> {
        let name = self.name.read(cx).value().trim().to_owned();
        Field::Name.clean(&name)?;
        let topic = self.topic.read(cx).value().to_owned();
        let voice = self.kind == NewKind::Voice;
        let has_categories = !categories(rows).is_empty();
        Ok(match &self.target {
            Target::Category(id) => {
                let (was_name, was_icon) = rows
                    .iter()
                    .find_map(|row| match row {
                        Row::Category {
                            id: found,
                            name,
                            icon,
                        } if found == id => Some((name.clone(), icon.clone())),
                        _ => None,
                    })
                    .ok_or("The category is no longer available.")?;
                let mut out = Vec::new();
                if name != was_name {
                    out.push(Change::RenameCategory {
                        id: id.clone(),
                        name,
                    });
                }
                // An icon this app doesn't know shows as a folder; it is only
                // replaced when the person picks one.
                if self.icon != category_icon(&was_icon) {
                    out.push(Change::CategoryIcon {
                        id: id.clone(),
                        icon: self.icon.to_owned(),
                    });
                }
                out
            }
            Target::New if self.kind == NewKind::Category => vec![Change::CreateCategory {
                name,
                icon: Some(self.icon.to_owned()),
            }],
            Target::New => vec![Change::CreateChannel {
                name,
                kind: if voice { Kind::Voice } else { Kind::Text },
                category: self.category.clone().filter(|_| has_categories),
                setup: Setup {
                    topic: Some(topic),
                    slowmode: Some(self.slowmode),
                    bitrate: voice.then_some(self.kbps),
                    screenshare: voice.then_some(self.screenshare),
                    audio_mode: if voice { self.audio_mode } else { None },
                    password: (offers_password(server, voice, false)
                        && !self.password.read(cx).value().is_empty())
                    .then(|| self.password.read(cx).value().to_owned()),
                },
            }],
            Target::Channel(id) => {
                let (_, was_name, was) =
                    find_channel(rows, id).ok_or("The channel is no longer available.")?;
                let description = self.description.read(cx).value().to_owned();
                let limit = typed_limit(self.limit.read(cx).value());
                let typed = self.password.read(cx).value().to_owned();
                if invid_core::sidebar::channel_password(&typed).is_err() {
                    return Err("Use 128 characters or fewer for the password.");
                }
                let afk_minutes = if offers_afk(server, was) {
                    Some(typed_afk_minutes(self.afk.read(cx).value())?)
                } else {
                    None
                };
                let values = Values {
                    voice,
                    name: &name,
                    topic: &topic,
                    description: supports(server, "channel.description")
                        .then_some(description.as_str()),
                    category: has_categories.then_some(self.category.as_deref()),
                    slowmode: self.slowmode,
                    kbps: self.kbps,
                    limit: (supports(server, "channel.limit") && !was.is_default).then_some(limit),
                    screenshare: self.screenshare,
                    audio_mode: self.audio_mode,
                    password: offers_password(server, voice, was.is_default || was.afk.is_some())
                        .then(|| password_change(&typed, was.has_password, self.remove_password))
                        .flatten(),
                    afk_minutes,
                };
                // One request, so the changes succeed or fail together.
                let edits = edits(was_name, was, &values);
                if edits.is_empty() {
                    Vec::new()
                } else {
                    vec![Change::UpdateChannel {
                        id: id.clone(),
                        edits,
                    }]
                }
            }
        })
    }
}

fn hint(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(text.into())
}

fn labelled(label: impl Into<SharedString>, body: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(6.))
        .child(field_label(label))
        .child(body)
}

/// The radio mark of a `.vmode`.
pub(super) fn radio(on: bool) -> impl IntoElement {
    div()
        .flex_none()
        .size(theme::sp(14.))
        .rounded_full()
        .border_1()
        .border_color(if on { theme::ACCENT } else { theme::TEXT_3 })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |d| {
            d.child(div().size(theme::sp(8.)).rounded_full().bg(theme::ACCENT))
        })
}

pub fn render(
    screen: &mut VoiceScreen,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let Some(view) = screen.session.read(cx).connected_view().cloned() else {
        return div().into_any_element();
    };
    let Some(form) = screen.channel_form.as_ref() else {
        return div().into_any_element();
    };
    let rows = &view.channels;
    let server = &view.community.server;
    let groups = categories(rows);
    let editing = form.target != Target::New;
    let custom_picture = match &form.target {
        Target::Category(id) => view.community.category_images.contains_key(id),
        _ => false,
    };
    let is_category = form.kind == NewKind::Category;
    let voiced = form.kind == NewKind::Voice;
    let name_value = form.name.read(cx).value().to_owned();
    let error = (!name_value.is_empty())
        .then(|| Field::Name.clean(&name_value).err())
        .flatten();
    let mut body = div().flex().flex_col().gap(theme::sp(16.));

    if !editing {
        let mut kinds = div()
            .id("vform-kinds")
            .role(gpui::Role::RadioGroup)
            .aria_label("Channel type")
            .flex()
            .flex_col()
            .gap(theme::sp(6.));
        let options: [(NewKind, &str, &str, &str); 3] = [
            (
                NewKind::Text,
                "tag",
                "Text",
                "Messages, images, files and reactions",
            ),
            (
                NewKind::Voice,
                "volume_up",
                "Voice",
                "Talk and share screens, with a chat beside it",
            ),
            (
                NewKind::Category,
                "create_new_folder",
                "Category",
                "Groups channels under a heading with its own icon",
            ),
        ];
        for (i, (kind, icon, label, about)) in options.into_iter().enumerate() {
            if kind == NewKind::Category && !supports(server, "categories") {
                continue;
            }
            let on = form.kind == kind;
            kinds = kinds.child(
                div()
                    .id(("vform-kind", i))
                    .keyboard()
                    .role(gpui::Role::RadioButton)
                    .aria_toggled(gpui::Toggled::from(on))
                    .aria_label(label)
                    .flex()
                    .items_center()
                    .gap(theme::sp(10.))
                    .py(theme::sp(10.))
                    .px(theme::sp(12.))
                    .rounded(theme::RADIUS_CONTROL)
                    .border_1()
                    .border_color(if on {
                        theme::ACCENT_LINE
                    } else {
                        theme::BORDER
                    })
                    .when(on, |d| d.bg(theme::ACCENT_TINT))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.channel_form.as_mut() {
                            f.kind = kind;
                        }
                        cx.notify();
                    }))
                    .child(radio(on))
                    .child(Icon::new(icon).size(theme::sp(20.)).color(if on {
                        theme::ACCENT_TEXT
                    } else {
                        theme::TEXT_3
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            // `.vmode strong` keeps the body's 14px.
                            .child(
                                div()
                                    .text_size(theme::TEXT_BODY)
                                    .line_height(theme::sp(21.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::TEXT)
                                    .child(label),
                            )
                            .child(hint(about)),
                    ),
            );
        }
        body = body.child(
            // A fieldset's legend, 8px above its choices.
            div()
                .flex()
                .flex_col()
                .gap(theme::sp(8.))
                .child(super::settings::legend("Channel type"))
                .child(kinds),
        );
    }

    // The name, led by the icon it will have (`.vname`).
    let focused = form.name.focus_handle(cx).is_focused(window);
    let lead = if is_category {
        form.icon
    } else if voiced {
        "volume_up"
    } else {
        "tag"
    };
    body = body.child(
        labelled(
            if is_category {
                "Category name"
            } else {
                "Channel name"
            },
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .min_h(theme::sp(44.))
                .px(theme::sp(12.))
                .rounded(theme::RADIUS_CONTROL)
                .border_1()
                .border_color(if focused {
                    theme::ACCENT
                } else {
                    theme::CONTROL_BORDER
                })
                .when(focused, |d| d.shadow(theme::focus_ring()))
                .bg(theme::SUNKEN)
                .child(Icon::new(lead).size(theme::sp(20.)).color(theme::TEXT_3))
                .child(div().flex_1().min_w_0().child(form.name.clone())),
        )
        .when_some(error, |d, e| {
            d.child(
                div()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::DANGER_TEXT)
                    .child(e),
            )
        }),
    );

    // What makes the AFK channel what it is, first.
    if let Target::Channel(id) = &form.target
        && find_channel(rows, id).is_some_and(|(_, _, d)| offers_afk(server, d))
    {
        body = body.child(afk_field(form, cx));
    }

    if is_category {
        let mut grid = div()
            .id("vform-icons")
            .role(gpui::Role::RadioGroup)
            .aria_label("Icon")
            .grid()
            .grid_cols(8)
            .gap(theme::sp(6.));
        for (i, (icon, label)) in CATEGORY_ICONS.iter().enumerate() {
            let on = form.icon == *icon;
            let icon: &'static str = icon;
            grid = grid.child(
                div()
                    .id(("vform-icon", i))
                    .keyboard()
                    .role(gpui::Role::RadioButton)
                    .aria_toggled(gpui::Toggled::from(on))
                    .aria_label(*label)
                    .tooltip(crate::ui::tooltip(*label))
                    .h(theme::sp(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS_CONTROL)
                    .border_1()
                    .border_color(if on {
                        theme::ACCENT
                    } else {
                        theme::CONTROL_BORDER
                    })
                    .when(on, |d| d.bg(theme::ACCENT_TINT))
                    .when(!on, |d| d.hover(|s| s.bg(theme::RAISED)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.channel_form.as_mut() {
                            f.icon = icon;
                        }
                        cx.notify();
                    }))
                    .child(Icon::new(icon).size(theme::sp(22.)).color(if on {
                        theme::ACCENT_TEXT
                    } else {
                        theme::TEXT_2
                    })),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(theme::sp(6.))
                .child(field_label("Icon"))
                .child(grid)
                .child(hint(format!(
                    "Everyone on {} sees this category. Add channels to it with its + button.",
                    screen.session.read(cx).viewed_name()
                )))
                // Set only in the server's panel; the icon chosen here shows
                // wherever the picture can't.
                .when(custom_picture, |d| {
                    d.child(hint(
                        "This category uses a custom icon set in the server's panel.",
                    ))
                }),
        );
    } else {
        if !groups.is_empty() {
            let selected = form
                .category
                .as_ref()
                .and_then(|c| groups.iter().position(|(id, _)| id == c))
                .map_or(0, |i| i + 1);
            let ids: Vec<Option<String>> = std::iter::once(None)
                .chain(groups.iter().map(|(id, _)| Some(id.clone())))
                .collect();
            let names: Vec<String> = std::iter::once("No category".to_owned())
                .chain(groups.iter().map(|(_, n)| n.clone()))
                .collect();
            let entity = cx.entity().downgrade();
            body = body.child(labelled(
                "Category",
                Select::new("vform-category", names, selected)
                    .large()
                    .label("Category")
                    .on_change(move |i, _, cx| {
                        let pick = ids.get(i).cloned().flatten();
                        let _ = entity.update(cx, |this, cx| {
                            if let Some(f) = this.channel_form.as_mut() {
                                f.category = pick;
                            }
                            cx.notify();
                        });
                    }),
            ));
        }
        body = body.child(labelled("Topic", form.topic.clone()));
        if editing && supports(server, "channel.description") {
            body = body.child(
                labelled("Description", form.description.clone()).child(hint(
                    "Shown in Channel info, where links open in your browser and pictures they link to can be shown.",
                )),
            );
        }
        let choices = slowmode_choices(form.slowmode);
        let selected = choices
            .iter()
            .position(|&c| c == form.slowmode)
            .unwrap_or(0);
        let labels: Vec<String> = choices.iter().map(|&c| model::slowmode_label(c)).collect();
        let entity = cx.entity().downgrade();
        body = body.child(
            labelled(
                "Slow mode",
                Select::new("vform-slowmode", labels, selected)
                    .large()
                    .label("Slow mode")
                    .on_change(move |i, _, cx| {
                        let seconds = choices.get(i).copied().unwrap_or(0);
                        let _ = entity.update(cx, |this, cx| {
                            if let Some(f) = this.channel_form.as_mut() {
                                f.slowmode = seconds;
                            }
                            cx.notify();
                        });
                    }),
            )
            .child(hint(
                "How long each person waits between messages. People allowed to ignore slow mode aren't limited.",
            )),
        );
        if voiced {
            if let Some(mode) = form.audio_mode {
                let entity = cx.entity().downgrade();
                body = body.child(labelled(
                    "Audio mode",
                    Select::new("vform-audio-mode", vec!["Voice".to_owned(), "Music".to_owned()], usize::from(mode == ChannelAudio::Music))
                        .large().label("Audio mode")
                        .on_change(move |i, _, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                if let Some(f) = this.channel_form.as_mut() {
                                    f.audio_mode = Some(if i == 1 { ChannelAudio::Music } else { ChannelAudio::Voice });
                                }
                                cx.notify();
                            });
                        }),
                ).child(hint("Voice is mono; Music is stereo. Changes apply when each person next joins. Older apps may not follow this setting.")));
            }
            let kbps = form.kbps;
            let entity = cx.entity().downgrade();
            body = body.child(
                labelled(
                    format!("Voice quality: {kbps} kbps"),
                    Slider::new("vform-quality", kbps as f32, 16., 128.)
                        .step(8.)
                        .label("Voice quality")
                        .on_change(move |v, _, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                if let Some(f) = this.channel_form.as_mut() {
                                    f.kbps = ((v / 8.).round() * 8.).clamp(16., 128.) as u32;
                                }
                                cx.notify();
                            });
                        }),
                )
                .child(hint(
                    "Opus. 64 kbps suits speech; higher uses more bandwidth for everyone in the channel. Applies straight away to the people inside.",
                )),
            );
            if let Target::Channel(id) = &form.target
                && supports(server, "channel.limit")
            {
                let default = find_channel(rows, id).is_some_and(|(_, _, d)| d.is_default);
                form.limit.update(cx, |f, cx| f.set_disabled(default, cx));
                body = body.child(
                    labelled(
                        "User limit",
                        div().w(theme::sp(120.)).child(form.limit.clone()),
                    )
                    .child(hint(if default {
                        "The default channel can't have a user limit, as everyone arrives there.".to_owned()
                    } else {
                        format!("Up to {USER_LIMIT_MAX} people. 0 or empty is no limit. People who manage channels, and anyone moved in, can still join a full channel.")
                    })),
                );
            }
            let editing_details = match &form.target {
                Target::Channel(id) => find_channel(rows, id).map(|(_, _, d)| d),
                _ => None,
            };
            let default = editing_details.is_some_and(|d| d.is_default);
            let afk = editing_details.filter(|d| offers_afk(server, d)).is_some();
            // The AFK channel can't have a password.
            if offers_password(server, true, default || afk) {
                body = body.child(password_field(form, editing, cx));
            }
            let entity = cx.entity().downgrade();
            body = body.child(
                Switch::new("vform-share", form.screenshare, "Screen sharing")
                    .hint(SHARE_BEST)
                    .on_change(move |on, _, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            if let Some(f) = this.channel_form.as_mut() {
                                f.screenshare = on;
                            }
                            cx.notify();
                        });
                    }),
            );
        }
    }

    let title = form.title();
    let focus = form.name.focus_handle(cx);
    let afk_wrong = match &form.target {
        Target::Channel(id) => find_channel(rows, id).is_some_and(|(_, _, d)| {
            offers_afk(server, d) && typed_afk_minutes(form.afk.read(cx).value()).is_err()
        }),
        _ => false,
    };
    let blocked = name_value.trim().is_empty() || error.is_some() || afk_wrong;
    Dialog::new("vform", title, dismiss)
        .ruled()
        .autofocus(&focus)
        .child(body)
        .footer(
            Button::new("vform-cancel", "Cancel")
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| this.close_ask(cx))),
        )
        .footer(
            Button::new("vform-save", if editing { "Save" } else { "Create" })
                .primary()
                .disabled(blocked)
                .on_click(cx.listener(|this, _, _, cx| this.save_channel_form(cx))),
        )
        .into_any_element()
}

/// The AFK channel's timeout, with what it means.
fn afk_field(form: &ChannelForm, cx: &mut Context<VoiceScreen>) -> gpui::Div {
    let typed = form.afk.read(cx).value().to_owned();
    let error = typed_afk_minutes(&typed).err();
    labelled(
        "Move here after (minutes)",
        div().w(theme::sp(120.)).child(form.afk.clone()),
    )
    .when_some(error, |d, e| {
        d.child(
            div()
                .text_size(theme::TEXT_META)
                .text_color(theme::DANGER_TEXT)
                .child(e),
        )
    })
    .child(hint(
        "This is the AFK channel. People idle this long, from 1 to 240 minutes, are moved here. Nobody can talk or share in it. Talking, sharing or using the computer counts as active; older apps are never moved.",
    ))
}

/// A voice channel's password: optional on create; when editing, says one
/// is set (never what it is), with a way to remove it, and anything typed
/// replaces it.
fn password_field(form: &ChannelForm, editing: bool, cx: &mut Context<VoiceScreen>) -> gpui::Div {
    let typed = !form.password.read(cx).value().is_empty();
    let set = editing && form.password_set;
    let toggle = |remove: bool| {
        move |this: &mut VoiceScreen,
              _: &gpui::ClickEvent,
              _: &mut Window,
              cx: &mut Context<VoiceScreen>| {
            if let Some(f) = this.channel_form.as_mut() {
                f.remove_password = remove;
            }
            cx.notify();
        }
    };
    let status = set.then(|| {
        let removing = form.remove_password && !typed;
        div()
            .id("vform-password-status")
            .flex()
            .items_center()
            .gap(theme::sp(8.))
            .child(Icon::new("key").size(theme::sp(18.)).color(if removing {
                theme::TEXT_3
            } else {
                theme::TEXT_2
            }))
            .child(
                div()
                    .flex_1()
                    .text_size(theme::TEXT_BODY)
                    .text_color(theme::TEXT_2)
                    .child(if typed {
                        "Password set. Saving replaces it with the new one."
                    } else if removing {
                        "Saving removes the password."
                    } else {
                        "Password set"
                    }),
            )
            .when(!typed, |d| {
                d.child(if removing {
                    Button::new("vform-password-keep", "Keep password")
                        .small()
                        .ghost()
                        .on_click(cx.listener(toggle(false)))
                } else {
                    Button::new("vform-password-remove", "Remove password")
                        .small()
                        .ghost()
                        .danger(true)
                        .on_click(cx.listener(toggle(true)))
                })
            })
    });
    labelled(
        if set { "Password" } else { "Password (optional)" },
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(8.))
            .children(status)
            .child(div().w(theme::sp(280.)).child(form.password.clone())),
    )
    .child(hint(
        "People need it to join, unless they manage channels or are moved in. It isn't shown to anyone, and people already inside stay.",
    ))
}

impl VoiceScreen {
    pub(super) fn save_channel_form(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.session.read(cx).connected_view().cloned() else {
            return;
        };
        let Some(form) = self.channel_form.as_ref() else {
            return;
        };
        match form.changes(&view.channels, &view.community.server, cx) {
            Ok(changes) => {
                for change in changes {
                    super::channels::manage(self.session.read(cx), change);
                }
                self.close_ask(cx);
            }
            Err(e) => crate::ui::toast::show(crate::ui::toast::Toast::danger(e, ""), cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_changes_are_sent_only_when_supported() {
        let mut was = Details {
            audio_mode: Some(ChannelAudio::Voice),
            ..Default::default()
        };
        let now = Values {
            voice: true,
            name: "Lobby",
            topic: "",
            description: None,
            category: None,
            slowmode: 0,
            kbps: 0,
            limit: None,
            screenshare: false,
            audio_mode: Some(ChannelAudio::Music),
            password: None,
            afk_minutes: None,
        };
        assert_eq!(
            edits("Lobby", &was, &now),
            vec![ChannelEdit::AudioMode(ChannelAudio::Music)]
        );
        was.audio_mode = None;
        assert!(edits("Lobby", &was, &now).is_empty());
    }

    #[test]
    fn edits_only_what_changed() {
        let was = Details {
            topic: "Old".into(),
            bitrate: 64_000,
            screenshare: true,
            slowmode: 0,
            ..Default::default()
        };
        let same = Values {
            voice: true,
            name: "Lobby",
            topic: "Old",
            description: None,
            category: None,
            slowmode: 0,
            kbps: 64,
            limit: None,
            screenshare: true,
            audio_mode: None,
            password: None,
            afk_minutes: None,
        };
        assert!(edits("Lobby", &was, &same).is_empty());
        let changed = Values {
            name: " Hall ",
            slowmode: 30,
            kbps: 96,
            screenshare: false,
            ..same
        };
        assert_eq!(
            edits("Lobby", &was, &changed),
            vec![
                ChannelEdit::Text(Field::Name, "Hall".into()),
                ChannelEdit::Number(NumberField::SlowMode, 30),
                ChannelEdit::Number(NumberField::Bitrate, 96),
                ChannelEdit::Screenshare(false),
            ]
        );
        // Bitrate and screen sharing mean nothing without voice.
        let text = Values {
            voice: false,
            ..changed
        };
        assert_eq!(edits("Lobby", &was, &text).len(), 2);
    }

    #[test]
    fn passwords_are_replaced_removed_or_left() {
        // Typed: replaces, whether one was set or not.
        assert_eq!(password_change("pw", true, false), Some(Some("pw")));
        assert_eq!(password_change("pw", true, true), Some(Some("pw")));
        assert_eq!(password_change("pw", false, false), Some(Some("pw")));
        // Remove password, when one is set.
        assert_eq!(password_change("", true, true), Some(None));
        // Otherwise unchanged: no field sent.
        assert_eq!(password_change("", true, false), None);
        assert_eq!(password_change("", false, true), None);
        let was = Details {
            bitrate: 64_000,
            screenshare: true,
            has_password: true,
            ..Default::default()
        };
        let values = Values {
            voice: true,
            name: "Den",
            topic: "",
            description: None,
            category: None,
            slowmode: 0,
            kbps: 64,
            limit: None,
            screenshare: true,
            audio_mode: None,
            password: Some(None),
            afk_minutes: None,
        };
        assert_eq!(
            edits("Den", &was, &values),
            vec![ChannelEdit::Password(None)]
        );
        let unchanged = Values {
            password: None,
            ..values
        };
        assert!(edits("Den", &was, &unchanged).is_empty());
        // Offered only for voice channels other than the default, on
        // servers that have passwords.
        let mut server = ServerInfo::default();
        assert!(!offers_password(&server, true, false));
        server.features = vec!["channel.password".into()];
        assert!(offers_password(&server, true, false));
        assert!(!offers_password(&server, true, true));
        assert!(!offers_password(&server, false, false));
    }

    #[test]
    fn the_afk_timeout_is_offered_checked_and_sent_when_changed() {
        let was = Details {
            bitrate: 64_000,
            screenshare: true,
            afk: Some(15),
            ..Default::default()
        };
        let values = Values {
            voice: true,
            name: "Away",
            topic: "",
            description: None,
            category: None,
            slowmode: 0,
            kbps: 64,
            limit: None,
            screenshare: true,
            audio_mode: None,
            password: None,
            afk_minutes: Some(15),
        };
        assert!(edits("Away", &was, &values).is_empty());
        assert_eq!(
            edits(
                "Away",
                &was,
                &Values {
                    afk_minutes: Some(45),
                    ..values
                }
            ),
            vec![ChannelEdit::AfkMinutes(45)]
        );
        // Never on a channel that isn't the AFK channel.
        let plain = Details {
            bitrate: 64_000,
            screenshare: true,
            ..Default::default()
        };
        assert!(
            edits(
                "Away",
                &plain,
                &Values {
                    afk_minutes: Some(45),
                    ..values
                }
            )
            .is_empty()
        );
        assert_eq!(typed_afk_minutes(" 30 "), Ok(30));
        assert_eq!(typed_afk_minutes("240"), Ok(240));
        for wrong in ["", "0", "241", "1.5", "-3", "soon"] {
            assert!(typed_afk_minutes(wrong).is_err(), "{wrong}");
        }
        let mut server = ServerInfo::default();
        assert!(!offers_afk(&server, &was));
        server.features = vec!["channel.afk".into()];
        assert!(offers_afk(&server, &was));
        assert!(!offers_afk(&server, &plain));
    }

    #[test]
    fn limits_and_choices() {
        assert_eq!(typed_limit(""), 0);
        assert_eq!(typed_limit("12.7"), 12);
        assert_eq!(typed_limit("500"), 99);
        assert_eq!(typed_limit("-3"), 0);
        assert_eq!(slowmode_choices(30).len(), 14);
        assert_eq!(slowmode_choices(45).last(), Some(&45));
        assert_eq!(category_icon("emoji_events"), "emoji_events");
        assert_eq!(category_icon("javascript"), "folder");
    }
}
