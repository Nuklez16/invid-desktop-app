//! Moderation of other members: what the local member may do to someone
//! (the server's permission and rank rules, as `permissions.ts` of the 1.0.0
//! client reads them), the requests that do it, and their answers in words.
//! The server decides; this only hides what it would refuse.
mod kept;
mod log;
pub(crate) use kept::{Held as HeldLogs, Saver, hashed};
pub use kept::{Keep, MAX_LINES, SavedLine};
pub(crate) use log::Carried;
pub use log::{Happened, LogEntry, LogKind, LogPreferences, LogWho, ServerLog};

use crate::{
    e2ee::{POKE_TEXT_MAX, SealedPoke},
    session::{Member, View},
    text::AuthorKind,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const FORBIDDEN: &str = "You don't have permission to do that.";
const GONE: &str = "They are no longer connected.";
/// Longest reason for a kick or ban, in characters (as the 1.0.0 prompt).
pub const NOTE_MAX: usize = POKE_TEXT_MAX;
pub const REASON_MAX: usize = 200;
/// Longest time-out in minutes: a week. Zero lifts one.
pub const TIMEOUT_MAX: u32 = 10_080;
/// Pokes kept for the window to show.
const POKES_KEPT: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A poke with an optional note of at most 100 characters.
    Poke(Option<String>),
    ServerMute(bool),
    /// To a voice channel, or out of voice with `None`.
    Move(Option<String>),
    Kick(String),
    /// Bans have no duration in Protocol 2; the server keeps them until lifted.
    Ban(String),
    /// Minutes, 0 to lift.
    Timeout(u32),
    Info,
}

/// What the server said about a connected member.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub username: String,
    pub channel_id: Option<String>,
    pub connected_ms: Option<u64>,
    pub idle_ms: Option<u64>,
    pub ping_ms: Option<u64>,
    pub devices: Option<u64>,
}

impl Info {
    pub fn summary(&self) -> String {
        let mut parts = vec![self.username.clone()];
        if let Some(ms) = self.connected_ms {
            parts.push(format!("connected {}", span(ms)));
        }
        if let Some(ms) = self.idle_ms {
            parts.push(format!("idle {}", span(ms)));
        }
        if let Some(ms) = self.ping_ms {
            parts.push(format!("ping {ms} ms"));
        }
        if let Some(n) = self.devices {
            parts.push(format!("{n} device{}", if n == 1 { "" } else { "s" }));
        }
        parts.join(", ")
    }
}

fn span(ms: u64) -> String {
    match ms / 1000 {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86_400 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        s => format!("{} d {} h", s / 86_400, s % 86_400 / 3600),
    }
}

/// The result of one moderation request.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    Refused(String),
    Info(Info),
}

impl Outcome {
    pub fn text(&self) -> String {
        match self {
            Outcome::Done(text) | Outcome::Refused(text) => text.clone(),
            Outcome::Info(info) => info.summary(),
        }
    }
}

/// A poke received.
#[derive(Clone, Debug, PartialEq)]
pub struct Poke {
    pub id: u64,
    pub from: u64,
    pub name: String,
    /// The server's time in ms.
    pub at: u64,
    pub note: Option<String>,
    /// A note came that could not be opened or was not signed by the sender.
    pub unreadable: bool,
}

impl Poke {
    pub fn text(&self) -> String {
        match (&self.note, self.unreadable) {
            (Some(note), _) => format!("{} poked you: {note}", self.name),
            (None, true) => format!("{} poked you, but the note could not be opened.", self.name),
            (None, false) => format!("{} poked you.", self.name),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub standing: Standing,
    /// The latest result and its sequence number, which grows with each.
    pub result: Option<(u64, Outcome)>,
    /// Pokes, oldest first, by increasing id.
    pub pokes: Vec<Poke>,
    pub log: ServerLog,
}

/// What each action needs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Allowed {
    pub poke: bool,
    pub info: bool,
    pub mute: bool,
    pub move_here: bool,
    pub remove: bool,
    pub timeout: bool,
    pub kick: bool,
    pub ban: bool,
    /// Only lifting a time-out: the anti-spam limits can give a bot one, but
    /// nobody else can.
    pub lift_timeout: bool,
}

impl Allowed {
    pub fn any(&self) -> bool {
        *self != Allowed::default()
    }
}

/// The local member's server permissions and rank.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Standing {
    pub me: u64,
    pub admin: bool,
    pub permissions: Vec<String>,
    pub roles: Vec<String>,
    /// Every role's id and position; higher is higher.
    pub positions: Vec<(String, i64)>,
    pub role_names: HashMap<String, String>,
    pub timeout_until: Option<u64>,
}

impl Standing {
    /// Read `me` and `roles` from the hello state.
    pub(crate) fn read(hello: &Value, me: u64) -> Self {
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mine = &hello["me"];
        let positions = (hello["roles"].as_array().into_iter().flatten())
            .filter_map(|r| Some((r["id"].as_str()?.to_owned(), r["position"].as_i64()?)))
            .collect();
        Standing {
            me,
            admin: mine["admin"] == true,
            permissions: strings(&mine["permissions"]),
            roles: strings(&mine["roles"]),
            positions,
            role_names: (hello["roles"].as_array().into_iter().flatten())
                .filter_map(|role| {
                    Some((role["id"].as_str()?.into(), role["name"].as_str()?.into()))
                })
                .collect(),
            timeout_until: mine["timeoutUntil"].as_u64(),
        }
    }

    pub fn can_manage_channels(&self) -> bool {
        self.has("channel.manage")
    }

    fn has(&self, key: &str) -> bool {
        self.permissions.iter().any(|k| k == "*" || k == key)
    }

    fn is_admin(&self) -> bool {
        self.admin || self.has("*")
    }

    /// The position of someone's highest role; 0 is everyone's.
    fn position(&self, roles: &[String], admin: bool) -> i64 {
        (self.positions.iter())
            .filter(|(id, _)| id != "everyone" && (roles.contains(id) || (admin && id == "admin")))
            .map(|(_, position)| *position)
            .max()
            .unwrap_or(0)
    }

    fn outranks(&self, target: &Member) -> bool {
        if target.id == self.me {
            return false;
        }
        self.is_admin()
            || self.position(&target.roles, target.admin) < self.position(&self.roles, self.admin)
    }

    pub fn timed_out(&self, now_ms: u64) -> bool {
        self.timeout_until.is_some_and(|until| until > now_ms)
    }

    /// What this member may do to `target`, who is online. `here` is the
    /// voice channel this member is in.
    pub fn allowed(&self, target: &Member, here: Option<&str>, now_ms: u64) -> Allowed {
        let own = target.id == self.me;
        let over = self.outranks(target);
        let can_mute = self.has("member.mute");
        // The server refuses these for a bot, which is moderated by its roles
        // and its token.
        if target.kind == AuthorKind::Bot {
            return Allowed {
                info: true,
                lift_timeout: over
                    && can_mute
                    && target.timeout_until.is_some_and(|until| until > now_ms),
                ..Default::default()
            };
        }
        Allowed {
            poke: !own && self.has("member.poke") && !self.timed_out(now_ms),
            info: true,
            mute: (over || (own && self.is_admin())) && can_mute,
            move_here: !own
                && over
                && self.has("member.move")
                && here.is_some_and(|channel| target.channel_id.as_deref() != Some(channel)),
            remove: !own && over && self.has("member.move") && target.channel_id.is_some(),
            timeout: !own && over && can_mute,
            kick: !own && over && self.has("member.kick"),
            ban: !own && over && self.has("member.ban"),
            lift_timeout: false,
        }
    }
}

/// Words for a refused request. `retry` is the server's `retryAfter`: in
/// milliseconds, except for `busy`, where Protocol 2 gives seconds.
pub fn refusal(code: &str, retry: Option<u64>, action: &Action) -> String {
    let wait = |ms: u64| ms.div_ceil(1000).max(1);
    match code {
        "forbidden" => FORBIDDEN.into(),
        "slow_down" => match retry {
            Some(ms) => format!("Wait {} s.", wait(ms)),
            None => "Wait a moment.".into(),
        },
        "busy" => match retry {
            Some(seconds) => format!("Wait {} s.", seconds.max(1)),
            None => "The server is busy. Try again shortly.".into(),
        },
        "timed_out" => match retry {
            Some(ms) => format!("You're timed out. Wait {} s.", wait(ms)),
            None => "You're timed out.".into(),
        },
        "not_found" => GONE.into(),
        "too_large" => "That note is too long.".into(),
        "invalid" => match action {
            Action::Poke(_) => "You can't poke them.".into(),
            Action::Move(_) => "They can't be moved there.".into(),
            _ => "The server did not accept that.".into(),
        },
        "voice_offline" => "Voice is offline.".into(),
        "signed_out" => "You are signed out.".into(),
        _ => "The server refused that.".into(),
    }
}

struct Pending {
    name: String,
    action: Action,
}

#[derive(Default)]
pub(crate) struct Moderation {
    pending: HashMap<u64, Pending>,
    seq: u64,
    /// Whether the server log knows who was already online on this
    /// connection. A server whose hello lists nobody sends everyone in its
    /// first `presence` instead, and that list is where the log starts, not
    /// a list of arrivals.
    log_known: bool,
    /// People the server said had gone (`member.gone`), whose leaving the
    /// next `presence` shows again: not logged twice.
    log_gone: HashSet<u64>,
    /// Moves a moderator made (`member.moved`), by person and destination,
    /// already logged with who made them.
    log_moved: HashMap<u64, Option<String>>,
    /// Who was here before a dropped connection, when the reconnect's hello
    /// listed nobody: the first `presence` is compared with it instead.
    log_before: Option<std::sync::Arc<Vec<crate::session::Member>>>,
}

impl Moderation {
    fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    pub(crate) fn finish(&mut self, view: &mut View, outcome: Outcome) {
        let seq = self.next();
        view.board.result = Some((seq, outcome));
    }

    /// Check a request against what this member may do, and build it. A
    /// refusal is recorded as the result. `seal` makes a note's sealed form
    /// for one user, or `None` when it cannot be sealed.
    pub(crate) fn prepare(
        &mut self,
        view: &mut View,
        user: u64,
        action: Action,
        now_ms: u64,
        seal: impl FnOnce(u64, &str) -> Option<SealedPoke>,
    ) -> Option<(Value, String, Action)> {
        let refuse = |this: &mut Self, view: &mut View, why: &str| {
            this.finish(view, Outcome::Refused(why.into()));
            None
        };
        let Some(target) = view.members.iter().find(|m| m.id == user).cloned() else {
            return refuse(self, view, GONE);
        };
        let here = view.voice.channel.clone();
        let allowed = view
            .board
            .standing
            .allowed(&target, here.as_deref(), now_ms);
        let permitted = match &action {
            Action::Poke(_) => allowed.poke,
            Action::ServerMute(_) => allowed.mute,
            Action::Move(Some(_)) => allowed.move_here || allowed.remove,
            Action::Move(None) => allowed.remove,
            Action::Kick(_) => allowed.kick,
            Action::Ban(_) => allowed.ban,
            Action::Timeout(0) => allowed.timeout || allowed.lift_timeout,
            Action::Timeout(_) => allowed.timeout,
            Action::Info => allowed.info,
        };
        if !permitted {
            return refuse(self, view, FORBIDDEN);
        }
        let record = match &action {
            Action::Poke(note) => {
                let note = note.as_deref().map(str::trim).filter(|n| !n.is_empty());
                if note.is_some_and(|n| n.chars().count() > POKE_TEXT_MAX) {
                    return refuse(
                        self,
                        view,
                        &format!("A note is at most {POKE_TEXT_MAX} characters."),
                    );
                }
                match note.map(|n| seal(user, n)) {
                    Some(None) => {
                        return refuse(self, view, "The note could not be sealed for them.");
                    }
                    Some(Some(sealed)) => {
                        json!({"op":"member.poke","userId":user,"sealed":sealed})
                    }
                    None => json!({"op":"member.poke","userId":user}),
                }
            }
            Action::ServerMute(muted) => json!({"op":"member.mute","userId":user,"muted":muted}),
            Action::Move(channel) => json!({"op":"member.move","userId":user,"channelId":channel}),
            Action::Kick(reason) | Action::Ban(reason) => {
                let reason = reason.trim();
                if reason.chars().count() > REASON_MAX {
                    return refuse(
                        self,
                        view,
                        &format!("A reason is at most {REASON_MAX} characters."),
                    );
                }
                let op = if matches!(action, Action::Kick(_)) {
                    "member.kick"
                } else {
                    "member.ban"
                };
                json!({"op":op,"userId":user,"reason":reason})
            }
            Action::Timeout(minutes) => {
                if *minutes > TIMEOUT_MAX {
                    return refuse(self, view, "A time-out is at most a week (10080 minutes).");
                }
                json!({"op":"member.timeout","userId":user,"minutes":minutes})
            }
            Action::Info => json!({"op":"member.info","userId":user}),
        };
        Some((record, target.shown().to_owned(), action))
    }

    /// Why [`Self::prepare`] refused the last request.
    pub(crate) fn denied(&self, view: &View) -> crate::asked::Denied {
        use crate::asked::Denied;
        match view.board.result.as_ref().map(|(_, outcome)| outcome) {
            Some(Outcome::Refused(why)) if why == FORBIDDEN => Denied::as_server("forbidden", why),
            Some(Outcome::Refused(why)) if why == GONE => Denied::as_server("not_found", why),
            Some(Outcome::Refused(why)) => why.as_str().into(),
            _ => "That can't be done.".into(),
        }
    }

    pub(crate) fn sent(&mut self, id: u64, name: String, action: Action) {
        self.pending.insert(id, Pending { name, action });
    }

    /// An answer to a moderation request: true if it was one.
    pub(crate) fn reply(&mut self, view: &mut View, reply: &Value) -> bool {
        let Some(Pending { name, action }) =
            reply["re"].as_u64().and_then(|id| self.pending.remove(&id))
        else {
            return false;
        };
        let outcome = if reply["ok"] == true {
            match &action {
                Action::Info => Outcome::Info(info(&name, &reply["info"])),
                other => Outcome::Done(done(other, &name)),
            }
        } else {
            let retry = reply["retryAfter"].as_u64();
            Outcome::Refused(refusal(
                reply["error"].as_str().unwrap_or(""),
                retry,
                &action,
            ))
        };
        self.finish(view, outcome);
        true
    }

    /// A `poke` event. `open` reads its sealed note, or `None` if it cannot.
    pub(crate) fn poked(
        &mut self,
        view: &mut View,
        event: &Value,
        open: impl FnOnce(&SealedPoke) -> Option<String>,
    ) {
        let Some(from) = event["from"].as_u64() else {
            return;
        };
        let sealed = event.get("sealed").filter(|s| !s.is_null());
        let note = sealed.map(|s| {
            serde_json::from_value::<SealedPoke>(s.clone())
                .ok()
                .filter(|s| s.from == from)
                .and_then(|s| open(&s))
        });
        let name = view.name_of(from).unwrap_or("Someone").to_owned();
        let id = self.next();
        let pokes = &mut view.board.pokes;
        pokes.push(Poke {
            id,
            from,
            name,
            at: event["at"].as_u64().unwrap_or(0),
            unreadable: matches!(note, Some(None)),
            note: note.flatten(),
        });
        if pokes.len() > POKES_KEPT {
            pokes.remove(0);
        }
        self.log_poke(view);
    }
}

fn done(action: &Action, name: &str) -> String {
    match action {
        Action::Poke(_) => format!("Poked {name}."),
        Action::ServerMute(true) => format!("Server-muted {name}."),
        Action::ServerMute(false) => format!("Removed the server mute from {name}."),
        Action::Move(Some(_)) => format!("Moved {name}."),
        Action::Move(None) => format!("Removed {name} from the channel."),
        Action::Kick(_) => format!("Kicked {name}."),
        Action::Ban(_) => format!("Banned {name}."),
        Action::Timeout(0) => format!("Lifted the time-out of {name}."),
        Action::Timeout(minutes) => format!("Timed out {name} for {minutes} min."),
        Action::Info => String::new(),
    }
}

fn info(name: &str, value: &Value) -> Info {
    Info {
        username: value["username"].as_str().unwrap_or(name).to_owned(),
        channel_id: value["channelId"].as_str().map(String::from),
        connected_ms: value["connectedMs"].as_u64(),
        idle_ms: value["idleMs"].as_u64(),
        ping_ms: value["ping"].as_u64(),
        devices: value["devices"]
            .as_array()
            .map(|d| d.len() as u64)
            .or_else(|| value["devices"].as_u64()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::Voice;

    fn member(id: u64, roles: &[&str], admin: bool, channel: Option<&str>) -> Member {
        serde_json::from_value(json!({"id":id,"username":format!("user{id}"),"devices":1,
            "muted":false,"deafened":false,"serverMuted":false,"away":false,"admin":admin,
            "roles":roles,"channelId":channel}))
        .unwrap()
    }

    fn hello(me: Value) -> Value {
        json!({"me":me,"roles":[
            {"id":"everyone","position":0},{"id":"mod","position":2},
            {"id":"helper","position":1},{"id":"admin","position":99}]})
    }

    fn standing(permissions: &[&str], roles: &[&str], admin: bool) -> Standing {
        Standing::read(
            &hello(json!({"admin":admin,"permissions":permissions,"roles":roles})),
            1,
        )
    }

    fn view(standing: Standing, members: Vec<Member>) -> View {
        View {
            channels: Default::default(),
            members: members.into(),
            voice: Voice::default(),
            text: Default::default(),
            board: Box::new(Board {
                standing,
                ..Default::default()
            }),
            community: Default::default(),
        }
    }

    #[test]
    fn rank_decides_who_a_moderator_may_act_on() {
        let s = standing(
            &["member.kick", "member.mute", "member.move"],
            &["mod"],
            false,
        );
        let peer = member(2, &["mod"], false, None);
        let lower = member(3, &["helper"], false, Some("v1"));
        let plain = member(4, &[], false, None);
        let admin = member(5, &[], true, None);
        assert!(!s.allowed(&peer, None, 0).kick, "equal rank is not above");
        assert!(s.allowed(&lower, None, 0).kick);
        assert!(s.allowed(&plain, None, 0).kick);
        assert!(!s.allowed(&admin, None, 0).kick, "nobody outranks an Admin");
        // No ban key, no ban; no poke key, no poke.
        assert!(!s.allowed(&lower, None, 0).ban);
        assert!(!s.allowed(&lower, None, 0).poke);
        assert!(s.allowed(&lower, None, 0).timeout);
        assert!(s.allowed(&lower, None, 0).info);
    }

    #[test]
    fn a_bot_is_offered_only_what_the_server_does_to_bots() {
        let s = standing(&["*"], &["admin"], true);
        let mut bot = member(1 << 52, &[], false, None);
        bot.kind = AuthorKind::Bot;
        let info = Allowed {
            info: true,
            ..Default::default()
        };
        assert_eq!(s.allowed(&bot, Some("v1"), 100), info);
        bot.timeout_until = Some(500);
        let lift = Allowed {
            lift_timeout: true,
            ..info
        };
        assert_eq!(s.allowed(&bot, Some("v1"), 100), lift);
        assert_eq!(s.allowed(&bot, Some("v1"), 500), info);
        // By rank, as for people.
        let below = standing(&["member.mute"], &[], false);
        assert_eq!(below.allowed(&bot, None, 100), info);
        bot.timeout_until = Some(u64::MAX);
        let id = bot.id;
        let mut v = view(s, vec![bot]);
        let mut m = Moderation::default();
        let mut ask = |action| m.prepare(&mut v, id, action, 100, |_, _| None);
        assert!(ask(Action::Kick(String::new())).is_none());
        assert!(ask(Action::Timeout(5)).is_none());
        let (record, ..) = ask(Action::Timeout(0)).unwrap();
        assert_eq!(record["minutes"], 0);
    }

    #[test]
    fn an_admin_outranks_everyone_but_themselves() {
        let s = standing(&["*"], &["admin"], true);
        let me = member(1, &["admin"], true, None);
        let other = member(2, &["admin"], true, None);
        assert!(s.allowed(&other, None, 0).ban);
        let own = s.allowed(&me, None, 0);
        assert!(own.mute, "an Admin may server-mute themselves");
        assert!(!own.kick && !own.ban && !own.poke && !own.timeout);
    }

    #[test]
    fn nobody_without_keys_may_do_anything_but_ask_for_info() {
        let s = standing(&[], &[], false);
        let other = member(2, &[], false, Some("v1"));
        let allowed = s.allowed(&other, Some("v1"), 0);
        assert_eq!(
            allowed,
            Allowed {
                info: true,
                ..Default::default()
            }
        );
        assert!(allowed.any());
    }

    #[test]
    fn moving_needs_a_channel_to_move_from_or_to() {
        let s = standing(&["member.move"], &["mod"], false);
        let in_other = member(2, &[], false, Some("v2"));
        let in_mine = member(3, &[], false, Some("v1"));
        let nowhere = member(4, &[], false, None);
        let a = s.allowed(&in_other, Some("v1"), 0);
        assert!(a.move_here && a.remove);
        let a = s.allowed(&in_mine, Some("v1"), 0);
        assert!(!a.move_here && a.remove);
        let a = s.allowed(&nowhere, Some("v1"), 0);
        assert!(a.move_here && !a.remove);
        assert!(!s.allowed(&nowhere, None, 0).move_here);
    }

    #[test]
    fn a_timed_out_member_may_not_poke() {
        let mut s = standing(&["member.poke"], &[], false);
        let other = member(2, &[], false, None);
        assert!(s.allowed(&other, None, 100).poke);
        s.timeout_until = Some(500);
        assert!(!s.allowed(&other, None, 100).poke);
        assert!(s.allowed(&other, None, 500).poke);
    }

    #[test]
    fn refusals_read_like_the_old_client() {
        let poke = Action::Poke(None);
        assert_eq!(
            refusal("forbidden", None, &poke),
            "You don't have permission to do that."
        );
        assert_eq!(refusal("slow_down", Some(4200), &poke), "Wait 5 s.");
        assert_eq!(refusal("slow_down", Some(1), &poke), "Wait 1 s.");
        assert_eq!(refusal("busy", Some(3), &poke), "Wait 3 s.");
        assert_eq!(
            refusal("timed_out", Some(61_000), &poke),
            "You're timed out. Wait 61 s."
        );
        assert_eq!(
            refusal("not_found", None, &poke),
            "They are no longer connected."
        );
        assert_eq!(refusal("invalid", None, &poke), "You can't poke them.");
        assert_eq!(
            refusal("invalid", None, &Action::Move(Some("x".into()))),
            "They can't be moved there."
        );
        assert_eq!(refusal("weird", None, &poke), "The server refused that.");
    }

    fn two() -> View {
        let mut v = view(
            standing(&["member.kick", "member.poke"], &["mod"], false),
            vec![
                member(1, &["mod"], false, None),
                member(2, &[], false, None),
            ],
        );
        v.voice.channel = None;
        v
    }

    #[test]
    fn requests_are_checked_and_replies_become_words() {
        let mut m = Moderation::default();
        let mut v = two();
        // Not allowed: no ban key.
        assert!(
            m.prepare(&mut v, 2, Action::Ban(String::new()), 0, |_, _| None)
                .is_none()
        );
        assert_eq!(
            v.board.result.as_ref().map(|r| r.1.clone()),
            Some(Outcome::Refused(
                "You don't have permission to do that.".into()
            ))
        );
        // Over-long reason and a gone member are refused before sending.
        let long = Action::Kick("x".repeat(201));
        assert!(m.prepare(&mut v, 2, long, 0, |_, _| None).is_none());
        assert!(m.prepare(&mut v, 9, Action::Info, 0, |_, _| None).is_none());
        let (record, name, action) = m
            .prepare(&mut v, 2, Action::Kick(" spam ".into()), 0, |_, _| None)
            .unwrap();
        assert_eq!(
            record,
            json!({"op":"member.kick","userId":2,"reason":"spam"})
        );
        m.sent(7, name, action);
        assert!(!m.reply(&mut v, &json!({"re":8,"ok":true})));
        assert!(m.reply(&mut v, &json!({"re":7,"ok":true})));
        assert_eq!(
            v.board.result.as_ref().unwrap().1,
            Outcome::Done("Kicked user2.".into())
        );
        // A refusal carries the server's wait.
        let (_, name, action) = m
            .prepare(&mut v, 2, Action::Poke(None), 0, |_, _| None)
            .unwrap();
        m.sent(8, name, action);
        assert!(m.reply(
            &mut v,
            &json!({"re":8,"ok":false,"error":"slow_down","retryAfter":2500})
        ));
        assert_eq!(
            v.board.result.as_ref().unwrap().1,
            Outcome::Refused("Wait 3 s.".into())
        );
        assert_eq!(v.board.result.as_ref().unwrap().0, m.seq);
    }

    #[test]
    fn a_poke_note_is_sealed_only_when_there_is_one() {
        let mut m = Moderation::default();
        let mut v = two();
        let (record, ..) = m
            .prepare(
                &mut v,
                2,
                Action::Poke(Some("  ".into())),
                0,
                |_, _| panic!(),
            )
            .unwrap();
        assert_eq!(record, json!({"op":"member.poke","userId":2}));
        let note = Action::Poke(Some("x".repeat(101)));
        assert!(m.prepare(&mut v, 2, note, 0, |_, _| panic!()).is_none());
        let sealing = Action::Poke(Some("hi".into()));
        assert!(m.prepare(&mut v, 2, sealing, 0, |_, _| None).is_none());
    }

    #[test]
    fn incoming_pokes_name_the_sender_and_keep_only_the_latest() {
        let mut m = Moderation::default();
        let mut v = two();
        m.poked(
            &mut v,
            &json!({"event":"poke","from":2,"at":5,"sealed":null}),
            |_| panic!(),
        );
        assert_eq!(v.board.pokes[0].text(), "user2 poked you.");
        // A sealed note that cannot be opened is said so, never shown.
        let sealed =
            json!({"v":1,"from":2,"to":1,"device":"d","sentAt":1,"wraps":[],"iv":"","ct":""});
        m.poked(
            &mut v,
            &json!({"event":"poke","from":2,"at":6,"sealed":sealed}),
            |_| None,
        );
        assert!(v.board.pokes[1].unreadable);
        m.poked(
            &mut v,
            &json!({"event":"poke","from":2,"at":7,"sealed":sealed}),
            |_| Some("hello".into()),
        );
        assert_eq!(v.board.pokes[2].text(), "user2 poked you: hello");
        // Someone not online is still someone; a forged sender is unreadable.
        m.poked(
            &mut v,
            &json!({"event":"poke","from":9,"at":7}),
            |_| panic!(),
        );
        assert_eq!(v.board.pokes[3].name, "Someone");
        m.poked(
            &mut v,
            &json!({"event":"poke","from":3,"at":7,"sealed":sealed}),
            |_| panic!(),
        );
        assert!(v.board.pokes[4].unreadable);
        for _ in 0..30 {
            m.poked(&mut v, &json!({"event":"poke","from":2,"at":8}), |_| None);
        }
        assert_eq!(v.board.pokes.len(), POKES_KEPT);
        assert!(v.board.pokes.windows(2).all(|w| w[0].id < w[1].id));
    }

    #[test]
    fn info_is_summarised() {
        let v = json!({"username":"Ann","connectedMs":125000,"idleMs":4000,"ping":31,"devices":[{},{}]});
        assert_eq!(
            info("x", &v).summary(),
            "Ann, connected 2 min, idle 4 s, ping 31 ms, 2 devices"
        );
    }
}
