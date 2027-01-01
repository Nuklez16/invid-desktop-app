//! The server as a community: its name and features, roles, everyone it
//! knows (online or not), bans, connection quality, custom emoji, typing,
//! and the administration requests 1.0.0's VoiceClient made (roles, member
//! roles and Admin, bans, privilege keys, leaving the server).
//!
//! Everything here is presentation read from a server that may be hostile.
//! A malformed entry is left out or shown plainly; it never ends the
//! session. Permissions are still decided by the server and by
//! `moderation::Standing`, which reads the raw state as before.
use crate::{client_info, text::AuthorKind};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// The most roles, known members, bans and emoji kept.
const MAX_ROLES: usize = 250;
const MAX_KNOWN: usize = 100_000;
const MAX_BANS: usize = 10_000;
const MAX_EMOJI: usize = 1000;
/// The most `member.list` pages asked for in one listing (as 1.0.0).
const MEMBER_PAGES: u32 = 100;
/// How long someone shows as typing without another `typing` event.
pub const TYPING_FOR: Duration = Duration::from_secs(6);
/// The shortest gap between two `typing` requests from this device.
const TYPING_EVERY: Duration = Duration::from_secs(2);
/// The longest away message the server takes, in characters.
pub const AWAY_MAX: usize = 80;
/// The server feature for `Request::UpdateServer`, which needs
/// `server_icon::MANAGE` too.
pub const RENAMES: &str = "server.update";
/// The longest server name, in UTF-16 units, as the server counts.
pub const SERVER_NAME_MAX: usize = 60;
/// The longest role name the server takes, in characters.
pub const ROLE_NAME_MAX: usize = 32;
/// The longest nickname the server takes, in UTF-16 units.
pub const NICKNAME_MAX: usize = 32;
const MAX_ID: u64 = 9_007_199_254_740_991;

/// Text from the server for display: control and direction characters
/// dropped, line breaks as spaces, cut to `max` characters.
pub(crate) fn display(value: &Value, max: usize) -> String {
    value
        .as_str()
        .map(|t| crate::inbox::display_text(t, max))
        .unwrap_or_default()
}

/// `#rrggbb`, lower-cased, or None.
pub(crate) fn colour(value: &Value) -> Option<String> {
    let s = value.as_str()?;
    (s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| s.to_ascii_lowercase())
}

/// An id the server names a role, channel or emoji by: printable ASCII.
pub(crate) fn plain_id(value: &Value, max: usize) -> Option<String> {
    let s = value.as_str()?;
    ((1..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())).then(|| s.to_owned())
}

pub(crate) fn user_id(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| (1..=MAX_ID).contains(n))
}

fn strings(value: &Value, max: usize, each: usize) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| plain_id(v, each))
        .take(max)
        .collect()
}

/// A role: higher `position` is higher; `everyone` is 0 and `admin` the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub id: String,
    pub name: String,
    /// `#rrggbb`, or None for no colour.
    pub colour: Option<String>,
    pub position: i64,
    pub permissions: Vec<String>,
    pub mentionable: bool,
    /// Holders are listed apart from everyone else.
    pub hoist: bool,
}

impl Role {
    fn read(v: &Value) -> Option<Self> {
        Some(Self {
            id: plain_id(&v["id"], 64)?,
            name: display(&v["name"], 64),
            colour: colour(&v["colour"]),
            position: v["position"].as_i64()?,
            permissions: strings(&v["permissions"], 64, 64),
            mentionable: v["mentionable"] == true,
            hoist: v["hoist"] == true,
        })
    }
}

/// Roles from a `roles` list, bottom to top, each id once.
pub(crate) fn roles(value: &Value) -> Vec<Role> {
    let mut out: Vec<Role> = Vec::new();
    for role in value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Role::read)
    {
        if out.len() < MAX_ROLES && !out.iter().any(|r| r.id == role.id) {
            out.push(role);
        }
    }
    out.sort_by_key(|r| r.position);
    out
}

/// Someone the server knows, online or not (`member.list`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownMember {
    pub user_id: u64,
    /// The account name. To show someone, use [`KnownMember::shown`] or
    /// `session::View::name_of`.
    pub name: String,
    /// What they are called on this server (`member.nickname`), or None.
    pub nickname: Option<String>,
    /// Role ids held; Admin is among them.
    pub role_ids: Vec<String>,
    /// When their last connection closed (ms), or None.
    pub last_seen: Option<u64>,
    /// When a time-out ends (ms), carried from the live member who left.
    pub timeout_until: Option<u64>,
    /// A person or a bot.
    pub kind: AuthorKind,
}

impl KnownMember {
    fn read(v: &Value) -> Option<Self> {
        Some(Self {
            user_id: user_id(&v["userId"])?,
            name: display(&v["name"], 64),
            nickname: read_nickname(&v["nickname"]),
            role_ids: strings(&v["roleIds"], MAX_ROLES, 64),
            last_seen: v["lastSeen"].as_u64(),
            timeout_until: None,
            kind: AuthorKind::of(v),
        })
    }

    /// The name to show for them.
    pub fn shown(&self) -> &str {
        crate::session::shown_name(self.nickname.as_deref(), &self.name)
    }
}

/// A nickname from the server, cleaned for display; None for none.
pub(crate) fn read_nickname(value: &Value) -> Option<String> {
    let name = display(value, NICKNAME_MAX);
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// A nickname as typed, cleaned as the server cleans names: None when it is
/// empty, which removes the nickname.
pub fn nickname(text: &str) -> Result<Option<String>, &'static str> {
    let name = clean_name(text);
    if name.encode_utf16().count() > NICKNAME_MAX {
        return Err("A nickname is 1 to 32 characters.");
    }
    Ok((!name.is_empty()).then_some(name))
}

/// A server's name as typed, cleaned as the server cleans names.
pub fn server_name(text: &str) -> Result<String, &'static str> {
    let name = clean_name(text);
    if name.is_empty() || name.encode_utf16().count() > SERVER_NAME_MAX {
        return Err("A server's name is 1 to 60 characters.");
    }
    Ok(name)
}

/// A banned person, for the list of bans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ban {
    pub member_id: u64,
    pub username: String,
    pub reason: String,
    pub banned_by: String,
    /// Milliseconds since the Unix epoch.
    pub created_at: u64,
}

/// Those in the server's reply to `Request::ListBans`.
pub fn bans_in(reply: &Value) -> Vec<Ban> {
    bans(&reply["bans"])
}

fn bans(value: &Value) -> Vec<Ban> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            Some(Ban {
                member_id: user_id(&v["memberId"])?,
                username: display(&v["username"], 64),
                reason: display(&v["reason"], 200),
                banned_by: display(&v["bannedBy"], 64),
                created_at: v["createdAt"].as_u64().unwrap_or(0),
            })
        })
        .take(MAX_BANS)
        .collect()
}

/// Someone's connection: ping in ms, loss in percent (None outside a channel).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quality {
    pub ping: Option<u32>,
    pub loss: Option<f32>,
}

/// How far this computer trusts someone's devices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyTrust {
    /// Their security code was compared and still matches.
    Verified,
    /// Their devices changed since they were pinned or confirmed; their
    /// devices are not trusted until the new code is compared.
    Changed,
    #[default]
    Unverified,
}

/// One of this person's own devices on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnDevice {
    pub device_id: String,
    /// When it was made, in ms since the epoch.
    pub created_at: u64,
    /// The device of this computer.
    pub current: bool,
}

impl OwnDevice {
    /// When it was made, for people: "Oct 12, 2026, 3:05 PM".
    pub fn added(&self) -> String {
        crate::local_time::date_time((self.created_at / 1000) as i64)
    }
}

/// Security details for the open server (`Request::SecurityCode`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Security {
    /// This person's own code, over all their devices.
    pub own_code: Option<String>,
    pub own_devices: Vec<OwnDevice>,
    /// The last code asked for: whose, the code (None when they have no
    /// listed devices), and how far they are trusted.
    pub code: Option<(u64, Option<String>, KeyTrust)>,
}

/// A server's own emoji, typed as `:name:`; its picture is `/api/emojis/{id}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emoji {
    pub id: String,
    pub name: String,
}

/// A category picture's path on the server: `/api/category-icons/<id>`
/// with an optional `?v=<n>`, nothing else, so a hostile server cannot
/// point the session elsewhere (as 1.0.0's `categoryImageUrl`).
pub(crate) fn category_image(value: &Value) -> Option<String> {
    let path = value.as_str()?;
    let rest = path.strip_prefix("/api/category-icons/")?;
    let (id, version) = rest.split_once("?v=").unwrap_or((rest, "0"));
    let id_ok = (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    let version_ok =
        (1..=15).contains(&version.len()) && version.bytes().all(|b| b.is_ascii_digit());
    (id_ok && version_ok).then(|| path.to_owned())
}

fn category_images(value: &Value) -> HashMap<String, String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((plain_id(&c["id"], 128)?, category_image(&c["image"])?)))
        .take(MAX_KNOWN)
        .collect()
}

fn emojis(value: &Value) -> Vec<Emoji> {
    let ok = |n: &str| {
        (2..=32).contains(&n.len())
            && n.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let name = v["name"].as_str().filter(|n| ok(n))?.to_owned();
            let id = plain_id(&v["id"], 64)?;
            id.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                .then_some(Emoji { id, name })
        })
        .take(MAX_EMOJI)
        .collect()
}

/// The server's own description of itself, live.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The name colour for people whose roles have none, or None.
    pub name_colour: Option<String>,
    /// Optional abilities, such as `members.list`, `member.leave`, `categories`.
    pub features: Vec<String>,
    /// The public address its owner set (`server.address`), or None.
    pub address: Option<crate::invite::PublicAddress>,
    /// The server's own icon: its `/api/server-icon?v=<n>` path (fetch with
    /// `voice::Command::picture`), or None.
    pub icon: Option<String>,
}

impl ServerInfo {
    /// Whether the server lists a feature.
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
    /// Whether a permission does anything here, and so is worth showing.
    pub fn offers(&self, permission: &str) -> bool {
        crate::sidebar::permission_feature(permission).is_none_or(|f| self.has(f))
    }
    fn read(&mut self, v: &Value) {
        self.name = display(&v["name"], 100);
        self.version = display(&v["version"], 64);
        self.name_colour = colour(&v["nameColour"]);
        self.address = crate::invite::PublicAddress::read(&v["address"]);
        self.icon = crate::server_icon::path(&v["icon"]);
    }
}

/// The server's voice service, as the `voice` event reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Service {
    #[default]
    Running,
    Starting,
    Stopped,
    Failed,
}

/// This app's own media figures, as reported to the server each second and
/// shown in client info. Rates in bytes a second over the last second,
/// network losses in percent over the last ten.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MediaStats {
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub rate_sent: f64,
    pub rate_received: f64,
    pub loss_sent: f64,
    pub loss_received: f64,
    pub voice_bitrate: u64,
}

/// What the server said about a connected member (`member.info`), with
/// their app's media figures when they are in a channel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemberInfo {
    pub id: u64,
    pub username: String,
    pub admin: bool,
    pub channel_id: Option<String>,
    pub connected_ms: u64,
    pub idle_ms: u64,
    pub ping: Option<u64>,
    pub devices: Option<u64>,
    pub stats: Option<MediaStats>,
    /// Their app's version and operating system, where both the app and the
    /// server have `client.info`.
    pub version: Option<String>,
    pub os: Option<String>,
}

fn finite(v: &Value, max: f64) -> f64 {
    v.as_f64()
        .filter(|n| n.is_finite())
        .unwrap_or(0.)
        .clamp(0., max)
}

pub(crate) fn media_stats(v: &Value) -> Option<MediaStats> {
    v.is_object().then(|| MediaStats {
        bytes_sent: v["bytesSent"].as_u64().unwrap_or(0),
        bytes_received: v["bytesReceived"].as_u64().unwrap_or(0),
        rate_sent: finite(&v["rateSent"], 1e12),
        rate_received: finite(&v["rateReceived"], 1e12),
        loss_sent: finite(&v["lossSent"], 100.),
        loss_received: finite(&v["lossReceived"], 100.),
        voice_bitrate: v["voiceBitrate"].as_u64().unwrap_or(0).min(10_000_000),
    })
}

pub(crate) fn member_info(v: &Value) -> Option<MemberInfo> {
    Some(MemberInfo {
        id: user_id(&v["id"])?,
        username: display(&v["username"], 64),
        admin: v["admin"] == true,
        channel_id: plain_id(&v["channelId"], 128),
        connected_ms: v["connectedMs"].as_u64().unwrap_or(0),
        idle_ms: v["idleMs"].as_u64().unwrap_or(0),
        ping: v["ping"].as_u64(),
        devices: v["devices"].as_u64(),
        stats: media_stats(&v["stats"]),
        version: client_info::field(&v["version"], client_info::VERSION_MAX),
        os: client_info::field(&v["os"], client_info::OS_MAX),
    })
}

/// The server feature for `Request::OpenInvite`.
pub const OPENS_INVITES: &str = "invite.open";

/// A request for the server, answered in `Community::result`.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// A new role just above everyone: name (up to 32), colour `#rrggbb`,
    /// permissions, mentionable, hoist.
    CreateRole(RoleDraft),
    /// Change a role; only the fields set are sent.
    UpdateRole(String, RoleChange),
    DeleteRole(String),
    /// Every role but everyone and Admin, bottom to top.
    ReorderRoles(Vec<String>),
    /// Give someone exactly these roles (not everyone).
    MemberRoles(u64, Vec<String>),
    /// Add or take the Admin role.
    MemberAdmin(u64, bool),
    /// Load everyone the server knows into `known` (`members.list` servers).
    ListMembers,
    /// Load the ban list into `bans`.
    ListBans,
    Unban(u64),
    /// Redeem a privilege key for the Admin role. Never logged.
    RedeemKey(zeroize::Zeroizing<String>),
    /// Leave the server for good; this computer's device and keys for the
    /// account there are deleted once the server agrees (as 1.0.0 did).
    Leave,
    /// Remove one of this person's devices, or with `member.ban` anyone's
    /// that is not connected.
    RemoveDevice(String),
    /// Ask what the server knows of a connected person; answered in `info`.
    Info(u64),
    /// Ask again while their client info is open: answered in `info` the
    /// same way, but a refusal says nothing.
    RefreshInfo(u64),
    /// Say that this person is typing in a channel (sent at most every 2 s).
    Typing(String),
    /// The away message sent with the away state (up to 80 characters).
    AwayMessage(String),
    /// The custom status shown beside this person's name, or None to clear
    /// it. Kept for later connections, and sent again after each.
    Status(Option<crate::status::CustomStatus>),
    /// Name someone on this server, or None to remove their nickname.
    /// Oneself with one's own id; others need `nickname.manage` and rank.
    Nickname(u64, Option<String>),
    /// Change the server's name, the default name colour, or both
    /// ([`RENAMES`]); only the fields set are sent.
    UpdateServer(ServerChange),
    /// Show the engine's developer figures in `developer`.
    DeveloperStats(bool),
    /// Someone's security code and trust, into `security.code`; also
    /// refreshes this person's own code and devices.
    SecurityCode(u64),
    /// This person compared someone's code and it matched: trust their
    /// devices as they are now. Refused if they changed meanwhile.
    ConfirmCode(u64, String),
    /// Make an invite, answered in `made_invite`: the channel it leads to,
    /// how many hours it lasts (one of `invite::HOURS`) and how many people
    /// may use it, with None for no channel, no end and no limit.
    CreateInvite {
        channel: Option<String>,
        hours: Option<u32>,
        max_uses: Option<u32>,
    },
    /// Load the invites this person may manage into `invites`.
    ListInvites,
    /// Stop an invite working, by its token.
    RevokeInvite(zeroize::Zeroizing<String>),
    /// Ask where an invite to this server leads, being on it already
    /// ([`OPENS_INVITES`]). The caller's number comes back
    /// with the answer in `opened_invite`; one the connection ends before is
    /// never answered.
    OpenInvite(u64, crate::invite::Link),
    /// Load the webhooks of the channels this person can view into
    /// `webhooks` ([`crate::webhook::FEATURE`], [`crate::webhook::MANAGE`]).
    /// It is asked for again and again, so a refusal is only told in
    /// `webhooks_refused`.
    ListWebhooks,
    /// Make a webhook that posts in a channel. The caller's number comes back
    /// in `webhook_answer`, and with the address in `made_webhook`; one the
    /// connection ends before is never answered. So it is with the next two.
    CreateWebhook {
        number: u64,
        name: String,
        channel: String,
    },
    /// Rename a webhook, move it to another channel, or both; None leaves
    /// one as it is.
    UpdateWebhook {
        number: u64,
        id: u64,
        name: Option<String>,
        channel: Option<String>,
    },
    DeleteWebhook(u64),
    /// Give a webhook a new address; the old one stops working at once.
    RegenerateWebhook {
        number: u64,
        id: u64,
    },
    /// Drop the address the request of this number got, or is still to get:
    /// the caller has it, or no longer wants it.
    ForgetWebhook(u64),
    /// Load the bots into `bots` ([`crate::bot::FEATURE`],
    /// [`crate::bot::MANAGE`]). As with webhooks, a refusal is only told in
    /// `bots_refused`.
    ListBots,
    /// Make a bot. The caller's number comes back in `bot_answer`, and with
    /// the token in `made_bot`; one the connection ends before is never
    /// answered. So it is with the next two.
    CreateBot {
        number: u64,
        name: String,
    },
    /// Rename a bot.
    UpdateBot {
        number: u64,
        id: u64,
        name: String,
    },
    DeleteBot(u64),
    /// Give a bot a new token; the old one stops working at once, and the bot
    /// is disconnected. `remove_devices` also takes its devices away, for a
    /// token someone else may have used.
    RegenerateBot {
        number: u64,
        id: u64,
        remove_devices: bool,
    },
    /// Drop the token the request of this number got, or is still to get.
    ForgetBotToken(u64),
    /// For a bot's own session: everything it can be asked for, in place of
    /// what it said before ([`crate::command::FEATURE`]).
    SetCommands(Vec<crate::command::SlashCommand>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoleDraft {
    pub name: String,
    pub colour: Option<String>,
    pub permissions: Vec<String>,
    pub mentionable: bool,
    pub hoist: bool,
}

/// Fields of a role to change; None leaves one as it is. `colour:
/// Some(None)` removes the colour.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoleChange {
    pub name: Option<String>,
    pub colour: Option<Option<String>>,
    pub permissions: Option<Vec<String>>,
    pub mentionable: Option<bool>,
    pub hoist: Option<bool>,
}

/// What to change about the server; None leaves a field as it is.
/// `name_colour: Some(None)` goes back to the app's own text colour.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerChange {
    pub name: Option<String>,
    pub name_colour: Option<Option<String>>,
}

/// Which request an outcome answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    CreateRole,
    UpdateRole,
    DeleteRole,
    ReorderRoles,
    MemberRoles,
    MemberAdmin,
    ListMembers,
    ListBans,
    Unban,
    RedeemKey,
    Leave,
    RemoveDevice,
    Info,
    ConfirmCode,
    Nickname,
    UpdateServer,
    Status,
    CreateInvite,
    ListInvites,
    RevokeInvite,
    CreateWebhook,
    UpdateWebhook,
    DeleteWebhook,
    RegenerateWebhook,
    CreateBot,
    UpdateBot,
    DeleteBot,
    RegenerateBot,
    SetCommands,
}

/// The answer to one request, in words for the person.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub kind: Kind,
    pub ok: bool,
    pub message: String,
    /// The role made or changed, for CreateRole and UpdateRole.
    pub role: Option<Role>,
}

/// The community part of a session's view.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Community {
    pub server: ServerInfo,
    /// Every role, bottom (everyone) to top (Admin).
    pub roles: Vec<Role>,
    /// Everyone the server knows, asked for with each connection to a server
    /// that lists `members.list`; None until the list is in.
    pub known: Option<Vec<KnownMember>>,
    pub listing: bool,
    /// The ban list, once listed (and kept current for those who may ban).
    pub bans: Option<Vec<Ban>>,
    /// Everyone's connection, by user id.
    pub quality: HashMap<u64, Quality>,
    pub service: Service,
    /// The voice channel another of this person's devices took voice to.
    /// Joining a channel here takes voice back.
    pub elsewhere: Option<String>,
    pub emojis: Vec<Emoji>,
    /// Own code and devices, and the last code asked for.
    pub security: Security,
    /// Categories with a picture of their own: category id to its
    /// `/api/category-icons/...` path (fetch with `voice::Command::picture`).
    pub category_images: HashMap<String, String>,
    /// Who is typing where: (channel, user, until).
    pub typing: Vec<(String, u64, Instant)>,
    /// The away message last set here.
    pub away_message: String,
    /// The custom status last set here, until its time passes.
    pub status: Option<crate::status::CustomStatus>,
    /// This app's own media figures, while in a channel.
    pub stats: Option<MediaStats>,
    /// The worse of its losses over the last second alone, in percent, for
    /// the voice bar's connection notice, which does its own waiting.
    pub loss_now: Option<f64>,
    /// The engine's latest figures while in voice: name and value. Copy
    /// diagnostics has them; Settings shows them when `developer_on`.
    pub developer: Vec<(String, f64)>,
    pub developer_on: bool,
    /// The latest `member.info` answer.
    pub info: Option<MemberInfo>,
    /// When it came, so times in it can keep counting.
    pub info_at: Option<Instant>,
    /// The invites this person may manage, once listed: live ones first.
    pub invites: Option<Vec<crate::invite::Invite>>,
    /// The invite last made here.
    pub made_invite: Option<crate::invite::Invite>,
    /// Where this session reached the server. Links are made with
    /// [`Community::invite_address`].
    pub reached: Option<crate::invite::Reached>,
    /// The channel the link just used leads to, in the first session after
    /// joining with one. It may be gone, or not for this person to see.
    pub invite_channel: Option<String>,
    /// The answer to the last `Request::OpenInvite`, by its number: the
    /// channel the invite leads to, if any, or why it no longer works.
    pub opened_invite: Option<(u64, Result<Option<String>, String>)>,
    /// The webhooks this person may manage, once listed, oldest first.
    pub webhooks: Option<Vec<crate::webhook::Webhook>>,
    /// Why the list last asked for didn't come, until it is asked for again.
    pub webhooks_refused: Option<String>,
    /// The last numbered webhook request answered, and whether it was taken.
    pub webhook_answer: Option<(u64, bool)>,
    /// The webhook the request of this number made or gave a new address,
    /// with that address, which the server tells only once. It is here until
    /// `Request::ForgetWebhook`, a newer such request, or its deletion.
    pub made_webhook: Option<(u64, crate::webhook::Made)>,
    /// The port programs outside post to webhooks at, or None while the
    /// server takes no posts.
    pub integrations_port: Option<u16>,
    /// This session is a bot's (`Discovery::open_bot`).
    pub is_bot: bool,
    /// The bots, once listed, oldest first.
    pub bots: Option<Vec<crate::bot::Bot>>,
    /// Why the list last asked for didn't come, until it is asked for again.
    pub bots_refused: Option<String>,
    /// The last numbered bot request answered, and whether it was taken.
    pub bot_answer: Option<(u64, bool)>,
    /// The bot the request of this number made or gave a new token, with that
    /// token, which the server tells only once. It is here until
    /// `Request::ForgetBotToken`, a newer such request, or its deletion.
    pub made_bot: Option<(u64, crate::bot::Made)>,
    /// Bots that a change made here shut out until they get a new token.
    pub bots_need_token: Option<crate::bot::NeedToken>,
    /// What each bot can be asked for, whether or not it is connected or can
    /// see a channel: oldest bot first, those without commands left out.
    pub commands: std::sync::Arc<Vec<crate::command::BotCommands>>,
    /// This person's notification settings for the server, as the unread
    /// counts follow them.
    pub notify: std::sync::Arc<crate::voice_settings::ServerNotify>,
    /// The latest outcome and its sequence number, which grows with each.
    pub result: Option<(u64, Outcome)>,
}

impl Community {
    /// What this server can show of the person's status: not the emoji of
    /// another server.
    pub(crate) fn status_here(&self) -> Option<crate::status::CustomStatus> {
        (self.status.as_ref()?).for_server(&self.server.id, &self.emojis)
    }

    /// Where links to this server lead: the public address it gave, else the
    /// one this session reached it by.
    pub fn invite_address(&self) -> Option<crate::invite::Reached> {
        Some(self.reached.as_ref()?.at(self.server.address.as_ref()))
    }

    /// Who is typing in a channel now (not this person).
    pub fn typing_in(&self, channel: &str) -> Vec<u64> {
        let now = Instant::now();
        self.typing
            .iter()
            .filter(|(c, _, until)| c == channel && *until > now)
            .map(|(_, user, _)| *user)
            .collect()
    }

    /// A role by id.
    pub fn role(&self, id: &str) -> Option<&Role> {
        self.roles.iter().find(|r| r.id == id)
    }

    /// The colour to draw someone's name in: their highest coloured role,
    /// else the server's default, else None (the app's text colour).
    pub fn name_colour(&self, role_ids: &[String], admin: bool) -> Option<String> {
        self.roles
            .iter()
            .rev()
            .filter(|r| role_ids.contains(&r.id) || (admin && r.id == "admin"))
            .find_map(|r| r.colour.clone())
            .or_else(|| self.server.name_colour.clone())
    }

    /// The colour of a message author's name: from the roles of the member
    /// online (`members`), else as the full member list knows them.
    pub fn author_colour(&self, user: u64, members: &[crate::session::Member]) -> Option<String> {
        if let Some(m) = members.iter().find(|m| m.id == user) {
            return self.name_colour(&m.roles, m.admin);
        }
        let known = self.known.as_ref()?.iter().find(|m| m.user_id == user)?;
        self.name_colour(&known.role_ids, false)
    }

    /// The highest hoisted role someone holds, for grouping the member list.
    pub fn hoisted(&self, role_ids: &[String], admin: bool) -> Option<&Role> {
        self.roles
            .iter()
            .rev()
            .filter(|r| r.hoist && r.id != "everyone")
            .find(|r| role_ids.contains(&r.id) || (admin && r.id == "admin"))
    }
}

/// The longest notification body, in characters (1.0.0's NOTIFY_BODY_MAX).
pub const NOTIFY_BODY_MAX: usize = 140;

impl crate::session::View {
    /// A message notification as 1.0.0 showed it: "Server · #channel" and
    /// "author: text" on one line, mentions as names, cut to 140 characters.
    pub fn notification(&self, alert: &crate::text::Alert) -> (String, String) {
        let channel = self
            .channels
            .iter()
            .find_map(|row| match row {
                crate::sidebar::Row::Voice { id, name, .. }
                | crate::sidebar::Row::Text { id, name, .. }
                    if *id == alert.channel =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .or_else(|| {
                self.text
                    .thread
                    .as_ref()
                    .filter(|t| t.id == alert.channel)
                    .map(|t| t.name.clone())
            })
            .unwrap_or_else(|| "thread".into());
        let title = format!("{} · #{channel}", self.community.server.name);
        let users = self.names();
        let roles: HashMap<String, String> = self
            .community
            .roles
            .iter()
            .map(|r| (r.id.clone(), r.name.clone()))
            .collect();
        let text = crate::text::search::names(&alert.text, &users, &roles);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = format!(
            "{}: {}",
            alert.sender(self),
            if text.is_empty() {
                "Sent an attachment"
            } else {
                &text
            }
        );
        let body = if line.chars().count() > NOTIFY_BODY_MAX {
            let cut: String = line.chars().take(NOTIFY_BODY_MAX - 1).collect();
            format!("{}…", cut.trim_end())
        } else {
            line
        };
        (title, body)
    }
}

/// What the session does after a reply.
#[derive(Debug, PartialEq)]
pub(crate) enum Follow {
    Nothing,
    /// Send this request next (another member.list page).
    Send(Value, Pending),
    /// The server agreed to `member.leave`.
    Left,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Pending {
    /// Nothing is awaited (typing).
    None,
    Plain(Kind),
    /// The saved status, sent without being asked to: a time-out that
    /// refuses it is no news.
    SavedStatus,
    /// `RefreshInfo`: no outcome either way.
    Refresh,
    /// `OpenInvite`, by its number.
    Opened(u64),
    /// `ListWebhooks`: no outcome either way, as it is asked for again and
    /// again and could take the place of another's.
    Webhooks,
    /// Making or changing a webhook, by the caller's number.
    Webhook(u64, Kind),
    /// Deleting the webhook with this id.
    WebhookGone(u64),
    /// `ListBots`, making or changing a bot, and deleting one: as webhooks.
    Bots,
    Bot(u64, Kind),
    BotGone(u64),
    Page {
        after: Option<u64>,
        page: u32,
    },
}

/// Requests in flight and the member list being fetched.
#[derive(Default)]
pub(crate) struct Tracker {
    pending: HashMap<u64, Pending>,
    seq: u64,
    paging: Option<Vec<KnownMember>>,
    typed: Option<(String, Instant)>,
    /// When to send the status again that a time-out refused.
    status_again: Option<Instant>,
    /// The webhook request whose address is wanted, by its number.
    address_for: Option<u64>,
    /// The bot request whose token is wanted, by its number.
    token_for: Option<u64>,
    /// Counts `Community::bots_need_token`.
    need_seq: u64,
}

/// The longest wait before a status refused for a time-out is tried again.
const STATUS_AGAIN_MAX: Duration = Duration::from_secs(24 * 3600);

/// The server feature for the member list.
const MEMBERS: &str = "members.list";

fn known_upsert(list: &mut Vec<KnownMember>, member: KnownMember) {
    if let Some(old) = list.iter_mut().find(|m| m.user_id == member.user_id) {
        let timeout = old.timeout_until;
        *old = member;
        old.timeout_until = old.timeout_until.or(timeout);
    } else if list.len() < MAX_KNOWN {
        let at = list.partition_point(|m| m.user_id < member.user_id);
        list.insert(at, member);
    }
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn refusal(reply: &Value) -> String {
    let message = display(&reply["message"], 300);
    if !message.trim().is_empty() {
        // How long to wait, when it says (ms).
        return match reply["retryAfter"].as_u64() {
            Some(ms) if reply["error"] == "slow_down" => {
                format!("{message} Try again in {} s.", ms.div_ceil(1000).max(1))
            }
            _ => message,
        };
    }
    match reply["error"].as_str().unwrap_or("") {
        "forbidden" => "You don't have permission to do that.",
        "not_found" => "That no longer exists.",
        "invalid" => "The server did not accept that.",
        "invalid_key" => "That key is not valid.",
        "slow_down" => "Wait a moment and try again.",
        "timed_out" => "You are timed out.",
        "full" | "limit" => "The limit has been reached.",
        "unknown_op" => "This server cannot do that.",
        _ => "The server refused that.",
    }
    .into()
}

fn done(kind: Kind) -> &'static str {
    match kind {
        Kind::CreateRole => "Role created.",
        Kind::UpdateRole => "Role saved.",
        Kind::DeleteRole => "Role deleted.",
        Kind::ReorderRoles => "Role order saved.",
        Kind::MemberRoles => "Roles updated.",
        Kind::MemberAdmin => "Admin updated.",
        Kind::ListMembers | Kind::ListBans | Kind::Info | Kind::ListInvites => "",
        Kind::CreateWebhook => "Webhook made.",
        Kind::UpdateWebhook => "Webhook saved.",
        Kind::DeleteWebhook => "Webhook deleted.",
        Kind::RegenerateWebhook => "Webhook address changed.",
        Kind::CreateBot => "Bot made.",
        Kind::UpdateBot => "Bot saved.",
        Kind::DeleteBot => "Bot deleted.",
        Kind::RegenerateBot => "Bot token changed.",
        Kind::SetCommands => "Commands set.",
        Kind::CreateInvite => "Invite link made.",
        Kind::RevokeInvite => "Invite revoked.",
        Kind::Unban => "Unbanned.",
        Kind::RedeemKey => "Key redeemed: you are an Admin.",
        Kind::Leave => "You left the server.",
        Kind::RemoveDevice => "Device removed.",
        Kind::ConfirmCode => "Security code confirmed.",
        Kind::Nickname => "Nickname saved.",
        Kind::UpdateServer => "Server saved.",
        Kind::Status => "",
    }
}

/// A name someone types, as the server cleans it: no control characters, and
/// none of those that show as nothing or turn the text's direction, except
/// what emoji are made of. A webhook's name in a message is cleaned of more
/// (`text::embed::name`).
pub(crate) fn clean_name(name: &str) -> String {
    let mut kept = String::with_capacity(name.len());
    for c in name.chars() {
        let hidden = c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
        // A joiner inside an emoji ("👩‍💻") stays.
        let joins = c == '\u{200D}'
            && (kept.chars().next_back()).is_some_and(|p| !p.is_ascii() && !p.is_alphabetic());
        if !hidden || joins {
            kept.push(c);
        }
    }
    kept.trim().to_owned()
}

fn role_name(name: &str) -> Result<String, &'static str> {
    let name = clean_name(name);
    if name.is_empty() || name.chars().count() > ROLE_NAME_MAX {
        return Err("A role's name is 1 to 32 characters.");
    }
    Ok(name)
}

fn checked_colour(c: &Option<String>) -> Result<Value, &'static str> {
    match c {
        None => Ok(Value::Null),
        Some(c) => colour(&json!(c))
            .map(Value::from)
            .ok_or("A colour is #rrggbb."),
    }
}

fn keys(list: &[String]) -> Result<Vec<String>, &'static str> {
    if list.len() > 64
        || !list
            .iter()
            .all(|k| (1..=64).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_graphic()))
    {
        return Err("Those permissions are not valid.");
    }
    Ok(list.to_vec())
}

impl Tracker {
    /// The member list, asked for as a connection opens: Members shows who is
    /// offline from it, and names, roles and whispers look people up in it.
    pub(crate) fn opening(&mut self, view: &mut Community) -> Option<(Value, Pending)> {
        if !view.server.has(MEMBERS) {
            return None;
        }
        self.prepare(view, Request::ListMembers)
    }

    /// Whether a change to the member list needs the whole list again, there
    /// being none to change: the last one asked for was refused.
    fn unlisted(&self, view: &Community) -> bool {
        view.known.is_none() && self.paging.is_none() && view.server.has(MEMBERS)
    }

    /// The outcome of a request answered here, not by the server.
    pub(crate) fn local(&mut self, view: &mut Community, kind: Kind, ok: bool, message: &str) {
        self.finish(view, kind, ok, message.into(), None);
    }

    fn finish(
        &mut self,
        view: &mut Community,
        kind: Kind,
        ok: bool,
        message: String,
        role: Option<Role>,
    ) {
        self.seq += 1;
        view.result = Some((
            self.seq,
            Outcome {
                kind,
                ok,
                message,
                role,
            },
        ));
    }

    /// Build the record for a request, or refuse it here. Typing, away
    /// messages and developer figures change the view without a reply.
    pub(crate) fn prepare(
        &mut self,
        view: &mut Community,
        request: Request,
    ) -> Option<(Value, Pending)> {
        let plain = |kind| Pending::Plain(kind);
        let built: Result<(Value, Pending), (Kind, &'static str)> = match request {
            Request::CreateRole(d) => (|| {
                let name = role_name(&d.name)?;
                Ok((json!({"op":"role.create","name":name,"colour":checked_colour(&d.colour)?,
                    "permissions":keys(&d.permissions)?,"mentionable":d.mentionable,"hoist":d.hoist}),
                    plain(Kind::CreateRole)))
            })()
            .map_err(|e| (Kind::CreateRole, e)),
            Request::UpdateRole(id, c) => (|| {
                let mut record = json!({"op":"role.update","roleId":id});
                if let Some(name) = &c.name {
                    record["name"] = role_name(name)?.into();
                }
                if let Some(colour) = &c.colour {
                    record["colour"] = checked_colour(colour)?;
                }
                if let Some(p) = &c.permissions {
                    record["permissions"] = keys(p)?.into();
                }
                if let Some(m) = c.mentionable {
                    record["mentionable"] = m.into();
                }
                if let Some(h) = c.hoist {
                    record["hoist"] = h.into();
                }
                Ok((record, plain(Kind::UpdateRole)))
            })()
            .map_err(|e| (Kind::UpdateRole, e)),
            Request::DeleteRole(id) => Ok((json!({"op":"role.delete","roleId":id}), plain(Kind::DeleteRole))),
            Request::ReorderRoles(ids) => keys(&ids)
                .map(|ids| (json!({"op":"role.reorder","roleIds":ids}), plain(Kind::ReorderRoles)))
                .map_err(|_| (Kind::ReorderRoles, "That order is not valid.")),
            Request::MemberRoles(user, ids) => keys(&ids)
                .map(|ids| (json!({"op":"member.roles","userId":user,"roleIds":ids}), plain(Kind::MemberRoles)))
                .map_err(|_| (Kind::MemberRoles, "Those roles are not valid.")),
            Request::MemberAdmin(user, admin) => Ok((json!({"op":"member.admin","userId":user,"admin":admin}), plain(Kind::MemberAdmin))),
            // Not gated on `features`: the native server answers member.list
            // and member.leave but lists no features. One that cannot is
            // refused by the server (`unknown_op`).
            Request::ListMembers => {
                if self.paging.is_some() {
                    return None;
                }
                self.paging = Some(Vec::new());
                view.listing = true;
                Ok((json!({"op":"member.list"}), Pending::Page { after: None, page: 0 }))
            }
            Request::ListBans => Ok((json!({"op":"bans.list"}), plain(Kind::ListBans))),
            Request::Unban(user) => Ok((json!({"op":"member.unban","userId":user}), plain(Kind::Unban))),
            Request::RedeemKey(key) => {
                let key = key.trim();
                if key.is_empty() || key.len() > 256 {
                    Err((Kind::RedeemKey, "That key is not valid."))
                } else {
                    Ok((json!({"op":"key.redeem","key":key}), plain(Kind::RedeemKey)))
                }
            }
            Request::Leave => Ok((json!({"op":"member.leave"}), plain(Kind::Leave))),
            Request::RemoveDevice(device) => {
                if (1..=64).contains(&device.len())
                    && device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    Ok((json!({"op":"device.remove","deviceId":device}), plain(Kind::RemoveDevice)))
                } else {
                    Err((Kind::RemoveDevice, "That device is not valid."))
                }
            }
            Request::Info(user) => Ok((json!({"op":"member.info","userId":user}), plain(Kind::Info))),
            Request::RefreshInfo(user) => Ok((json!({"op":"member.info","userId":user}), Pending::Refresh)),
            Request::Typing(channel) => {
                let now = Instant::now();
                if self
                    .typed
                    .as_ref()
                    .is_some_and(|(c, at)| *c == channel && now.duration_since(*at) < TYPING_EVERY)
                {
                    return None;
                }
                self.typed = Some((channel.clone(), now));
                // No answer is awaited.
                return Some((json!({"op":"typing","channelId":channel}), Pending::None));
            }
            Request::AwayMessage(text) => {
                view.away_message = crate::inbox::display_text(text.trim(), AWAY_MAX);
                return None;
            }
            Request::Status(status) => {
                let status = status.filter(|s| !s.over(now_ms()));
                view.status = status;
                // Sent by the session, with how it is muted.
                return None;
            }
            Request::Nickname(user, _) if crate::bot::is_id(user) => {
                Err((Kind::Nickname, "A bot goes by its own name."))
            }
            Request::Nickname(user, name) => nickname(name.as_deref().unwrap_or_default())
                .map(|name| (json!({"op":"nickname.set","userId":user,"name":name}), plain(Kind::Nickname)))
                .map_err(|e| (Kind::Nickname, e)),
            Request::UpdateServer(c) => (|| {
                let mut record = json!({"op":"server.update"});
                if let Some(name) = &c.name {
                    record["name"] = server_name(name)?.into();
                }
                if let Some(colour) = &c.name_colour {
                    record["nameColour"] = checked_colour(colour)?;
                }
                Ok((record, plain(Kind::UpdateServer)))
            })()
            .map_err(|e| (Kind::UpdateServer, e)),
            Request::DeveloperStats(on) => {
                view.developer_on = on;
                return None;
            }
            Request::CreateInvite { channel, hours, max_uses } => {
                if hours.is_some_and(|h| !crate::invite::HOURS.contains(&h))
                    || max_uses.is_some_and(|n| !(1..=crate::invite::USES_MAX).contains(&n))
                {
                    Err((Kind::CreateInvite, "Those limits are not valid."))
                } else {
                    let mut record = json!({"op":"invite.create"});
                    // What is not limited is left out.
                    if let Some(channel) = channel {
                        record["channelId"] = channel.into();
                    }
                    if let Some(hours) = hours {
                        record["hours"] = hours.into();
                    }
                    if let Some(uses) = max_uses {
                        record["maxUses"] = uses.into();
                    }
                    Ok((record, plain(Kind::CreateInvite)))
                }
            }
            Request::ListInvites => Ok((json!({"op":"invite.list"}), plain(Kind::ListInvites))),
            Request::RevokeInvite(token) => {
                Ok((json!({"op":"invite.revoke","token":*token}), plain(Kind::RevokeInvite)))
            }
            Request::OpenInvite(number, link) => Ok((
                json!({"op":"invite.open","token":link.token()}),
                Pending::Opened(number),
            )),
            Request::ListWebhooks => {
                view.webhooks_refused = None;
                Ok((json!({"op":"webhook.list"}), Pending::Webhooks))
            }
            Request::CreateWebhook {
                number,
                name,
                channel,
            } => {
                self.await_address(view, number);
                let kind = Kind::CreateWebhook;
                crate::webhook::create(&name, &channel)
                    .map(|record| (record, Pending::Webhook(number, kind)))
                    .map_err(|e| {
                        view.webhook_answer = Some((number, false));
                        (kind, e)
                    })
            }
            Request::UpdateWebhook {
                number,
                id,
                name,
                channel,
            } => {
                let kind = Kind::UpdateWebhook;
                crate::webhook::update(id, name.as_deref(), channel.as_deref())
                    .map(|record| (record, Pending::Webhook(number, kind)))
                    .map_err(|e| {
                        view.webhook_answer = Some((number, false));
                        (kind, e)
                    })
            }
            Request::DeleteWebhook(id) => {
                Ok((json!({"op":"webhook.delete","webhookId":id}), Pending::WebhookGone(id)))
            }
            Request::RegenerateWebhook { number, id } => {
                self.await_address(view, number);
                Ok((
                    json!({"op":"webhook.token","webhookId":id}),
                    Pending::Webhook(number, Kind::RegenerateWebhook),
                ))
            }
            Request::ForgetWebhook(number) => {
                self.address_for = self.address_for.filter(|n| *n != number);
                view.made_webhook = view.made_webhook.take().filter(|(n, _)| *n != number);
                return None;
            }
            Request::ListBots => {
                view.bots_refused = None;
                Ok((json!({"op":"bot.list"}), Pending::Bots))
            }
            Request::CreateBot { number, name } => {
                self.await_token(view, number);
                self.bot(view, number, Kind::CreateBot, crate::bot::create(&name))
            }
            Request::UpdateBot { number, id, name } => {
                self.bot(view, number, Kind::UpdateBot, crate::bot::update(id, &name))
            }
            Request::DeleteBot(id) => {
                Ok((json!({"op":"bot.delete","botId":id}), Pending::BotGone(id)))
            }
            Request::RegenerateBot {
                number,
                id,
                remove_devices,
            } => {
                self.await_token(view, number);
                let record = crate::bot::token(id, remove_devices);
                self.bot(view, number, Kind::RegenerateBot, Ok(record))
            }
            Request::ForgetBotToken(number) => {
                self.token_for = self.token_for.filter(|n| *n != number);
                view.made_bot = view.made_bot.take().filter(|(n, _)| *n != number);
                return None;
            }
            Request::SetCommands(commands) => match view.is_bot {
                true => crate::command::set(commands).map(|r| (r, plain(Kind::SetCommands))),
                false => Err("Only a bot has commands."),
            }
            .map_err(|e| (Kind::SetCommands, e)),
            // Answered by the session from its pins.
            Request::SecurityCode(_) | Request::ConfirmCode(..) => return None,
        };
        match built {
            Ok(done) => Some(done),
            Err((kind, why)) => {
                self.finish(view, kind, false, why.into(), None);
                None
            }
        }
    }

    fn bot(
        &self,
        view: &mut Community,
        number: u64,
        kind: Kind,
        record: Result<Value, &'static str>,
    ) -> Result<(Value, Pending), (Kind, &'static str)> {
        record
            .map(|record| (record, Pending::Bot(number, kind)))
            .map_err(|e| {
                view.bot_answer = Some((number, false));
                (kind, e)
            })
    }

    /// Only the newest request for a bot's token keeps it.
    fn await_token(&mut self, view: &mut Community, number: u64) {
        self.token_for = Some(number);
        view.made_bot = None;
    }

    /// The bots a reply, to whatever request, says were shut out by it. True
    /// when it named any.
    pub(crate) fn need_token(&mut self, view: &mut Community, reply: &Value) -> bool {
        let bots = crate::bot::need_token(reply);
        if bots.is_empty() {
            return false;
        }
        for bot in view.bots.iter_mut().flatten() {
            bot.needs_token |= bots.iter().any(|b| b.id == bot.id);
        }
        self.need_seq += 1;
        view.bots_need_token = Some(crate::bot::NeedToken {
            seq: self.need_seq,
            bots,
        });
        true
    }

    /// A bot that has a new token, or is gone, needs none.
    fn token_settled(view: &mut Community, id: u64) {
        if let Some(need) = &mut view.bots_need_token {
            need.bots.retain(|b| b.id != id);
        }
        view.bots_need_token = (view.bots_need_token.take()).filter(|n| !n.bots.is_empty());
    }

    /// Only the newest request for a webhook's address keeps it.
    fn await_address(&mut self, view: &mut Community, number: u64) {
        self.address_for = Some(number);
        view.made_webhook = None;
    }

    pub(crate) fn sent(&mut self, id: u64, pending: Pending) {
        if pending != Pending::None {
            self.pending.insert(id, pending);
        }
    }

    /// When the status that a time-out refused is to be sent again.
    pub(crate) fn status_again(&self) -> Option<Instant> {
        self.status_again
    }

    /// The time-out was lifted: a status it refused is sent now.
    pub(crate) fn timeout_over(&mut self) {
        if self.status_again.is_some() {
            self.status_again = Some(Instant::now());
        }
    }

    /// The status is being sent, or there is none any more.
    pub(crate) fn status_settled(&mut self) {
        self.status_again = None;
    }

    /// The server refused the status. One refused for a time-out is kept
    /// and sent again when that ends; one refused for good is dropped.
    fn status_refused(&mut self, view: &mut Community, reply: &Value, asked: bool) {
        let mut message = refusal(reply);
        match reply["error"].as_str() {
            Some("timed_out") => {
                if view.status.is_some() {
                    let left = reply["retryAfter"].as_u64().or_else(|| {
                        let until = reply["timeoutUntil"].as_u64()?;
                        Some(until.saturating_sub(now_ms()))
                    });
                    let wait = Duration::from_millis(left.unwrap_or(60_000))
                        .clamp(Duration::from_secs(1), STATUS_AGAIN_MAX);
                    self.status_again = Some(Instant::now() + wait);
                }
                if !asked {
                    return;
                }
                message = "You can't change your status while you're timed out. The new one is shown when the time-out ends.".into();
            }
            // It passes.
            Some("busy") => {}
            // Anything else would be refused again.
            _ => view.status = None,
        }
        self.finish(view, Kind::Status, false, message, None);
    }

    /// An answer to one of these requests; None when it was not one.
    pub(crate) fn reply(&mut self, view: &mut Community, reply: &Value) -> Option<Follow> {
        let pending = reply["re"]
            .as_u64()
            .and_then(|id| self.pending.remove(&id))?;
        let ok = reply["ok"] == true;
        match pending {
            Pending::None => Some(Follow::Nothing),
            Pending::Refresh => {
                if ok && let Some(info) = member_info(&reply["info"]) {
                    view.info = Some(info);
                    view.info_at = Some(Instant::now());
                }
                Some(Follow::Nothing)
            }
            Pending::Opened(number) => {
                view.opened_invite = Some((
                    number,
                    match ok {
                        true => Ok(plain_id(&reply["channelId"], 128)),
                        false => Err(refusal(reply)),
                    },
                ));
                Some(Follow::Nothing)
            }
            Pending::Webhooks => {
                match ok {
                    true => view.webhooks = Some(crate::webhook::webhooks(&reply["webhooks"])),
                    false => view.webhooks_refused = Some(refusal(reply)),
                }
                Some(Follow::Nothing)
            }
            Pending::Webhook(number, kind) => {
                view.webhook_answer = Some((number, ok));
                if !ok {
                    self.finish(view, kind, false, refusal(reply), None);
                    return Some(Follow::Nothing);
                }
                if self.address_for == Some(number) {
                    view.made_webhook =
                        crate::webhook::Made::read(reply).map(|made| (number, made));
                }
                let webhook = crate::webhook::Webhook::read(&reply["webhook"]);
                if let (Some(webhook), Some(list)) = (webhook, &mut view.webhooks) {
                    match list.iter_mut().find(|w| w.id == webhook.id) {
                        Some(old) => *old = webhook,
                        None => list.push(webhook),
                    }
                }
                self.finish(view, kind, true, done(kind).into(), None);
                Some(Follow::Nothing)
            }
            Pending::WebhookGone(id) => {
                let kind = Kind::DeleteWebhook;
                if !ok {
                    self.finish(view, kind, false, refusal(reply), None);
                    return Some(Follow::Nothing);
                }
                if let Some(list) = &mut view.webhooks {
                    list.retain(|w| w.id != id);
                }
                view.made_webhook = (view.made_webhook.take()).filter(|(_, m)| m.webhook.id != id);
                self.finish(view, kind, true, done(kind).into(), None);
                Some(Follow::Send(
                    json!({"op":"webhook.list"}),
                    Pending::Webhooks,
                ))
            }
            Pending::Bots => {
                match ok {
                    true => view.bots = Some(crate::bot::bots(&reply["bots"])),
                    false => view.bots_refused = Some(refusal(reply)),
                }
                Some(Follow::Nothing)
            }
            Pending::Bot(number, kind) => {
                view.bot_answer = Some((number, ok));
                if !ok {
                    self.finish(view, kind, false, refusal(reply), None);
                    return Some(Follow::Nothing);
                }
                if self.token_for == Some(number) {
                    view.made_bot = crate::bot::Made::read(reply).map(|made| (number, made));
                }
                if let Some(bot) = crate::bot::Bot::read(&reply["bot"]) {
                    if !bot.needs_token {
                        Self::token_settled(view, bot.id);
                    }
                    if let Some(list) = &mut view.bots {
                        match list.iter_mut().find(|b| b.id == bot.id) {
                            Some(old) => *old = bot,
                            None => list.push(bot),
                        }
                    }
                }
                self.finish(view, kind, true, done(kind).into(), None);
                Some(Follow::Nothing)
            }
            Pending::BotGone(id) => {
                let kind = Kind::DeleteBot;
                if !ok {
                    self.finish(view, kind, false, refusal(reply), None);
                    return Some(Follow::Nothing);
                }
                if let Some(list) = &mut view.bots {
                    list.retain(|b| b.id != id);
                }
                view.made_bot = (view.made_bot.take()).filter(|(_, m)| m.bot.id != id);
                Self::token_settled(view, id);
                self.finish(view, kind, true, done(kind).into(), None);
                Some(Follow::Send(json!({"op":"bot.list"}), Pending::Bots))
            }
            Pending::Page { after, page } => {
                let Some(mut list) = self.paging.take() else {
                    return Some(Follow::Nothing);
                };
                if !ok {
                    view.listing = false;
                    self.finish(view, Kind::ListMembers, false, refusal(reply), None);
                    return Some(Follow::Nothing);
                }
                let members: Vec<KnownMember> = reply["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(KnownMember::read)
                    .take(1000)
                    .collect();
                let last = members.iter().map(|m| m.user_id).max();
                for m in members {
                    known_upsert(&mut list, m);
                }
                let more = reply["more"] == true
                    && page + 1 < MEMBER_PAGES
                    && last.is_some_and(|l| after.is_none_or(|a| l > a));
                if more {
                    self.paging = Some(list);
                    let after = last;
                    return Some(Follow::Send(
                        json!({"op":"member.list","after":after}),
                        Pending::Page {
                            after,
                            page: page + 1,
                        },
                    ));
                }
                // Keep the time-outs carried from people who left.
                if let Some(old) = &view.known {
                    for m in &mut list {
                        m.timeout_until = old
                            .iter()
                            .find(|o| o.user_id == m.user_id)
                            .and_then(|o| o.timeout_until);
                    }
                }
                view.known = Some(list);
                view.listing = false;
                Some(Follow::Nothing)
            }
            Pending::SavedStatus => {
                if !ok {
                    self.status_refused(view, reply, false);
                }
                Some(Follow::Nothing)
            }
            Pending::Plain(Kind::Status) if !ok => {
                self.status_refused(view, reply, true);
                Some(Follow::Nothing)
            }
            Pending::Plain(kind) => {
                if !ok {
                    self.finish(view, kind, false, refusal(reply), None);
                    return Some(Follow::Nothing);
                }
                match kind {
                    Kind::ListBans => view.bans = Some(bans(&reply["bans"])),
                    Kind::ListInvites => {
                        view.invites = Some(crate::invite::invites(&reply["invites"]));
                    }
                    Kind::CreateInvite => {
                        view.made_invite = crate::invite::Invite::read(&reply["invite"]);
                    }
                    // The `server` event says the same to everyone.
                    Kind::UpdateServer if reply["server"].is_object() => {
                        view.server.read(&reply["server"]);
                    }
                    Kind::Info => {
                        view.info = member_info(&reply["info"]);
                        view.info_at = Some(Instant::now());
                    }
                    _ => {}
                }
                let role = matches!(kind, Kind::CreateRole | Kind::UpdateRole)
                    .then(|| Role::read(&reply["role"]))
                    .flatten();
                if let Some(role) = &role {
                    match view.roles.iter_mut().find(|r| r.id == role.id) {
                        Some(old) => *old = role.clone(),
                        None => view.roles.push(role.clone()),
                    }
                    view.roles.sort_by_key(|r| r.position);
                }
                self.finish(view, kind, true, done(kind).into(), role);
                Some(match kind {
                    Kind::Leave => Follow::Left,
                    // The server doesn't announce changes to invites.
                    Kind::CreateInvite | Kind::RevokeInvite => Follow::Send(
                        json!({"op":"invite.list"}),
                        Pending::Plain(Kind::ListInvites),
                    ),
                    _ => Follow::Nothing,
                })
            }
        }
    }

    /// An event this part of the view follows; true when it changed it.
    /// `relist` is set when the whole member list must be fetched again.
    pub(crate) fn event(&mut self, view: &mut Community, event: &Value, relist: &mut bool) -> bool {
        match event["event"].as_str().unwrap_or("") {
            "server" => view.server.read(&event["server"]),
            "roles" => view.roles = roles(&event["roles"]),
            "bans" => view.bans = Some(bans(&event["bans"])),
            "emojis" => view.emojis = emojis(&event["emojis"]),
            "webhooks" => {
                // Not said is not changed: a server that takes no posts any
                // more says 0.
                if event.get("integrationsPort").is_none() {
                    return false;
                }
                let port = crate::webhook::integrations_port(event);
                if port == view.integrations_port {
                    return false;
                }
                view.integrations_port = port;
            }
            "commands" => {
                let commands = crate::command::listed(event);
                if *view.commands == commands {
                    return false;
                }
                view.commands = commands.into();
            }
            // The sidebar reads the rest of this event too.
            "categories" => {
                view.category_images = category_images(&event["categories"]);
                return false;
            }
            "quality" => {
                let next: HashMap<u64, Quality> = event["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|q| {
                        Some((
                            user_id(&q["id"])?,
                            Quality {
                                ping: q["ping"].as_u64().map(|p| p.min(600_000) as u32),
                                loss: q["loss"]
                                    .as_f64()
                                    .filter(|l| l.is_finite())
                                    .map(|l| l.clamp(0., 100.) as f32),
                            },
                        ))
                    })
                    .take(MAX_KNOWN)
                    .collect();
                // Only a change is shown.
                if next == view.quality {
                    return false;
                }
                view.quality = next;
            }
            "voice" => {
                view.service = match event["voice"].as_str() {
                    Some("running") => Service::Running,
                    Some("starting") => Service::Starting,
                    Some("stopped") => Service::Stopped,
                    _ => Service::Failed,
                }
            }
            "typing" => {
                let (Some(channel), Some(user)) = (
                    plain_id(&event["channelId"], 128),
                    user_id(&event["userId"]),
                ) else {
                    return false;
                };
                let now = Instant::now();
                view.typing
                    .retain(|(c, u, until)| *until > now && !(*c == channel && *u == user));
                if view.typing.len() < 256 {
                    view.typing.push((channel, user, now + TYPING_FOR));
                }
            }
            "message" => {
                // Their message arrived: they stopped typing.
                let m = &event["message"];
                let (channel, author) = (m["channelId"].as_str(), m["author"]["id"].as_u64());
                let before = view.typing.len();
                view.typing
                    .retain(|(c, u, _)| Some(c.as_str()) != channel || Some(*u) != author);
                return before != view.typing.len();
            }
            "member.known" => {
                let Some(member) = KnownMember::read(&event["member"]) else {
                    return false;
                };
                if let Some(list) = self.paging.as_mut() {
                    known_upsert(list, member.clone());
                }
                match view.known.as_mut() {
                    Some(list) => known_upsert(list, member),
                    None => {
                        *relist |= self.unlisted(view);
                        return false;
                    }
                }
            }
            "member.forgotten" => {
                let Some(id) = user_id(&event["userId"]) else {
                    return false;
                };
                if let Some(list) = self.paging.as_mut() {
                    list.retain(|m| m.user_id != id);
                }
                match view.known.as_mut() {
                    Some(list) => list.retain(|m| m.user_id != id),
                    None => return false,
                }
            }
            "member.refresh" => {
                *relist |= self.unlisted(view) || (view.known.is_some() && self.paging.is_none());
                return false;
            }
            _ => return false,
        }
        true
    }

    /// Read the state `hello` carries.
    pub(crate) fn hello(&mut self, view: &mut Community, hello: &Value) {
        view.server.id = hello["server"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        view.server.read(&hello["server"]);
        view.server.features = strings(&hello["features"], 64, 64);
        view.roles = roles(&hello["roles"]);
        view.emojis = emojis(&hello["emojis"]);
        view.category_images = category_images(&hello["categories"]);
        view.integrations_port = crate::webhook::integrations_port(&hello["webhooks"]);
        view.is_bot = AuthorKind::of(&hello["me"]) == AuthorKind::Bot;
        view.commands = crate::command::listed(&hello["commands"]).into();
    }

    /// People who left since the last presence were last seen now; their
    /// time-out is kept from the live entry (as 1.0.0 did).
    pub(crate) fn presence(
        &mut self,
        view: &mut Community,
        before: &[crate::session::Member],
        after: &[crate::session::Member],
        now_ms: u64,
    ) {
        // The list being fetched too: its page with them may be in already.
        for known in [self.paging.as_mut(), view.known.as_mut()]
            .into_iter()
            .flatten()
        {
            for gone in before
                .iter()
                .filter(|b| !after.iter().any(|a| a.id == b.id))
            {
                if let Some(entry) = known.iter_mut().find(|k| k.user_id == gone.id) {
                    entry.last_seen = Some(now_ms);
                    entry.timeout_until = gone.timeout_until;
                }
            }
        }
    }
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    #[test]
    fn notifications_read_as_1_0_0_wrote_them() {
        let mut view = crate::session::View {
            channels: vec![crate::sidebar::Row::Text {
                id: "c1".into(),
                name: "general".into(),
                details: Default::default(),
                can_send: true,
            }]
            .into(),
            members: vec![crate::session::Member {
                id: 5,
                username: "Sam".into(),
                ..Default::default()
            }]
            .into(),
            voice: Default::default(),
            text: Default::default(),
            board: Default::default(),
            community: Default::default(),
        };
        view.community.server.name = "Home".into();
        let alert = crate::text::Alert {
            seq: 1,
            channel: "c1".into(),
            message_id: 9,
            author_id: 6,
            kind: Default::default(),
            author: "Ana".into(),
            shown_name: None,
            text: "hi   <@5> there".into(),
            attachments: 0,
            mentioned: true,
        };
        assert_eq!(
            view.notification(&alert),
            ("Home · #general".into(), "Ana: hi @Sam there".into())
        );
        let long = crate::text::Alert {
            channel: "gone".into(),
            text: "x".repeat(500),
            ..alert.clone()
        };
        let (title, body) = view.notification(&long);
        assert_eq!(title, "Home · #thread");
        assert_eq!(body.chars().count(), NOTIFY_BODY_MAX);
        assert!(body.ends_with('…'));
        let empty = crate::text::Alert {
            text: String::new(),
            attachments: 1,
            ..alert.clone()
        };
        assert_eq!(view.notification(&empty).1, "Ana: Sent an attachment");
        assert!(!format!("{alert:?}").contains("there"));
    }

    /// Sam (5) is Captain here, Ana (6) left with a nickname, Bo (7) with
    /// none.
    fn nicknamed() -> crate::session::View {
        let known = |id: u64, name: &str, nickname: Value| {
            KnownMember::read(&json!({"userId":id,"name":name,"roleIds":[],"nickname":nickname}))
                .unwrap()
        };
        crate::session::View {
            channels: Default::default(),
            members: crate::session::members(&json!([{"id":5,"username":"Sam","devices":1,
                "nickname":" Captain\u{202e} ","muted":false,"deafened":false,
                "serverMuted":false,"away":false,"admin":false,
                "status":{"text":"Raiding","emoji":"🎮","until":50}},
                {"id":8,"username":"Di","devices":1,"nickname":"","muted":false,
                "deafened":false,"serverMuted":false,"away":false,"admin":false,"status":7}]))
            .unwrap(),
            voice: Default::default(),
            text: Default::default(),
            board: Default::default(),
            community: Box::new(Community {
                known: Some(vec![
                    // Older than what the connected list says.
                    known(5, "Sam", json!("Old")),
                    known(6, "Ana", json!("Wren")),
                    known(7, "Bo", Value::Null),
                    known(8, "Di", json!("Stale")),
                ]),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn an_invite_is_opened_while_connected() {
        let (mut view, mut asks) = (Community::default(), Tracker::default());
        let mut ask = |reply: Value| {
            let link = crate::invite::Link::new("home", 9987, [1; 32], "AbCdEfGhIjKlMnOpQrSt_-");
            let request = Request::OpenInvite(7, link.unwrap());
            assert!(!format!("{request:?}").contains("AbCd"));
            let (record, pending) = asks.prepare(&mut view, request).unwrap();
            assert_eq!(
                record,
                json!({"op":"invite.open","token":"AbCdEfGhIjKlMnOpQrSt_-"})
            );
            asks.sent(7, pending);
            assert_eq!(asks.reply(&mut view, &reply), Some(Follow::Nothing));
            // Not among the outcomes, which are told as failed requests.
            assert_eq!(view.result, None);
            view.opened_invite.take().unwrap()
        };
        assert_eq!(
            ask(json!({"re":7,"ok":true,"channelId":"c1"})),
            (7, Ok(Some("c1".into())))
        );
        assert_eq!(
            ask(json!({"re":7,"ok":true,"channelId":null})),
            (7, Ok(None))
        );
        assert_eq!(
            ask(json!({"re":7,"ok":false,"error":"invite_invalid",
                "message":"This invite is no longer valid."})),
            (7, Err("This invite is no longer valid.".into()))
        );
        assert_eq!(
            ask(
                json!({"re":7,"ok":false,"error":"slow_down","retryAfter":1500,
                "message":"You're opening invites too quickly."})
            ),
            (
                7,
                Err("You're opening invites too quickly. Try again in 2 s.".into())
            )
        );
    }

    #[test]
    fn names_people_type_keep_their_emoji() {
        for name in [
            "\u{1f170}\u{fe0f} Team",
            "❤\u{fe0f}",
            "1\u{fe0f}\u{20e3}",
            "👩\u{200d}💻",
        ] {
            assert_eq!(clean_name(name), name);
            assert_eq!(role_name(name).as_deref(), Ok(name));
            assert_eq!(server_name(name).as_deref(), Ok(name));
            assert_eq!(nickname(name), Ok(Some(name.to_owned())));
        }
        for name in [
            "a\u{200b}na",
            "ana\u{200d}",
            "\u{202e}ana",
            "\u{2066}ana\u{feff}\n",
        ] {
            assert_eq!(clean_name(name), "ana", "{name:?}");
        }
    }

    #[test]
    fn invites_are_made_listed_and_revoked() {
        use crate::invite::State;
        let token = "AbCdEfGhIjKlMnOpQrSt_-";
        let invite = |uses: u32| {
            json!({"token":token,"creator":{"id":5,"username":"Sam"},"channelId":null,
                "createdAt":1,"expiresAt":null,"maxUses":5,"uses":uses,"revoked":false})
        };
        let (mut view, mut asks) = (Community::default(), Tracker::default());
        let make = |channel: Option<&str>, hours, max_uses| Request::CreateInvite {
            channel: channel.map(Into::into),
            hours,
            max_uses,
        };
        // Limits the server doesn't offer never leave.
        for (hours, uses) in [(Some(2), None), (None, Some(0)), (None, Some(1001))] {
            assert!(asks.prepare(&mut view, make(None, hours, uses)).is_none());
            assert!(!view.result.take().unwrap().1.ok);
        }
        let (record, _) = asks.prepare(&mut view, make(None, None, None)).unwrap();
        assert_eq!(record, json!({"op":"invite.create"}));
        let (record, pending) =
            (asks.prepare(&mut view, make(Some("c1"), Some(24), Some(5)))).unwrap();
        assert_eq!(
            record,
            json!({"op":"invite.create","channelId":"c1","hours":24,"maxUses":5})
        );
        asks.sent(1, pending);
        // Made: the list is asked for again.
        let follow = asks.reply(&mut view, &json!({"re":1,"ok":true,"invite":invite(0)}));
        let Some(Follow::Send(record, pending)) = follow else {
            panic!("not listed again");
        };
        assert_eq!(record, json!({"op":"invite.list"}));
        assert_eq!(view.made_invite.as_ref().unwrap().token, token);
        assert_eq!(view.result.as_ref().unwrap().1.kind, Kind::CreateInvite);
        asks.sent(2, pending);
        let follow = asks.reply(
            &mut view,
            &json!({"re":2,"ok":true,"invites":[invite(5), 3]}),
        );
        assert_eq!(follow, Some(Follow::Nothing));
        let list = view.invites.clone().unwrap();
        assert_eq!((list.len(), list[0].state(2)), (1, State::UsedUp));
        let (record, pending) = asks
            .prepare(&mut view, Request::RevokeInvite(token.to_owned().into()))
            .unwrap();
        assert_eq!(record, json!({"op":"invite.revoke","token":token}));
        asks.sent(3, pending);
        // Refused: in the server's words, and the list stays.
        asks.reply(
            &mut view,
            &json!({"re":3,"ok":false,"error":"forbidden","message":"No."}),
        );
        let (_, outcome) = view.result.clone().unwrap();
        assert_eq!((outcome.ok, outcome.message.as_str()), (false, "No."));
        assert_eq!(view.invites, Some(list));
    }

    #[test]
    fn one_name_is_shown_for_a_person_everywhere() {
        let view = nicknamed();
        assert_eq!(view.name_of(5), Some("Captain"));
        assert_eq!(view.name_of(6), Some("Wren"));
        assert_eq!(view.name_of(7), Some("Bo"));
        // Connected without a nickname: the older list doesn't bring it back.
        assert_eq!(view.name_of(8), Some("Di"));
        assert_eq!(view.name_of(9), None);
        // Someone who left the server keeps the name their message carries.
        assert_eq!(view.author_name(9, "Zed"), "Zed");
        assert_eq!(view.author_name(5, "Sam"), "Captain");
        assert_eq!(view.name_for_account("Ana"), "Wren");
        assert_eq!(view.name_for_account("Nobody"), "Nobody");
        assert_eq!(view.account_behind(5), Some("Sam"));
        assert_eq!(view.account_behind(6), Some("Ana"));
        assert_eq!(
            (view.account_behind(7), view.account_behind(8)),
            (None, None)
        );
        let names = view.names();
        assert_eq!(
            (names[&5].as_str(), names[&6].as_str()),
            ("Captain", "Wren")
        );
        assert_eq!(view.accounts_behind()[&5], "Sam");
        assert!(!view.accounts_behind().contains_key(&7));
        // Notifications use it for the author and for people mentioned.
        let alert = crate::text::Alert {
            seq: 1,
            channel: "c".into(),
            message_id: 1,
            author_id: 6,
            kind: Default::default(),
            author: "Ana".into(),
            shown_name: None,
            text: "hi <@5>".into(),
            attachments: 0,
            mentioned: false,
        };
        assert_eq!(view.notification(&alert).1, "Wren: hi @Captain");
        // A webhook's says so, however it is called and whoever has its number.
        let hooked = |name: &str| crate::text::Alert {
            kind: crate::text::AuthorKind::Webhook,
            shown_name: Some(name.into()),
            ..alert.clone()
        };
        assert_eq!(
            view.notification(&hooked("ana")).1,
            "ana (webhook): hi @Captain"
        );
        let long = view.notification(&hooked(&"n".repeat(80))).1;
        assert_eq!(long, format!("{}… (webhook): hi @Captain", "n".repeat(31)));
        let quote = crate::text::Quote {
            author_id: 5,
            kind: Default::default(),
            author: "Sam".into(),
            words: "in 5".into(),
        };
        assert_eq!(quote.line(&view), "Captain · in 5");
        // A webhook goes by the name it gave itself, whoever has its number.
        let quote = crate::text::Quote {
            kind: crate::text::AuthorKind::Webhook,
            ..quote
        };
        assert_eq!(quote.line(&view), "Sam (webhook) · in 5");
    }

    #[test]
    fn members_carry_a_status_until_it_is_over() {
        let view = nicknamed();
        let sam = &view.members[0];
        assert_eq!(sam.status_at(49).map(|s| s.text.as_str()), Some("Raiding"));
        assert_eq!(sam.status_at(50), None);
        // An odd one is no reason to refuse the list.
        assert_eq!(view.members[1].status, None);
    }

    #[test]
    fn nicknames_are_cleaned_and_counted_as_the_server_does() {
        assert_eq!(nickname("  Big\n Ben\u{200b} "), Ok(Some("Big Ben".into())));
        assert_eq!(nickname("  "), Ok(None));
        assert_eq!(nickname("👩‍💻").unwrap().unwrap(), "👩‍💻");
        assert_eq!(nickname("a\u{200d}b"), Ok(Some("ab".into())));
        assert!(nickname(&"a".repeat(32)).is_ok());
        assert!(nickname(&"a".repeat(33)).is_err());
        assert!(nickname(&"🦀".repeat(17)).is_err());
    }

    #[test]
    fn nickname_requests_and_their_refusals() {
        let (mut tracker, mut view) = (Tracker::default(), Community::default());
        let ask = |t: &mut Tracker, v: &mut Community, name: Option<&str>| {
            t.prepare(v, Request::Nickname(5, name.map(str::to_owned)))
        };
        let (record, pending) = ask(&mut tracker, &mut view, Some(" Cap ")).unwrap();
        assert_eq!(record, json!({"op":"nickname.set","userId":5,"name":"Cap"}));
        assert_eq!(
            ask(&mut tracker, &mut view, None).unwrap().0["name"],
            Value::Null
        );
        assert!(ask(&mut tracker, &mut view, Some(&"a".repeat(33))).is_none());
        assert!(!view.result.as_ref().unwrap().1.ok);
        let mut said = |reply: Value| {
            tracker.sent(1, pending.clone());
            tracker.reply(&mut view, &reply).unwrap();
            view.result.clone().unwrap().1.message
        };
        let refused = |error: &str, message: &str| json!({"re":1,"ok":false,"error":error,"message":message,"retryAfter":41_200});
        assert_eq!(
            said(refused(
                "slow_down",
                "You're changing nicknames too quickly."
            )),
            "You're changing nicknames too quickly. Try again in 42 s."
        );
        assert_eq!(
            said(refused("timed_out", "You are timed out.")),
            "You are timed out."
        );
        assert_eq!(
            said(refused("forbidden", "")),
            "You don't have permission to do that."
        );
    }

    #[test]
    fn server_names_are_cleaned_and_counted_as_the_server_does() {
        assert_eq!(server_name(" The\u{202e} Den\n"), Ok("The Den".into()));
        assert!(server_name(&"é".repeat(60)).is_ok());
        assert!(server_name(&"é".repeat(61)).is_err());
        // Two units each.
        assert!(server_name(&"🦀".repeat(30)).is_ok());
        assert!(server_name(&"🦀".repeat(31)).is_err());
        assert!(server_name(" \u{200b} ").is_err());
    }

    #[test]
    fn changing_the_server_sends_only_what_changed() {
        let (mut tracker, mut view) = (Tracker::default(), Community::default());
        let ask = |t: &mut Tracker, v: &mut Community, name: Option<&str>, colour| {
            let change = ServerChange {
                name: name.map(str::to_owned),
                name_colour: colour,
            };
            t.prepare(v, Request::UpdateServer(change))
        };
        let (record, pending) = ask(&mut tracker, &mut view, Some(" Den "), None).unwrap();
        assert_eq!(record, json!({"op":"server.update","name":"Den"}));
        let colour = Some(Some("#46a758".to_owned()));
        assert_eq!(
            ask(&mut tracker, &mut view, None, colour).unwrap().0,
            json!({"op":"server.update","nameColour":"#46a758"})
        );
        assert_eq!(
            ask(&mut tracker, &mut view, None, Some(None)).unwrap().0,
            json!({"op":"server.update","nameColour":null})
        );
        // Refused here, in words, and never sent.
        assert!(ask(&mut tracker, &mut view, Some(" "), None).is_none());
        assert!(ask(&mut tracker, &mut view, None, Some(Some("red".into()))).is_none());
        let outcome = view.result.clone().unwrap().1;
        assert_eq!((outcome.kind, outcome.ok), (Kind::UpdateServer, false));

        view.server.id = "s".into();
        view.server.features = vec![RENAMES.into()];
        let mut said = |reply: Value| {
            tracker.sent(1, pending.clone());
            tracker.reply(&mut view, &reply).unwrap();
            let outcome = view.result.clone().unwrap().1;
            (outcome.ok, outcome.message, view.server.clone())
        };
        let (ok, _, server) = said(json!({"re":1,"ok":true,
            "server":{"id":"s","name":"Den","version":"1.11.0","nameColour":"#46a758","icon":"/api/server-icon?v=3"}}));
        assert!(ok && server.has(RENAMES));
        assert_eq!((server.id.as_str(), server.name.as_str()), ("s", "Den"));
        assert_eq!(server.name_colour.as_deref(), Some("#46a758"));
        assert_eq!(server.icon.as_deref(), Some("/api/server-icon?v=3"));
        let (ok, words, server) = said(json!({"re":1,"ok":false,"error":"slow_down",
            "message":"You're changing the server's settings too quickly.","retryAfter":41_200}));
        assert!(!ok && server.name == "Den");
        assert_eq!(
            words,
            "You're changing the server's settings too quickly. Try again in 42 s."
        );
        let (_, words, _) = said(json!({"re":1,"ok":false,"error":"forbidden"}));
        assert_eq!(words, "You don't have permission to do that.");
    }

    #[test]
    fn a_status_is_kept_until_the_server_refuses_it() {
        let (mut tracker, mut view) = (Tracker::default(), Community::default());
        let status = |until| crate::status::CustomStatus::new("Raiding", None, until).unwrap();
        let set = |t: &mut Tracker, v: &mut Community, s| {
            assert!(t.prepare(v, Request::Status(s)).is_none());
        };
        set(&mut tracker, &mut view, status(Some(5)));
        assert_eq!(view.status, None, "already over");
        set(&mut tracker, &mut view, status(None));
        assert!(view.status.is_some());
        for (error, kept) in [("busy", true), ("invalid", false)] {
            tracker.sent(1, Pending::Plain(Kind::Status));
            let reply = json!({"re":1,"ok":false,"error":error});
            tracker.reply(&mut view, &reply).unwrap();
            assert_eq!(view.status.is_some(), kept, "{error}");
        }
    }

    #[test]
    fn a_status_refused_for_a_time_out_is_sent_again_when_it_ends() {
        let (mut tracker, mut view) = (Tracker::default(), Community::default());
        let refused = |more: Value| {
            let mut reply = json!({"re":1,"ok":false,"error":"timed_out",
                "message":"You are timed out and can't set a status for now."});
            for (k, v) in more.as_object().unwrap() {
                reply[k] = v.clone();
            }
            reply
        };
        let left = |t: &Tracker| {
            let at = t.status_again().expect("sent again");
            at.saturating_duration_since(Instant::now()).as_millis()
        };
        view.status = crate::status::CustomStatus::new("Raiding", None, None).unwrap();
        // Sent again by itself, as on connecting: kept, and nothing is said.
        tracker.sent(1, Pending::SavedStatus);
        let reply = refused(json!({"retryAfter":90_000}));
        tracker.reply(&mut view, &reply).unwrap();
        assert!(view.status.is_some() && view.result.is_none());
        assert!((80_000..=90_000).contains(&left(&tracker)));
        // Set by hand: kept too, and the person is told.
        tracker.sent(1, Pending::Plain(Kind::Status));
        let reply = refused(json!({"timeoutUntil":now_ms() + 50_000}));
        tracker.reply(&mut view, &reply).unwrap();
        assert!(view.status.is_some());
        assert!((40_000..=50_000).contains(&left(&tracker)));
        let (_, said) = view.result.take().unwrap();
        assert!(!said.ok && said.message.contains("while you're timed out"));
        // Odd times are neither at once, for ever nor a panic.
        for (ms, range) in [(0, 500..=1000), (u64::MAX, 60_000..=u128::MAX)] {
            tracker.sent(1, Pending::SavedStatus);
            let reply = refused(json!({"retryAfter":ms}));
            tracker.reply(&mut view, &reply).unwrap();
            assert!(range.contains(&left(&tracker)), "{ms}");
        }
        // Lifted early.
        tracker.timeout_over();
        assert_eq!(left(&tracker), 0);
        tracker.status_settled();
        tracker.timeout_over();
        assert_eq!(tracker.status_again(), None);
        // Cleared meanwhile: there is nothing to send again.
        view.status = None;
        tracker.sent(1, Pending::SavedStatus);
        tracker.reply(&mut view, &refused(json!({}))).unwrap();
        assert_eq!(tracker.status_again(), None);
        // Refused for good: dropped, and said even when nobody asked.
        view.status = crate::status::CustomStatus::new("Raiding", None, None).unwrap();
        tracker.sent(1, Pending::SavedStatus);
        let reply = json!({"re":1,"ok":false,"error":"invalid"});
        tracker.reply(&mut view, &reply).unwrap();
        assert!(view.status.is_none() && view.result.is_some());
    }

    #[test]
    fn permissions_are_offered_with_their_feature() {
        let mut server = ServerInfo::default();
        assert!(server.offers("voice.speak") && server.offers("member.kick"));
        for (key, feature) in [
            ("poll.create", "poll.create"),
            ("nickname.manage", "member.nickname"),
            ("invite.create", "invite"),
            (crate::webhook::MANAGE, crate::webhook::FEATURE),
            ("voice.record", "voice.record"),
            ("voice.priority", "voice.priority"),
            ("voice.whisper", "voice.whisper"),
        ] {
            assert!(!server.offers(key), "{key}");
            server.features = vec![feature.into()];
            assert!(server.offers(key), "{key}");
        }
    }

    #[test]
    fn category_pictures_stay_on_their_path() {
        for good in ["/api/category-icons/abc", "/api/category-icons/a_b-1?v=3"] {
            assert_eq!(category_image(&json!(good)).as_deref(), Some(good));
        }
        for bad in [
            json!("https://evil.example/api/category-icons/a"),
            json!("/api/category-icons/../attachments/x"),
            json!("/api/category-icons/a?v=1&token=x"),
            json!("/api/category-icons/a?v="),
            json!("/api/category-icons/"),
            json!("/api/emojis/a"),
            json!(7),
        ] {
            assert_eq!(category_image(&bad), None, "{bad}");
        }
        let images = category_images(&json!([{"id":"c1","image":"/api/category-icons/c1?v=2"},
            {"id":"c2","image":null},{"id":"c3","image":"//evil"},{"image":"/api/category-icons/x"}]));
        assert_eq!(images.len(), 1);
        assert_eq!(images["c1"], "/api/category-icons/c1?v=2");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_says_when_it_was_added() {
        let device = OwnDevice {
            device_id: "a".into(),
            created_at: 1_797_000_000_000,
            current: false,
        };
        assert!(device.added().contains("2026"), "{}", device.added());
    }

    #[test]
    fn roles_are_read_leniently_and_sorted() {
        let list = roles(&json!([
            {"id":"admin","name":"Admin","colour":"#FF0000","position":9,"permissions":["*"],"mentionable":false,"hoist":true},
            {"id":"everyone","name":"everyone","colour":null,"position":0,"permissions":["text.send"]},
            {"id":"mods","name":"Mods\u{202E}\n","colour":"red","position":3,"permissions":["member.kick", 5],"mentionable":true,"hoist":"yes"},
            {"id":"mods","name":"dup","position":4},
            {"name":"no id","position":1},
            {"id":"bad\nid","position":1},
            "junk"
        ]));
        assert_eq!(
            list.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["everyone", "mods", "admin"]
        );
        assert_eq!(list[2].colour.as_deref(), Some("#ff0000"));
        assert_eq!(list[1].name, "Mods ");
        assert_eq!(list[1].colour, None);
        assert_eq!(list[1].permissions, ["member.kick"]);
        assert!(list[1].mentionable && !list[1].hoist && list[2].hoist);
    }

    #[test]
    fn name_colours_and_hoisting_follow_the_highest_role() {
        let mut c = Community {
            roles: roles(&json!([
                {"id":"everyone","position":0,"colour":"#111111"},
                {"id":"a","position":1,"colour":"#aaaaaa","hoist":true},
                {"id":"b","position":2},
                {"id":"admin","position":3,"colour":"#ff0000","hoist":true}
            ])),
            ..Default::default()
        };
        let ids = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            c.name_colour(&ids(&["a", "b"]), false).as_deref(),
            Some("#aaaaaa")
        );
        assert_eq!(
            c.name_colour(&ids(&["a"]), true).as_deref(),
            Some("#ff0000")
        );
        assert_eq!(c.name_colour(&[], false), None);
        c.server.name_colour = Some("#123456".into());
        assert_eq!(
            c.name_colour(&ids(&["b"]), false).as_deref(),
            Some("#123456")
        );
        assert_eq!(c.hoisted(&ids(&["a", "b"]), false).unwrap().id, "a");
        assert_eq!(c.hoisted(&ids(&["b"]), false), None);
    }

    fn reply(t: &mut Tracker, view: &mut Community, id: u64, body: Value) -> Option<Follow> {
        let mut body = body;
        body["re"] = id.into();
        t.reply(view, &body)
    }

    #[test]
    fn member_list_pages_and_follows_changes() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        let (record, pending) = t.prepare(&mut view, Request::ListMembers).unwrap();
        assert_eq!(record, json!({"op":"member.list"}));
        // One listing at a time.
        assert!(t.prepare(&mut view, Request::ListMembers).is_none());
        t.sent(2, pending);
        let mut relist = false;
        // A change during the fetch is applied over it.
        t.event(&mut view, &json!({"event":"member.known","member":{"userId":9,"name":"Late","roleIds":[],"lastSeen":null}}), &mut relist);
        let next = reply(
            &mut t,
            &mut view,
            2,
            json!({"ok":true,"more":true,"members":[
                {"userId":5,"name":"Sam","roleIds":["mods"],"lastSeen":1000},
                {"userId":7,"name":"Bad\u{7}","roleIds":[1,"a"],"lastSeen":"x"},
                {"userId":0,"name":"zero"}, {"name":"none"}
            ]}),
        );
        let Some(Follow::Send(record, pending)) = next else {
            panic!("{next:?}")
        };
        assert_eq!(record, json!({"op":"member.list","after":7}));
        t.sent(3, pending);
        assert_eq!(
            reply(
                &mut t,
                &mut view,
                3,
                json!({"ok":true,"more":true,"members":[]})
            ),
            Some(Follow::Nothing)
        );
        let known = view.known.clone().unwrap();
        assert_eq!(
            known.iter().map(|m| m.user_id).collect::<Vec<_>>(),
            [5, 7, 9]
        );
        assert_eq!(
            (
                known[1].name.as_str(),
                known[1].role_ids.clone(),
                known[1].last_seen
            ),
            ("Bad", vec!["a".to_string()], None)
        );
        assert!(!view.listing);
        assert!(t.event(
            &mut view,
            &json!({"event":"member.forgotten","userId":5}),
            &mut relist
        ));
        assert_eq!(view.known.as_ref().unwrap().len(), 2);
        t.event(&mut view, &json!({"event":"member.refresh"}), &mut relist);
        assert!(relist);
    }

    #[test]
    fn a_connection_lists_everyone_the_server_knows() {
        let hello = |features: Value| {
            json!({"server":{"id":"s","name":"Home","version":"1.8.0"},
                "features":features,"roles":[],"emojis":[]})
        };
        // One that doesn't list the feature isn't asked.
        let mut t = Tracker::default();
        let mut view = Community::default();
        t.hello(&mut view, &hello(json!(["member.leave"])));
        assert!(t.opening(&mut view).is_none());
        let mut relist = false;
        let known = |id: u64, name: &str| {
            json!({"event":"member.known",
                "member":{"userId":id,"name":name,"roleIds":[],"lastSeen":null}})
        };
        t.event(&mut view, &known(9, "Late"), &mut relist);
        t.event(&mut view, &json!({"event":"member.refresh"}), &mut relist);
        assert!(!relist);

        // Each connection starts afresh and asks.
        for _ in 0..2 {
            let mut t = Tracker::default();
            let mut view = Community::default();
            t.hello(&mut view, &hello(json!(["members.list"])));
            let (record, pending) = t.opening(&mut view).unwrap();
            assert_eq!(record, json!({"op":"member.list"}));
            assert!(view.listing);
            t.sent(1, pending);
            // Someone new, and someone who leaves, before the list is in.
            t.event(&mut view, &known(9, "Late"), &mut relist);
            assert_eq!((view.known.as_ref(), relist), (None, false));
            let sam = crate::session::Member {
                id: 5,
                username: "Sam".into(),
                ..Default::default()
            };
            let list = json!({"ok":true,"more":false,"members":[
                {"userId":5,"name":"Sam","roleIds":[],"lastSeen":1000},
                {"userId":7,"name":"Ana","roleIds":["mods"],"lastSeen":2000}]});
            reply(&mut t, &mut view, 1, list);
            let ids: Vec<_> = (view.known.iter().flatten())
                .map(|m| (m.user_id, m.last_seen))
                .collect();
            assert_eq!(ids, [(5, Some(1000)), (7, Some(2000)), (9, None)]);
            t.presence(&mut view, &[sam], &[], 3000);
            assert_eq!(view.known.as_ref().unwrap()[0].last_seen, Some(3000));
        }
    }

    #[test]
    fn a_change_asks_again_for_a_member_list_that_was_refused() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        view.server.features = vec!["members.list".into()];
        let (_, p) = t.opening(&mut view).unwrap();
        t.sent(1, p);
        reply(
            &mut t,
            &mut view,
            1,
            json!({"ok":false,"error":"unavailable"}),
        );
        assert!(view.known.is_none() && !view.listing);
        let ana = json!({"event":"member.known","member":{"userId":7,"name":"Ana","roleIds":[],"lastSeen":null}});
        let mut relist = false;
        t.event(&mut view, &ana, &mut relist);
        assert!(relist);
        // Once: the change is kept with the list on its way.
        let (_, p) = t.prepare(&mut view, Request::ListMembers).unwrap();
        t.sent(2, p);
        relist = false;
        t.event(&mut view, &ana, &mut relist);
        assert!(!relist);
        reply(
            &mut t,
            &mut view,
            2,
            json!({"ok":true,"more":false,"members":[]}),
        );
        assert_eq!(view.known.unwrap()[0].name, "Ana");
    }

    #[test]
    fn the_icon_follows_the_server() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        let mut relist = false;
        let server = |icon: Value| json!({"id":"s","name":"Home","version":"1.10.0","icon":icon});
        let first = json!("/api/server-icon?v=1");
        t.hello(
            &mut view,
            &json!({"server":server(first),"features":["server.icon"]}),
        );
        assert_eq!(view.server.icon.as_deref(), Some("/api/server-icon?v=1"));
        let mut told = |server: Value| {
            assert!(t.event(
                &mut view,
                &json!({"event":"server","server":server}),
                &mut relist
            ));
            assert!(view.server.has("server.icon") && view.server.name == "Home");
            view.server.icon.clone()
        };
        let second = "/api/server-icon?v=2";
        assert_eq!(told(server(json!(second))).as_deref(), Some(second));
        // One that leads elsewhere is as good as none.
        assert_eq!(told(server(json!("https://evil.example/a.png"))), None);
        assert_eq!(told(server(json!(second))).as_deref(), Some(second));
        assert_eq!(told(server(Value::Null)), None);
        // A server from before says nothing of it.
        told(server(json!(second)));
        assert_eq!(
            told(json!({"id":"s","name":"Home","version":"1.9.0"})),
            None
        );
    }

    #[test]
    fn the_public_address_follows_the_server() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        let mut relist = false;
        let at =
            |view: &Community| (view.server.address.as_ref()).map(|a| (a.host.clone(), a.port));
        t.hello(
            &mut view,
            &json!({"server":{"id":"s","name":"Home","version":"1.9.0",
                "address":{"host":"voice.example.com","port":9987}},"features":["server.address"]}),
        );
        assert_eq!(at(&view), Some(("voice.example.com".into(), 9987)));
        let mut told = |view: &mut Community, address: Value| {
            let mut server = json!({"id":"s","name":"Home","version":"1.9.0"});
            if !address.is_null() {
                server["address"] = address;
            }
            t.event(
                view,
                &json!({"event":"server","server":server}),
                &mut relist,
            )
        };
        assert!(told(&mut view, json!({"host":"2001:DB8::1","port":4000})));
        assert_eq!(at(&view), Some(("2001:db8::1".into(), 4000)));
        // A bad one is as good as none, and the rest is still read.
        told(&mut view, json!({"host":"not a host","port":4000}));
        assert_eq!((at(&view), view.server.name.as_str()), (None, "Home"));
        told(&mut view, json!({"host":"203.0.113.10","port":9987}));
        assert_eq!(at(&view), Some(("203.0.113.10".into(), 9987)));
        // Cleared by the owner.
        told(&mut view, Value::Null);
        assert_eq!(at(&view), None);
    }

    #[test]
    fn a_page_that_does_not_move_on_ends_the_listing() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        view.server.features = vec!["members.list".into()];
        let (_, p) = t.prepare(&mut view, Request::ListMembers).unwrap();
        t.sent(1, p);
        let Some(Follow::Send(_, p)) = reply(
            &mut t,
            &mut view,
            1,
            json!({"ok":true,"more":true,"members":[{"userId":8,"name":"a","roleIds":[]}]}),
        ) else {
            panic!()
        };
        t.sent(2, p);
        // The same last id again: stop rather than ask forever.
        assert_eq!(
            reply(
                &mut t,
                &mut view,
                2,
                json!({"ok":true,"more":true,"members":[{"userId":8,"name":"a","roleIds":[]}]})
            ),
            Some(Follow::Nothing)
        );
        assert_eq!(view.known.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn role_requests_are_checked_and_answered() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        let (record, p) = t
            .prepare(
                &mut view,
                Request::CreateRole(RoleDraft {
                    name: "  Mods\u{200B} ".into(),
                    colour: Some("#00FF00".into()),
                    permissions: vec!["member.kick".into()],
                    mentionable: true,
                    hoist: false,
                }),
            )
            .unwrap();
        assert_eq!(
            record,
            json!({"op":"role.create","name":"Mods","colour":"#00ff00","permissions":["member.kick"],"mentionable":true,"hoist":false})
        );
        t.sent(4, p);
        reply(
            &mut t,
            &mut view,
            4,
            json!({"ok":true,"role":{"id":"r1","name":"Mods","colour":"#00ff00","position":1,"permissions":["member.kick"],"mentionable":true,"hoist":false}}),
        );
        let (_, outcome) = view.result.clone().unwrap();
        assert!(outcome.ok && outcome.kind == Kind::CreateRole && outcome.role.is_some());
        assert_eq!(view.roles.len(), 1);
        for bad in [
            RoleDraft {
                name: " ".into(),
                ..Default::default()
            },
            RoleDraft {
                name: "x".repeat(33),
                ..Default::default()
            },
            RoleDraft {
                name: "a".into(),
                colour: Some("red".into()),
                ..Default::default()
            },
        ] {
            assert!(t.prepare(&mut view, Request::CreateRole(bad)).is_none());
            assert!(!view.result.as_ref().unwrap().1.ok);
        }
        let (record, p) = t
            .prepare(
                &mut view,
                Request::UpdateRole(
                    "r1".into(),
                    RoleChange {
                        colour: Some(None),
                        hoist: Some(true),
                        ..Default::default()
                    },
                ),
            )
            .unwrap();
        assert_eq!(
            record,
            json!({"op":"role.update","roleId":"r1","colour":null,"hoist":true})
        );
        t.sent(5, p);
        reply(
            &mut t,
            &mut view,
            5,
            json!({"ok":false,"error":"forbidden","message":"Mods is as high as your highest role or higher.\u{202E}"}),
        );
        let (_, outcome) = view.result.clone().unwrap();
        assert!(!outcome.ok);
        assert_eq!(
            outcome.message,
            "Mods is as high as your highest role or higher."
        );
        let (record, _) = t
            .prepare(&mut view, Request::MemberRoles(5, vec!["r1".into()]))
            .unwrap();
        assert_eq!(
            record,
            json!({"op":"member.roles","userId":5,"roleIds":["r1"]})
        );
        let (record, _) = t
            .prepare(
                &mut view,
                Request::ReorderRoles(vec!["a".into(), "b".into()]),
            )
            .unwrap();
        assert_eq!(record, json!({"op":"role.reorder","roleIds":["a","b"]}));
        let (record, _) = t.prepare(&mut view, Request::MemberAdmin(5, true)).unwrap();
        assert_eq!(record, json!({"op":"member.admin","userId":5,"admin":true}));
        let (record, _) = t
            .prepare(&mut view, Request::DeleteRole("r1".into()))
            .unwrap();
        assert_eq!(record, json!({"op":"role.delete","roleId":"r1"}));
    }

    #[test]
    fn bans_keys_leaving_and_devices() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        let (record, p) = t.prepare(&mut view, Request::ListBans).unwrap();
        assert_eq!(record, json!({"op":"bans.list"}));
        t.sent(1, p);
        reply(
            &mut t,
            &mut view,
            1,
            json!({"ok":true,"bans":[{"memberId":5,"username":"Sam","reason":"spam\nspam","bannedBy":"Ann","createdAt":7},{"memberId":"x"}]}),
        );
        assert_eq!(view.bans.as_ref().unwrap().len(), 1);
        assert_eq!(view.bans.as_ref().unwrap()[0].reason, "spam spam");
        let (record, _) = t.prepare(&mut view, Request::Unban(5)).unwrap();
        assert_eq!(record, json!({"op":"member.unban","userId":5}));
        assert!(
            t.prepare(
                &mut view,
                Request::RedeemKey(zeroize::Zeroizing::new(" ".into()))
            )
            .is_none()
        );
        let (record, _) = t
            .prepare(
                &mut view,
                Request::RedeemKey(zeroize::Zeroizing::new(" k ".into())),
            )
            .unwrap();
        assert_eq!(record, json!({"op":"key.redeem","key":"k"}));
        let (record, p) = t.prepare(&mut view, Request::Leave).unwrap();
        assert_eq!(record, json!({"op":"member.leave"}));
        t.sent(9, p);
        assert_eq!(
            reply(&mut t, &mut view, 9, json!({"ok":true})),
            Some(Follow::Left)
        );
        assert!(
            t.prepare(&mut view, Request::RemoveDevice("../x".into()))
                .is_none()
        );
        let (record, _) = t
            .prepare(
                &mut view,
                Request::RemoveDevice("AAAAAAAAAAAAAAAAAAAAAA".into()),
            )
            .unwrap();
        assert_eq!(
            record,
            json!({"op":"device.remove","deviceId":"AAAAAAAAAAAAAAAAAAAAAA"})
        );
        // An answer to something else is not ours.
        assert_eq!(t.reply(&mut view, &json!({"re":77,"ok":true})), None);
    }

    #[test]
    fn live_events_are_read_leniently() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        let mut relist = false;
        t.hello(&mut view, &json!({"server":{"id":"s","name":"Home\u{202E}","version":"1.1.0","nameColour":"#ABCDEF"},
            "features":["members.list",7,"member.leave"],"roles":[],"emojis":[{"id":"e1","name":"gg"},{"id":"e/2","name":"no"},{"id":"e3","name":"Bad"}]}));
        assert_eq!(
            (
                view.server.name.as_str(),
                view.server.name_colour.as_deref()
            ),
            ("Home", Some("#abcdef"))
        );
        assert!(view.server.has("member.leave") && !view.server.has("categories"));
        assert_eq!(
            view.emojis,
            vec![Emoji {
                id: "e1".into(),
                name: "gg".into()
            }]
        );
        t.event(&mut view, &json!({"event":"quality","members":[{"id":5,"ping":40,"loss":1.5},{"id":6,"ping":null,"loss":900},{"id":"x"}]}), &mut relist);
        assert_eq!(
            view.quality[&5],
            Quality {
                ping: Some(40),
                loss: Some(1.5)
            }
        );
        assert_eq!(
            view.quality[&6],
            Quality {
                ping: None,
                loss: Some(100.)
            }
        );
        assert_eq!(view.quality.len(), 2);
        t.event(
            &mut view,
            &json!({"event":"voice","voice":"stopped"}),
            &mut relist,
        );
        assert_eq!(view.service, Service::Stopped);
        t.event(
            &mut view,
            &json!({"event":"typing","channelId":"c","userId":5}),
            &mut relist,
        );
        t.event(
            &mut view,
            &json!({"event":"typing","channelId":"c","userId":5}),
            &mut relist,
        );
        assert_eq!(view.typing_in("c"), vec![5]);
        assert!(t.event(
            &mut view,
            &json!({"event":"message","message":{"channelId":"c","author":{"id":5}}}),
            &mut relist
        ));
        assert!(view.typing_in("c").is_empty());
        // Typing is sent at most every two seconds per channel.
        assert!(t.prepare(&mut view, Request::Typing("c".into())).is_some());
        assert!(t.prepare(&mut view, Request::Typing("c".into())).is_none());
        assert!(t.prepare(&mut view, Request::Typing("d".into())).is_some());
        t.prepare(
            &mut view,
            Request::AwayMessage(format!("  brb\u{202E} {}", "x".repeat(100))),
        );
        assert_eq!(view.away_message.chars().count(), AWAY_MAX);
        assert!(view.away_message.starts_with("brb "));
    }

    #[test]
    fn refreshing_client_info_is_quiet() {
        let mut t = Tracker::default();
        let mut view = Community::default();
        let (record, pending) = t.prepare(&mut view, Request::RefreshInfo(5)).unwrap();
        assert_eq!(record, json!({"op":"member.info","userId":5}));
        t.sent(3, pending);
        let body = json!({"ok":true,"info":{"id":5,"username":"Sam","connectedMs":4000}});
        assert_eq!(reply(&mut t, &mut view, 3, body), Some(Follow::Nothing));
        assert_eq!(view.info.as_ref().map(|i| i.connected_ms), Some(4000));
        assert!(view.info_at.is_some());
        // No outcome when it works, and none when it is refused either.
        assert!(view.result.is_none());
        let (_, pending) = t.prepare(&mut view, Request::RefreshInfo(5)).unwrap();
        t.sent(4, pending);
        let refused = json!({"ok":false,"error":"not_found"});
        assert_eq!(reply(&mut t, &mut view, 4, refused), Some(Follow::Nothing));
        assert!(view.result.is_none());
        assert_eq!(view.info.as_ref().map(|i| i.id), Some(5));
        // The first ask still says when it fails.
        let (_, pending) = t.prepare(&mut view, Request::Info(6)).unwrap();
        t.sent(5, pending);
        reply(
            &mut t,
            &mut view,
            5,
            json!({"ok":false,"error":"not_found"}),
        );
        assert!(view.result.as_ref().is_some_and(|(_, o)| !o.ok));
    }

    #[test]
    fn member_info_carries_their_stats() {
        let info = member_info(&json!({"id":5,"username":"Sam","admin":false,"channelId":"c","connectedMs":10,"idleMs":2,"ping":30,"devices":2,
            "stats":{"bytesSent":1,"bytesReceived":2,"rateSent":3.5,"rateReceived":"x","lossSent":250,"lossReceived":-1,"voiceBitrate":64000}})).unwrap();
        let s = info.stats.unwrap();
        assert_eq!(
            (
                s.rate_sent,
                s.rate_received,
                s.loss_sent,
                s.loss_received,
                s.voice_bitrate
            ),
            (3.5, 0., 100., 0., 64000)
        );
        assert_eq!(
            member_info(&json!({"id":5,"stats":null})).unwrap().stats,
            None
        );
        assert_eq!(member_info(&json!({"id":0})), None);
    }

    #[test]
    fn member_info_carries_their_version_and_system() {
        let read = |version: Value, os: Value| {
            let info = member_info(&json!({"id":5,"version":version,"os":os})).unwrap();
            (info.version, info.os)
        };
        assert_eq!(
            read(json!("1.13.0"), json!("Windows 11 24H2")),
            (Some("1.13.0".into()), Some("Windows 11 24H2".into()))
        );
        // An older app or server says nothing.
        let old = member_info(&json!({"id":5})).unwrap();
        assert_eq!((old.version, old.os), (None, None));
        assert_eq!(read(json!(7), json!(" \n ")), (None, None));
        assert_eq!(
            read(json!("9".repeat(500)), json!("é".repeat(500))),
            (Some("9".repeat(32)), Some("é".repeat(64)))
        );
        assert_eq!(
            read(json!("1.\u{0}2\u{202e}"), json!("Ubuntu\n24.04\u{7}")),
            (Some("1.2".into()), Some("Ubuntu 24.04".into()))
        );
    }
}
