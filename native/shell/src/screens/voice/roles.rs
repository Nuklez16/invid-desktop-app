//! Server settings → Roles (`RolesDialog.tsx`): create, edit, reorder and
//! delete roles. The server enforces rank; this only disables what it would
//! refuse: roles at or above your highest, and permissions you do not hold.
use super::{
    chat::IntoDismiss,
    colour::{self, Hsv},
    model,
    screen::VoiceScreen,
    style,
};
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{
        Button, Checkbox, Dialog, Icon, IconButton, Popover, Scrollbar, Switch, TextField,
        popover::Placement, popover_surface,
    },
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window, canvas,
    div, prelude::FluentBuilder,
};
use invid_core::{
    community::{Community, Kind, Request, Role, RoleChange, RoleDraft},
    moderation::Standing,
};

pub const EVERYONE: &str = "everyone";
pub const ADMIN: &str = "admin";

/// Colours offered as swatches (`ROLE_SWATCHES`); any other can be picked
/// from the last swatch.
pub const SWATCHES: [(&str, &str); 8] = [
    ("Red", "#e5484d"),
    ("Orange", "#f76b15"),
    ("Yellow", "#ffc53d"),
    ("Green", "#46a758"),
    ("Teal", "#12a594"),
    ("Blue", "#3e63dd"),
    ("Purple", "#8e4ec6"),
    ("Pink", "#d6409f"),
];

/// Server keys then channel keys, grouped as the Roles dialog shows them
/// (`SERVER_GROUPS`, `CHANNEL_GROUPS`): group, key, label, hint.
/// A permission: key, label, hint.
pub type Permission = (&'static str, &'static str, &'static str);

pub const GROUPS: [(&str, &[Permission]); 5] = [
    (
        "Server",
        &[
            (
                "channel.manage",
                "Manage channels",
                "Create, edit, reorder and delete channels, set their permissions and slow mode.",
            ),
            (
                "role.manage",
                "Manage roles",
                "Create, edit and reorder roles below their own highest role, and give them to people.",
            ),
            (
                "server.manage",
                "Manage the server",
                "Change the server's icon and anti-spam settings.",
            ),
            (
                "invite.create",
                "Create invites",
                "Make links that let people join the server, and take back their own.",
            ),
            (
                "member.poke",
                "Poke people",
                "Send someone a pop-up with a sound and an optional short note. Everyone can by default.",
            ),
        ],
    ),
    (
        "Moderation",
        &[
            (
                "member.kick",
                "Kick people",
                "Disconnect someone from the server. They can come back.",
            ),
            (
                "member.move",
                "Move people",
                "Move someone to another voice channel or out of voice.",
            ),
            (
                "member.mute",
                "Mute and time out people",
                "Server-mute someone, or stop them posting for a while.",
            ),
            (
                "member.ban",
                "Ban people",
                "Ban and unban people, and see the ban list.",
            ),
            (
                "nickname.manage",
                "Manage nicknames",
                "Change or remove the nicknames of people below their own highest role.",
            ),
        ],
    ),
    (
        "General",
        &[(
            "channel.view",
            "View channel",
            "See the channel, its messages, who is typing and its files. Without it the channel isn't there for them.",
        )],
    ),
    (
        "Voice",
        &[
            ("voice.connect", "Connect", "Join the voice channel."),
            ("voice.speak", "Speak", "Be heard in the voice channel."),
            (
                "voice.screenshare",
                "Share screen",
                "Share a screen, where the channel allows screen sharing.",
            ),
            (
                "voice.record",
                "Record",
                "Record the voice channel. Everyone in it is told while a recording runs.",
            ),
            (
                "voice.priority",
                "Priority speaker",
                "Be heard over everyone else, who are turned down while they talk.",
            ),
            (
                "voice.whisper",
                "Whisper",
                "Talk to chosen people or channels only, across the server.",
            ),
        ],
    ),
    (
        "Text",
        &[
            (
                "text.send",
                "Send messages",
                "Post messages in the channel's chat.",
            ),
            (
                "text.attach",
                "Attach files",
                "Send images, video and sound, and upload channel files.",
            ),
            (
                "text.react",
                "Add reactions",
                "React to messages with emoji.",
            ),
            (
                "poll.create",
                "Create polls",
                "Post polls in the channel's chat.",
            ),
            (
                "text.mentionEveryone",
                "Mention @everyone, @here and all roles",
                "Notify everyone at once, and mention roles that can't normally be mentioned.",
            ),
            (
                "thread.create",
                "Start threads",
                "Start a thread from a message or in the channel.",
            ),
            (
                "text.manage",
                "Manage messages",
                "Delete other people's messages, pin and unpin, and manage threads.",
            ),
            (
                "text.bypassSlowmode",
                "Ignore slow mode",
                "Post without waiting for the channel's slow mode.",
            ),
        ],
    ),
];

/// A role as being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub colour: Option<String>,
    pub mentionable: bool,
    pub hoist: bool,
    pub permissions: Vec<String>,
}

impl Draft {
    pub fn of(role: &Role) -> Self {
        Self {
            name: role.name.clone(),
            colour: role.colour.clone(),
            mentionable: role.mentionable,
            hoist: role.hoist,
            permissions: role.permissions.clone(),
        }
    }
}

fn same_set(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

/// The highest position among this person's roles (`highestPosition`).
fn highest(standing: &Standing) -> i64 {
    standing
        .positions
        .iter()
        .filter(|(id, _)| {
            id != EVERYONE && (standing.roles.contains(id) || (standing.admin && id == ADMIN))
        })
        .map(|(_, p)| *p)
        .max()
        .unwrap_or(0)
}

/// Whether this person may change a role (`canTouchRole`): Admin only by
/// Admins; others with Manage roles, below their own highest role.
pub fn can_touch(standing: &Standing, role: &Role) -> bool {
    if role.id == ADMIN {
        return model::is_admin(standing);
    }
    if !model::has(standing, "role.manage") {
        return false;
    }
    model::is_admin(standing) || role.position < highest(standing)
}

/// Whether this person may grant a permission: only those they hold.
pub fn can_grant(standing: &Standing, key: &str) -> bool {
    model::has(standing, key)
}

/// Highest first, as the member list ranks them.
pub fn ranked(roles: &[Role]) -> Vec<&Role> {
    let mut out: Vec<&Role> = roles.iter().collect();
    out.sort_by_key(|r| std::cmp::Reverse(r.position));
    out
}

/// Every role but everyone and Admin, bottom to top: what reordering sends.
fn movable(roles: &[Role]) -> Vec<&Role> {
    let mut out: Vec<&Role> = roles
        .iter()
        .filter(|r| r.id != EVERYONE && r.id != ADMIN)
        .collect();
    out.sort_by_key(|r| r.position);
    out
}

/// The order with `id` moved up (`by` 1) or down (-1), if it can move.
pub fn moved(standing: &Standing, roles: &[Role], id: &str, by: i32) -> Option<Vec<String>> {
    let list = movable(roles);
    let from = list.iter().position(|r| r.id == id)?;
    let to = usize::try_from(from as i64 + i64::from(by)).ok()?;
    let other = list.get(to)?;
    if !can_touch(standing, list[from]) || !can_touch(standing, other) {
        return None;
    }
    let mut ids: Vec<String> = list.iter().map(|r| r.id.clone()).collect();
    ids.swap(from, to);
    Some(ids)
}

/// The first role this person can change, else everyone.
pub fn first_selection(standing: &Standing, roles: &[Role]) -> String {
    ranked(roles)
        .into_iter()
        .find(|r| r.id != ADMIN && r.id != EVERYONE && can_touch(standing, r))
        .map_or_else(|| EVERYONE.into(), |r| r.id.clone())
}

/// Whether the draft differs from the role.
pub fn dirty(role: &Role, draft: &Draft) -> bool {
    draft.name.trim() != role.name
        || draft.colour != role.colour
        || draft.mentionable != role.mentionable
        || draft.hoist != role.hoist
        || !same_set(&draft.permissions, &role.permissions)
}

/// What Save sends: only the fields that changed; everyone keeps its name
/// and Admin its permissions.
pub fn change(role: &Role, draft: &Draft) -> RoleChange {
    let mut c = RoleChange::default();
    let name = draft.name.trim();
    if role.id != EVERYONE && name != role.name {
        c.name = Some(name.to_owned());
    }
    if draft.colour != role.colour {
        c.colour = Some(draft.colour.clone());
    }
    if draft.mentionable != role.mentionable {
        c.mentionable = Some(draft.mentionable);
    }
    if draft.hoist != role.hoist {
        c.hoist = Some(draft.hoist);
    }
    if role.id != ADMIN && !same_set(&draft.permissions, &role.permissions) {
        c.permissions = Some(draft.permissions.clone());
    }
    c
}

/// `#RRGGBB` typed in as the server keeps it, or None.
/// What the colour field shows for a role without a colour (1.0.0's
/// `draft.colour ?? "#99aab5"`).
const CUSTOM_DEFAULT: &str = "#99aab5";

pub fn typed_colour(value: &str) -> Option<String> {
    let v = value.trim();
    let v = v.strip_prefix('#').unwrap_or(v);
    (v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{}", v.to_ascii_lowercase()))
}

/// The dialog's state while it is open.
pub struct RolesEditor {
    pub selected: String,
    draft: Option<(String, Draft)>,
    name: Entity<TextField>,
    custom: Entity<TextField>,
    /// The fields' scroller (`.vroles__edit`).
    pub scroll: ScrollHandle,
    /// The custom colour's picker is open, at this colour.
    picker: bool,
    hsv: Hsv,
    areas: colour::Areas,
    /// The last community outcome seen, so a new one is answered once.
    seen: u64,
    busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl RolesEditor {
    pub fn new(
        community: &Community,
        standing: &Standing,
        window: &mut Window,
        cx: &mut Context<VoiceScreen>,
    ) -> Self {
        let name = cx.new(|cx| TextField::new(cx).label("Role name"));
        let custom = cx.new(|cx| {
            TextField::new(cx)
                .placeholder("#99aab5")
                .label("Custom colour")
        });
        let subscriptions = vec![
            cx.subscribe_in(
                &name,
                window,
                |this: &mut VoiceScreen, f, _: &crate::ui::FieldEvent, _, cx| {
                    let value: String = f.read(cx).value().chars().take(32).collect();
                    if let Some((_, d)) = this.roles.as_mut().and_then(|r| r.draft.as_mut()) {
                        d.name = value;
                    }
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &custom,
                window,
                |this: &mut VoiceScreen, f, _: &crate::ui::FieldEvent, _, cx| {
                    if let Some(colour) = typed_colour(f.read(cx).value())
                        && let Some(r) = this.roles.as_mut()
                    {
                        // Typing moves the picker unless the text is the
                        // colour it already shows (as after a drag).
                        if r.hsv.hex() != colour
                            && let Some(hsv) = Hsv::from_hex(&colour)
                        {
                            r.hsv = hsv;
                        }
                        if let Some((_, d)) = r.draft.as_mut() {
                            d.colour = Some(colour);
                        }
                    }
                    cx.notify();
                },
            ),
        ];
        let mut editor = Self {
            selected: first_selection(standing, &community.roles),
            draft: None,
            name,
            custom,
            scroll: ScrollHandle::new(),
            picker: false,
            hsv: Hsv::from_hex(CUSTOM_DEFAULT).unwrap_or(Hsv {
                h: 0.,
                s: 0.,
                v: 0.6,
            }),
            areas: colour::Areas::default(),
            seen: community.result.as_ref().map_or(0, |(seq, _)| *seq),
            busy: false,
            _subscriptions: subscriptions,
        };
        editor.sync(community, cx);
        editor
    }

    /// Follows the server: a role made here is picked, a saved one starts
    /// the draft again, and a role that went falls back to everyone. Edits
    /// in progress stay while others change roles.
    pub fn sync(&mut self, community: &Community, cx: &mut App) {
        if let Some((seq, outcome)) = &community.result
            && *seq > self.seen
        {
            self.seen = *seq;
            if matches!(outcome.kind, Kind::CreateRole | Kind::UpdateRole) {
                self.busy = false;
                if outcome.ok
                    && let Some(role) = &outcome.role
                {
                    if outcome.kind == Kind::CreateRole {
                        self.selected = role.id.clone();
                    } else if role.id == self.selected {
                        self.draft = None;
                    }
                }
            }
        }
        if !community.roles.iter().any(|r| r.id == self.selected) {
            self.selected = EVERYONE.into();
        }
        let Some(role) = community.roles.iter().find(|r| r.id == self.selected) else {
            self.draft = None;
            return;
        };
        if self.draft.as_ref().is_none_or(|(id, _)| *id != role.id) {
            let draft = Draft::of(role);
            let name = draft.name.clone();
            // Left empty without a colour: filling it in would pick one.
            let colour = draft.colour.clone().unwrap_or_default();
            self.draft = Some((role.id.clone(), draft));
            self.picker = false;
            if let Some(hsv) = Hsv::from_hex(if colour.is_empty() {
                CUSTOM_DEFAULT
            } else {
                &colour
            }) {
                self.hsv = hsv;
            }
            self.name.update(cx, |f, cx| f.set_value(&name, cx));
            self.custom.update(cx, |f, cx| f.set_value(&colour, cx));
        }
    }

    fn reset(&mut self, cx: &mut App) {
        self.draft = None;
        let _ = cx;
    }
}

fn editor(screen: &mut VoiceScreen) -> Option<&mut RolesEditor> {
    screen.roles.as_mut()
}

fn note(icon: &'static str, text: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(theme::sp(8.))
        .text_size(theme::sp(13.))
        .text_color(theme::TEXT_3)
        .child(Icon::new(icon).size(theme::sp(16.)).color(theme::TEXT_3))
        .child(text)
}

/// `.vsettings__group > legend`: 12px bold capitals, 0.06em apart, 8px
/// over the first permission (4px here and the group's 4px gap).
fn heading(text: &'static str) -> impl IntoElement {
    div().pb(theme::sp(4.)).child(
        crate::ui::Spaced::new(text)
            .uppercase()
            .weight(FontWeight::BOLD)
            .size(theme::sp(12.))
            .line_height(theme::sp(18.))
            .tracking(0.06)
            .color(theme::TEXT_3),
    )
}

/// The Roles dialog.
pub fn render(
    screen: &mut VoiceScreen,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &Window,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let Some(view) = screen.session.read(cx).connected_view().cloned() else {
        return div().into_any_element();
    };
    let community = &view.community;
    let standing = &view.board.standing;
    if screen.roles.is_none() {
        return div().into_any_element();
    }
    let selected = screen
        .roles
        .as_ref()
        .map(|r| r.selected.clone())
        .unwrap_or_default();
    let busy = screen.roles.as_ref().is_some_and(|r| r.busy);
    let roles = ranked(&community.roles);

    // The list, highest first.
    let mut list = div()
        .id("vroles-list")
        .flex()
        .flex_col()
        .gap(theme::sp(2.))
        .min_h_0()
        .overflow_y_scroll()
        .role(gpui::Role::List)
        .aria_label("Roles, highest first");
    for (i, role) in roles.iter().enumerate() {
        let picked = role.id == selected;
        let id = role.id.clone();
        let named = if role.id == EVERYONE {
            "@everyone".to_owned()
        } else {
            role.name.clone()
        };
        let fixed = role.id == EVERYONE || role.id == ADMIN;
        let up = moved(standing, &community.roles, &role.id, 1);
        let down = moved(standing, &community.roles, &role.id, -1);
        let mut moves = div().flex().flex_none().pr(theme::sp(2.)).invisible();
        if picked {
            moves = moves.visible();
        }
        moves = moves.group_hover(format!("vrole-{i}"), |s| s.visible());
        let row_moves = (!fixed).then(|| {
            let up_name = named.clone();
            let down_name = named.clone();
            moves
                .child(
                    IconButton::new(
                        ("vrole-up", i),
                        "arrow_upward",
                        format!("Move {up_name} up"),
                    )
                    .when(up.is_none(), |b| b.color(theme::DISABLED))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ids) = up.clone() {
                            this.session
                                .update(cx, |s, _| s.request(Request::ReorderRoles(ids)));
                        }
                    })),
                )
                .child(
                    IconButton::new(
                        ("vrole-down", i),
                        "arrow_downward",
                        format!("Move {down_name} down"),
                    )
                    .when(down.is_none(), |b| b.color(theme::DISABLED))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ids) = down.clone() {
                            this.session
                                .update(cx, |s, _| s.request(Request::ReorderRoles(ids)));
                        }
                    })),
                )
        });
        list = list.child(
            div()
                .group(format!("vrole-{i}"))
                .flex()
                .items_center()
                .rounded(theme::RADIUS_CONTROL)
                .when(picked, |d| {
                    d.bg(theme::RAISED).border_l_2().border_color(theme::ACCENT)
                })
                .hover(|s| s.bg(theme::RAISED))
                .child(
                    div()
                        .id(("vrole-pick", i))
                        .keyboard()
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(theme::sp(10.))
                        .min_w_0()
                        .min_h(theme::sp(36.))
                        .px(theme::sp(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if picked { theme::TEXT } else { theme::TEXT_2 })
                        .cursor_pointer()
                        .role(gpui::Role::Button)
                        .aria_label(named.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let community = this
                                .session
                                .read(cx)
                                .connected_view()
                                .map(|v| v.community.clone());
                            if let Some(r) = editor(this) {
                                r.selected = id.clone();
                                r.draft = None;
                                if let Some(c) = community {
                                    r.sync(&c, cx);
                                }
                            }
                            cx.notify();
                        }))
                        .child(role_dot(role.colour.as_deref()))
                        .child(div().flex_1().min_w_0().truncate().child(named.clone()))
                        .when(!can_touch(standing, role), |d| {
                            d.child(Icon::new("lock").size(theme::sp(14.)).color(theme::TEXT_3))
                        }),
                )
                .children(row_moves),
        );
    }
    let side = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(theme::sp(8.))
        .w(theme::sp(220.))
        .min_h_0()
        .pr(theme::sp(12.))
        .border_r_1()
        .border_color(theme::BORDER)
        .child(
            Button::new("vroles-create", "Create role")
                .small()
                .icon("add")
                .disabled(busy || !model::has(standing, "role.manage"))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(r) = editor(this) {
                        r.busy = true;
                    }
                    this.session.update(cx, |s, _| {
                        s.request(Request::CreateRole(RoleDraft {
                            name: "New role".into(),
                            ..Default::default()
                        }))
                    });
                    cx.notify();
                }))
                .block(),
        )
        .child(list);

    let edit = edit_pane(screen, community, standing, busy, window, cx);
    let body = div()
        .flex()
        .gap(theme::sp(24.))
        // `min(62vh, 560px)`.
        .h(gpui::px(
            (f32::from(window.viewport_size().height) * 0.62)
                .min(f32::from(theme::scaled(560., window))),
        ))
        .child(side)
        .child(edit);
    Dialog::new("vroles", "Roles", dismiss)
        .width(theme::sp(820.))
        .child(body)
        .footer(
            Button::new("vroles-close", "Close")
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.roles = None;
                    this.close_ask(cx)
                })),
        )
        .into_any_element()
}

/// `.vrole-dot`: the role's colour, or an outline for none.
pub fn role_dot(colour: Option<&str>) -> gpui::Div {
    match colour.and_then(style::hex_colour) {
        Some(c) => style::dot(12., c),
        None => div()
            .flex_none()
            .size(theme::sp(12.))
            .rounded_full()
            .border_2()
            .border_color(theme::CONTROL_HOVER),
    }
}

/// `.vroles__swatch.is-active`: a 2px ring in the text colour, 2px out
/// (`outline-offset`), the dialog's surface showing between.
fn active_ring(window: &Window) -> Vec<gpui::BoxShadow> {
    let ring = |colour: gpui::Rgba, spread: f32| gpui::BoxShadow {
        color: theme::colour(colour),
        offset: gpui::point(gpui::px(0.), gpui::px(0.)),
        blur_radius: gpui::px(0.),
        spread_radius: theme::scaled(spread, window),
        inset: false,
    };
    vec![ring(theme::TEXT, 4.), ring(theme::SURFACE, 2.)]
}

/// `.vroles__swatch.is-none`: a ring with a slash, in the control hover grey.
fn no_colour_mark() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |bounds: gpui::Bounds<gpui::Pixels>, _, window, _| {
            use gpui::{PathBuilder, point, px};
            // 1.0.0's 135° gradient band from 45% to 55%: a stripe a tenth
            // of the diagonal wide, from corner to corner, inside the ring.
            let side = bounds.size.width.as_f32();
            let c = bounds.center();
            let width = side * std::f32::consts::SQRT_2 * 0.1;
            let reach = px(side / 2. / std::f32::consts::SQRT_2);
            let mut path = PathBuilder::stroke(px(width));
            path.move_to(point(c.x - reach, c.y + reach));
            path.line_to(point(c.x + reach, c.y - reach));
            if let Ok(path) = path.build() {
                window.paint_path(path, theme::colour(theme::CONTROL_HOVER));
            }
        },
    )
    .absolute()
    .size_full()
}

fn edit_pane(
    screen: &mut VoiceScreen,
    community: &Community,
    standing: &Standing,
    busy: bool,
    window: &Window,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let Some(r) = screen.roles.as_ref() else {
        return div().into_any_element();
    };
    let Some(role) = community.roles.iter().find(|x| x.id == r.selected).cloned() else {
        return div().flex_1().into_any_element();
    };
    let Some((_, draft)) = r.draft.clone() else {
        return div().flex_1().into_any_element();
    };
    let touchable = can_touch(standing, &role);
    let everyone = role.id == EVERYONE;
    let admin = role.id == ADMIN;
    let enabled = touchable && !busy;
    let is_dirty = dirty(&role, &draft);
    let set = |f: fn(&mut Draft, bool)| {
        move |this: &mut VoiceScreen, on: bool, cx: &mut Context<VoiceScreen>| {
            if let Some((_, d)) = this.roles.as_mut().and_then(|r| r.draft.as_mut()) {
                f(d, on);
            }
            cx.notify();
        }
    };
    let mut fields = div()
        .flex()
        .flex_col()
        .gap(theme::sp(16.))
        .min_w_0()
        .when(!enabled, |d| d.opacity(0.6));
    if !everyone {
        fields = fields.child(
            div()
                .flex()
                .flex_col()
                .gap(theme::sp(6.))
                .child(super::screen::field_label("Role name"))
                .child(r.name.clone()),
        );
        // `.vroles__swatches`: 28px circles 8px apart, then the custom
        // colour (`.vroles__custom`, 36x30), which opens the picker.
        let mut swatches = div()
            .id("vrole-colours")
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::sp(8.))
            .role(gpui::Role::Group)
            .aria_label("Colour");
        let ring = active_ring(window);
        let swatch = |id: gpui::ElementId, label: &'static str, on: bool| {
            div()
                .id(id)
                .relative()
                .flex_none()
                .size(theme::sp(28.))
                .rounded_full()
                .when(on, |d| d.shadow(ring.clone()))
                .role(gpui::Role::Button)
                .aria_label(label)
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(enabled, |d| d.cursor_pointer().keyboard())
        };
        swatches = swatches.child(
            swatch(
                "vrole-colour-none".into(),
                "No colour",
                draft.colour.is_none(),
            )
            .border_2()
            .border_color(theme::CONTROL_HOVER)
            .child(no_colour_mark())
            .on_click(cx.listener(move |this, _, _, cx| {
                if enabled && let Some((_, d)) = this.roles.as_mut().and_then(|r| r.draft.as_mut())
                {
                    d.colour = None;
                }
                cx.notify();
            })),
        );
        for (i, (label, hex)) in SWATCHES.iter().enumerate() {
            let on = draft.colour.as_deref() == Some(*hex);
            let colour = style::hex_colour(hex).unwrap_or(theme::TEXT_3);
            swatches = swatches.child(
                swatch(("vrole-swatch", i).into(), label, on)
                    .bg(colour)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if enabled && let Some(r) = this.roles.as_mut() {
                            if let Some(hsv) = Hsv::from_hex(hex) {
                                r.hsv = hsv;
                            }
                            if let Some((_, d)) = r.draft.as_mut() {
                                d.colour = Some((*hex).to_owned());
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        let custom_colour = draft
            .colour
            .as_deref()
            .and_then(style::hex_colour)
            .or_else(|| style::hex_colour(CUSTOM_DEFAULT))
            .unwrap_or(theme::TEXT_3);
        let open = r.picker && enabled;
        let trigger = div()
            .id("vrole-colour-custom")
            .keyboard()
            .flex_none()
            .w(theme::sp(36.))
            .h(theme::sp(30.))
            .rounded(theme::RADIUS_CONTROL)
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .bg(custom_colour)
            .role(gpui::Role::Button)
            .aria_label("Custom colour")
            .aria_expanded(open)
            .tooltip(crate::ui::tooltip("Custom colour"))
            .when(enabled, |d| d.cursor_pointer())
            .on_click(cx.listener(move |this, _, _, cx| {
                if enabled && let Some(r) = this.roles.as_mut() {
                    r.picker = !r.picker;
                }
                cx.notify();
            }));
        let hsv = r.hsv;
        let picker = open.then(|| {
            popover_surface()
                .id("vrole-picker")
                .w(theme::sp(232.))
                .p(theme::sp(12.))
                .flex()
                .flex_col()
                .gap(theme::sp(12.))
                .role(gpui::Role::Dialog)
                .aria_label("Custom colour")
                .child(colour::picker(
                    hsv,
                    &r.areas,
                    cx.listener(|this, hsv: &Hsv, _, cx| {
                        let hex = hsv.hex();
                        if let Some(r) = this.roles.as_mut() {
                            r.hsv = *hsv;
                            if let Some((_, d)) = r.draft.as_mut() {
                                d.colour = Some(hex.clone());
                            }
                            r.custom.update(cx, |f, cx| f.set_value(&hex, cx));
                        }
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::sp(8.))
                        .child(
                            div()
                                .flex_none()
                                .size(theme::sp(30.))
                                .rounded(theme::RADIUS_CONTROL)
                                .border_1()
                                .border_color(theme::CONTROL_BORDER)
                                .bg(custom_colour),
                        )
                        .child(div().flex_1().min_w_0().child(r.custom.clone())),
                )
        });
        let mut custom = Popover::new(
            "vrole-colour-picker",
            open,
            trigger,
            cx.listener(|this, _: &(), _, cx| {
                if let Some(r) = this.roles.as_mut() {
                    r.picker = false;
                }
                cx.notify();
            })
            .into_dismiss(),
        )
        .placement(Placement::BelowStart)
        .gap(theme::sp(6.));
        if let Some(picker) = picker {
            custom = custom.content(picker);
        }
        swatches = swatches.child(custom);
        fields = fields
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(6.))
                    .child(super::screen::field_label("Colour"))
                    .child(swatches),
            )
            .child({
                let on = set(|d, v| d.hoist = v);
                Switch::new("vrole-hoist", draft.hoist, "Show apart in the member list")
                    .hint("People with this role are listed under its name.")
                    .disabled(!enabled)
                    .on_change(style::owned(
                        cx.listener(move |this, v: &bool, _, cx| on(this, *v, cx)),
                    ))
            })
            .child({
                let on = set(|d, v| d.mentionable = v);
                Switch::new(
                    "vrole-mention",
                    draft.mentionable,
                    "Anyone can @mention this role",
                )
                .hint("Otherwise only people who can mention @everyone can.")
                .disabled(!enabled)
                .on_change(style::owned(
                    cx.listener(move |this, v: &bool, _, cx| on(this, *v, cx)),
                ))
            });
    }
    if admin {
        fields = fields.child(
            div()
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_3)
                .child("Admins can do everything on the server. The Admin role's permissions can't change."),
        );
    } else {
        let mut n: usize = 0;
        for (group, keys) in GROUPS {
            let mut block = div()
                .flex()
                .flex_col()
                .gap(theme::sp(4.))
                .child(heading(group));
            for (key, label, hint) in keys.iter() {
                // An older server knows no such permission.
                if !community.server.offers(key) {
                    continue;
                }
                n += 1;
                let checked = draft.permissions.iter().any(|p| p == key || p == "*");
                // Only what you hold can be given; taking away is allowed within rank.
                let locked = !checked && !can_grant(standing, key);
                let key = (*key).to_owned();
                block = block.child(
                    div()
                        .id(("vrole-perm-row", n))
                        .flex()
                        .flex_col()
                        .gap(theme::sp(2.))
                        .py(theme::sp(6.))
                        .when(locked, |d| d.opacity(0.5))
                        .when(locked, |d| {
                            d.tooltip(crate::ui::tooltip(
                                "You can only give permissions you have yourself.",
                            ))
                        })
                        .child(
                            Checkbox::new(("vrole-perm", n), checked, *label)
                                .disabled(locked || !enabled)
                                .on_change(style::owned(cx.listener(
                                    move |this, on: &bool, _, cx| {
                                        if let Some((_, d)) =
                                            this.roles.as_mut().and_then(|r| r.draft.as_mut())
                                        {
                                            d.permissions.retain(|p| p != &key && p != "*");
                                            if *on {
                                                d.permissions.push(key.clone());
                                            }
                                        }
                                        cx.notify();
                                    },
                                ))),
                        )
                        .child(
                            div()
                                .pl(theme::sp(30.))
                                .text_size(theme::sp(12.))
                                .text_color(theme::TEXT_3)
                                .child(*hint),
                        ),
                );
            }
            fields = fields.child(block);
        }
    }
    let form_label = if everyone {
        "Edit @everyone".to_owned()
    } else {
        format!("Edit {}", role.name)
    };
    // Laid out in a block that scrolls, so the fields keep their height.
    let fields_column = div()
        .flex()
        .flex_col()
        .gap(theme::sp(16.))
        .when(!touchable, |d| {
            d.child(note(
                "lock",
                if admin {
                    "Only Admins can change the Admin role."
                } else {
                    "This role is at or above your highest role, so you can't change it."
                },
            ))
        })
        .child(fields);
    let name_ok = everyone || !draft.name.trim().is_empty();
    let delete_name = role.name.clone();
    let delete_id = role.id.clone();
    let save_role = role.clone();
    let save_draft = draft.clone();
    let actions = touchable.then(|| {
        div()
            .flex()
            .items_center()
            .gap(theme::sp(8.))
            .pt(theme::sp(12.))
            .pb(theme::sp(2.))
            .border_t_1()
            .border_color(theme::BORDER)
            .when(!everyone && !admin, |d| {
                d.child(
                    Button::new("vrole-delete", "Delete role")
                        .ghost()
                        .danger(true)
                        .icon("delete")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_confirm(
                                crate::ui::Confirm {
                                    title: "Delete role".into(),
                                    body: format!(
                                        "Delete {delete_name}? Everyone who has it loses it, and its channel permissions go."
                                    )
                                    .into(),
                                    label: "Delete".into(),
                                },
                                super::screen::ConfirmRun::DeleteRole(delete_id.clone()),
                                cx,
                            )
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("vrole-reset", "Reset")
                    .ghost()
                    .disabled(!is_dirty || busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let community = this.session.read(cx).connected_view().map(|v| v.community.clone());
                        if let Some(r) = editor(this) {
                            r.reset(cx);
                            if let Some(c) = community {
                                r.sync(&c, cx);
                            }
                        }
                        cx.notify();
                    })),
            )
            .child(
                Button::new("vrole-save", "Save changes")
                    .primary()
                    .disabled(!is_dirty || busy || !name_ok)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let c = change(&save_role, &save_draft);
                        if let Some(r) = editor(this) {
                            r.busy = true;
                        }
                        let id = save_role.id.clone();
                        this.session.update(cx, |s, _| s.request(Request::UpdateRole(id, c)));
                        cx.notify();
                    })),
            )
    });
    // `.vroles__edit`: scrolls, 8px of padding then the thin scrollbar's
    // gutter (10px) on the right, the actions stuck under the fields.
    let scroll = r.scroll.clone();
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .pr(theme::sp(18.))
        .child(
            div()
                .id("vroles-edit")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .role(gpui::Role::Form)
                .aria_label(form_label)
                .child(fields_column),
        )
        .children(actions)
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(theme::sp(10.))
                .child(Scrollbar::new("vroles-edit-bar", &scroll)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(id: &str, position: i64) -> Role {
        Role {
            id: id.into(),
            name: id.into(),
            colour: None,
            position,
            permissions: vec![],
            mentionable: false,
            hoist: false,
        }
    }

    fn roles() -> Vec<Role> {
        vec![
            role("everyone", 0),
            role("regular", 1),
            role("mod", 2),
            role("admin", 3),
        ]
    }

    fn standing(perms: &[&str], mine: &[&str], admin: bool) -> Standing {
        Standing {
            me: 1,
            admin,
            permissions: perms.iter().map(|s| (*s).into()).collect(),
            roles: mine.iter().map(|s| (*s).into()).collect(),
            positions: roles().iter().map(|r| (r.id.clone(), r.position)).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn rank_rules_follow_1_0_0() {
        let moderator = standing(&["role.manage", "member.kick"], &["mod"], false);
        let r = roles();
        assert!(can_touch(&moderator, &r[1]));
        assert!(!can_touch(&moderator, &r[2]), "their own highest role");
        assert!(!can_touch(&moderator, &r[3]), "Admin is for Admins");
        assert!(can_touch(&moderator, &r[0]));
        let plain = standing(&["member.kick"], &["mod"], false);
        assert!(!can_touch(&plain, &r[1]), "no Manage roles");
        let admin = standing(&["*"], &[], true);
        assert!(r.iter().all(|x| can_touch(&admin, x)));
        assert!(can_grant(&moderator, "member.kick"));
        assert!(!can_grant(&moderator, "member.ban"));
        assert!(can_grant(&admin, "member.ban"));
        assert_eq!(first_selection(&moderator, &r), "regular");
        assert_eq!(first_selection(&plain, &r), "everyone");
    }

    #[test]
    fn reordering_swaps_within_rank() {
        let r = roles();
        let admin = standing(&["*"], &[], true);
        assert_eq!(
            moved(&admin, &r, "regular", 1),
            Some(vec!["mod".into(), "regular".into()])
        );
        assert_eq!(moved(&admin, &r, "regular", -1), None, "nothing below");
        assert_eq!(moved(&admin, &r, "mod", 1), None, "Admin stays on top");
        let moderator = standing(&["role.manage"], &["mod"], false);
        assert_eq!(
            moved(&moderator, &r, "regular", 1),
            None,
            "not above their own"
        );
    }

    #[test]
    fn saving_sends_only_changes() {
        let mut r = role("mod", 2);
        r.permissions = vec!["member.kick".into(), "member.move".into()];
        let mut d = Draft::of(&r);
        assert!(!dirty(&r, &d));
        d.permissions = vec!["member.move".into(), "member.kick".into()];
        assert!(!dirty(&r, &d), "order does not matter");
        d.name = " Moderators ".into();
        d.colour = Some("#46a758".into());
        let c = change(&r, &d);
        assert_eq!(c.name.as_deref(), Some("Moderators"));
        assert_eq!(c.colour, Some(Some("#46a758".into())));
        assert_eq!(c.permissions, None);
        let everyone = role("everyone", 0);
        let mut d = Draft::of(&everyone);
        d.name = "x".into();
        d.permissions = vec!["text.send".into()];
        let c = change(&everyone, &d);
        assert_eq!(c.name, None);
        assert_eq!(c.permissions, Some(vec!["text.send".into()]));
        let admin = role("admin", 3);
        let mut d = Draft::of(&admin);
        d.permissions = vec![];
        d.colour = Some("#e5484d".into());
        let c = change(&admin, &d);
        assert_eq!(c.permissions, None);
        assert!(c.colour.is_some());
        assert_eq!(typed_colour(" #A1B2C3 "), Some("#a1b2c3".into()));
        assert_eq!(typed_colour("a1b2c3"), Some("#a1b2c3".into()));
        assert_eq!(typed_colour("#a1b2c"), None);
        assert_eq!(typed_colour("url(x)"), None);
    }
}
