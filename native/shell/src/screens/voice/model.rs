//! Voice mode's rules as plain functions, from 1.0.0's `ConnectionPane.tsx`,
//! `VoiceSidebar.tsx`, `menus.ts`, `channelList.ts`, `permissions.ts` and
//! `util.ts`, so they can be tested without a window.
use super::lines;
use invid_core::{
    community::{Community, MediaStats, MemberInfo, Quality, Role},
    moderation::Standing,
    session::{Member, View},
    sidebar::{Details, Row},
};
use std::collections::{HashMap, HashSet};

/// 1.0.0's `RETRY_LIMIT`: attempts before reconnecting gives up.
pub const RETRY_LIMIT: u8 = 15;

/// Two letters to stand for a server: the initials of its name, or the start
/// of its address (`serverInitials`).
pub fn server_initials(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let letters: String = if words.len() > 1 && !words[0].starts_with(|c: char| c.is_ascii_digit())
    {
        words[0]
            .chars()
            .take(1)
            .chain(words[1].chars().take(1))
            .collect()
    } else {
        words
            .first()
            .map_or("?".into(), |w| w.chars().take(2).collect())
    };
    letters.to_uppercase()
}

/// A size in bytes for people: "512 B", "8.3 KB", "120 MB" (`formatBytes`).
pub fn format_bytes(count: u64) -> String {
    if count < 1024 {
        return format!("{count} B");
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut value = count as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit < units.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if value >= 100. {
        format!("{} {}", value.round(), units[unit])
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

/// A length of time: "45s", "3m 05s", "2h 03m 05s" (`duration`).
pub fn duration(ms: u64) -> String {
    let total = ms / 1000;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// A packet loss, always to one decimal: "0.0%", "4.2%", "12.5%".
pub fn percent(value: f64) -> String {
    format!("{value:.1}%")
}

/// Client info's "Packet loss": "0.4% in · 0.0% out" from the person's own
/// figures. Without them, the one figure the server has for someone else,
/// the worse of the two. None outside a channel.
pub fn packet_loss(stats: Option<&MediaStats>, server: Option<f32>) -> Option<String> {
    match stats {
        Some(s) => Some(format!(
            "{} in · {} out",
            percent(s.loss_received),
            percent(s.loss_sent)
        )),
        None => server.map(|loss| percent(f64::from(loss))),
    }
}

/// Client info's rows about the person's app. `own` is this app's version
/// and operating system when it is about oneself, whatever the server
/// says; someone else's show only where the server gave them.
pub fn app_rows(info: &MemberInfo, own: Option<(&str, &str)>) -> Vec<(&'static str, String)> {
    let (version, os) = match own {
        Some((version, os)) => (Some(version), Some(os)),
        None => (info.version.as_deref(), info.os.as_deref()),
    };
    [("Version", version), ("Operating system", os)]
        .into_iter()
        .filter_map(|(label, value)| Some((label, value?.to_owned())))
        .collect()
}

/// A media clock: "0:07", "3:25", "1:02:03".
pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.).floor() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

// ---------------------------------------------------------------------------
// Connection states (ConnectionPane.tsx)

/// Amber is in progress or recoverable, red has ended, grey waits on the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Warn,
    Danger,
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ring {
    Spin,
    Breathe,
    Drain,
    Full,
}

/// Why a connection to the server on screen ended (1.0.0's `Ended`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// Reconnecting gave up, or the server refused with a message.
    GaveUp(String),
    Kicked(String),
    Banned(String),
    Replaced,
    /// The server presented another certificate; its fingerprint.
    Certificate([u8; 32]),
    /// Nobody confirmed the server's certificate here yet; its fingerprint.
    Untrusted([u8; 32]),
    /// The server says it is another one than the one saved.
    Identity,
    /// Its password is needed: it changed, one typed here was refused, or
    /// the invite that stood in for it no longer works.
    Password(Asked),
    /// This computer's keys for the server cannot be used.
    DeviceKeys(String),
}

/// Said where a server wants its password from someone an invite let in.
pub const INVITE_OVER: &str = "Your invite to this server no longer works. Enter the server's password, or ask for a new invite.";

/// The password saved for a server was refused.
pub const SAVED_OVER: &str =
    "The password saved on this computer no longer works. Enter the new one to connect.";

/// Why a server's password is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// Not entered since the app opened, and not saved here.
    Needed,
    /// The one saved here was refused. It stays saved until another is.
    Saved,
    Changed,
    Wrong,
    InviteOver,
}

/// A connection being made or won back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reconnect {
    pub attempt: u8,
    /// Dialling now rather than waiting.
    pub trying: bool,
    pub offline: bool,
    /// The server said it is restarting, with its message (may be empty).
    pub restarting: Option<String>,
    /// The voice channel to go back to.
    pub rejoin: Option<String>,
}

/// The phase of the connection to the server on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Reconnecting(Reconnect),
}

/// How a connection that isn't simply connected shows, in the pane and in
/// brief in the sidebar (`ConnectionView`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionView {
    pub tone: Tone,
    pub title: &'static str,
    pub icon: &'static str,
    pub badge: &'static str,
    pub status: String,
    pub busy: bool,
    pub ring: Ring,
    pub label: &'static str,
    pub text: &'static str,
    pub sub: String,
    pub dot: Option<&'static str>,
}

const BACK: &str = "Channels and people come back once you're reconnected.";

/// How many attempts there will be isn't said: a server that stays
/// connected is tried for as long as it takes.
fn attempts(r: &Reconnect) -> String {
    r.attempt.to_string()
}

/// What to show for the server on screen (`connectionView`): an ended
/// connection's reason, or the connection being made or won back. None when
/// connected, or idle.
pub fn connection_view(
    phase: Option<&Phase>,
    ended: Option<&Ended>,
    name: &str,
    address: &str,
) -> Option<ConnectionView> {
    let gone =
        |tone, title, icon, badge, status: String, label, text, sub: &str, dot| ConnectionView {
            tone,
            title,
            icon,
            badge,
            status,
            busy: false,
            ring: Ring::Full,
            label,
            text,
            sub: sub.into(),
            dot,
        };
    if let Some(ended) = ended {
        return Some(match ended {
            Ended::GaveUp(message) | Ended::DeviceKeys(message) => gone(
                Tone::Danger,
                "Couldn't reconnect",
                "error",
                "error",
                if message.is_empty() {
                    format!("Tried {RETRY_LIMIT} times without success")
                } else {
                    message.clone()
                },
                "Connection lost",
                BACK,
                "Connection lost",
                Some("Connection lost"),
            ),
            Ended::Kicked(_) => gone(
                Tone::Danger,
                "Kicked",
                "person_remove",
                "close",
                format!("You were kicked from {name}"),
                "Disconnected",
                "Connect again to see channels and people.",
                "Disconnected · kicked",
                None,
            ),
            Ended::Banned(_) => gone(
                Tone::Danger,
                "Banned",
                "block",
                "block",
                format!("You were banned from {name}"),
                "Banned",
                "You can't see this server's channels.",
                "Banned",
                None,
            ),
            Ended::Replaced => gone(
                Tone::Warn,
                "Connected elsewhere",
                "devices",
                "swap_horiz",
                "This device connected from another window".into(),
                "Disconnected",
                "Connect here to see channels and people.",
                "Disconnected · open in another window",
                None,
            ),
            Ended::Certificate(_) => gone(
                Tone::Danger,
                "Identity changed",
                "gpp_maybe",
                "warning",
                "This server's certificate changed".into(),
                "Disconnected",
                "Check the server's identity to connect again.",
                "Disconnected · certificate changed",
                None,
            ),
            Ended::Untrusted(_) => gone(
                Tone::Warn,
                "Not trusted yet",
                "gpp_maybe",
                "warning",
                format!("Check that {name} is the right server"),
                "Disconnected",
                "Check the server's fingerprint to connect.",
                "Disconnected · not trusted yet",
                None,
            ),
            Ended::Identity => gone(
                Tone::Danger,
                "Identity changed",
                "gpp_maybe",
                "warning",
                "This server's identity doesn't match the one saved".into(),
                "Disconnected",
                "It may be another server, or one saved at another address.",
                "Disconnected · identity changed",
                None,
            ),
            Ended::Password(asked) => gone(
                Tone::Warn,
                match asked {
                    Asked::InviteOver | Asked::Needed => "Password needed",
                    Asked::Changed | Asked::Wrong | Asked::Saved => "Password changed",
                },
                "password",
                "password",
                match asked {
                    Asked::Wrong => format!("{name} didn't accept that password"),
                    Asked::Changed => format!("{name} needs its new password"),
                    Asked::Saved => format!("{name} didn't accept the saved password"),
                    Asked::InviteOver | Asked::Needed => format!("{name} needs its password"),
                },
                "Disconnected",
                "Enter the password to connect again.",
                "Disconnected · password needed",
                None,
            ),
        });
    }
    match phase? {
        Phase::Connecting => Some(ConnectionView {
            tone: Tone::Warn,
            title: "Connecting",
            icon: "sync",
            badge: "sync",
            status: format!("Connecting to {name}…"),
            busy: true,
            ring: Ring::Spin,
            label: "Connecting",
            text: "Channels and people show once you're connected.",
            sub: format!("Connecting · {address}"),
            dot: Some("Connecting"),
        }),
        Phase::Reconnecting(r) if r.offline => Some(ConnectionView {
            tone: Tone::Idle,
            title: "No internet connection",
            icon: "wifi_off",
            badge: "wifi_off",
            status: "Waiting for your internet connection".into(),
            busy: false,
            ring: Ring::Breathe,
            label: "No internet",
            text: "Channels and people come back once you're online.",
            sub: "Waiting for internet".into(),
            dot: Some("Waiting for internet"),
        }),
        Phase::Reconnecting(r) if r.restarting.is_some() => Some(ConnectionView {
            tone: Tone::Warn,
            title: "Server restarting",
            icon: "restart_alt",
            badge: "restart_alt",
            status: format!("{name} is restarting"),
            busy: false,
            ring: Ring::Spin,
            label: "Server restarting",
            text: "Channels and people come back once the server is up.",
            sub: if r.attempt > 1 {
                format!("Reconnecting · attempt {}", attempts(r))
            } else {
                "Restarting · reconnecting automatically".into()
            },
            dot: Some("Reconnecting"),
        }),
        Phase::Reconnecting(r) => Some(ConnectionView {
            tone: Tone::Warn,
            title: "Server disconnected",
            icon: "wifi_off",
            badge: "wifi_off",
            status: if r.trying {
                format!("Reconnecting… attempt {}", attempts(r))
            } else {
                format!("Awaiting connect retry {}", attempts(r))
            },
            busy: r.trying,
            ring: if r.trying { Ring::Spin } else { Ring::Drain },
            label: "Reconnecting",
            text: BACK,
            sub: format!("Reconnecting · attempt {}", attempts(r)),
            dot: Some("Reconnecting"),
        }),
    }
}

/// The attempt line said after "… is restarting", once an attempt failed.
pub fn restart_attempt_line(r: &Reconnect) -> Option<String> {
    (r.restarting.is_some() && r.attempt > 1).then(|| {
        if r.trying {
            format!("Reconnecting… attempt {}", attempts(r))
        } else {
            format!("Awaiting connect retry {}", attempts(r))
        }
    })
}

/// Whether the countdown shows: not offline, and while restarting only
/// once an attempt failed.
pub fn counting(r: &Reconnect) -> bool {
    !r.offline && (r.restarting.is_none() || r.attempt > 1)
}

/// "Next try in 12s" or "Trying now" (`Countdown`).
pub fn countdown_text(trying: bool, seconds: Option<u64>) -> String {
    match seconds {
        Some(s) if !trying => format!("Next try in {s}s"),
        _ => "Trying now".into(),
    }
}

/// Whole seconds until a moment, rounded up (`useSecondsUntil`).
pub fn seconds_until(left: std::time::Duration) -> u64 {
    left.as_millis().div_ceil(1000) as u64
}

/// One tick per attempt: used, current or still to come (`Ticks`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Used,
    Current,
    Ahead,
}

pub fn ticks(attempt: u8) -> Vec<Tick> {
    (1..=RETRY_LIMIT)
        .map(|n| match n.cmp(&attempt) {
            std::cmp::Ordering::Less => Tick::Used,
            std::cmp::Ordering::Equal => Tick::Current,
            std::cmp::Ordering::Greater => Tick::Ahead,
        })
        .collect()
}

/// The pane's buttons and lines for a state (the body of `ConnectionPane`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneText {
    pub reason: Option<(&'static str, String)>,
    pub note: String,
    pub secondary: Option<PaneAction>,
    pub primary: Option<PaneAction>,
    /// Draw the attempt ticks, at this attempt (RETRY_LIMIT + 1 when spent).
    pub ticks: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneAction {
    Close,
    Cancel,
    Disconnect,
    TryAgain,
    ResetKeys,
    ConnectAgain,
    RemoveSaved,
    ConnectHere,
    Trust,
    Connect,
    TryNow,
    RetryNow,
}

impl PaneAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Close => "Close",
            Self::Cancel => "Cancel",
            Self::Disconnect => "Disconnect",
            Self::TryAgain => "Try again",
            Self::ResetKeys => "Reset keys for this server",
            Self::ConnectAgain => "Connect again",
            Self::RemoveSaved => "Remove bookmark",
            Self::ConnectHere => "Connect here",
            Self::Trust => "Trust and connect",
            Self::Connect => "Connect",
            Self::TryNow => "Try now",
            Self::RetryNow => "Retry now",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Close | Self::Cancel => "close",
            Self::Disconnect => "link_off",
            Self::TryAgain | Self::TryNow | Self::RetryNow => "refresh",
            Self::ResetKeys => "restart_alt",
            Self::ConnectAgain | Self::ConnectHere | Self::Connect => "link",
            Self::RemoveSaved => "bookmark_remove",
            Self::Trust => "verified_user",
        }
    }
}

pub fn pane_text(phase: Option<&Phase>, ended: Option<&Ended>, name: &str) -> PaneText {
    let mut t = PaneText::default();
    if let Some(ended) = ended {
        t.secondary = Some(PaneAction::Close);
        match ended {
            Ended::DeviceKeys(_) => {
                t.primary = Some(PaneAction::ResetKeys);
                t.note = "Resetting gives this computer a new device for this server and connects again.".into();
            }
            Ended::GaveUp(message) => {
                if message.is_empty() {
                    t.primary = Some(PaneAction::TryAgain);
                    t.note =
                        format!("{name} may be offline, or your internet connection may be down.");
                    t.ticks = Some(RETRY_LIMIT + 1);
                } else {
                    t.note = "You can close this and connect again later.".into();
                }
            }
            Ended::Kicked(reason) => {
                t.reason = (!reason.is_empty()).then(|| ("Reason", reason.clone()));
                t.note = "You can connect again. An admin may kick you again or ban you.".into();
                t.primary = Some(PaneAction::ConnectAgain);
            }
            Ended::Banned(reason) => {
                t.reason = (!reason.is_empty()).then(|| ("Reason", reason.clone()));
                t.note = "You can't connect to this server while the ban lasts. Ask its admins if you think this is a mistake.".into();
                t.primary = Some(PaneAction::RemoveSaved);
            }
            Ended::Replaced => {
                t.note = "Only one window on a device can be connected to a server, so this one was disconnected.".into();
                t.primary = Some(PaneAction::ConnectHere);
            }
            Ended::Certificate(_) => {
                t.note = "That happens when the server was reinstalled, and also when someone is intercepting the connection. Only trust it if the server's owner confirms this fingerprint.".into();
                t.primary = Some(PaneAction::Trust);
            }
            Ended::Untrusted(_) => {
                t.note = "Compare this fingerprint with the one the server's owner gave you before you trust it.".into();
                t.primary = Some(PaneAction::Trust);
            }
            Ended::Identity => {
                t.note = "Ask the server's owner whether it was moved or reinstalled. If it was, forget its identity in Manage bookmarks and connect again.".into();
                t.primary = Some(PaneAction::ConnectAgain);
            }
            Ended::Password(asked) => {
                t.note = match asked {
                    Asked::Needed => {
                        "Invid Desktop asks for it again after a restart, unless you save it on this computer."
                    }
                    Asked::Saved => SAVED_OVER,
                    Asked::Wrong => "Check the password with the server's owner and try again.",
                    Asked::Changed => {
                        "The password was changed while you were connected. Ask the server's owner for the new one."
                    }
                    Asked::InviteOver => INVITE_OVER,
                }
                .into();
                t.primary = Some(PaneAction::Connect);
            }
        }
        return t;
    }
    match phase {
        Some(Phase::Reconnecting(r)) => {
            t.secondary = Some(PaneAction::Disconnect);
            if r.offline {
                t.note = format!(
                    "Invid Desktop can't reach the internet, so it only tries {name} every 30 seconds. It reconnects as soon as your connection is back. Your mute and deafen stay as they were."
                );
                t.primary = Some(PaneAction::TryNow);
            } else if let Some(message) = &r.restarting {
                t.reason =
                    (!message.is_empty()).then(|| ("Message from the server", message.clone()));
                t.note = "You'll be reconnected automatically and put back in your channel.".into();
            } else {
                t.note = match &r.rejoin {
                    Some(channel) => {
                        format!("You'll rejoin {channel} as soon as the connection is back.")
                    }
                    None => "Your mute and deafen settings stay as they were.".into(),
                };
                t.primary = Some(PaneAction::RetryNow);
                // One that stays connected goes on past the last of them.
                t.ticks = (r.attempt <= RETRY_LIMIT).then_some(r.attempt);
            }
        }
        _ => {
            t.note =
                "Checking the server's identity and signing in with your Invid account.".into();
            t.secondary = Some(PaneAction::Cancel);
        }
    }
    t
}

/// A certificate fingerprint as 1.0.0 printed it: colon-separated hex pairs.
pub fn fingerprint(bytes: &[u8; 32]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

// ---------------------------------------------------------------------------
// The channel list (channelList.ts)

/// A channel as the sidebar needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub voice: bool,
    pub details: &'a Details,
    /// Voice: may connect. Text: may send.
    pub allowed: bool,
}

pub fn channel(row: &Row) -> Option<Channel<'_>> {
    match row {
        Row::Category { .. } => None,
        Row::Voice {
            id,
            name,
            details,
            can_connect,
            ..
        } => Some(Channel {
            id,
            name,
            voice: true,
            details,
            allowed: *can_connect,
        }),
        Row::Text {
            id,
            name,
            details,
            can_send,
        } => Some(Channel {
            id,
            name,
            voice: false,
            details,
            allowed: *can_send,
        }),
    }
}

pub fn find_channel<'a>(rows: &'a [Row], id: &str) -> Option<Channel<'a>> {
    rows.iter().filter_map(channel).find(|c| c.id == id)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group<'a> {
    pub text: Vec<Channel<'a>>,
    pub voice: Vec<Channel<'a>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CategoryGroup<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub icon: &'a str,
    pub group: Group<'a>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelList<'a> {
    pub loose: Group<'a>,
    pub categories: Vec<CategoryGroup<'a>>,
}

/// Sorts channels into the sidebar's groups, keeping their order within
/// each (`groupChannels`). The core lists categories in position order.
pub fn group_channels(rows: &[Row]) -> ChannelList<'_> {
    let categories: Vec<(&str, &str, &str)> = rows
        .iter()
        .filter_map(|r| match r {
            Row::Category { id, name, icon } => Some((id.as_str(), name.as_str(), icon.as_str())),
            _ => None,
        })
        .collect();
    let under = |category: Option<&str>| {
        let inside: Vec<Channel> = rows
            .iter()
            .filter_map(channel)
            .filter(|c| {
                let own = c
                    .details
                    .category
                    .as_deref()
                    .filter(|id| categories.iter().any(|k| k.0 == *id));
                own == category
            })
            .collect();
        Group {
            text: inside.iter().filter(|c| !c.voice).cloned().collect(),
            voice: inside.into_iter().filter(|c| c.voice).collect(),
        }
    };
    ChannelList {
        loose: under(None),
        categories: categories
            .iter()
            .map(|&(id, name, icon)| CategoryGroup {
                id,
                name,
                icon,
                group: under(Some(id)),
            })
            .collect(),
    }
}

/// The category icons the server takes (`CATEGORY_ICONS`); others draw as
/// a folder (`categoryIcon`).
pub fn category_icon(icon: &str) -> &str {
    if invid_core::sidebar::CATEGORY_ICONS
        .iter()
        .any(|(i, _)| *i == icon)
    {
        icon
    } else {
        "folder"
    }
}

/// The ids of a channel's group (same kind and category), in order.
pub fn group_of(rows: &[Row], id: &str) -> Vec<String> {
    let Some(moving) = find_channel(rows, id) else {
        return Vec::new();
    };
    // A category that is gone leaves its channels loose, as the list does.
    let home = |c: &Channel| -> Option<String> {
        c.details.category.clone().filter(|cat| {
            rows.iter()
                .any(|r| matches!(r, Row::Category { id, .. } if id == cat))
        })
    };
    rows.iter()
        .filter_map(channel)
        .filter(|c| c.voice == moving.voice && home(c) == home(&moving))
        .map(|c| c.id.to_owned())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Before,
    After,
}

/// A channel's block on screen while dragging: its edges, and the middle
/// of its own row.
#[derive(Clone, Debug, PartialEq)]
pub struct DropRow {
    pub id: String,
    pub top: f32,
    pub middle: f32,
    pub bottom: f32,
}

/// How far past the first or last row of its group a dragged channel still lands there.
pub const DROP_REACH: f32 = 18.;

/// Where a channel dragged to height `y` lands among the rows of its group
/// (`dropSlot`).
pub fn drop_slot(rows: &[DropRow], y: f32) -> Option<(String, Edge)> {
    let (first, last) = (rows.first()?, rows.last()?);
    if y < first.top - DROP_REACH || y > last.bottom + DROP_REACH {
        return None;
    }
    let Some(index) = rows.iter().position(|r| y < r.middle) else {
        return Some((last.id.clone(), Edge::After));
    };
    match index.checked_sub(1).map(|i| &rows[i]) {
        Some(above) if y <= above.bottom => Some((above.id.clone(), Edge::After)),
        _ => Some((rows[index].id.clone(), Edge::Before)),
    }
}

/// The row whose place a channel takes when dropped before or after
/// `target` in `group` (the core's `Destination::Row`), or None when nothing
/// would change.
pub fn drop_target(group: &[String], moving: &str, target: &str, edge: Edge) -> Option<String> {
    let from = group.iter().position(|id| id == moving)?;
    let mut rest: Vec<&String> = group.iter().filter(|id| *id != moving).collect();
    let at = rest.iter().position(|id| *id == target)? + usize::from(edge == Edge::After);
    rest.insert(at.min(rest.len()), &group[from]);
    let to = rest.iter().position(|id| *id == moving)?;
    (to != from).then(|| group[to].clone())
}

// ---------------------------------------------------------------------------
// Badges and people

/// A channel row's count: mentions in red, otherwise unread in grey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    Unread(usize),
    Mentions(usize),
}

impl Mark {
    pub fn text(&self) -> String {
        let n = |n: usize| {
            if n > 99 {
                "99+".to_string()
            } else {
                n.to_string()
            }
        };
        match self {
            Mark::None => String::new(),
            Mark::Unread(c) => n(*c),
            Mark::Mentions(c) => format!("@{}", n(*c)),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Mark::None => String::new(),
            Mark::Unread(c) => format!("{c} unread"),
            Mark::Mentions(1) => "1 mention".into(),
            Mark::Mentions(c) => format!("{c} mentions"),
        }
    }
}

/// Unread and mentions for a channel's row; a muted channel shows mentions
/// but no unread, and the channel on screen shows no unread (`marks`).
pub fn mark(unread: usize, mentions: usize, muted: bool, shown: bool) -> Mark {
    let unread = if shown || muted { 0 } else { unread };
    if mentions > 0 {
        Mark::Mentions(mentions)
    } else if unread > 0 {
        Mark::Unread(unread)
    } else {
        Mark::None
    }
}

/// The people not in a voice channel, and those in one this person can't
/// see, grouped as the sidebar lists them.
#[derive(Default)]
pub struct People<'a> {
    pub unseen: Vec<&'a Member>,
    /// Hoisted roles, highest first, with their people.
    pub hoisted: Vec<(&'a Role, Vec<&'a Member>)>,
    pub rest: Vec<&'a Member>,
}

pub fn people<'a>(members: &'a [Member], rows: &[Row], community: &'a Community) -> People<'a> {
    let visible = |id: &str| rows.iter().filter_map(channel).any(|c| c.id == id);
    let mut out = People::default();
    for m in members {
        match m.channel_id.as_deref() {
            Some(id) if !visible(id) => out.unseen.push(m),
            Some(_) => {}
            None => match roles_held(&community.roles, &m.roles, m.admin)
                .into_iter()
                .find(|r| r.hoist && r.id != "everyone")
            {
                Some(role) => match out.hoisted.iter_mut().find(|(r, _)| r.id == role.id) {
                    Some((_, list)) => list.push(m),
                    None => out.hoisted.push((role, vec![m])),
                },
                None => out.rest.push(m),
            },
        }
    }
    out.hoisted.sort_by_key(|h| std::cmp::Reverse(h.0.position));
    out
}

/// Whether `@word` (lower case) finds someone: by what they are called here
/// or by their account name, from its start or that of a word in it.
pub fn mention_matches(m: &Member, word: &str) -> bool {
    let starts = |name: &str| {
        let name = name.to_lowercase();
        name.starts_with(word) || name.split_whitespace().any(|w| w.starts_with(word))
    };
    starts(m.shown()) || starts(&m.username)
}

/// How a mention reads, in messages and in the message box: `@` and the
/// name shown for the person here, or the role's.
pub fn mention_text(view: &View, mention: &lines::Piece) -> Option<String> {
    use lines::Piece;
    let name = match mention {
        Piece::User(id) => view.name_of(*id).unwrap_or("unknown"),
        Piece::Role(id) => (view.community.roles.iter())
            .find(|r| &r.id == id)
            .map_or("unknown", |r| r.name.as_str()),
        Piece::Everyone => "everyone",
        Piece::Here => "here",
        _ => return None,
    };
    Some(format!("@{name}"))
}

/// The account name of someone the server knows, on it now or not.
pub fn account_name(view: &View, user: u64) -> Option<&str> {
    (view.members.iter())
        .find(|m| m.id == user)
        .map(|m| m.username.as_str())
        .or_else(|| {
            (view.community.known.iter().flatten())
                .find(|k| k.user_id == user)
                .map(|k| k.name.as_str())
        })
}

/// Someone in the `@` picker: "Captain (sam)" for a nickname, so people
/// called alike can be told apart.
pub fn mention_label(m: &Member) -> String {
    if m.nickname.is_some() {
        format!("{} ({})", m.shown(), m.username)
    } else {
        m.username.clone()
    }
}

/// Three bars, as a phone shows signal (`signalLevel`): None without figures.
pub fn signal_level(q: Option<&Quality>) -> Option<u8> {
    let q = q?;
    if q.ping.is_none() && q.loss.is_none() {
        return None;
    }
    let ping = q.ping.unwrap_or(0);
    let loss = q.loss.unwrap_or(0.);
    Some(if loss >= 5. || ping >= 250 {
        1
    } else if loss >= 1. || ping >= 120 {
        2
    } else {
        3
    })
}

/// "Ping 42 ms · 0.5% packet loss" (`qualityText`).
pub fn quality_text(q: &Quality) -> String {
    let mut parts = Vec::new();
    if let Some(p) = q.ping {
        parts.push(format!("Ping {p} ms"));
    }
    if let Some(l) = q.loss {
        parts.push(format!("{} packet loss", percent(f64::from(l))));
    }
    parts.join(" · ")
}

/// This device's own connection while in voice: the engine's round trip
/// and packet loss, refreshed every second, else the server's `quality`
/// figures for this person (every 5 seconds). Loss is the worse of sending
/// and receiving over the last second, to one decimal: [`Unstable`] waits by
/// itself, and over ten seconds one short burst would pass for a poor
/// connection.
pub fn own_quality(view: &View) -> Option<Quality> {
    view.voice.channel.as_ref()?;
    let server = view.community.quality.get(&view.board.standing.me);
    let ping = view.voice.rtt_ms.or(server.and_then(|q| q.ping));
    let loss = (view.community.loss_now)
        .map(|l| l as f32)
        .or(server.and_then(|q| q.loss))
        .map(|l| (l * 10.).round() / 10.);
    (ping.is_some() || loss.is_some()).then_some(Quality { ping, loss })
}

/// How long the connection must be poor before the voice bar says
/// "Unstable connection", and fair or better before it stops.
pub const UNSTABLE_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether the voice bar says "Unstable connection": once this device's
/// connection has been poor (one bar of [`signal_level`]) for
/// [`UNSTABLE_AFTER`] running, until it has been fair or better as long.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Unstable {
    shown: bool,
    /// Since when the figures have said the other thing.
    turning: Option<std::time::Instant>,
    /// The figures last seen, for the tooltip.
    pub last: Option<Quality>,
}

impl Unstable {
    /// Takes the figures at `now` (`None` outside voice or before any) and
    /// returns whether the notice shows.
    pub fn observe(&mut self, q: Option<Quality>, now: std::time::Instant) -> bool {
        let poor = signal_level(q.as_ref()) == Some(1);
        if q.is_none() {
            // Out of voice: nothing to say, at once.
            self.shown = false;
            self.turning = None;
        } else if poor == self.shown {
            self.turning = None;
        } else {
            let since = *self.turning.get_or_insert(now);
            if now.duration_since(since) >= UNSTABLE_AFTER {
                self.shown = poor;
                self.turning = None;
            }
        }
        self.last = q;
        self.shown
    }

    pub fn shown(&self) -> bool {
        self.shown
    }
}

/// The voice bar's notice tooltip: "Ping 310 ms · 7.0% packet loss. Voice
/// and screen shares may break up."
pub fn unstable_text(q: &Quality) -> String {
    let figures = quality_text(q);
    if figures.is_empty() {
        "Voice and screen shares may break up.".into()
    } else {
        format!("{figures}. Voice and screen shares may break up.")
    }
}

pub fn signal_label(q: &Quality) -> Option<String> {
    let level = signal_level(Some(q))?;
    Some(format!(
        "Connection {}: {}",
        ["", "poor", "fair", "good"][level as usize],
        quality_text(q)
    ))
}

/// What a person's row says to a screen reader (`MemberRow`'s status).
pub fn member_status(
    m: &Member,
    elsewhere: bool,
    timed_out: bool,
    speaking: bool,
    whispering: bool,
) -> String {
    let parts: Vec<&str> = [
        (elsewhere, "in voice on your other device, not this one"),
        (m.away, "away"),
        (timed_out, "timed out"),
        (m.server_muted, "muted by an admin"),
        (m.deafened, "deafened"),
        (m.muted && !m.deafened, "muted"),
        (m.recording, "recording"),
        (m.priority, "priority speaker"),
        (speaking, "talking"),
        (whispering, "whispering to you"),
    ]
    .into_iter()
    .filter_map(|(on, s)| on.then_some(s))
    .collect();
    if parts.is_empty() {
        m.shown().to_owned()
    } else {
        format!("{}, {}", m.shown(), parts.join(", "))
    }
}

// ---------------------------------------------------------------------------
// Permissions (permissions.ts)

/// Whether joining `channel` must ask for its password first: the server
/// has channel passwords, the channel has one, and the person neither
/// manages channels nor is in it already (on any device). The server
/// decides in the end; a refusal opens the prompt anyway.
pub fn needs_password(view: &View, channel: &str) -> bool {
    let locked = view.channels.iter().any(|row| {
        matches!(row, Row::Voice { id, details, .. } if id == channel && details.has_password)
    });
    let me = view.board.standing.me;
    let inside = view.voice.channel.as_deref() == Some(channel)
        || (view.members.iter()).any(|m| m.id == me && m.channel_id.as_deref() == Some(channel));
    view.community.server.has("channel.password")
        && locked
        && !inside
        && !has(&view.board.standing, "channel.manage")
}

pub fn has(standing: &Standing, key: &str) -> bool {
    standing.permissions.iter().any(|k| k == "*" || k == key)
}

pub fn is_admin(standing: &Standing) -> bool {
    standing.admin || has(standing, "*")
}

fn position(standing: &Standing, roles: &[String], admin: bool) -> i64 {
    standing
        .positions
        .iter()
        .filter(|(id, _)| id != "everyone" && (roles.contains(id) || (admin && id == "admin")))
        .map(|(_, p)| *p)
        .max()
        .unwrap_or(0)
}

/// Whether this person ranks above `target` (`outranks`).
pub fn outranks(standing: &Standing, target: u64, roles: &[String], admin: bool) -> bool {
    if target == standing.me {
        return false;
    }
    is_admin(standing)
        || position(standing, roles, admin) < position(standing, &standing.roles, standing.admin)
}

// ---------------------------------------------------------------------------
// Menus (menus.ts)

#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry<A> {
    Item {
        action: A,
        icon: &'static str,
        label: String,
        danger: bool,
        disabled: bool,
        hint: Option<String>,
    },
    Rule,
}

fn item<A>(action: A, icon: &'static str, label: impl Into<String>) -> MenuEntry<A> {
    MenuEntry::Item {
        action,
        icon,
        label: label.into(),
        danger: false,
        disabled: false,
        hint: None,
    }
}

fn danger<A>(action: A, icon: &'static str, label: &str) -> MenuEntry<A> {
    MenuEntry::Item {
        action,
        icon,
        label: label.into(),
        danger: true,
        disabled: false,
        hint: None,
    }
}

/// Drops rules at either end and doubled rules, as `openMenu` did with
/// its `false` entries.
pub fn tidy<A>(entries: Vec<MenuEntry<A>>) -> Vec<MenuEntry<A>> {
    let mut out: Vec<MenuEntry<A>> = Vec::with_capacity(entries.len());
    for e in entries {
        if matches!(e, MenuEntry::Rule) && matches!(out.last(), None | Some(MenuEntry::Rule)) {
            continue;
        }
        out.push(e);
    }
    while matches!(out.last(), Some(MenuEntry::Rule)) {
        out.pop();
    }
    out
}

/// "after 15 min": how long idle before the AFK channel, in Channel info.
pub fn afk_after(minutes: u32) -> String {
    match minutes {
        60 => "after 1 hour".into(),
        m if m > 60 && m % 60 == 0 => format!("after {} hours", m / 60),
        m => format!("after {m} min"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelAction {
    MarkRead,
    Mute,
    Leave,
    Join,
    Files,
    Invite,
    Notifications,
    Edit,
    Permissions,
    MakeDefault,
    MakeAfk,
    StopAfk,
    Delete,
}

pub struct ChannelMenu {
    pub voice: bool,
    pub mine: bool,
    pub may_join: bool,
    pub service_running: bool,
    pub manage: bool,
    pub is_default: bool,
    /// The server has an AFK channel to offer (`channel.afk`).
    pub afk_feature: bool,
    /// This is the server's AFK channel.
    pub is_afk: bool,
    pub has_password: bool,
    /// This person may make invites to it (`invite.create`).
    pub invite: bool,
    /// It has unread messages or mentions.
    pub unread: bool,
    /// Muted on this computer: no notifications and no unread count.
    pub muted: bool,
}

pub fn channel_menu(c: &ChannelMenu) -> Vec<MenuEntry<ChannelAction>> {
    // First, as Discord has it; greyed with nothing to mark.
    let mut out = vec![
        MenuEntry::Item {
            action: ChannelAction::MarkRead,
            icon: "mark_chat_read",
            label: "Mark as read".into(),
            danger: false,
            disabled: !c.unread,
            hint: None,
        },
        if c.muted {
            item(
                ChannelAction::Mute,
                "notifications_active",
                "Unmute channel",
            )
        } else {
            item(ChannelAction::Mute, "notifications_off", "Mute channel")
        },
        MenuEntry::Rule,
    ];
    if c.voice {
        if c.mine {
            out.push(item(ChannelAction::Leave, "logout", "Leave channel"));
        } else {
            out.push(MenuEntry::Item {
                action: ChannelAction::Join,
                icon: if c.may_join { "volume_up" } else { "lock" },
                label: "Join channel".into(),
                danger: false,
                disabled: !c.service_running || !c.may_join,
                hint: None,
            });
        }
    }
    if c.invite {
        out.push(item(ChannelAction::Invite, "person_add", "Invite people…"));
    }
    out.push(item(ChannelAction::Files, "folder", "Files"));
    out.push(item(
        ChannelAction::Notifications,
        "notifications",
        "Notification settings…",
    ));
    out.push(MenuEntry::Rule);
    if c.manage {
        out.push(item(ChannelAction::Edit, "edit", "Edit channel"));
        out.push(item(ChannelAction::Permissions, "lock", "Permissions"));
        if c.voice && !c.is_default {
            out.push(MenuEntry::Item {
                action: ChannelAction::MakeDefault,
                icon: "star",
                label: "Make default channel".into(),
                danger: false,
                disabled: c.is_afk,
                hint: c.is_afk.then(|| "AFK channel".into()),
            });
        }
        if c.voice && c.afk_feature {
            if c.is_afk {
                out.push(item(
                    ChannelAction::StopAfk,
                    "bedtime",
                    "Stop using as AFK channel",
                ));
            } else {
                // The server refuses the default channel and a channel with
                // a password; say which instead of hiding it.
                let why = if c.is_default {
                    Some("Default channel")
                } else if c.has_password {
                    Some("Has a password")
                } else {
                    None
                };
                out.push(MenuEntry::Item {
                    action: ChannelAction::MakeAfk,
                    icon: "bedtime",
                    label: "Make AFK channel".into(),
                    danger: false,
                    disabled: why.is_some(),
                    hint: why.map(Into::into),
                });
            }
        }
        if !c.is_default {
            out.push(danger(ChannelAction::Delete, "delete", "Delete channel"));
        }
    }
    tidy(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CategoryAction {
    Edit,
    Delete,
}

pub fn category_menu() -> Vec<MenuEntry<CategoryAction>> {
    vec![
        item(CategoryAction::Edit, "edit", "Edit category"),
        danger(CategoryAction::Delete, "delete", "Delete category"),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberAction {
    Info,
    Profile,
    MuteForMe,
    UnmuteForMe,
    Volume,
    Poke,
    SetAway,
    ComeBack,
    Nickname,
    Status,
    MoveHere,
    RemoveFromChannel,
    ServerMute,
    Timeout,
    Roles,
    Kick,
    Ban,
}

/// What the person's menu knows about them and about this person.
pub struct MemberMenu<'a> {
    pub standing: &'a Standing,
    pub target: u64,
    pub roles: &'a [String],
    pub admin: bool,
    pub offline: bool,
    pub muted_for_me: bool,
    pub away_now: bool,
    pub server_muted: bool,
    pub target_channel: Option<&'a str>,
    pub my_channel: Option<&'a str>,
    /// Until when they are timed out, as words, when they are now.
    pub timed_out_until: Option<String>,
    /// The server has nicknames.
    pub nicknames: bool,
    /// Whether one has a custom status now; None on a server without them.
    pub status: Option<bool>,
}

pub fn member_menu(m: &MemberMenu) -> Vec<MenuEntry<MemberAction>> {
    let s = m.standing;
    let me = m.target == s.me;
    let over = outranks(s, m.target, m.roles, m.admin);
    let role_manager = has(s, "role.manage") && (over || (me && is_admin(s)));
    let mut out = Vec::new();
    if !m.offline {
        out.push(item(MemberAction::Info, "info", "Client info"));
    }
    out.push(item(MemberAction::Profile, "person", "View profile"));
    if !me {
        out.push(if m.muted_for_me {
            item(MemberAction::UnmuteForMe, "volume_up", "Unmute for me")
        } else {
            item(MemberAction::MuteForMe, "volume_off", "Mute for me")
        });
        out.push(item(MemberAction::Volume, "tune", "Volume"));
        if !m.offline && has(s, "member.poke") {
            out.push(item(MemberAction::Poke, "notifications_active", "Poke…"));
        }
    } else {
        out.push(if m.away_now {
            item(MemberAction::ComeBack, "schedule", "Come back")
        } else {
            item(MemberAction::SetAway, "schedule", "Set away")
        });
        if let Some(set) = m.status {
            out.push(item(
                MemberAction::Status,
                "mood",
                super::status::menu_label(set),
            ));
        }
    }
    if m.nicknames && (me || over && has(s, "nickname.manage")) {
        out.push(item(MemberAction::Nickname, "edit", "Change nickname…"));
    }
    out.push(MenuEntry::Rule);
    let can_move = has(s, "member.move");
    if !me
        && !m.offline
        && over
        && can_move
        && m.my_channel.is_some()
        && m.target_channel != m.my_channel
    {
        out.push(item(
            MemberAction::MoveHere,
            "swap_horiz",
            "Move to my channel",
        ));
    }
    if !me && over && can_move && m.target_channel.is_some() {
        out.push(item(
            MemberAction::RemoveFromChannel,
            "logout",
            "Remove from channel",
        ));
    }
    if !m.offline && (over || (me && is_admin(s))) && has(s, "member.mute") {
        out.push(item(
            MemberAction::ServerMute,
            "mic",
            if m.server_muted {
                "Remove server mute"
            } else {
                "Server mute"
            },
        ));
    }
    if !me && over && has(s, "member.mute") {
        out.push(item(
            MemberAction::Timeout,
            "timer",
            match &m.timed_out_until {
                Some(until) => format!("Time out (until {until})…"),
                None => "Time out…".into(),
            },
        ));
    }
    if role_manager {
        out.push(item(MemberAction::Roles, "shield", "Roles…"));
    }
    out.push(MenuEntry::Rule);
    if !me && !m.offline && over && has(s, "member.kick") {
        out.push(danger(MemberAction::Kick, "person_remove", "Kick"));
    }
    if !me && over && has(s, "member.ban") {
        out.push(danger(MemberAction::Ban, "block", "Ban"));
    }
    tidy(out)
}

/// Time-out lengths offered on a person's menu, in minutes.
pub const TIMEOUTS: [(&str, u32); 4] = [
    ("5 minutes", 5),
    ("1 hour", 60),
    ("1 day", 1440),
    ("1 week", 10080),
];

/// A custom time-out from its field: whole minutes from 1 to a week.
pub fn timeout_minutes(value: &str) -> Result<u32, &'static str> {
    match value.trim().parse::<u32>() {
        Ok(m) if (1..=10080).contains(&m) => Ok(m),
        _ => Err("Enter a whole number of minutes from 1 to 10080 (a week)."),
    }
}

// ---------------------------------------------------------------------------
// The voice bar (VoiceBar.tsx)

/// What the voice bar's name says.
#[allow(clippy::too_many_arguments)]
pub fn voice_bar_where(
    lost: bool,
    phase: Option<&Phase>,
    voice_off: bool,
    channel: Option<&str>,
    elsewhere: bool,
) -> String {
    if lost {
        return "Connection lost".into();
    }
    match phase {
        Some(Phase::Reconnecting(r)) => {
            return if r.offline {
                "No internet"
            } else if r.restarting.is_some() && r.attempt == 1 {
                "Restarting…"
            } else {
                "Reconnecting…"
            }
            .into();
        }
        Some(Phase::Connecting) => return "Connecting…".into(),
        None => {}
    }
    if voice_off {
        "Voice is offline".into()
    } else if let Some(c) = channel {
        c.into()
    } else if elsewhere {
        "Voice is on your other device".into()
    } else {
        "Not in a channel".into()
    }
}

/// How this person's voice is (`voiceStatusLabel`): "Securing voice…"
/// until the core says the group key is confirmed, then "Voice connected".
pub fn voice_status_label(v: &invid_core::voice::Voice) -> String {
    if v.channel.is_none() {
        "Not connected"
    } else if v.joining {
        "Connecting voice"
    } else if !v.secured {
        "Securing voice…"
    } else {
        "Voice connected"
    }
    .into()
}

/// Where the header says what joining voice leaves on another server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaves {
    /// Beside the button.
    Beside,
    /// Under the channel's name, in the topic's place.
    Under,
    /// In the button's tooltip only, which always has it.
    Tip,
}

/// What of the chat's header has room, by how much there is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderFit {
    pub leaves: Leaves,
    pub topic: bool,
    /// The search box, rather than a button that opens it.
    pub search: bool,
    /// The words on Leave voice or Join voice, and of voice's state.
    pub voice_words: bool,
    /// Members and Channel info as buttons, rather than in the menu.
    pub panels: bool,
}

/// What the header holds besides the channel's name.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeaderHas {
    pub members: bool,
    /// Leave voice or Join voice.
    pub voice: bool,
    /// How many letters say how voice is, before Leave voice.
    pub status: usize,
    /// How many letters say what joining leaves.
    pub leaves: usize,
}

impl HeaderFit {
    /// The least the channel's icon and name are given while anything can
    /// still make room for them.
    const NAME: f32 = 96.;
    /// The least worth a second line of words under the name.
    const LINE: f32 = 116.;

    /// `width` is the header's, in 100% pixels. In order: the line on what
    /// joining leaves goes under the name, the topic goes, the search box
    /// and then the voice button shrink to their icons, and at last Members
    /// and Channel info go into the menu.
    pub fn of(width: f32, has: HeaderHas) -> Self {
        // Whichever step: the padding, and the gaps between the parts.
        let room = |search: f32, words: bool, leaves: bool, panels: bool| {
            let letters = |n: usize| 6.5 * n as f32;
            let status = match (has.status, words) {
                (0, _) => 0.,
                (_, false) => 8. + 10.,
                (n, true) => 8. + 6. + letters(n) + 10.,
            };
            let voice = match has.voice {
                true => 12. + 13. + status + if words { 122. } else { 38. },
                false => 0.,
            };
            let leaves = match has.leaves {
                n if n > 0 && leaves => letters(n).min(300.) + 10.,
                _ => 0.,
            };
            let panels = match (panels, has.members) {
                (false, _) => 0.,
                (true, false) => 30.,
                (true, true) => 60.,
            };
            width - 36. - 12. - (search + 6.) - panels - 32. - voice - leaves
        };
        const BOX: f32 = 140.;
        const ICON: f32 = 28.;
        let all = Self {
            leaves: Leaves::Beside,
            topic: true,
            search: true,
            voice_words: true,
            panels: true,
        };
        if room(BOX, true, true, true) >= Self::LINE {
            return all;
        }
        let under = |room: f32| {
            if has.leaves > 0 && room >= Self::LINE {
                Leaves::Under
            } else {
                Leaves::Tip
            }
        };
        let boxed = room(BOX, true, false, true);
        if boxed >= Self::NAME {
            return Self {
                leaves: under(boxed),
                topic: boxed >= Self::LINE,
                ..all
            };
        }
        for (voice_words, panels) in [(true, true), (false, true), (false, false)] {
            let left = room(ICON, voice_words, false, panels);
            if left >= Self::NAME || !panels {
                return Self {
                    leaves: under(left),
                    topic: false,
                    search: false,
                    voice_words,
                    panels,
                };
            }
        }
        unreachable!("the last step takes any width")
    }
}

/// Slow mode as the header shows it: "30s", "2m", "1h", "1m 30s".
pub fn slowmode_label(seconds: u32) -> String {
    const CHOICES: [(u32, &str); 14] = [
        (0, "Off"),
        (5, "5s"),
        (10, "10s"),
        (15, "15s"),
        (30, "30s"),
        (60, "1m"),
        (120, "2m"),
        (300, "5m"),
        (600, "10m"),
        (900, "15m"),
        (1800, "30m"),
        (3600, "1h"),
        (7200, "2h"),
        (21600, "6h"),
    ];
    if let Some((_, label)) = CHOICES.iter().find(|(s, _)| *s == seconds) {
        return (*label).into();
    }
    let parts = [
        (seconds / 3600, "h"),
        ((seconds % 3600) / 60, "m"),
        (seconds % 60, "s"),
    ];
    let text: Vec<String> = parts
        .iter()
        .filter(|(v, _)| *v > 0)
        .map(|(v, u)| format!("{v}{u}"))
        .collect();
    if text.is_empty() {
        "Off".into()
    } else {
        text.join(" ")
    }
}

// ---------------------------------------------------------------------------
// Hotkeys (hotkeys.ts)

/// Which actions share a key combination with another, by index.
pub fn hotkey_conflicts(keys: &[(usize, &str)]) -> Vec<usize> {
    let norm = |k: &str| {
        let mut parts: Vec<String> = k.split('+').map(|p| p.to_ascii_lowercase()).collect();
        let key = parts.pop().unwrap_or_default();
        parts.sort();
        parts.push(key);
        parts.join("+")
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for &(i, k) in keys {
        if k.is_empty() {
            continue;
        }
        if let Some(&first) = seen.get(&norm(k)) {
            if !out.contains(&first) {
                out.push(first);
            }
            out.push(i);
        } else {
            seen.insert(norm(k), i);
        }
    }
    out.sort_unstable();
    out
}

/// A stored combination for people: "Control+Shift+KeyM" → "Ctrl + Shift + M".
pub fn hotkey_label(keys: &str) -> String {
    keys.split('+')
        .map(|p| match p {
            "CapsLock" => "Caps Lock".into(),
            "ScrollLock" => "Scroll Lock".into(),
            "NumLock" => "Num Lock".into(),
            "PageUp" => "Page Up".into(),
            "PageDown" => "Page Down".into(),
            "Mouse3" => "Middle mouse".into(),
            "Mouse4" => "Mouse 4".into(),
            "Mouse5" => "Mouse 5".into(),
            "Control" => "Ctrl".to_string(),
            "Super" | "Meta" => "Super".into(),
            p if p.starts_with("Key") && p.len() == 4 => p[3..].into(),
            p if p.starts_with("Digit") && p.len() == 6 => p[5..].into(),
            p => p.into(),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Who someone is in the Members panel (`userList.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Online,
    Away,
    Offline,
}

/// One person in the Members panel: connected now, or known only.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: u64,
    /// The name to show, and the account name.
    pub name: String,
    pub account: String,
    pub presence: Presence,
    /// Role ids held (Admin's carried by `admin`).
    pub roles: Vec<String>,
    pub admin: bool,
    pub channel: Option<String>,
    pub away_message: String,
    pub status: Option<invid_core::status::CustomStatus>,
    pub avatar: Option<String>,
    pub last_seen: Option<u64>,
}

/// The highest role position someone holds, Admin above all.
fn entry_rank(roles: &[Role], held: &[String], admin: bool) -> i64 {
    if admin {
        return i64::MAX;
    }
    roles
        .iter()
        .filter(|r| held.contains(&r.id))
        .map(|r| r.position)
        .max()
        .unwrap_or(i64::MIN)
}

/// Everyone known and everyone connected, once each: online, away and
/// offline, each highest role first, then by the name shown ignoring case
/// (`groupUsers`). The live member's name and roles win.
pub fn group_users(
    known: Option<&[invid_core::community::KnownMember]>,
    live: &[Member],
    roles: &[Role],
) -> [Vec<Entry>; 3] {
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen = HashSet::new();
    let from_live = |m: &Member, last_seen| Entry {
        id: m.id,
        name: m.shown().to_owned(),
        account: m.username.clone(),
        presence: if m.away {
            Presence::Away
        } else {
            Presence::Online
        },
        roles: m.roles.clone(),
        admin: m.admin,
        channel: m.channel_id.clone(),
        away_message: m.away_message.clone(),
        status: m.status_at(super::session::now_ms()).cloned(),
        avatar: m.avatar.clone(),
        last_seen,
    };
    for k in known.unwrap_or_default() {
        if !seen.insert(k.user_id) {
            continue;
        }
        entries.push(match live.iter().find(|m| m.id == k.user_id) {
            Some(m) => from_live(m, k.last_seen),
            None => Entry {
                id: k.user_id,
                name: k.shown().to_owned(),
                account: k.name.clone(),
                presence: Presence::Offline,
                roles: k
                    .role_ids
                    .iter()
                    .filter(|r| *r != "admin")
                    .cloned()
                    .collect(),
                admin: k.role_ids.iter().any(|r| r == "admin"),
                channel: None,
                away_message: String::new(),
                status: None,
                avatar: None,
                last_seen: k.last_seen,
            },
        });
    }
    for m in live {
        if seen.insert(m.id) {
            entries.push(from_live(m, None));
        }
    }
    entries.sort_by(|a, b| {
        entry_rank(roles, &b.roles, b.admin)
            .cmp(&entry_rank(roles, &a.roles, a.admin))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.id.cmp(&b.id))
    });
    let mut groups: [Vec<Entry>; 3] = Default::default();
    for e in entries {
        let at = match e.presence {
            Presence::Online => 0,
            Presence::Away => 1,
            Presence::Offline => 2,
        };
        groups[at].push(e);
    }
    groups
}

/// "Last seen 5 minutes ago" (`lastSeenLabel`); times in ms.
pub fn last_seen_label(at: u64, now: u64) -> String {
    let minutes = now.saturating_sub(at) / 60_000;
    let plural = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    if minutes < 1 {
        return "Last seen just now".into();
    }
    if minutes < 60 {
        return format!("Last seen {}", plural(minutes, "minute"));
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("Last seen {}", plural(hours, "hour"));
    }
    let days = hours / 24;
    if days == 1 {
        return "Last seen yesterday".into();
    }
    if days < 30 {
        return format!("Last seen {}", plural(days, "day"));
    }
    let months = days / 30;
    if months < 12 {
        return format!("Last seen {}", plural(months, "month"));
    }
    "Last seen over a year ago".into()
}

/// "3 online · 12 members", or only who is online until the list loads.
pub fn member_summary(groups: &[Vec<Entry>; 3], loaded: bool) -> String {
    let online = groups[0].len() + groups[1].len();
    let total = online + groups[2].len();
    if loaded {
        format!(
            "{online} online · {total} {}",
            if total == 1 { "member" } else { "members" }
        )
    } else {
        format!("{online} online")
    }
}

/// Whether a name has the search in it, ignoring case (`nameMatches`).
pub fn name_matches(name: &str, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty() || name.to_lowercase().contains(&needle)
}

/// A Members panel section: its label, a role's colour, its people.
pub struct Section {
    pub label: String,
    pub colour: Option<String>,
    pub entries: Vec<Entry>,
}

/// The Members panel's sections: whoever is connected (away or not) under
/// their highest role, those without one under "Online", then everyone else
/// under "Offline". Each by name; empty ones left out.
pub fn member_sections(groups: &[Vec<Entry>; 3], roles: &[Role]) -> Vec<Section> {
    let [online, away, offline] = groups;
    let section = |label: &str, colour: Option<String>| Section {
        label: label.into(),
        colour,
        entries: Vec::new(),
    };
    // By role ID, highest first.
    let mut ranked: Vec<(&Role, Section)> = Vec::new();
    let mut none = section("Online", None);
    for e in online.iter().chain(away) {
        match roles_held(roles, &e.roles, e.admin).into_iter().next() {
            None => none.entries.push(e.clone()),
            Some(r) => match ranked.iter_mut().find(|(role, _)| role.id == r.id) {
                Some((_, s)) => s.entries.push(e.clone()),
                None => {
                    let mut s = section(&r.name, r.colour.clone());
                    s.entries.push(e.clone());
                    ranked.push((r, s));
                }
            },
        }
    }
    ranked.sort_by_key(|(r, _)| {
        std::cmp::Reverse(if r.id == "admin" {
            i64::MAX
        } else {
            r.position
        })
    });
    let mut gone = section("Offline", None);
    gone.entries = offline.clone();
    let mut out: Vec<Section> = ranked.into_iter().map(|(_, s)| s).collect();
    out.extend([none, gone]);
    out.retain(|s| !s.entries.is_empty());
    for s in &mut out {
        s.entries
            .sort_by_cached_key(|e| (e.name.to_lowercase(), e.id));
    }
    out
}

/// What a row of the search box's menu does.
#[derive(Clone, Debug, PartialEq)]
pub enum SearchAct {
    /// The box's text becomes this.
    Write(String),
    /// Search messages for what is typed.
    Submit,
    /// Open this person's menu.
    Member { id: u64, offline: bool },
}

/// A row of the menu under the search box.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchRow {
    /// The heading over it and those after it.
    pub heading: Option<&'static str>,
    pub icon: &'static str,
    pub label: String,
    pub hint: String,
    pub act: SearchAct,
}

/// The filters the search box offers: what is typed, its icon, what it does.
const SEARCH_FILTERS: [(&str, &str, &str); 7] = [
    ("from", "person", "From a person"),
    ("in", "tag", "Sent in a channel"),
    ("has", "attach_file", "With an image, file or link"),
    ("mentions", "campaign", "Mentions a person or role"),
    ("before", "calendar_month", "Before a date"),
    ("after", "calendar_month", "After a date"),
    ("pinned", "push_pin", "Pinned messages"),
];

/// The most people or channels the search box's menu lists.
const SEARCH_ROWS: usize = 8;

/// Where the last piece of a search text starts: after the last space that
/// isn't in quotes.
fn last_piece(text: &str) -> usize {
    let mut quoted = false;
    let mut start = 0;
    for (at, c) in text.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            start = at + c.len_utf8();
        }
    }
    start
}

/// The menu under the search box for what is typed: the filters, then a
/// filter's values, or the members a name finds.
pub fn search_rows(
    text: &str,
    people: &[Vec<Entry>; 3],
    channels: &[String],
    roles: &[Role],
) -> Vec<SearchRow> {
    let (before, piece) = text.split_at(last_piece(text));
    let row = |icon, label: String, hint: String, act| SearchRow {
        heading: None,
        icon,
        label,
        hint,
        act,
    };
    let head = |mut rows: Vec<SearchRow>, heading| {
        if let Some(first) = rows.first_mut() {
            first.heading = Some(heading);
        }
        rows
    };
    let filter = piece.split_once(':').and_then(|(key, value)| {
        let key = key.to_ascii_lowercase();
        let found = SEARCH_FILTERS.iter().find(|(k, ..)| *k == key)?;
        Some((*found, value))
    });
    if let Some(((key, icon, _), value)) = filter {
        // A quoted value that is closed is finished.
        if value.len() > 1 && value.starts_with('"') && value.ends_with('"') {
            return Vec::new();
        }
        let typed = value.trim_start_matches(['"', '@', '#']);
        let write = |value: &str| {
            let quote = if value.contains(char::is_whitespace) {
                "\""
            } else {
                ""
            };
            SearchAct::Write(format!("{before}{key}:{quote}{value}{quote} "))
        };
        let plain = |values: &[(&str, &str)]| {
            (values.iter())
                .filter(|(v, _)| v.starts_with(&typed.to_lowercase()))
                .map(|(v, hint)| row(icon, (*v).into(), (*hint).into(), write(v)))
                .collect::<Vec<_>>()
        };
        // A name with a quote in it can't be written as a filter.
        let named = |name: &&str| !name.contains('"') && name_matches(name, typed);
        let persons = || {
            (people.iter().flatten())
                .filter(|e| name_matches(&e.name, typed) || name_matches(&e.account, typed))
                .filter_map(|e| {
                    let name = [&e.name, &e.account]
                        .into_iter()
                        .find(|n| !n.contains('"'))?;
                    let hint = if e.account == e.name {
                        String::new()
                    } else {
                        e.account.clone()
                    };
                    Some(row("person", e.name.clone(), hint, write(name)))
                })
                .take(SEARCH_ROWS)
                .collect::<Vec<_>>()
        };
        return match key {
            "from" => head(persons(), "From"),
            "mentions" => {
                let mut rows = persons();
                rows.extend(
                    (roles.iter().filter(|r| r.id != "everyone"))
                        .map(|r| r.name.as_str())
                        .chain(["everyone", "here"])
                        .filter(named)
                        .take(SEARCH_ROWS)
                        .map(|n| row(icon, n.into(), String::new(), write(n))),
                );
                head(rows, "Mentions")
            }
            "in" => head(
                (channels.iter().map(String::as_str))
                    .filter(named)
                    .take(SEARCH_ROWS)
                    .map(|n| row(icon, n.into(), String::new(), write(n)))
                    .collect(),
                "In",
            ),
            "has" => head(
                plain(&[
                    ("image", ""),
                    ("video", ""),
                    ("sound", ""),
                    ("file", ""),
                    ("link", ""),
                ]),
                "With",
            ),
            "pinned" => head(plain(&[("true", "Only pinned messages")]), "Pinned"),
            _ => head(
                plain(&[("today", ""), ("yesterday", "")]),
                "A date like 2026-12-01, or",
            ),
        };
    }
    let mut rows = Vec::new();
    let words = text.trim();
    if !words.is_empty() {
        rows.push(row(
            "search",
            format!("Search messages for {words}"),
            "Enter".into(),
            SearchAct::Submit,
        ));
    }
    let typed = piece.to_lowercase();
    rows.extend(head(
        (SEARCH_FILTERS.iter())
            .filter(|(key, ..)| key.starts_with(&typed))
            .map(|(key, icon, label)| {
                let act = SearchAct::Write(format!("{before}{key}:"));
                row(icon, (*label).into(), format!("{key}:"), act)
            })
            .collect(),
        "Filters",
    ));
    // A name may have spaces: all that is typed, once it has no filter.
    if !words.is_empty() && !words.contains([':', '"']) {
        rows.extend(head(
            (people.iter().flatten())
                .filter(|e| name_matches(&e.name, words) || name_matches(&e.account, words))
                .take(SEARCH_ROWS)
                .map(|e| {
                    let offline = e.presence == Presence::Offline;
                    let act = SearchAct::Member { id: e.id, offline };
                    let hint = if offline { "Offline" } else { "" };
                    row("person", e.name.clone(), hint.into(), act)
                })
                .collect(),
            "Members",
        ));
    }
    rows
}

/// The roles someone holds, highest first, Admin first of all (`rolesOf`).
pub fn roles_held<'a>(roles: &'a [Role], held: &[String], admin: bool) -> Vec<&'a Role> {
    let mut out: Vec<&Role> = roles
        .iter()
        .filter(|r| held.contains(&r.id) || (admin && r.id == "admin"))
        .collect();
    out.sort_by_key(|r| {
        std::cmp::Reverse(if r.id == "admin" {
            i64::MAX
        } else {
            r.position
        })
    });
    out
}

/// "1,240" as en-US writes it.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The search panel's line: "3 results · Searched 1,240 messages in 3
/// channels · Stopped" (`SearchPanel`).
pub fn search_summary(status: &invid_core::text::search::Status) -> String {
    let plural = |n: usize, one: &str, many: &str| {
        format!("{} {}", thousands(n), if n == 1 { one } else { many })
    };
    let mut out = String::new();
    if !status.running {
        out.push_str(&format!(
            "{}{} {} · ",
            thousands(status.results.len()),
            if status.capped { "+" } else { "" },
            if status.results.len() == 1 {
                "result"
            } else {
                "results"
            }
        ));
    }
    out.push_str(&format!(
        "Searched {} in {}",
        plural(status.searched, "message", "messages"),
        plural(status.channels, "channel", "channels")
    ));
    if status.stopped {
        out.push_str(" · Stopped");
    }
    out
}

#[cfg(test)]
mod search_summary_tests {
    use super::*;

    #[test]
    fn reads_like_1_0_0() {
        assert_eq!(thousands(1240), "1,240");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000_000), "1,000,000");
        let mut s = invid_core::text::search::Status {
            running: true,
            searched: 1,
            channels: 3,
            ..Default::default()
        };
        assert_eq!(search_summary(&s), "Searched 1 message in 3 channels");
        s.running = false;
        s.stopped = true;
        assert_eq!(
            search_summary(&s),
            "0 results · Searched 1 message in 3 channels · Stopped"
        );
    }
}

#[cfg(test)]
mod members_panel_tests {
    use super::*;

    fn live(id: u64, name: &str, away: bool) -> Member {
        Member {
            id,
            username: name.into(),
            devices: 1,
            muted: false,
            deafened: false,
            server_muted: false,
            away,
            admin: false,
            channel_id: None,
            roles: Vec::new(),
            avatar: None,
            away_message: String::new(),
            status: None,
            nickname: None,
            timeout_until: None,
            caps: Vec::new(),
            recording: false,
            priority: false,
        }
    }

    fn known(user_id: u64, name: &str, roles: &[&str]) -> invid_core::community::KnownMember {
        invid_core::community::KnownMember {
            user_id,
            name: name.into(),
            nickname: None,
            role_ids: roles.iter().map(|r| r.to_string()).collect(),
            last_seen: Some(0),
            timeout_until: None,
        }
    }

    #[test]
    fn people_are_sorted_and_found_by_either_name() {
        let nicknamed = |id, name: &str, nickname: &str| Member {
            nickname: Some(nickname.into()),
            ..live(id, name, false)
        };
        let members = [
            live(1, "ben", false),
            nicknamed(2, "zoe", "Alpha"),
            nicknamed(3, "ana", "Night Owl"),
        ];
        let offline = invid_core::community::KnownMember {
            nickname: Some("Moss".into()),
            ..known(4, "fay", &[])
        };
        let groups = group_users(Some(&[offline]), &members, &[]);
        let names = |g: &[Entry]| g.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&groups[0]), ["Alpha", "ben", "Night Owl"]);
        assert_eq!(
            (names(&groups[2]), groups[2][0].account.as_str()),
            (vec!["Moss".into()], "fay")
        );
        let search = |query: &str| {
            (search_rows(query, &groups, &[], &[]).into_iter())
                .filter(|r| matches!(r.act, SearchAct::Member { .. }))
                .map(|r| r.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(search("owl"), ["Night Owl"]);
        assert_eq!(search("ana"), ["Night Owl"]);
        assert_eq!(search("fay"), ["Moss"]);

        let found = |word: &str| {
            let hits = members.iter().filter(|m| mention_matches(m, word));
            hits.map(mention_label).collect::<Vec<_>>()
        };
        assert_eq!(found("an"), ["Night Owl (ana)"]);
        assert_eq!(found("night"), ["Night Owl (ana)"]);
        assert_eq!(found("owl"), ["Night Owl (ana)"]);
        assert_eq!(found("b"), ["ben"]);
        assert_eq!(found("wl"), Vec::<String>::new());
        assert_eq!(found("").len(), 3);
        assert_eq!(
            member_status(&members[1], false, false, true, false),
            "Alpha, talking"
        );
    }

    #[test]
    fn everyone_once_by_presence_then_rank_then_name() {
        let mut ana = live(1, "ana", false);
        ana.admin = true;
        let list = [
            known(2, "Ben", &[]),
            known(1, "ana", &["admin"]),
            known(3, "cara", &[]),
        ];
        let members = [ana, live(4, "dana", false), live(3, "cara", true)];
        let groups = group_users(Some(&list), &members, &[]);
        let names = |g: &Vec<Entry>| g.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&groups[0]), ["ana", "dana"]);
        assert_eq!(names(&groups[1]), ["cara"]);
        assert_eq!(names(&groups[2]), ["Ben"]);
        assert_eq!(member_summary(&groups, true), "3 online · 4 members");
        assert_eq!(member_summary(&groups, false), "3 online");
        let sections = member_sections(&groups, &[]);
        let labels: Vec<_> = sections.iter().map(|s| s.label.as_str()).collect();
        // Away is connected too: no list of its own.
        assert_eq!(labels, ["Online", "Offline"]);
        assert_eq!(names(&sections[0].entries), ["ana", "cara", "dana"]);
    }

    fn role(id: &str, name: &str, position: i64) -> Role {
        Role {
            id: id.into(),
            name: name.into(),
            colour: None,
            position,
            permissions: Vec::new(),
            mentionable: false,
            hoist: false,
        }
    }

    #[test]
    fn connected_members_are_under_their_highest_role_and_the_rest_offline() {
        let roles = [role("mods", "Mods", 2), role("raid", "Raiders", 1)];
        let with = |id, name: &str, away, held: &[&str]| Member {
            roles: held.iter().map(|r| r.to_string()).collect(),
            ..live(id, name, away)
        };
        let members = [
            with(1, "zed", false, &["raid", "mods"]),
            with(2, "Ann", true, &["mods"]),
            with(3, "bob", false, &["raid"]),
            with(4, "cat", false, &[]),
        ];
        // Offline, whatever the role.
        let list = [known(5, "dan", &["mods"]), known(6, "Abe", &[])];
        let sections = member_sections(&group_users(Some(&list), &members, &roles), &roles);
        let shown: Vec<(&str, Vec<&str>)> = (sections.iter())
            .map(|s| {
                let names = s.entries.iter().map(|e| e.name.as_str()).collect();
                (s.label.as_str(), names)
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("Mods", vec!["Ann", "zed"]),
                ("Raiders", vec!["bob"]),
                ("Online", vec!["cat"]),
                ("Offline", vec!["Abe", "dan"]),
            ]
        );
    }

    #[test]
    fn the_search_box_offers_filters_then_their_values() {
        let nick = Member {
            nickname: Some("Night Owl".into()),
            ..live(1, "ana", false)
        };
        let people = group_users(Some(&[known(2, "ben", &[])]), &[nick], &[]);
        let channels = ["general".to_string(), "raid plans".to_string()];
        let roles = [role("mods", "Mods", 1)];
        let rows = |text: &str| search_rows(text, &people, &channels, &roles);
        let writes = |text: &str| {
            (rows(text).into_iter())
                .filter_map(|r| match r.act {
                    SearchAct::Write(t) => Some(t),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // Empty: every filter, under one heading.
        assert_eq!(rows("").len(), SEARCH_FILTERS.len());
        assert_eq!(rows("")[0].heading, Some("Filters"));
        assert!(rows("")[1..].iter().all(|r| r.heading.is_none()));
        assert_eq!(writes("loot fr"), ["loot from:"]);
        // Values, in quotes when they have a space; what is before stays.
        assert_eq!(writes("from:"), ["from:\"Night Owl\" ", "from:ben "]);
        assert_eq!(writes("loot from:an"), ["loot from:\"Night Owl\" "]);
        assert_eq!(writes("in:\"raid p"), ["in:\"raid plans\" "]);
        assert_eq!(writes("IN:#gen"), ["in:general "]);
        assert_eq!(writes("has:v"), ["has:video "]);
        assert_eq!(writes("mentions:mo"), ["mentions:Mods "]);
        assert_eq!(writes("pinned:"), ["pinned:true "]);
        assert!(rows("in:\"raid plans\"").is_empty());
        // Words: search for them, or open a member they find.
        let found = rows("be");
        assert_eq!(found[0].act, SearchAct::Submit);
        assert_eq!(
            found.last().unwrap().act,
            SearchAct::Member {
                id: 2,
                offline: true
            }
        );
    }

    #[test]
    fn known_members_who_are_not_connected_are_offline() {
        let members = [live(1, "ana", false)];
        let list = [
            known(1, "ana", &[]),
            known(2, "ben", &[]),
            known(3, "cara", &["admin"]),
        ];
        let groups = group_users(Some(&list), &members, &[]);
        let offline: Vec<_> = (groups[2].iter())
            .map(|e| (e.name.as_str(), e.presence, e.admin, e.last_seen))
            .collect();
        assert_eq!(
            offline,
            [
                ("cara", Presence::Offline, true, Some(0)),
                ("ben", Presence::Offline, false, Some(0)),
            ]
        );
        let sections = member_sections(&groups, &[]);
        let labels: Vec<_> = sections.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, ["Online", "Offline"]);
        // Until the list is in, only who is connected.
        assert!(group_users(None, &members, &[])[2].is_empty());
    }

    #[test]
    fn last_seen_reads_like_1_0_0() {
        let minute = 60_000;
        assert_eq!(last_seen_label(0, 30_000), "Last seen just now");
        assert_eq!(last_seen_label(0, minute), "Last seen 1 minute ago");
        assert_eq!(last_seen_label(0, 5 * minute), "Last seen 5 minutes ago");
        assert_eq!(last_seen_label(0, 120 * minute), "Last seen 2 hours ago");
        assert_eq!(last_seen_label(0, 30 * 60 * minute), "Last seen yesterday");
        assert_eq!(
            last_seen_label(0, 24 * 60 * 3 * minute),
            "Last seen 3 days ago"
        );
        assert_eq!(
            last_seen_label(0, 24 * 60 * 400 * minute),
            "Last seen over a year ago"
        );
    }
}

#[cfg(test)]
mod slow_tests {
    #[test]
    fn slow_mode_reads_like_1_0_0() {
        assert_eq!(super::slowmode_label(30), "30s");
        assert_eq!(super::slowmode_label(90), "1m 30s");
        assert_eq!(super::slowmode_label(3600), "1h");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passworded_channels_ask_unless_you_may_skip() {
        let row = |id: &str, has_password: bool| Row::Voice {
            id: id.into(),
            name: id.into(),
            details: Details {
                has_password,
                ..Default::default()
            },
            can_connect: true,
            can_speak: true,
        };
        let mut view = View {
            channels: std::sync::Arc::new(vec![row("den", true), row("hall", false)]),
            members: std::sync::Arc::new(vec![Member {
                id: 7,
                username: "Sam".into(),
                ..Default::default()
            }]),
            voice: Default::default(),
            text: Default::default(),
            board: Default::default(),
            community: Default::default(),
        };
        view.board.standing.me = 7;
        // An older server: no prompt (it has no passwords to ask for).
        assert!(!needs_password(&view, "den"));
        view.community.server.features = vec!["channel.password".into()];
        assert!(needs_password(&view, "den"));
        assert!(!needs_password(&view, "hall"));
        // Already inside, here or on another device.
        view.voice.channel = Some("den".into());
        assert!(!needs_password(&view, "den"));
        view.voice.channel = None;
        view.members = std::sync::Arc::new(vec![Member {
            id: 7,
            channel_id: Some("den".into()),
            ..Default::default()
        }]);
        assert!(!needs_password(&view, "den"));
        view.members = Default::default();
        // People who manage channels join without it.
        view.board.standing.permissions = vec!["channel.manage".into()];
        assert!(!needs_password(&view, "den"));
    }

    #[test]
    fn initials_follow_util_ts() {
        assert_eq!(server_initials("Friday Night Squad"), "FN");
        assert_eq!(server_initials("voice.example.com"), "VE");
        assert_eq!(server_initials("203.0.113.10"), "20");
        assert_eq!(server_initials("lan"), "LA");
        assert_eq!(server_initials("—"), "?");
    }

    #[test]
    fn sizes_and_durations_read_as_1_0_0() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(8_500), "8.3 KB");
        assert_eq!(format_bytes(120 * 1024 * 1024), "120 MB");
        assert_eq!(duration(45_000), "45s");
        assert_eq!(duration(185_000), "3m 05s");
        assert_eq!(duration(7_385_000), "2h 03m 05s");
        assert_eq!(percent(4.25), "4.2%");
        assert_eq!(percent(0.), "0.0%");
        assert_eq!(percent(12.5), "12.5%");
        assert_eq!(percent(100.), "100.0%");
        assert_eq!(clock(7.9), "0:07");
        assert_eq!(clock(3725.), "1:02:05");
    }

    #[test]
    fn reconnect_states_have_their_words_and_rings() {
        let r = Reconnect {
            attempt: 3,
            ..Default::default()
        };
        let v =
            connection_view(Some(&Phase::Reconnecting(r.clone())), None, "Squad", "a:1").unwrap();
        assert_eq!(v.status, "Awaiting connect retry 3");
        assert_eq!(v.ring, Ring::Drain);
        assert_eq!(v.sub, "Reconnecting · attempt 3");
        let trying = Reconnect { trying: true, ..r };
        let v = connection_view(Some(&Phase::Reconnecting(trying)), None, "Squad", "a").unwrap();
        assert_eq!(v.status, "Reconnecting… attempt 3");
        assert!(v.busy);
        let restart = Reconnect {
            attempt: 1,
            restarting: Some("Back in 5".into()),
            ..Default::default()
        };
        let v = connection_view(
            Some(&Phase::Reconnecting(restart.clone())),
            None,
            "Squad",
            "a",
        )
        .unwrap();
        assert_eq!(v.sub, "Restarting · reconnecting automatically");
        assert!(!counting(&restart));
        let t = pane_text(Some(&Phase::Reconnecting(restart)), None, "Squad");
        assert_eq!(
            t.reason,
            Some(("Message from the server", "Back in 5".into()))
        );
        assert_eq!(t.primary, None);
        let off = Reconnect {
            offline: true,
            ..Default::default()
        };
        let v = connection_view(Some(&Phase::Reconnecting(off)), None, "S", "a").unwrap();
        assert_eq!((v.tone, v.ring), (Tone::Idle, Ring::Breathe));
        assert!(connection_view(None, None, "S", "a").is_none());
    }

    #[test]
    fn ended_states_offer_their_actions() {
        let t = pane_text(None, Some(&Ended::Kicked("spam".into())), "Squad");
        assert_eq!(t.reason, Some(("Reason", "spam".into())));
        assert_eq!(t.primary, Some(PaneAction::ConnectAgain));
        assert_eq!(t.secondary, Some(PaneAction::Close));
        let t = pane_text(None, Some(&Ended::GaveUp(String::new())), "Squad");
        assert_eq!(t.primary, Some(PaneAction::TryAgain));
        assert_eq!(t.ticks, Some(16));
        assert_eq!(ticks(16).iter().filter(|t| **t == Tick::Used).count(), 15);
        let t = pane_text(None, Some(&Ended::GaveUp("Server full".into())), "Squad");
        assert_eq!(t.primary, None);
        let v = connection_view(None, Some(&Ended::Banned(String::new())), "Squad", "a").unwrap();
        assert_eq!(v.status, "You were banned from Squad");
        let v = connection_view(None, Some(&Ended::Password(Asked::Wrong)), "Squad", "a").unwrap();
        assert_eq!(v.status, "Squad didn't accept that password");
        let saved = Ended::Password(Asked::Saved);
        let v = connection_view(None, Some(&saved), "Squad", "a").unwrap();
        assert_eq!(v.status, "Squad didn't accept the saved password");
        let t = pane_text(None, Some(&saved), "Squad");
        assert_eq!(
            (t.note.as_str(), t.primary),
            (SAVED_OVER, Some(PaneAction::Connect))
        );
        let over = Ended::Password(Asked::InviteOver);
        let v = connection_view(None, Some(&over), "Squad", "a").unwrap();
        assert_eq!(v.status, "Squad needs its password");
        let t = pane_text(None, Some(&over), "Squad");
        assert_eq!(
            (t.note.as_str(), t.primary),
            (INVITE_OVER, Some(PaneAction::Connect))
        );
    }

    #[test]
    fn countdown_text_rounds_up() {
        assert_eq!(countdown_text(false, Some(12)), "Next try in 12s");
        assert_eq!(countdown_text(true, Some(12)), "Trying now");
        assert_eq!(countdown_text(false, None), "Trying now");
        assert_eq!(seconds_until(std::time::Duration::from_millis(11_001)), 12);
        assert_eq!(seconds_until(std::time::Duration::ZERO), 0);
    }

    fn rows() -> Vec<Row> {
        let d = |cat: Option<&str>| Details {
            category: cat.map(Into::into),
            ..Default::default()
        };
        vec![
            Row::Text {
                id: "t1".into(),
                name: "general".into(),
                details: d(None),
                can_send: true,
            },
            Row::Voice {
                id: "v1".into(),
                name: "Lobby".into(),
                details: d(None),
                can_connect: true,
                can_speak: true,
            },
            Row::Voice {
                id: "v2".into(),
                name: "Gaming".into(),
                details: d(None),
                can_connect: true,
                can_speak: true,
            },
            Row::Category {
                id: "c".into(),
                name: "Team".into(),
                icon: "sports_esports".into(),
            },
            Row::Voice {
                id: "v3".into(),
                name: "Scrim".into(),
                details: d(Some("c")),
                can_connect: true,
                can_speak: true,
            },
            Row::Text {
                id: "t2".into(),
                name: "plans".into(),
                details: d(Some("c")),
                can_send: true,
            },
            Row::Voice {
                id: "v4".into(),
                name: "Stray".into(),
                details: d(Some("gone")),
                can_connect: true,
                can_speak: true,
            },
        ]
    }

    #[test]
    fn channels_group_like_discord() {
        let rows = rows();
        let list = group_channels(&rows);
        fn ids<'a>(g: &[Channel<'a>]) -> Vec<&'a str> {
            g.iter().map(|c| c.id).collect()
        }
        assert_eq!(ids(&list.loose.text), ["t1"]);
        assert_eq!(ids(&list.loose.voice), ["v1", "v2", "v4"]);
        assert_eq!(list.categories.len(), 1);
        assert_eq!(ids(&list.categories[0].group.text), ["t2"]);
        assert_eq!(ids(&list.categories[0].group.voice), ["v3"]);
        assert_eq!(category_icon("sports_esports"), "sports_esports");
        assert_eq!(category_icon("rocket"), "folder");
    }

    #[test]
    fn drag_targets() {
        let r = |id: &str, top: f32| DropRow {
            id: id.into(),
            top,
            middle: top + 18.,
            bottom: top + 36.,
        };
        let slots = [r("a", 0.), r("b", 40.), r("c", 80.)];
        assert_eq!(drop_slot(&slots, -30.), None);
        assert_eq!(drop_slot(&slots, -10.), Some(("a".into(), Edge::Before)));
        assert_eq!(drop_slot(&slots, 30.), Some(("a".into(), Edge::After)));
        assert_eq!(drop_slot(&slots, 38.), Some(("b".into(), Edge::Before)));
        assert_eq!(drop_slot(&slots, 130.), Some(("c".into(), Edge::After)));
        assert_eq!(drop_slot(&slots, 140.), None);
        let g: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        assert_eq!(drop_target(&g, "a", "c", Edge::After), Some("c".into()));
        assert_eq!(drop_target(&g, "a", "c", Edge::Before), Some("b".into()));
        assert_eq!(drop_target(&g, "d", "a", Edge::Before), Some("a".into()));
        assert_eq!(drop_target(&g, "b", "a", Edge::After), None);
        assert_eq!(drop_target(&g, "b", "c", Edge::Before), None);
        assert_eq!(group_of(&rows(), "v2"), ["v1", "v2", "v4"]);
    }

    #[test]
    fn the_header_sheds_in_order_and_keeps_the_name() {
        let has = HeaderHas {
            members: true,
            voice: true,
            status: 0,
            leaves: 40,
        };
        let steps = |has: HeaderHas| {
            let mut steps: Vec<HeaderFit> =
                (250..1400).map(|w| HeaderFit::of(w as f32, has)).collect();
            steps.dedup();
            steps.reverse();
            steps
        };
        let shown = |f: &HeaderFit| (f.leaves, f.topic, f.search, f.voice_words, f.panels);
        use Leaves::{Beside, Tip, Under};
        assert_eq!(
            steps(has).iter().map(shown).collect::<Vec<_>>(),
            [
                (Beside, true, true, true, true),
                (Under, true, true, true, true),
                (Tip, false, true, true, true),
                // The box gone leaves more room than it needed.
                (Under, false, false, true, true),
                (Tip, false, false, true, true),
                (Under, false, false, false, true),
                (Tip, false, false, false, true),
                (Under, false, false, false, false),
                (Tip, false, false, false, false),
            ]
        );
        // A text channel in the smallest window at 100% keeps everything.
        let text = HeaderHas {
            members: true,
            ..Default::default()
        };
        assert!(HeaderFit::of(568., text).topic && HeaderFit::of(568., text).search);
    }

    #[test]
    fn badges() {
        assert_eq!(mark(3, 0, false, false), Mark::Unread(3));
        assert_eq!(mark(3, 0, true, false), Mark::None);
        assert_eq!(mark(3, 0, false, true), Mark::None);
        assert_eq!(mark(3, 2, true, true), Mark::Mentions(2));
        assert_eq!(Mark::Mentions(120).text(), "@99+");
        assert_eq!(Mark::Unread(7).text(), "7");
        assert_eq!(Mark::Mentions(1).label(), "1 mention");
    }

    fn member(id: u64, name: &str, channel: Option<&str>, roles: &[&str]) -> Member {
        Member {
            id,
            username: name.into(),
            devices: 1,
            muted: false,
            deafened: false,
            server_muted: false,
            away: false,
            admin: false,
            channel_id: channel.map(Into::into),
            roles: roles.iter().map(|r| r.to_string()).collect(),
            avatar: None,
            away_message: String::new(),
            status: None,
            nickname: None,
            timeout_until: None,
            caps: Vec::new(),
            recording: false,
            priority: false,
        }
    }

    #[test]
    fn people_group_by_hoisted_role() {
        let role = |id: &str, position, hoist| Role {
            id: id.into(),
            name: id.into(),
            colour: None,
            position,
            permissions: vec![],
            mentionable: false,
            hoist,
        };
        let community = Community {
            roles: vec![
                role("everyone", 0, false),
                role("mods", 2, true),
                role("vip", 1, true),
            ],
            ..Default::default()
        };
        let members = vec![
            member(1, "ana", Some("v1"), &[]),
            member(2, "ben", None, &["vip"]),
            member(3, "cat", None, &["mods", "vip"]),
            member(4, "dan", None, &[]),
            member(5, "eve", Some("hidden"), &[]),
        ];
        let p = people(&members, &rows(), &community);
        assert_eq!(p.unseen.iter().map(|m| m.id).collect::<Vec<_>>(), [5]);
        assert_eq!(
            p.hoisted
                .iter()
                .map(|(r, l)| (r.id.as_str(), l.len()))
                .collect::<Vec<_>>(),
            [("mods", 1), ("vip", 1)]
        );
        assert_eq!(p.rest.iter().map(|m| m.id).collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn client_info_gives_loss_both_ways_and_falls_back_to_one_figure() {
        let stats = MediaStats {
            loss_sent: 12.5,
            loss_received: 0.,
            ..Default::default()
        };
        assert_eq!(
            packet_loss(Some(&stats), Some(12.5)).as_deref(),
            Some("0.0% in · 12.5% out")
        );
        assert_eq!(packet_loss(None, Some(0.)).as_deref(), Some("0.0%"));
        assert_eq!(packet_loss(None, None), None);
    }

    #[test]
    fn client_info_shows_the_app_where_it_is_known() {
        let row = |label, value: &str| (label, value.to_owned());
        let mut info = MemberInfo::default();
        // An older app or server: no rows for someone else, both for oneself.
        assert!(app_rows(&info, None).is_empty());
        assert_eq!(
            app_rows(&info, Some(("1.12.0", "Ubuntu 24.04"))),
            [
                row("Version", "1.12.0"),
                row("Operating system", "Ubuntu 24.04")
            ]
        );
        info.version = Some("1.13.0".into());
        assert_eq!(app_rows(&info, None), [row("Version", "1.13.0")]);
        info.os = Some("Windows 11 24H2".into());
        assert_eq!(
            app_rows(&info, None),
            [
                row("Version", "1.13.0"),
                row("Operating system", "Windows 11 24H2")
            ]
        );
    }

    #[test]
    fn the_connection_notice_reads_the_last_second() {
        let mut view = View {
            channels: Default::default(),
            members: Default::default(),
            voice: Default::default(),
            text: Default::default(),
            board: Default::default(),
            community: Default::default(),
        };
        view.voice.channel = Some("lobby".into());
        view.community.stats = Some(MediaStats {
            loss_sent: 6.,
            ..Default::default()
        });
        view.community.loss_now = Some(0.);
        assert_eq!(own_quality(&view).unwrap().loss, Some(0.));
    }

    #[test]
    fn signal_bars() {
        let q = |ping, loss| Quality { ping, loss };
        assert_eq!(signal_level(None), None);
        assert_eq!(signal_level(Some(&q(None, None))), None);
        assert_eq!(signal_level(Some(&q(Some(40), Some(0.)))), Some(3));
        assert_eq!(signal_level(Some(&q(Some(130), None))), Some(2));
        assert_eq!(signal_level(Some(&q(Some(40), Some(6.)))), Some(1));
        assert_eq!(
            signal_label(&q(Some(42), Some(0.5))).unwrap(),
            "Connection good: Ping 42 ms · 0.5% packet loss"
        );
        assert_eq!(
            quality_text(&q(Some(42), Some(0.))),
            "Ping 42 ms · 0.0% packet loss"
        );
    }

    #[test]
    fn the_unstable_notice_waits_five_seconds_each_way() {
        use std::time::{Duration, Instant};
        let q = |ping, loss| {
            Some(Quality {
                ping: Some(ping),
                loss: Some(loss),
            })
        };
        let t0 = Instant::now();
        let at = |s: f32| t0 + Duration::from_secs_f32(s);
        let mut u = Unstable::default();
        assert!(!u.observe(q(40, 0.), at(0.)));
        // Poor for under 5 s, with a good second between: nothing.
        for s in 1..5 {
            assert!(!u.observe(q(310, 7.), at(s as f32)));
        }
        assert!(!u.observe(q(40, 4.9), at(5.)));
        assert!(!u.observe(q(260, 0.), at(6.)));
        assert!(!u.observe(q(40, 5.), at(10.9)));
        // Poor 5 s running (ping or loss).
        assert!(u.observe(q(40, 5.), at(11.)));
        assert_eq!(u.last, q(40, 5.));
        // Fair counts as better; a poor second starts the wait again.
        assert!(u.observe(q(130, 1.), at(12.)));
        assert!(u.observe(q(40, 0.), at(16.)));
        assert!(u.observe(q(300, 0.), at(16.5)));
        assert!(u.observe(q(40, 0.), at(17.)));
        assert!(u.observe(q(40, 0.), at(21.9)));
        assert!(!u.observe(q(40, 0.), at(22.)));
        // Out of voice clears it at once.
        for s in 30..=35 {
            u.observe(q(400, 20.), at(s as f32));
        }
        assert!(u.shown());
        assert!(!u.observe(None, at(36.)));
        assert_eq!(
            unstable_text(&Quality {
                ping: Some(310),
                loss: Some(7.)
            }),
            "Ping 310 ms · 7.0% packet loss. Voice and screen shares may break up."
        );
    }

    fn standing(perms: &[&str], admin: bool, roles: &[&str]) -> Standing {
        Standing {
            me: 1,
            admin,
            permissions: perms.iter().map(|p| p.to_string()).collect(),
            roles: roles.iter().map(|r| r.to_string()).collect(),
            positions: vec![
                ("everyone".into(), 0),
                ("mods".into(), 5),
                ("vip".into(), 2),
            ],
            ..Default::default()
        }
    }

    fn actions<A: Copy>(menu: &[MenuEntry<A>]) -> Vec<A> {
        menu.iter()
            .filter_map(|e| match e {
                MenuEntry::Item { action, .. } => Some(*action),
                MenuEntry::Rule => None,
            })
            .collect()
    }

    #[test]
    fn member_menus_by_permission() {
        use MemberAction::*;
        let plain = standing(&[], false, &[]);
        let base = |s| MemberMenu {
            standing: s,
            target: 2,
            roles: &[],
            admin: false,
            offline: false,
            muted_for_me: false,
            away_now: false,
            server_muted: false,
            target_channel: Some("v1"),
            my_channel: Some("v2"),
            timed_out_until: None,
            nicknames: false,
            status: None,
        };
        assert_eq!(
            actions(&member_menu(&base(&plain))),
            [Info, Profile, MuteForMe, Volume]
        );
        let mods = standing(
            &[
                "member.move",
                "member.mute",
                "member.kick",
                "member.ban",
                "member.poke",
                "role.manage",
            ],
            false,
            &["mods"],
        );
        assert_eq!(
            actions(&member_menu(&base(&mods))),
            [
                Info,
                Profile,
                MuteForMe,
                Volume,
                Poke,
                MoveHere,
                RemoveFromChannel,
                ServerMute,
                Timeout,
                Roles,
                Kick,
                Ban
            ]
        );
        // Not over someone of the same rank.
        let peer = ["mods".to_string()];
        let menu = member_menu(&MemberMenu {
            roles: &peer,
            ..base(&mods)
        });
        assert_eq!(actions(&menu), [Info, Profile, MuteForMe, Volume, Poke]);
        // Offline: no info, poke, move here, mute or kick.
        let menu = member_menu(&MemberMenu {
            offline: true,
            target_channel: None,
            ..base(&mods)
        });
        assert_eq!(
            actions(&menu),
            [Profile, MuteForMe, Volume, Timeout, Roles, Ban]
        );
        // Yourself.
        let menu = member_menu(&MemberMenu {
            target: 1,
            ..base(&plain)
        });
        assert_eq!(actions(&menu), [Info, Profile, SetAway]);
        let menu = member_menu(&MemberMenu {
            timed_out_until: Some("9:40 PM".into()),
            ..base(&mods)
        });
        assert!(menu.iter().any(
            |e| matches!(e, MenuEntry::Item { label, .. } if label == "Time out (until 9:40 PM)…")
        ));
        assert!(!matches!(menu.last(), Some(MenuEntry::Rule)));
    }

    #[test]
    fn nicknames_and_statuses_on_the_menu() {
        use MemberAction::*;
        let has_nick = |m: &MemberMenu| actions(&member_menu(m)).contains(&Nickname);
        let has_status = |m: &MemberMenu| actions(&member_menu(m)).contains(&Status);
        let plain = standing(&[], false, &[]);
        let mut mods = standing(&["nickname.manage"], false, &["mods"]);
        mods.positions.push(("admin".into(), 100));
        let peer = ["mods".to_string()];
        let base = |s, target| MemberMenu {
            standing: s,
            target,
            roles: &[],
            admin: false,
            offline: false,
            muted_for_me: false,
            away_now: false,
            server_muted: false,
            target_channel: None,
            my_channel: None,
            timed_out_until: None,
            nicknames: true,
            status: Some(false),
        };
        // One's own: always, with the features. Others': with the permission.
        assert!(has_nick(&base(&plain, 1)) && has_status(&base(&plain, 1)));
        assert!(!has_nick(&base(&plain, 2)) && !has_status(&base(&plain, 2)));
        assert!(has_nick(&base(&mods, 2)) && !has_status(&base(&mods, 2)));
        assert!(has_nick(&MemberMenu {
            offline: true,
            ..base(&mods, 2)
        }));
        // Not over someone as high, nor an admin.
        assert!(!has_nick(&MemberMenu {
            roles: &peer,
            ..base(&mods, 2)
        }));
        assert!(!has_nick(&MemberMenu {
            admin: true,
            ..base(&mods, 2)
        }));
        // A server without them.
        for target in [1, 2] {
            let old = MemberMenu {
                nicknames: false,
                status: None,
                ..base(&mods, target)
            };
            assert!(!has_nick(&old) && !has_status(&old));
        }
    }

    #[test]
    fn channel_menus_by_permission() {
        use ChannelAction::*;
        let c = ChannelMenu {
            voice: true,
            mine: false,
            may_join: true,
            service_running: true,
            manage: false,
            is_default: false,
            afk_feature: false,
            is_afk: false,
            has_password: false,
            invite: false,
            unread: false,
            muted: false,
        };
        assert_eq!(
            actions(&channel_menu(&c)),
            [MarkRead, Mute, Join, Files, Notifications]
        );
        // For those who may invite, in text and voice channels.
        for voice in [true, false] {
            let m = channel_menu(&ChannelMenu {
                invite: true,
                voice,
                ..c
            });
            assert!(actions(&m).contains(&Invite));
        }
        let m = channel_menu(&ChannelMenu { manage: true, ..c });
        assert_eq!(
            actions(&m),
            [
                MarkRead,
                Mute,
                Join,
                Files,
                Notifications,
                Edit,
                Permissions,
                MakeDefault,
                Delete
            ]
        );
        let m = channel_menu(&ChannelMenu {
            manage: true,
            is_default: true,
            mine: true,
            ..c
        });
        assert_eq!(
            actions(&m),
            [
                MarkRead,
                Mute,
                Leave,
                Files,
                Notifications,
                Edit,
                Permissions
            ]
        );
        let m = channel_menu(&ChannelMenu {
            may_join: false,
            ..c
        });
        assert!(matches!(
            &m[3],
            MenuEntry::Item {
                disabled: true,
                icon: "lock",
                ..
            }
        ));
        let m = channel_menu(&ChannelMenu {
            voice: false,
            manage: true,
            ..c
        });
        assert_eq!(
            actions(&m),
            [
                MarkRead,
                Mute,
                Files,
                Notifications,
                Edit,
                Permissions,
                Delete
            ]
        );
        // Text and voice channels alike: Mute reads as Unmute once muted.
        let label = |m: &[MenuEntry<ChannelAction>]| match &m[1] {
            MenuEntry::Item { label, .. } => label.to_string(),
            _ => String::new(),
        };
        assert_eq!(
            label(&channel_menu(&ChannelMenu { voice: false, ..c })),
            "Mute channel"
        );
        assert_eq!(
            label(&channel_menu(&ChannelMenu {
                voice: false,
                muted: true,
                ..c
            })),
            "Unmute channel"
        );
        // Mark as read is greyed with nothing unread.
        let greyed = |m: &[MenuEntry<ChannelAction>]| {
            matches!(
                &m[0],
                MenuEntry::Item {
                    action: MarkRead,
                    disabled: true,
                    ..
                }
            )
        };
        assert!(greyed(&channel_menu(&c)));
        assert!(!greyed(&channel_menu(&ChannelMenu { unread: true, ..c })));
        // The AFK channel, on servers that have one, for managers only.
        let afk = ChannelMenu {
            manage: true,
            afk_feature: true,
            ..c
        };
        assert!(actions(&channel_menu(&afk)).contains(&MakeAfk));
        assert!(
            !actions(&channel_menu(&ChannelMenu {
                manage: false,
                ..afk
            }))
            .contains(&MakeAfk)
        );
        assert!(
            !actions(&channel_menu(&ChannelMenu {
                voice: false,
                ..afk
            }))
            .contains(&MakeAfk)
        );
        assert!(
            !actions(&channel_menu(&ChannelMenu {
                afk_feature: false,
                ..afk
            }))
            .contains(&MakeAfk)
        );
        let entry = |m: Vec<MenuEntry<ChannelAction>>, wanted: ChannelAction| {
            m.into_iter().find_map(|e| match e {
                MenuEntry::Item {
                    action,
                    disabled,
                    hint,
                    ..
                } if action == wanted => Some((disabled, hint)),
                _ => None,
            })
        };
        assert_eq!(entry(channel_menu(&afk), MakeAfk), Some((false, None)));
        assert_eq!(
            entry(
                channel_menu(&ChannelMenu {
                    is_default: true,
                    ..afk
                }),
                MakeAfk
            ),
            Some((true, Some("Default channel".into())))
        );
        assert_eq!(
            entry(
                channel_menu(&ChannelMenu {
                    has_password: true,
                    ..afk
                }),
                MakeAfk
            ),
            Some((true, Some("Has a password".into())))
        );
        let on = channel_menu(&ChannelMenu {
            is_afk: true,
            ..afk
        });
        assert!(actions(&on).contains(&StopAfk) && !actions(&on).contains(&MakeAfk));
        assert_eq!(
            entry(on, MakeDefault),
            Some((true, Some("AFK channel".into())))
        );
    }

    #[test]
    fn afk_timeouts_read_naturally() {
        assert_eq!(afk_after(15), "after 15 min");
        assert_eq!(afk_after(90), "after 90 min");
        assert_eq!(afk_after(60), "after 1 hour");
        assert_eq!(afk_after(240), "after 4 hours");
    }

    #[test]
    fn timeout_field() {
        assert_eq!(timeout_minutes(" 30 "), Ok(30));
        assert!(timeout_minutes("0").is_err());
        assert!(timeout_minutes("10081").is_err());
        assert!(timeout_minutes("1.5").is_err());
    }

    #[test]
    fn voice_bar_words() {
        let r = Reconnect {
            attempt: 1,
            restarting: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(
            voice_bar_where(false, Some(&Phase::Reconnecting(r)), false, None, false),
            "Restarting…"
        );
        assert_eq!(
            voice_bar_where(true, None, false, None, false),
            "Connection lost"
        );
        assert_eq!(
            voice_bar_where(false, None, true, Some("Lobby"), false),
            "Voice is offline"
        );
        assert_eq!(
            voice_bar_where(false, None, false, Some("Lobby"), false),
            "Lobby"
        );
        assert_eq!(
            voice_bar_where(false, None, false, None, true),
            "Voice is on your other device"
        );
    }

    #[test]
    fn hotkey_conflicts_ignore_modifier_order_and_blanks() {
        let keys = [
            (0, "Control+Shift+KeyM"),
            (1, ""),
            (2, "Shift+Control+KeyM"),
            (3, "F8"),
            (4, "F9"),
            (5, "F8"),
        ];
        assert_eq!(hotkey_conflicts(&keys), [0, 2, 3, 5]);
        assert_eq!(hotkey_label("Control+Shift+KeyM"), "Ctrl + Shift + M");
        assert_eq!(hotkey_label("F8"), "F8");
    }

    #[test]
    fn fingerprints_print_as_hex_pairs() {
        let mut f = [0u8; 32];
        f[0] = 0xab;
        f[31] = 0x01;
        let s = fingerprint(&f);
        assert!(s.starts_with("AB:00:"));
        assert!(s.ends_with(":01"));
        assert_eq!(s.len(), 32 * 3 - 1);
    }
}

// ---- Screen shares and Watch together in the chat ------------------------------

/// Something live in this device's voice channel that a chat card opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Live {
    /// A person's screen share.
    Share(u64),
    Together,
}

/// How a card's first line starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lead {
    /// "ben started sharing", "ben started Watch together".
    Started,
    /// "ben is sharing": the share was on when this device arrived.
    Sharing,
    /// "ben is in control of Watch together": no notice of its start.
    InControl,
}

/// A card above the message box, with Open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveCard {
    pub live: Live,
    /// The person in line 1.
    pub who: u64,
    pub lead: Lead,
    /// Open can't be pressed: as many shares are shown as can be.
    pub full: bool,
}

/// The cards to draw, oldest first (the newest nearest the message box),
/// and how many more are live without one ("2 more are live").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveCards {
    pub cards: Vec<LiveCard>,
    pub more: usize,
}

/// The most cards drawn at once.
pub const LIVE_CARDS: usize = 2;

/// A plain line in the chat about a screen share or Watch together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveLine {
    /// "ben started Watch together: title", to someone already watching.
    WatchStarted { who: u64, title: String },
    /// "ana added title". Show queue goes after it while watching.
    Added { who: u64, title: String },
    /// "ben stopped sharing".
    ShareEnded { who: u64 },
    /// "Watch together ended: title"; no title when nothing played.
    WatchEnded { title: Option<String> },
}

/// Which chat line a key is, so lines of each kind keep their own numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LineKey {
    /// A `watch.notice`, by its serial.
    Notice(u64),
    /// Something the chat saw end, numbered by [`LiveMemory`].
    Ended(u64),
    /// A line about who is in control, by its serial.
    Control(u64),
}

/// How long a plain line stays in the chat.
pub const LINE_FOR: std::time::Duration = std::time::Duration::from_secs(120);

/// The most plain lines shown at once, control lines counted.
pub const LINES: usize = 3;

/// What is live in the channel now, as the chat needs it.
pub struct LiveNow<'a> {
    pub me: u64,
    pub connection: u64,
    /// This device's voice channel.
    pub channel: Option<&'a str>,
    /// Others' shares arriving, the newest last, and those already on.
    pub sharers: &'a [u64],
    pub already: &'a [u64],
    /// The shares shown here.
    pub watched: &'a [u64],
    /// The channel Watch together's state is for, and the session.
    pub watch_channel: Option<&'a str>,
    pub session: Option<&'a invid_core::watch::Session>,
    pub notices: &'a [invid_core::watch::Notice],
}

impl LiveNow<'_> {
    fn session(&self) -> Option<&invid_core::watch::Session> {
        self.session
            .filter(|_| self.channel.is_some() && self.watch_channel == self.channel)
    }
}

/// What the chat remembers of shares and Watch together between frames:
/// when each first appeared (for the cards' order), what ended (for the
/// lines), and how each notice was taken when first seen.
#[derive(Debug, Default)]
pub struct LiveMemory {
    /// Followed once: the first look keeps the notices already there.
    begun: bool,
    connection: u64,
    channel: Option<String>,
    /// When each live thing was first seen, in a count of appearances.
    order: HashMap<Live, u64>,
    appeared: u64,
    /// The last title Watch together played, for its ended line.
    title: Option<String>,
    /// Notices up to this serial belong to an earlier visit or session.
    floor: u64,
    /// Each notice's line, decided when it was first seen.
    decided: HashMap<u64, Option<LiveLine>>,
    /// What ended, numbered, oldest first.
    ended: Vec<(u64, LiveLine)>,
    ends: u64,
}

/// How many ended lines are remembered; more than are ever shown.
const ENDED_KEPT: usize = 8;

impl LiveMemory {
    /// Follows what is live now: what appeared and ended since the last
    /// look, and how new notices read.
    pub fn follow(&mut self, now: &LiveNow) {
        let latest = now.notices.iter().map(|n| n.serial).max().unwrap_or(0);
        if self.connection != now.connection || self.channel.as_deref() != now.channel {
            // Another visit: nothing seen before it ends in its lines.
            let first = !self.begun;
            *self = Self {
                begun: true,
                connection: now.connection,
                channel: now.channel.map(str::to_owned),
                floor: if first { 0 } else { latest },
                ends: self.ends,
                ..Default::default()
            };
        }
        if now.channel.is_none() {
            return;
        }
        // Ended since the last look.
        let mut gone: Vec<Live> = (self.order.keys().copied())
            .filter(|live| match live {
                Live::Share(user) => !now.sharers.contains(user),
                Live::Together => now.session().is_none(),
            })
            .collect();
        gone.sort_by_key(|live| self.order[live]);
        for live in gone {
            self.order.remove(&live);
            let line = match live {
                Live::Share(who) => LiveLine::ShareEnded { who },
                Live::Together => {
                    // The next session's notice is a newer one.
                    self.floor = self.floor.max(latest);
                    LiveLine::WatchEnded {
                        title: self.title.take(),
                    }
                }
            };
            self.ends += 1;
            self.ended.push((self.ends, line));
        }
        if self.ended.len() > ENDED_KEPT {
            self.ended.drain(..self.ended.len() - ENDED_KEPT);
        }
        // Appeared since the last look, shares in the order they started.
        let appearing = (now.sharers.iter())
            .filter(|user| **user != now.me)
            .map(|user| Live::Share(*user))
            .chain(now.session().map(|_| Live::Together));
        for live in appearing {
            if !self.order.contains_key(&live) {
                self.appeared += 1;
                self.order.insert(live, self.appeared);
            }
        }
        if let Some(item) = now.session().and_then(|s| s.current.as_ref()) {
            self.title = Some(item.title.clone());
        }
        // Each new notice in this channel, as it reads when first seen.
        let watching = now.session().is_some_and(|s| s.watching(now.me));
        self.decided
            .retain(|serial, _| now.notices.iter().any(|n| n.serial == *serial));
        for n in now.notices {
            if n.serial <= self.floor || Some(n.channel.as_str()) != now.channel {
                continue;
            }
            self.decided.entry(n.serial).or_insert_with(|| {
                if !n.started {
                    Some(LiveLine::Added {
                        who: n.user,
                        title: n.title.clone(),
                    })
                } else if watching && n.user != now.me {
                    Some(LiveLine::WatchStarted {
                        who: n.user,
                        title: n.title.clone(),
                    })
                } else {
                    // Its card says it, or the control line does.
                    None
                }
            });
        }
    }

    /// The cards for what is live now, after [`LiveMemory::follow`]: a
    /// share of someone else's not shown here, and Watch together while
    /// this device isn't watching it.
    pub fn cards(&self, now: &LiveNow) -> LiveCards {
        if now.channel.is_none() {
            return LiveCards::default();
        }
        let full = now.watched.len() >= invid_core::share::MAX_TILES;
        let mut cards: Vec<(u64, LiveCard)> = Vec::new();
        for user in now.sharers {
            if *user == now.me || now.watched.contains(user) {
                continue;
            }
            cards.push((
                self.order.get(&Live::Share(*user)).copied().unwrap_or(0),
                LiveCard {
                    live: Live::Share(*user),
                    who: *user,
                    lead: if now.already.contains(user) {
                        Lead::Sharing
                    } else {
                        Lead::Started
                    },
                    full,
                },
            ));
        }
        if let Some(session) = now.session().filter(|s| !s.watching(now.me)) {
            // Who started this session, by its newest notice.
            let started = (now.notices.iter().rev())
                .find(|n| {
                    n.started && n.serial > self.floor && Some(n.channel.as_str()) == now.channel
                })
                .map(|n| n.user);
            cards.push((
                self.order.get(&Live::Together).copied().unwrap_or(0),
                LiveCard {
                    live: Live::Together,
                    who: started.unwrap_or(session.controller_id),
                    lead: if started.is_some() {
                        Lead::Started
                    } else {
                        Lead::InControl
                    },
                    full: false,
                },
            ));
        }
        cards.sort_by_key(|(order, _)| *order);
        let more = cards.len().saturating_sub(LIVE_CARDS);
        LiveCards {
            cards: cards.into_iter().skip(more).map(|(_, card)| card).collect(),
            more,
        }
    }

    /// The plain lines there are, keyed, oldest first within each kind.
    pub fn lines(&self, now: &LiveNow) -> Vec<(LineKey, LiveLine)> {
        if now.channel.is_none() {
            return Vec::new();
        }
        let mut notices: Vec<(LineKey, LiveLine)> = (self.decided.iter())
            .filter_map(|(serial, line)| Some((LineKey::Notice(*serial), line.clone()?)))
            .collect();
        notices.sort_by_key(|(key, _)| *key);
        notices.extend(
            (self.ended.iter()).map(|(serial, line)| (LineKey::Ended(*serial), line.clone())),
        );
        notices
    }
}

/// Of the lines there are, those to show at `now`: each stays
/// [`LINE_FOR`] from when it was first seen (`seen`, kept by the caller),
/// and only the newest [`LINES`] show, oldest first. Lines no longer
/// there are forgotten.
pub fn fresh_lines(
    keys: &[LineKey],
    seen: &mut HashMap<LineKey, std::time::Instant>,
    now: std::time::Instant,
) -> Vec<LineKey> {
    seen.retain(|key, _| keys.contains(key));
    let mut fresh: Vec<(std::time::Instant, LineKey)> = keys
        .iter()
        .map(|key| (*seen.entry(*key).or_insert(now), *key))
        .filter(|(at, _)| now.duration_since(*at) < LINE_FOR)
        .collect();
    fresh.sort();
    let skip = fresh.len().saturating_sub(LINES);
    fresh.into_iter().skip(skip).map(|(_, key)| key).collect()
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use invid_core::watch::{Item, Notice, Session};

    const ME: u64 = 1;
    const BEN: u64 = 2;
    const CARA: u64 = 3;

    struct World {
        channel: Option<&'static str>,
        sharers: Vec<u64>,
        already: Vec<u64>,
        watched: Vec<u64>,
        session: Option<Session>,
        notices: Vec<Notice>,
        connection: u64,
    }

    impl World {
        fn new() -> Self {
            Self {
                channel: Some("lobby"),
                sharers: Vec::new(),
                already: Vec::new(),
                watched: Vec::new(),
                session: None,
                notices: Vec::new(),
                connection: 1,
            }
        }

        fn now(&self) -> LiveNow<'_> {
            LiveNow {
                me: ME,
                connection: self.connection,
                channel: self.channel,
                sharers: &self.sharers,
                already: &self.already,
                watched: &self.watched,
                watch_channel: Some("lobby"),
                session: self.session.as_ref(),
                notices: &self.notices,
            }
        }

        fn look(&self, memory: &mut LiveMemory) -> (LiveCards, Vec<LiveLine>) {
            let now = self.now();
            memory.follow(&now);
            let lines = memory.lines(&now).into_iter().map(|(_, l)| l).collect();
            (memory.cards(&now), lines)
        }

        fn notice(&mut self, started: bool, user: u64, title: &str) {
            let serial = self.notices.last().map_or(1, |n| n.serial + 1);
            self.notices.push(Notice {
                serial,
                channel: "lobby".into(),
                started,
                user,
                title: title.into(),
                item: String::new(),
            });
        }
    }

    fn session(controller: u64, viewers: &[u64], title: Option<&str>) -> Session {
        Session {
            controller_id: controller,
            viewers: viewers.to_vec(),
            current: title.map(|t| Item {
                title: t.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn shown(cards: &LiveCards) -> Vec<Live> {
        cards.cards.iter().map(|c| c.live).collect()
    }

    #[test]
    fn a_share_has_a_card_until_it_is_open_and_again_after_leaving_it() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.sharers = vec![BEN];
        let (cards, _) = world.look(&mut memory);
        assert_eq!(
            cards.cards,
            [LiveCard {
                live: Live::Share(BEN),
                who: BEN,
                lead: Lead::Started,
                full: false,
            }]
        );
        // Opened: gone. Left: back.
        world.watched = vec![BEN];
        assert!(world.look(&mut memory).0.cards.is_empty());
        world.watched.clear();
        assert_eq!(shown(&world.look(&mut memory).0), [Live::Share(BEN)]);
    }

    #[test]
    fn no_card_for_your_own_share_nor_outside_voice() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.sharers = vec![ME];
        assert!(world.look(&mut memory).0.cards.is_empty());
        world.sharers = vec![BEN];
        world.channel = None;
        assert!(world.look(&mut memory).0.cards.is_empty());
    }

    #[test]
    fn a_share_already_on_on_arrival_is_sharing() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.sharers = vec![BEN];
        world.already = vec![BEN];
        assert_eq!(world.look(&mut memory).0.cards[0].lead, Lead::Sharing);
    }

    #[test]
    fn watch_together_has_a_card_until_joined_and_again_after_leaving() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.session = Some(session(BEN, &[BEN, CARA], Some("Highlights")));
        world.notice(true, BEN, "Highlights");
        let (cards, lines) = world.look(&mut memory);
        assert_eq!(
            cards.cards,
            [LiveCard {
                live: Live::Together,
                who: BEN,
                lead: Lead::Started,
                full: false,
            }]
        );
        // Its start is on the card, not a line.
        assert!(lines.is_empty());
        world.session = Some(session(BEN, &[BEN, CARA, ME], Some("Highlights")));
        assert!(world.look(&mut memory).0.cards.is_empty());
        world.session = Some(session(BEN, &[BEN, CARA], Some("Highlights")));
        assert_eq!(shown(&world.look(&mut memory).0), [Live::Together]);
    }

    #[test]
    fn watch_together_with_no_notice_says_who_is_in_control() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.session = Some(session(CARA, &[CARA], None));
        let card = world.look(&mut memory).0.cards[0];
        assert_eq!((card.who, card.lead), (CARA, Lead::InControl));
        // A later session's card isn't credited to the first one's notice.
        world.notice(true, BEN, "First");
        world.look(&mut memory);
        world.session = None;
        world.look(&mut memory);
        world.session = Some(session(CARA, &[CARA], None));
        let card = world.look(&mut memory).0.cards[0];
        assert_eq!((card.who, card.lead), (CARA, Lead::InControl));
    }

    #[test]
    fn cards_show_whichever_text_channel_is_read() {
        // Nothing here depends on the text channel on screen: the cards
        // follow the voice channel alone.
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.sharers = vec![BEN];
        world.session = Some(session(CARA, &[CARA], None));
        assert_eq!(world.look(&mut memory).0.cards.len(), 2);
        // Watch together's state for another channel isn't this one's.
        let mut now = world.now();
        now.watch_channel = Some("gaming");
        memory.follow(&now);
        assert_eq!(shown(&memory.cards(&now)), [Live::Share(BEN)]);
    }

    #[test]
    fn more_than_two_collapse_into_a_count_newest_nearest_the_box() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.sharers = vec![BEN];
        world.look(&mut memory);
        world.session = Some(session(CARA, &[CARA], None));
        world.look(&mut memory);
        world.sharers = vec![BEN, CARA];
        let (cards, _) = world.look(&mut memory);
        assert_eq!(shown(&cards), [Live::Together, Live::Share(CARA)]);
        assert_eq!(cards.more, 1);
        world.sharers = vec![BEN, CARA, 4, 5];
        let (cards, _) = world.look(&mut memory);
        assert_eq!(shown(&cards), [Live::Share(4), Live::Share(5)]);
        assert_eq!(cards.more, 3);
    }

    #[test]
    fn open_is_off_with_eight_shares_shown() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.sharers = (10..19).collect();
        world.watched = (10..17).collect();
        assert!(!world.look(&mut memory).0.cards[0].full);
        world.watched = (10..18).collect();
        let (cards, _) = world.look(&mut memory);
        assert_eq!(shown(&cards), [Live::Share(18)]);
        assert!(cards.cards[0].full);
        // Watch together opens whatever the shares.
        world.session = Some(session(CARA, &[CARA], None));
        let (cards, _) = world.look(&mut memory);
        assert!(!cards.cards[1].full);
    }

    #[test]
    fn what_ends_while_here_gets_a_line_and_leaving_says_nothing() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.sharers = vec![BEN, ME];
        world.session = Some(session(CARA, &[CARA, ME], Some("Highlights")));
        world.look(&mut memory);
        world.sharers = vec![ME];
        world.session = None;
        let (cards, lines) = world.look(&mut memory);
        assert!(cards.cards.is_empty());
        assert_eq!(
            lines,
            [
                LiveLine::ShareEnded { who: BEN },
                LiveLine::WatchEnded {
                    title: Some("Highlights".into())
                }
            ]
        );
        // Your own share ending says nothing here.
        world.sharers.clear();
        assert_eq!(world.look(&mut memory).1.len(), 2);
        // Leaving voice isn't an end, and forgets what was told.
        world.sharers = vec![BEN];
        world.look(&mut memory);
        world.channel = None;
        world.sharers.clear();
        assert!(world.look(&mut memory).1.is_empty());
        world.channel = Some("lobby");
        assert!(world.look(&mut memory).1.is_empty());
    }

    #[test]
    fn notices_read_as_lines_by_what_was_true_when_they_came() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.session = Some(session(BEN, &[BEN, ME], Some("One")));
        world.look(&mut memory);
        // Already watching: its start is a line. Your own start isn't.
        world.notice(true, BEN, "Two");
        world.notice(true, ME, "Three");
        world.notice(false, CARA, "Four");
        assert_eq!(
            world.look(&mut memory).1,
            [
                LiveLine::WatchStarted {
                    who: BEN,
                    title: "Two".into()
                },
                LiveLine::Added {
                    who: CARA,
                    title: "Four".into()
                }
            ]
        );
        // Leaving later doesn't change how they read.
        world.session = Some(session(BEN, &[BEN], Some("One")));
        assert_eq!(world.look(&mut memory).1.len(), 2);
        // A notice for another channel isn't this one's.
        world.notices.push(Notice {
            serial: 9,
            channel: "gaming".into(),
            started: false,
            user: CARA,
            title: "Elsewhere".into(),
            item: String::new(),
        });
        assert_eq!(world.look(&mut memory).1.len(), 2);
    }

    #[test]
    fn a_reconnect_or_another_channel_starts_afresh() {
        let mut memory = LiveMemory::default();
        let mut world = World::new();
        world.notice(false, CARA, "Old");
        assert_eq!(world.look(&mut memory).1.len(), 1);
        world.connection = 2;
        assert!(world.look(&mut memory).1.is_empty());
        world.notice(false, CARA, "New");
        assert_eq!(world.look(&mut memory).1.len(), 1);
    }

    #[test]
    fn lines_go_after_two_minutes_and_only_the_newest_three_show() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut seen = HashMap::new();
        let keys = [LineKey::Notice(1), LineKey::Control(1)];
        assert_eq!(fresh_lines(&keys, &mut seen, start), keys);
        let later = start + Duration::from_secs(60);
        let keys = [
            LineKey::Notice(1),
            LineKey::Control(1),
            LineKey::Notice(2),
            LineKey::Ended(1),
        ];
        assert_eq!(
            fresh_lines(&keys, &mut seen, later),
            [LineKey::Control(1), LineKey::Notice(2), LineKey::Ended(1)]
        );
        // The first two go at two minutes; the others stay.
        let gone = start + LINE_FOR;
        assert_eq!(
            fresh_lines(&keys, &mut seen, gone),
            [LineKey::Notice(2), LineKey::Ended(1)]
        );
        // A line no longer there is forgotten.
        fresh_lines(&[LineKey::Ended(1)], &mut seen, gone);
        assert_eq!(seen.len(), 1);
    }
}

// ---- The pane a share or Watch together shows in --------------------------------

// Heights are in 100% pixels, so the interface scale counts: a 1280 x 800
// window at 150% is 853 x 533. "The column" is what is under the channel's
// header: the pane, then the messages and the message box.

/// What the pane takes besides its video: the title row (37.5, two lines of
/// text), the controls row (28), the gaps between the three rows (2 x 10),
/// the padding (2 x 12) and the border.
pub const PANE_ROWS: f32 = 110.5;
/// The gap between the pane's rows.
pub const PANE_GAP: f32 = 10.;
/// What the video leaves for the messages and the message box together.
const CHAT_ROOM: f32 = 150.;
/// With less than this the chat isn't usable beside the video.
const CHAT_LEAST: f32 = 110.;
/// The box shown in the place of a video that plays in its own window.
pub const NOTE_HEIGHT: f32 = 96.;
/// The most, and the least, the queue takes under that box.
const UNDER_MOST: f32 = 160.;
const UNDER_LEAST: f32 = 80.;
/// In windows under this height the chat can be hidden.
pub const SMALL_UNDER: f32 = 700.;

/// The height of the large pane's video in a window `window` high whose
/// column is `column` high: 42% of the window, between 200 and 480, but
/// never so much that the chat gets under 150, unless that takes it under
/// 200. A share and Watch together use the same, so they are laid out alike.
/// A provider that asks for more has its player at `least` as high.
pub fn video_height(window: f32, column: f32, least: f32) -> f32 {
    let video = (0.42 * window).clamp(200., 480.);
    (video.min(column - PANE_ROWS - CHAT_ROOM)).max(least.max(200.))
}

/// What the large pane holds between its title and its controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holds {
    /// The video, or a column at its height.
    Video,
    /// The box of a video in its own window.
    Note,
    /// That box, with the queue under it.
    NoteAndQueue,
}

/// How the chat shows under the large pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatPart {
    #[default]
    Shown,
    /// The pane fills the column.
    Hidden,
    /// In the video's place, between the pane's rows and the window's
    /// bottom: shown in a window too small for both.
    Instead,
}

/// How the large pane and the chat share the column.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub chat: ChatPart,
    /// The window is small enough for a button that hides the chat.
    pub small: bool,
    /// The video box. With the chat hidden it takes what is left instead.
    pub video: f32,
    /// The most the queue takes under a [`Holds::NoteAndQueue`] box.
    pub under: f32,
    /// What is left for the messages and the message box.
    pub chat_height: f32,
}

/// Shares out a `column` in a window `window` high. The chat shows or not
/// as the person chose; while they haven't, it is hidden where the pane
/// would leave it under 110. Chosen there, it takes the video's place, so
/// the message box is never pushed off the window. A larger window always
/// shows both. `least` is as for [`video_height`].
pub fn room(window: f32, column: f32, holds: Holds, least: f32, choice: Option<bool>) -> Room {
    let small = window < SMALL_UNDER;
    let video = video_height(window, column, least);
    let beside_note = column - PANE_ROWS - NOTE_HEIGHT - PANE_GAP;
    let under = (beside_note - CHAT_ROOM).clamp(UNDER_LEAST, UNDER_MOST);
    let left = column
        - PANE_ROWS
        - match holds {
            Holds::Video => video,
            Holds::Note => NOTE_HEIGHT,
            Holds::NoteAndQueue => NOTE_HEIGHT + PANE_GAP + under,
        };
    let fits = !small || left >= CHAT_LEAST;
    let chat = match (choice.unwrap_or(fits) || !small, fits) {
        (false, _) => ChatPart::Hidden,
        (true, true) => ChatPart::Shown,
        (true, false) => ChatPart::Instead,
    };
    Room {
        chat,
        small,
        video,
        under: match chat {
            ChatPart::Hidden => beside_note.clamp(0., UNDER_MOST),
            _ => under,
        },
        chat_height: match chat {
            ChatPart::Hidden => 0.,
            ChatPart::Shown => left,
            // The rows without the video, and without its gap.
            ChatPart::Instead => column - PANE_ROWS + PANE_GAP,
        },
    }
}

/// How high the message box's text may grow, and what waits above it in
/// the box (files, a link's card), in a chat `chat` high, so the box stays
/// inside it. `strip` is the "Replying to" row; `waiting`, whether anything
/// waits.
pub fn message_box_room(chat: f32, strip: bool, waiting: bool) -> (f32, f32) {
    // Under the box, its padding and border, and the strip.
    let free = chat - 16. - 10. - if strip { 30. } else { 0. };
    let text = (free - if waiting { 120. } else { 24. }).clamp(36., 200.);
    (text, (free - text).max(0.))
}

/// The content width from which the controls row has room for the time.
pub const TIME_FROM: f32 = 500.;
/// The content width from which it has room for the volume's slider, and
/// for 8px between the controls.
pub const SLIDER_FROM: f32 = 418.;

/// The content width from which it has room to seek. With less, as in the
/// smallest window at the largest interface size, the skip button goes too
/// where full screen has it.
pub const SEEK_FROM: f32 = 270.;

/// Something the hidden chat has to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum News {
    /// A card for something live.
    Card(Live),
    Line(LineKey),
}

/// What of a channel's chat was there when it was last on screen, to say
/// when something arrived since.
#[derive(Debug, Default)]
pub struct Arrivals {
    channel: Option<String>,
    /// The newest message then; `None` until the channel's are loaded.
    message: Option<u64>,
    known: HashSet<News>,
}

impl Arrivals {
    /// Whether something arrived while the chat is `hidden`. `newest` is the
    /// newest message's id and the newest from someone else (0 for none),
    /// or `None` while they load; `there`, the cards and lines there are;
    /// `open`, what is live and open here, which is no news once left.
    pub fn look(
        &mut self,
        hidden: bool,
        channel: Option<&str>,
        newest: Option<(u64, u64)>,
        there: &[News],
        open: &[Live],
    ) -> bool {
        let open = open.iter().map(|live| News::Card(*live));
        if !hidden || self.channel.as_deref() != channel {
            self.channel = channel.map(str::to_owned);
            self.message = newest.map(|(id, _)| id);
            self.known = there.iter().copied().chain(open).collect();
            return false;
        }
        let open: Vec<News> = open.collect();
        // Ended: the same person going live again is news.
        self.known.retain(|n| there.contains(n) || open.contains(n));
        self.known.extend(open);
        if self.message.is_none() {
            self.message = newest.map(|(id, _)| id);
        }
        let message = newest
            .zip(self.message)
            .is_some_and(|((_, theirs), seen)| theirs > seen);
        message || there.iter().any(|n| !self.known.contains(n))
    }
}

/// The content width, in 100% pixels, from which a column fits beside the
/// pane's video. Under it, the column takes the video's place.
pub const BESIDE_FROM: f32 = 900.;

/// How a part of the pane's side column shows: Watch together's queue, or
/// the small tiles of the other things open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnPart {
    /// Nothing is in it, and there is no button for it.
    Empty,
    Closed,
    /// Open, beside the video.
    Beside,
    /// Open, in the video's place.
    Instead,
}

impl ColumnPart {
    pub fn open(self) -> bool {
        matches!(self, Self::Beside | Self::Instead)
    }
}

/// How the queue shows with `queued` items in a pane whose content is
/// `width` 100% pixels wide: as the person chose for this session, or open
/// where it fits beside the video while they haven't chosen.
pub fn queue_panel(width: f32, choice: Option<bool>, queued: usize) -> ColumnPart {
    let fits = width >= BESIDE_FROM;
    if queued == 0 {
        ColumnPart::Empty
    } else if !choice.unwrap_or(fits) {
        ColumnPart::Closed
    } else if fits {
        ColumnPart::Beside
    } else {
        ColumnPart::Instead
    }
}

/// How the small tiles of the `others` things open show: always beside
/// the video where they fit; under that width only while `opened` with
/// their button, in the video's place.
pub fn others_panel(width: f32, opened: bool, others: usize) -> ColumnPart {
    queue_panel(width, Some(opened || width >= BESIDE_FROM), others)
}

/// Which of the things open here is large, and in what order they were
/// opened. This device's own choice: nothing of it is told to the server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// The things open, the one opened last at the end.
    order: Vec<Live>,
    /// Always one of `order`, and there whenever anything is open.
    large: Option<Live>,
}

impl Layout {
    /// Takes in what is `open` now, however it was opened or ended: what
    /// is new becomes large, and when the large one went, the one opened
    /// last of the rest does. Says whether another is large than before.
    pub fn follow(&mut self, open: &[Live]) -> bool {
        let before = self.large;
        self.order.retain(|live| open.contains(live));
        for live in open {
            if !self.order.contains(live) {
                self.order.push(*live);
                self.large = Some(*live);
            }
        }
        if self.large.is_none_or(|live| !self.order.contains(&live)) {
            self.large = self.order.last().copied();
        }
        self.large != before
    }

    /// Makes `live` the large one, if it is open.
    pub fn make_large(&mut self, live: Live) {
        if self.order.contains(&live) {
            self.large = Some(live);
        }
    }

    pub fn large(&self) -> Option<Live> {
        self.large
    }

    /// The small ones, in the order they were opened.
    pub fn others(&self) -> Vec<Live> {
        let others = self.order.iter().copied();
        others.filter(|live| Some(*live) != self.large).collect()
    }
}

/// What "Stop for everyone?" says: who it ends for and what it clears, or,
/// on a server that can't end it (no `watch.stop`), what it does instead.
pub fn stop_question(people: usize, queued: usize, ends: bool) -> String {
    if !ends {
        return "This stops the video and clears the queue. The others stay until they leave."
            .into();
    }
    let people = match people {
        1 => "1 person".to_string(),
        n => format!("{n} people"),
    };
    match queued {
        0 => format!("This ends Watch together for {people}."),
        1 => format!("This ends Watch together for {people} and clears the 1 video in the queue."),
        n => {
            format!("This ends Watch together for {people} and clears the {n} videos in the queue.")
        }
    }
}

// ---- When there is no video to show ---------------------------------------------

/// Why Watch together can't play on a Windows without WebView2.
#[cfg_attr(not(any(windows, test, feature = "preview")), allow(dead_code))]
pub const NEEDS_WEBVIEW2: &str = "Install Microsoft Edge WebView2 to watch together.";

/// Why Play can't, on the same Windows.
#[cfg_attr(not(any(windows, test, feature = "preview")), allow(dead_code))]
pub const PLAY_NEEDS_WEBVIEW2: &str = "Install Microsoft Edge WebView2 to play links here.";

/// What the button under the words does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remedy {
    /// The next in the queue, for everyone.
    Skip,
    /// `/watch ` in the message box, as + › Watch together.
    AddLink,
    /// Start the player, or the share, again; or load the link again.
    TryAgain,
}

/// Said in the video's place when there is no video to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CantPlay {
    pub icon: &'static str,
    pub words: String,
    pub remedy: Option<Remedy>,
}

/// What decides whether Watch together can play here.
#[derive(Clone, Copy, Debug)]
pub struct TogetherNow<'a> {
    /// The session has a current item.
    pub item: bool,
    /// Who is in control, when it isn't you.
    pub controller: Option<&'a str>,
    /// Why the player couldn't start, in words.
    pub unavailable: Option<&'a str>,
    /// The player's error code for the current item.
    pub error: Option<&'a str>,
    /// The service whose player has too little room.
    pub cramped: Option<&'a str>,
}

/// Why Watch together shows no video, if it can't. An empty queue comes
/// before a player that couldn't start: there is nothing to play yet.
pub fn together_cant_play(now: TogetherNow) -> Option<CantPlay> {
    let yours = |remedy| now.controller.is_none().then_some(remedy);
    if !now.item {
        return Some(CantPlay {
            icon: "playlist_play",
            words: match now.controller {
                None => "The queue is empty. Add a link with /watch.".into(),
                Some(name) => format!("The queue is empty. {name} can add a link."),
            },
            remedy: yours(Remedy::AddLink),
        });
    }
    if let Some(why) = now.unavailable {
        return Some(CantPlay {
            icon: "warning",
            words: why.to_owned(),
            remedy: Some(Remedy::TryAgain),
        });
    }
    let Some(code) = now.error else {
        return now.cramped.map(needs_room);
    };
    let words = error_words(code);
    Some(CantPlay {
        icon: "warning",
        words: match now.controller {
            Some(name) if blocked(code) || code == OFFLINE => {
                format!("{words} {name} can skip it.")
            }
            _ => words.into(),
        },
        remedy: yours(Remedy::Skip),
    })
}

/// Why the personal player shows no video, if it can't: the player
/// couldn't start (`unavailable`, in words), gave an `error` code, or has
/// too little room for the service named by `cramped`. Trying again helps
/// unless the video itself or the room is the reason.
pub fn personal_cant_play(
    unavailable: Option<&str>,
    error: Option<&str>,
    cramped: Option<&str>,
) -> Option<CantPlay> {
    if let (None, None, Some(service)) = (unavailable, error, cramped) {
        return Some(needs_room(service));
    }
    let (words, again) = match (unavailable, error) {
        (Some(why), _) => (why, true),
        (None, Some(code)) => (error_words(code), !blocked(code) && !gone(code)),
        (None, None) => return None,
    };
    Some(CantPlay {
        icon: "warning",
        words: words.to_owned(),
        remedy: again.then_some(Remedy::TryAgain),
    })
}

/// What a player too small for its `service` says; it goes on by itself.
fn needs_room(service: &str) -> CantPlay {
    CantPlay {
        icon: "open_in_full",
        words: format!("{service} needs a larger player. Give it more room to go on."),
        remedy: None,
    }
}

/// What a share without a picture says: that it waits for the first, or
/// why it can't be shown.
pub fn share_cant_show(name: &str, failure: Option<&str>) -> CantPlay {
    match failure {
        Some(why) => CantPlay {
            icon: "warning",
            words: why.to_owned(),
            remedy: Some(Remedy::TryAgain),
        },
        None => CantPlay {
            icon: "cast",
            words: format!("Waiting for {name}'s screen…"),
            remedy: None,
        },
    }
}

/// YouTube's codes for a video that plays only on its own site.
fn blocked(code: &str) -> bool {
    matches!(code, "youtube-101" | "youtube-150" | "youtube-153")
}

/// The providers' codes for a video that isn't there.
fn gone(code: &str) -> bool {
    code == "youtube-100"
}

/// Twitch's channel isn't live.
const OFFLINE: &str = "twitch-offline";

/// The player's error, in words.
fn error_words(code: &str) -> &'static str {
    match code {
        code if blocked(code) => "Its owner doesn't allow it to play outside YouTube.",
        code if gone(code) => "This video was removed or made private.",
        "youtube-2" | "youtube-5" => "YouTube couldn't play this video.",
        OFFLINE => "This channel isn't live right now.",
        "twitch-silent" => "Twitch didn't play this. It may have been removed.",
        "spotify-silent" => "Spotify didn't play this. It may have been removed.",
        "unreachable" => "The player couldn't reach the site.",
        _ => "This can't be played here.",
    }
}

#[cfg(test)]
mod cant_play_tests {
    use super::*;

    const PLAYS: TogetherNow = TogetherNow {
        item: true,
        controller: None,
        unavailable: None,
        error: None,
        cramped: None,
    };
    const BENS: TogetherNow = TogetherNow {
        controller: Some("ben"),
        ..PLAYS
    };

    fn says(now: TogetherNow) -> (&'static str, String, Option<Remedy>) {
        let state = together_cant_play(now).expect("a reason");
        (state.icon, state.words, state.remedy)
    }

    #[test]
    fn nothing_is_said_while_it_plays() {
        assert_eq!(together_cant_play(PLAYS), None);
        assert_eq!(together_cant_play(BENS), None);
    }

    #[test]
    fn a_blocked_video_is_skipped_by_the_person_in_control() {
        for code in ["youtube-101", "youtube-150", "youtube-153"] {
            let error = Some(code);
            assert_eq!(
                says(TogetherNow { error, ..PLAYS }),
                (
                    "warning",
                    "Its owner doesn't allow it to play outside YouTube.".into(),
                    Some(Remedy::Skip)
                )
            );
            assert_eq!(
                says(TogetherNow { error, ..BENS }),
                (
                    "warning",
                    "Its owner doesn't allow it to play outside YouTube. ben can skip it.".into(),
                    None
                )
            );
        }
    }

    #[test]
    fn any_other_error_is_in_words() {
        for (code, words) in [
            ("youtube-100", "This video was removed or made private."),
            ("youtube-2", "YouTube couldn't play this video."),
            ("youtube-5", "YouTube couldn't play this video."),
            ("unreachable", "The player couldn't reach the site."),
            (
                "twitch-silent",
                "Twitch didn't play this. It may have been removed.",
            ),
            ("soundcloud", "This can't be played here."),
        ] {
            let error = Some(code);
            let expected = |remedy| ("warning", words.to_owned(), remedy);
            assert_eq!(
                says(TogetherNow { error, ..PLAYS }),
                expected(Some(Remedy::Skip))
            );
            assert_eq!(says(TogetherNow { error, ..BENS }), expected(None));
        }
    }

    #[test]
    fn a_channel_that_isnt_live_is_skipped_by_the_person_in_control() {
        let error = Some("twitch-offline");
        // Room makes no difference to it.
        let cramped = Some("Twitch");
        let said = says(TogetherNow {
            error,
            cramped,
            ..PLAYS
        });
        assert_eq!(said.1, "This channel isn't live right now.");
        assert_eq!(said.2, Some(Remedy::Skip));
        let said = says(TogetherNow { error, ..BENS });
        assert_eq!(
            said.1,
            "This channel isn't live right now. ben can skip it."
        );
        assert_eq!(said.2, None);
        let said = says(TogetherNow { cramped, ..PLAYS });
        assert_eq!(
            said.1,
            "Twitch needs a larger player. Give it more room to go on."
        );
        assert_eq!(said.2, None);
    }

    #[test]
    fn the_personal_player_tries_again_unless_the_video_is_the_reason() {
        assert_eq!(personal_cant_play(None, None, None), None);
        let cramped = personal_cant_play(None, None, Some("Twitch")).expect("a reason");
        assert_eq!(
            cramped.words,
            "Twitch needs a larger player. Give it more room to go on."
        );
        assert_eq!(cramped.remedy, None);
        let says = |unavailable, error| {
            let state = personal_cant_play(unavailable, error, Some("Twitch")).expect("a reason");
            (state.words, state.remedy)
        };
        assert_eq!(
            says(Some(PLAY_NEEDS_WEBVIEW2), Some("unreachable")),
            (PLAY_NEEDS_WEBVIEW2.into(), Some(Remedy::TryAgain))
        );
        for (code, words, again) in [
            ("unreachable", "The player couldn't reach the site.", true),
            ("provider", "This can't be played here.", true),
            ("twitch-offline", "This channel isn't live right now.", true),
            (
                "youtube-100",
                "This video was removed or made private.",
                false,
            ),
            (
                "youtube-150",
                "Its owner doesn't allow it to play outside YouTube.",
                false,
            ),
        ] {
            let remedy = again.then_some(Remedy::TryAgain);
            assert_eq!(says(None, Some(code)), (words.into(), remedy), "{code}");
        }
    }

    #[test]
    fn an_empty_queue_says_who_can_add_a_link() {
        // Whatever the player said before.
        for (unavailable, error) in [(None, None), (Some(NEEDS_WEBVIEW2), Some("youtube-150"))] {
            let empty = |now| TogetherNow {
                item: false,
                unavailable,
                error,
                ..now
            };
            assert_eq!(
                says(empty(PLAYS)),
                (
                    "playlist_play",
                    "The queue is empty. Add a link with /watch.".into(),
                    Some(Remedy::AddLink)
                )
            );
            assert_eq!(
                says(empty(BENS)),
                (
                    "playlist_play",
                    "The queue is empty. ben can add a link.".into(),
                    None
                )
            );
        }
    }

    #[test]
    fn a_player_that_couldnt_start_is_tried_again_by_anyone() {
        for now in [PLAYS, BENS] {
            assert_eq!(
                says(TogetherNow {
                    unavailable: Some(NEEDS_WEBVIEW2),
                    ..now
                }),
                (
                    "warning",
                    "Install Microsoft Edge WebView2 to watch together.".into(),
                    Some(Remedy::TryAgain)
                )
            );
        }
    }

    #[test]
    fn a_share_waits_or_says_why_it_cant_be_shown() {
        assert_eq!(
            share_cant_show("ben", None),
            CantPlay {
                icon: "cast",
                words: "Waiting for ben's screen…".into(),
                remedy: None
            }
        );
        let why = "This screen share can't be shown. The video codec couldn't start.";
        assert_eq!(
            share_cant_show("ben", Some(why)),
            CantPlay {
                icon: "warning",
                words: why.into(),
                remedy: Some(Remedy::TryAgain)
            }
        );
    }
}

#[cfg(test)]
mod pane_tests {
    use super::*;

    /// The title bar (64) and the channel's header (72).
    const ABOVE: f32 = 136.;

    fn room_at(height: f32, scale: f32, holds: Holds, choice: Option<bool>) -> Room {
        let window = height / scale;
        room(window, window - ABOVE, holds, 0., choice)
    }

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 0.1, "{a} is not {b}");
    }

    #[test]
    fn the_video_leaves_the_chat_its_room() {
        // 1280 x 800: 42% of the window.
        near(video_height(800., 664., 0.), 336.);
        // 940 x 600: 464 - 110.5 - 150, not 42% (252).
        near(video_height(600., 464., 0.), 203.5);
        // 1280 x 800 at 150%, 533 high: 200, not 136.8.
        near(video_height(533.33, 397.33, 0.), 200.);
        // Never over 480.
        near(video_height(1600., 1464., 0.), 480.);
    }

    #[test]
    fn the_chat_starts_hidden_only_where_it_would_get_under_110() {
        let at = |height, scale| room_at(height, scale, Holds::Video, None);
        let room = at(800., 1.);
        assert_eq!((room.chat, room.small), (ChatPart::Shown, false));
        near(room.chat_height, 217.5);
        let room = at(600., 1.);
        assert_eq!((room.chat, room.small), (ChatPart::Shown, true));
        near(room.chat_height, 150.);
        // 86.8 would be left.
        assert_eq!(at(800., 1.5).chat, ChatPart::Hidden);
        assert_eq!(at(600., 1.25).chat, ChatPart::Hidden);
        assert_eq!(at(600., 1.5).chat, ChatPart::Hidden);
        // Either side of 110.
        assert_eq!(at(557., 1.).chat, ChatPart::Shown);
        assert_eq!(at(556., 1.).chat, ChatPart::Hidden);
    }

    #[test]
    fn a_player_that_needs_300_gets_it_from_the_chat() {
        let at = |window: f32, choice| room(window, window - ABOVE, Holds::Video, 300., choice);
        // The least window: the chat gives way, and the pane fills it.
        let room = at(600., None);
        assert_eq!((room.chat, room.small), (ChatPart::Hidden, true));
        let filled = 600. - ABOVE - PANE_ROWS;
        assert!(filled >= 300., "{filled}");
        // From 657 both fit.
        let room = at(657., None);
        assert_eq!(room.chat, ChatPart::Shown);
        near(room.video, 300.);
        near(room.chat_height, 110.5);
        assert_eq!(at(656., None).chat, ChatPart::Hidden);
        near(at(700., None).video, 300.);
        // Where 42% is more it stays that.
        near(at(800., None).video, 336.);
    }

    #[test]
    fn the_choice_about_the_chat_counts_in_small_windows_only() {
        let at = |height, choice| room_at(height, 1., Holds::Video, choice);
        assert_eq!(at(600., Some(false)).chat, ChatPart::Hidden);
        assert_eq!(at(600., Some(true)).chat, ChatPart::Shown);
        assert_eq!(at(699., Some(false)).chat, ChatPart::Hidden);
        assert_eq!(at(700., Some(false)).chat, ChatPart::Shown);
        assert!(!at(700., None).small);
        // Shown where both don't fit: the chat has the video's place.
        let room = at(480., Some(true));
        assert_eq!(room.chat, ChatPart::Instead);
        near(room.chat_height, 243.5);
    }

    #[test]
    fn at_every_scale_the_message_box_fits_and_the_video_has_200_real_pixels() {
        // The typing line, a one-line message box and the padding under it.
        const BOX: f32 = 24. + 46. + 16.;
        for percent in 80..=150 {
            let scale = percent as f32 / 100.;
            for height in [600., 800.] {
                let column = height / scale - ABOVE;
                for holds in [Holds::Video, Holds::Note, Holds::NoteAndQueue] {
                    for choice in [None, Some(true), Some(false)] {
                        let room = room_at(height, scale, holds, choice);
                        let at = format!("{height} at {percent}%, {holds:?}, {choice:?}: {room:?}");
                        let content = match (room.chat, holds) {
                            (ChatPart::Hidden, _) => column - PANE_ROWS,
                            (ChatPart::Instead, _) => -PANE_GAP,
                            (_, Holds::Video) => room.video,
                            (_, Holds::Note) => NOTE_HEIGHT,
                            (_, Holds::NoteAndQueue) => NOTE_HEIGHT + PANE_GAP + room.under,
                        };
                        // The pane and the chat are the column, no more.
                        near(PANE_ROWS + content + room.chat_height, column);
                        match room.chat {
                            ChatPart::Hidden => assert!(content * scale >= 200., "{at}"),
                            _ => assert!(room.chat_height >= BOX, "{at}"),
                        }
                        if room.chat == ChatPart::Shown && holds == Holds::Video {
                            assert!(room.video * scale >= 160., "{at}");
                            assert!(room.video >= 200., "{at}");
                        }
                        if choice.is_none() {
                            assert_ne!(room.chat, ChatPart::Instead, "{at}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_message_box_and_what_waits_in_it_stay_inside_the_chat() {
        assert_eq!(message_box_room(400., false, false), (200., 174.));
        for chat in 110..=600 {
            for (strip, waiting) in [(false, false), (true, false), (false, true), (true, true)] {
                let (text, above) = message_box_room(chat as f32, strip, waiting);
                assert!((36. ..=200.).contains(&text));
                let above = if waiting { above } else { 0. };
                let strip = if strip { 30. } else { 0. };
                assert!(strip + above + text + 26. <= chat as f32);
            }
        }
    }

    #[test]
    fn a_hidden_chat_tells_of_what_arrived_since() {
        const CARD: News = News::Card(Live::Share(3));
        const LINE: News = News::Line(LineKey::Notice(1));
        let mut chat = Arrivals::default();
        let lobby = Some("lobby");
        // Hidden from the first look: what is there is no news.
        assert!(!chat.look(true, lobby, None, &[CARD], &[]));
        assert!(!chat.look(true, lobby, Some((5, 5)), &[CARD], &[]));
        // Your own message, then someone else's.
        assert!(!chat.look(true, lobby, Some((6, 5)), &[CARD], &[]));
        assert!(chat.look(true, lobby, Some((7, 7)), &[CARD], &[]));
        // Shown, then hidden again: seen.
        assert!(!chat.look(false, lobby, Some((7, 7)), &[CARD], &[]));
        assert!(!chat.look(true, lobby, Some((7, 7)), &[CARD], &[]));
        assert!(chat.look(true, lobby, Some((7, 7)), &[CARD, LINE], &[]));
        assert!(!chat.look(false, lobby, Some((7, 7)), &[LINE], &[]));
        // Opened from elsewhere, then left: its card is no news.
        assert!(!chat.look(true, lobby, Some((7, 7)), &[LINE], &[Live::Share(3)]));
        assert!(!chat.look(true, lobby, Some((7, 7)), &[LINE, CARD], &[]));
        // Ended, then live again.
        assert!(!chat.look(true, lobby, Some((7, 7)), &[LINE], &[]));
        assert!(chat.look(true, lobby, Some((7, 7)), &[LINE, CARD], &[]));
        // Another channel starts afresh.
        assert!(!chat.look(true, Some("den"), Some((90, 90)), &[CARD], &[]));
    }

    #[test]
    fn the_queue_starts_open_where_it_fits_beside_the_video() {
        assert_eq!(queue_panel(948., None, 3), ColumnPart::Beside);
        assert_eq!(queue_panel(900., None, 3), ColumnPart::Beside);
        assert_eq!(queue_panel(899., None, 3), ColumnPart::Closed);
    }

    #[test]
    fn the_choice_about_the_queue_wins_over_the_width() {
        assert_eq!(queue_panel(948., Some(false), 3), ColumnPart::Closed);
        assert_eq!(queue_panel(948., Some(true), 3), ColumnPart::Beside);
        assert_eq!(queue_panel(608., Some(true), 3), ColumnPart::Instead);
        assert_eq!(queue_panel(608., Some(false), 3), ColumnPart::Closed);
    }

    #[test]
    fn an_empty_queue_has_no_panel_and_no_button() {
        for choice in [None, Some(true), Some(false)] {
            for width in [608., 948.] {
                assert_eq!(queue_panel(width, choice, 0), ColumnPart::Empty);
            }
        }
        assert!(!ColumnPart::Empty.open() && !ColumnPart::Closed.open());
        assert!(ColumnPart::Beside.open() && ColumnPart::Instead.open());
    }

    #[test]
    fn the_others_are_beside_the_video_or_behind_their_button() {
        assert_eq!(others_panel(948., false, 2), ColumnPart::Beside);
        assert_eq!(others_panel(948., true, 2), ColumnPart::Beside);
        assert_eq!(others_panel(899., false, 2), ColumnPart::Closed);
        assert_eq!(others_panel(899., true, 2), ColumnPart::Instead);
        assert_eq!(others_panel(948., true, 0), ColumnPart::Empty);
        assert_eq!(others_panel(608., true, 0), ColumnPart::Empty);
    }

    const BEN: Live = Live::Share(2);
    const CARA: Live = Live::Share(3);

    #[test]
    fn the_one_opened_last_is_large() {
        let mut layout = Layout::default();
        assert!(!layout.follow(&[]));
        assert_eq!(layout.large(), None);
        assert!(layout.follow(&[BEN]));
        assert_eq!((layout.large(), layout.others()), (Some(BEN), vec![]));
        // Wherever it is among what is open.
        assert!(layout.follow(&[CARA, BEN]));
        assert_eq!(layout.large(), Some(CARA));
        assert!(layout.follow(&[CARA, BEN, Live::Together]));
        assert_eq!(layout.large(), Some(Live::Together));
        assert_eq!(layout.others(), [BEN, CARA]);
        // Nothing changed.
        assert!(!layout.follow(&[CARA, BEN, Live::Together]));
        assert_eq!(layout.large(), Some(Live::Together));
    }

    #[test]
    fn a_small_one_made_large_stays_so() {
        let mut layout = Layout::default();
        let open = [BEN, Live::Together];
        layout.follow(&open);
        layout.make_large(BEN);
        assert!(!layout.follow(&open));
        assert_eq!(layout.large(), Some(BEN));
        assert_eq!(layout.others(), [Live::Together]);
        // Already large, or not open: nothing changes.
        layout.make_large(BEN);
        layout.make_large(CARA);
        assert_eq!(layout.large(), Some(BEN));
    }

    #[test]
    fn the_one_opened_last_of_the_rest_takes_over() {
        let mut layout = Layout::default();
        layout.follow(&[BEN]);
        layout.follow(&[BEN, Live::Together]);
        layout.follow(&[BEN, Live::Together, CARA]);
        layout.make_large(BEN);
        assert!(layout.follow(&[Live::Together, CARA]));
        assert_eq!(layout.large(), Some(CARA));
        assert!(layout.follow(&[Live::Together]));
        assert_eq!(layout.large(), Some(Live::Together));
        assert!(layout.follow(&[]));
        assert_eq!(layout, Layout::default());
    }

    #[test]
    fn a_small_one_that_ends_is_dropped_and_opened_again_is_large() {
        let mut layout = Layout::default();
        layout.follow(&[BEN]);
        layout.follow(&[BEN, Live::Together]);
        assert!(!layout.follow(&[Live::Together]));
        assert_eq!(layout.large(), Some(Live::Together));
        assert!(layout.others().is_empty());
        layout.follow(&[BEN, Live::Together]);
        assert_eq!(layout.large(), Some(BEN));
    }

    #[test]
    fn stopping_for_everyone_says_who_and_what_it_clears() {
        assert_eq!(
            stop_question(2, 3, true),
            "This ends Watch together for 2 people and clears the 3 videos in the queue."
        );
        assert_eq!(
            stop_question(1, 1, true),
            "This ends Watch together for 1 person and clears the 1 video in the queue."
        );
        assert_eq!(
            stop_question(3, 0, true),
            "This ends Watch together for 3 people."
        );
        assert_eq!(
            stop_question(2, 3, false),
            "This stops the video and clears the queue. The others stay until they leave."
        );
    }
}
