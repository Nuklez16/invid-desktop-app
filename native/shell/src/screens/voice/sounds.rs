//! Voice event sounds (1.0.0's `sounds.ts`): played when something changes in
//! the live view, through the core's player and the chosen sound pack.
use invid_core::{
    migration::NativeProfile,
    moderation::{Happened, Outcome},
    session::{Member, View},
    sidebar::{ChangeKind, Row},
    sounds::{Player, Preferences},
};
use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};

/// The longest a new connection settles in silence, if the join it waits for
/// is never confirmed (refused, or the server is slow). Only a safety net:
/// normally the window closes on session state.
const SETTLE_CAP: Duration = Duration::from_secs(6);

/// How long after the join is confirmed late presence updates (the other
/// members being listed) stay silent, unless the group is secure by then.
const SETTLE_TAIL: Duration = Duration::from_millis(1500);

/// How long after this device changed a channel a change to the channel
/// it is in counts as its own, not someone else's.
const OWN_CHANGE: Duration = Duration::from_secs(3);

/// A recording starting or stopping in this device's channel, its own too.
/// Whoever leaves while recording stops it, which is the more important news.
fn recordings(view: &View, old: &View) -> Option<&'static str> {
    let room = view.voice.channel.as_ref()?;
    let on = |list: &[Member]| -> Vec<u64> {
        list.iter()
            .filter(|m| m.recording && m.channel_id.as_ref() == Some(room))
            .map(|m| m.id)
            .collect()
    };
    let (now, before) = (on(&view.members), on(&old.members));
    if now.iter().any(|id| !before.contains(id)) {
        Some("recording_started")
    } else if before.iter().any(|id| !now.contains(id)) {
        Some("recording_stopped")
    } else {
        None
    }
}

/// How far back the Server log is searched for how someone came or went.
const LOG_LOOKBACK: usize = 64;

pub struct Sounds {
    pub prefs: Preferences,
    pub packs: Vec<(String, String)>,
    pub player: Player,
    pub output: String,
    seq: Sequence,
}

/// A connection settling: from its first view until the join that is part of
/// connecting is confirmed and the first presence after it is applied, only
/// the Connected sound plays.
#[derive(Debug)]
struct Settle {
    since: Instant,
    /// Waiting for this device to be confirmed in a channel.
    expects_join: bool,
    confirmed: Option<Instant>,
}

/// What decides the sound for each new view, apart from playing it.
#[derive(Default, Debug)]
pub struct Sequence {
    ready: bool,
    poke: u64,
    /// The automatic join after connecting was sent.
    join_sent: bool,
    settle: Option<Settle>,
    /// When this device last sent or heard back about a channel change.
    changed: Cell<Option<Instant>>,
}

impl Sequence {
    /// The connection ended or was lost: quiet until the next one.
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether a sound plays for this connection having ended.
    fn was_ready(&self) -> bool {
        self.ready
    }

    /// Whether the connection is still settling, when only Connected plays.
    fn settling(&self, now: Instant) -> bool {
        !self.ready
            || self
                .settle
                .as_ref()
                .is_some_and(|s| now.duration_since(s.since) < SETTLE_CAP)
    }

    /// The automatic join of a new connection was sent.
    pub fn expect_join(&mut self) {
        self.join_sent = true;
    }

    /// This device sent a channel change.
    pub fn changing(&self, now: Instant) {
        self.changed.set(Some(now));
    }

    /// The one sound for a new view, if any.
    pub fn step(&mut self, view: &View, old: Option<&View>, now: Instant) -> Option<&'static str> {
        let first = !self.ready;
        let v = &view.voice;
        let board = &view.board;
        if old.is_some_and(|o| ticket(o) != ticket(view)) && ticket(view).is_some() {
            self.changed.set(Some(now));
        }
        let own_change = self
            .changed
            .get()
            .is_some_and(|at| now.duration_since(at) < OWN_CHANGE);
        let event = feedback(view, old.filter(|_| self.ready), self.poke, own_change);
        self.poke = board.pokes.last().map_or(0, |p| p.id);
        self.ready = true;
        if first {
            // Landing in a channel (the default one, or the one rejoined
            // after a drop) is part of connecting, not a sound of its own.
            let expects_join = std::mem::take(&mut self.join_sent)
                || v.channel.is_some()
                || v.joining
                || v.back.pending;
            self.settle = expects_join.then_some(Settle {
                since: now,
                expects_join,
                confirmed: None,
            });
            return event;
        }
        let Some(settle) = &mut self.settle else {
            return event;
        };
        if now.duration_since(settle.since) >= SETTLE_CAP {
            self.settle = None;
            return event;
        }
        if settle.expects_join
            && settle.confirmed.is_none()
            && !v.joining
            && let Some(room) = &v.channel
            && view
                .members
                .iter()
                .any(|m| m.id == board.standing.me && m.channel_id.as_ref() == Some(room))
        {
            settle.confirmed = Some(now);
        }
        if let Some(at) = settle.confirmed
            && (v.secured || now.duration_since(at) >= SETTLE_TAIL)
        {
            self.settle = None;
        }
        None
    }
}

fn ticket(view: &View) -> Option<u64> {
    view.voice.channel_change.as_ref().map(|c| c.ticket)
}

impl Sounds {
    pub fn new(profile: &Arc<NativeProfile>) -> Self {
        let this = Self {
            prefs: profile.sounds(),
            packs: profile.sound_packs(),
            player: Player::start(profile),
            output: profile.audio_prefs().output_id,
            seq: Sequence::default(),
        };
        // Ready for the first sound, whenever it comes.
        this.warm();
        this
    }

    /// Decode the sounds and open the output ahead of the first one.
    pub fn warm(&self) {
        self.player.warm(&self.prefs, &self.output);
    }

    pub fn play(&self, id: &str) {
        self.player.play(&self.prefs, id, false, &self.output);
    }

    /// A sound for something outside the view (a file transfer): not
    /// while a connection settles, when only Connected plays.
    pub fn cue(&self, id: &str) {
        if !self.seq.settling(Instant::now()) {
            self.play(id);
        }
    }

    /// This device sent a channel change: the change to its own channel
    /// that follows is not someone else's.
    pub fn changing(&self) {
        self.seq.changing(Instant::now());
    }

    /// The connection ended or was lost: one sound, then quiet until the
    /// next connection.
    pub fn end(&mut self, reason: &str, quiet: bool) {
        if self.seq.was_ready() && !quiet {
            self.play(reason);
        }
        self.seq.reset();
    }

    /// The automatic join that is part of connecting was sent: it stays
    /// silent.
    pub fn expect_join(&mut self) {
        self.seq.expect_join();
    }

    /// The sound for what changed between two views, if any.
    pub fn voice_feedback(&mut self, view: &View, old: Option<&View>, quiet: bool) {
        let v = &view.voice;
        self.output = v.audio.resolve_opt(v.devices.as_deref(), false).to_owned();
        let event = self.seq.step(view, old, Instant::now());
        if let Some(event) = event
            && !quiet
        {
            self.play(event);
        }
    }
}

/// The sound for a refusal shown to the person.
pub fn refusal(message: &str) -> &'static str {
    if message.to_ascii_lowercase().contains("permission") {
        "no_permission"
    } else {
        "error"
    }
}

/// What the Server log last said happened to someone, if anything.
fn happened(view: &View, id: u64) -> Option<Happened> {
    view.board
        .log
        .entries
        .iter()
        .rev()
        .take(LOG_LOOKBACK)
        .filter(|e| e.who.as_ref().is_some_and(|w| w.id == id))
        .find_map(|e| e.happened())
}

/// The sound for someone leaving this channel: how they went, as the Server
/// log tells it.
fn departure(view: &View, id: u64) -> &'static str {
    let still_here = view.members.iter().any(|m| m.id == id);
    match happened(view, id) {
        Some(Happened::MovedByOther) if still_here => "member_moved_out",
        _ if still_here => "user_left",
        Some(Happened::LostConnection) => "member_lost_connection",
        Some(Happened::Kicked) => "member_kicked",
        Some(Happened::Banned) => "member_banned",
        _ => "member_disconnected",
    }
}

/// Someone joining or leaving this device's channel.
fn people(view: &View, old: &View) -> Option<&'static str> {
    let room = view.voice.channel.as_ref()?;
    let me = view.board.standing.me;
    let here = |list: &[Member]| -> Vec<u64> {
        list.iter()
            .filter(|m| m.id != me && m.channel_id.as_ref() == Some(room))
            .map(|m| m.id)
            .collect()
    };
    let (now, before) = (here(&view.members), here(&old.members));
    match now.len().cmp(&before.len()) {
        std::cmp::Ordering::Greater => {
            let came = now.iter().find(|id| !before.contains(id));
            Some(
                if came.is_some_and(|id| happened(view, *id) == Some(Happened::MovedByOther)) {
                    "member_moved_in"
                } else {
                    "user_joined"
                },
            )
        }
        std::cmp::Ordering::Less => Some(
            before
                .iter()
                .find(|id| !now.contains(id))
                .map_or("user_left", |id| departure(view, *id)),
        ),
        std::cmp::Ordering::Equal => None,
    }
}

/// Whether a channel's settings differ (not who may do what in it).
fn edited(a: &Row, b: &Row) -> bool {
    match (a, b) {
        (
            Row::Voice {
                name: n1,
                details: d1,
                ..
            },
            Row::Voice {
                name: n2,
                details: d2,
                ..
            },
        ) => {
            n1 != n2
                || (
                    &d1.topic,
                    &d1.description,
                    &d1.category,
                    d1.is_default,
                    d1.user_limit,
                    d1.slowmode,
                    d1.bitrate,
                    d1.screenshare,
                    d1.audio_mode,
                    d1.has_password,
                    d1.afk,
                ) != (
                    &d2.topic,
                    &d2.description,
                    &d2.category,
                    d2.is_default,
                    d2.user_limit,
                    d2.slowmode,
                    d2.bitrate,
                    d2.screenshare,
                    d2.audio_mode,
                    d2.has_password,
                    d2.afk,
                )
        }
        _ => false,
    }
}

fn row<'a>(view: &'a View, id: &str) -> Option<&'a Row> {
    view.channels.iter().find(|r| match r {
        Row::Voice { id: found, .. } => found == id,
        _ => false,
    })
}

/// The sounds 1.8 added that come from the view, after every older one.
fn more(view: &View, old: &View, own_change: bool) -> Option<&'static str> {
    let (v, o) = (&view.voice, &old.voice);
    // The answer to this device's channel change.
    if let Some(result) = &v.channel_change
        && ticket(old) != Some(result.ticket)
    {
        return match (result.error, result.kind) {
            (Some(error), _) => Some(refusal(error)),
            (None, ChangeKind::Create) => Some("channel_created"),
            (None, ChangeKind::Delete) => Some("channel_deleted"),
            (None, ChangeKind::Edit) => Some("channel_edited"),
            (None, ChangeKind::Files) => None,
        };
    }
    // Someone else changed the channel this device is in.
    if !own_change
        && !Arc::ptr_eq(&view.channels, &old.channels)
        && let Some(room) = &v.channel
        && o.channel.as_ref() == Some(room)
        && let (Some(now), Some(before)) = (row(view, room), row(old, room))
        && edited(now, before)
    {
        return Some("your_channel_edited");
    }
    // Refusals shown to the person ("Couldn't do that").
    if let Some((seq, Outcome::Refused(why))) = &view.board.result
        && old.board.result.as_ref().map(|r| r.0) != Some(*seq)
    {
        return Some(refusal(why));
    }
    if let Some((seq, outcome)) = &view.community.result
        && old.community.result.as_ref().map(|r| r.0) != Some(*seq)
        && !outcome.ok
        && !outcome.message.is_empty()
    {
        return Some(refusal(&outcome.message));
    }
    if view.text.channel.is_some()
        && view.text.channel == old.text.channel
        && view.text.sent > old.text.sent
    {
        return Some("message_sent");
    }
    let away = |s: invid_core::away::Status| s != invid_core::away::Status::Here;
    if away(v.away) != away(o.away) {
        return Some(if away(v.away) { "away_on" } else { "away_off" });
    }
    let me = view.board.standing.me;
    let roles = |list: &[Member]| list.iter().find(|m| m.id == me).map(|m| m.roles.clone());
    if let (Some(now), Some(before)) = (roles(&view.members), roles(&old.members)) {
        if now.iter().any(|r| !before.contains(r)) {
            return Some("role_added");
        }
        if before.iter().any(|r| !now.contains(r)) {
            return Some("role_removed");
        }
    }
    None
}

/// Which event sound a change plays: the first that applies, as 1.0.0 did,
/// then the ones added since.
pub fn feedback(
    view: &View,
    old: Option<&View>,
    last_poke: u64,
    own_change: bool,
) -> Option<&'static str> {
    let Some(old) = old else {
        return Some("connected");
    };
    let (v, o) = (&view.voice, &old.voice);
    let poke = view.board.pokes.last().map_or(0, |p| p.id);
    if poke > last_poke {
        Some("poke")
    } else if v.server_muted && !o.server_muted {
        Some("server_muted")
    } else if let Some(sound) = super::mute::sound((o.muted, o.deafened), (v.muted, v.deafened)) {
        Some(sound)
    } else if v.channel != o.channel {
        Some(
            if v.notice.as_deref() == Some("You were moved to another channel.") {
                "moved"
            } else {
                "channel_switched"
            },
        )
    } else if let Some(sound) = recordings(view, old) {
        Some(sound)
    } else if v
        .share
        .sharers
        .iter()
        .any(|id| !o.share.sharers.contains(id))
    {
        Some("share_started")
    } else {
        people(view, old).or_else(|| more(view, old, own_change))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use invid_core::{
        moderation::{Board, LogEntry, LogKind, LogWho},
        sidebar::ChangeResult,
        voice::Voice,
    };

    /// A view with this device as `ME`.
    fn at(v: Voice, members: Vec<Member>) -> View {
        View {
            channels: Arc::new(Vec::new()),
            members: Arc::new(members),
            voice: v,
            text: Box::default(),
            board: Box::new(board()),
            community: Box::default(),
        }
    }

    #[test]
    fn first_view_connects_then_changes_pick_one_sound() {
        let v = at(Voice::default(), vec![]);
        assert_eq!(feedback(&v, None, 0, false), Some("connected"));
        assert_eq!(feedback(&v, Some(&v), 0, false), None);
        let muted = at(
            Voice {
                muted: true,
                ..Default::default()
            },
            vec![],
        );
        assert_eq!(feedback(&muted, Some(&v), 0, false), Some("mic_muted"));
        let deaf = at(
            Voice {
                deafened: true,
                muted: true,
                ..Default::default()
            },
            vec![],
        );
        assert_eq!(feedback(&deaf, Some(&v), 0, false), Some("sound_muted"));
    }

    const ME: u64 = 1;

    fn member(id: u64, room: Option<&str>) -> Member {
        Member {
            id,
            channel_id: room.map(Into::into),
            ..Default::default()
        }
    }

    fn board() -> Board {
        let mut b = Board::default();
        b.standing.me = ME;
        b
    }

    fn voice(room: Option<&str>) -> Voice {
        Voice {
            channel: room.map(Into::into),
            ..Default::default()
        }
    }

    /// Feeds views one second apart (or `gap` apart) and collects the sounds.
    struct Run {
        seq: Sequence,
        at: Instant,
        last: Option<View>,
        heard: Vec<&'static str>,
    }

    impl Run {
        fn new() -> Self {
            Self {
                seq: Sequence::default(),
                at: Instant::now(),
                last: None,
                heard: Vec::new(),
            }
        }

        fn view(&mut self, v: Voice, members: Vec<Member>, gap_ms: u64) {
            self.show(at(v, members), gap_ms);
        }

        /// A whole view, with what the last one had unless it says.
        fn show(&mut self, view: View, gap_ms: u64) {
            self.at += Duration::from_millis(gap_ms);
            if let Some(e) = self.seq.step(&view, self.last.as_ref(), self.at) {
                self.heard.push(e);
            }
            self.last = Some(view);
        }

        /// The last view, changed by `f`.
        fn change(&mut self, gap_ms: u64, f: impl FnOnce(&mut View)) {
            let mut view = self.last.clone().expect("a view first");
            f(&mut view);
            self.show(view, gap_ms);
        }

        fn take(&mut self) -> Vec<&'static str> {
            std::mem::take(&mut self.heard)
        }

        /// A connection that lands in "lobby" with Ana already there.
        fn connect_and_land(&mut self) {
            // The session sends the join before it hands over the view.
            self.seq.expect_join();
            self.view(voice(None), vec![member(2, Some("lobby"))], 0);
            // The join answered; then every presence update and the keys.
            self.view(
                voice(Some("lobby")),
                vec![member(2, Some("lobby")), member(ME, Some("lobby"))],
                100,
            );
            self.view(
                Voice {
                    muted: true,
                    secured: true,
                    ..voice(Some("lobby"))
                },
                vec![
                    member(2, Some("lobby")),
                    member(3, Some("lobby")),
                    member(ME, Some("lobby")),
                ],
                100,
            );
        }
    }

    #[test]
    fn a_fresh_connect_into_the_default_channel_plays_only_connected() {
        let mut run = Run::new();
        run.connect_and_land();
        assert_eq!(run.take(), ["connected"]);
        // Settled: Ben joining afterwards is heard.
        let mut v = voice(Some("lobby"));
        v.muted = true;
        v.secured = true;
        let members = vec![
            member(2, Some("lobby")),
            member(3, Some("lobby")),
            member(4, Some("lobby")),
            member(ME, Some("lobby")),
        ];
        run.view(v, members, 100);
        assert_eq!(run.take(), ["user_joined"]);
    }

    #[test]
    fn a_connect_that_lands_in_no_channel_plays_only_connected() {
        let mut run = Run::new();
        run.view(voice(None), vec![member(2, Some("lobby"))], 0);
        run.view(
            voice(None),
            vec![member(2, Some("lobby")), member(ME, None)],
            50,
        );
        assert_eq!(run.take(), ["connected"]);
        // Nothing to wait for: a manual join right after is heard.
        run.view(
            voice(Some("lobby")),
            vec![member(2, Some("lobby")), member(ME, Some("lobby"))],
            50,
        );
        assert_eq!(run.take(), ["channel_switched"]);
    }

    #[test]
    fn a_drop_and_reconnect_plays_connection_lost_then_one_sound() {
        let mut run = Run::new();
        run.connect_and_land();
        run.take();
        // The session reports the drop (`Sounds::end` plays the lost sound
        // and resets); the core then rejoins the channel by itself.
        assert!(run.seq.was_ready());
        run.seq.reset();
        let mut back = voice(Some("lobby"));
        back.back.pending = true;
        run.view(back, vec![member(2, Some("lobby"))], 3000);
        run.view(
            voice(Some("lobby")),
            vec![member(2, Some("lobby")), member(ME, Some("lobby"))],
            100,
        );
        run.view(
            Voice {
                secured: true,
                ..voice(Some("lobby"))
            },
            vec![
                member(2, Some("lobby")),
                member(5, Some("lobby")),
                member(ME, Some("lobby")),
            ],
            100,
        );
        assert_eq!(run.take(), ["connected"]);
    }

    #[test]
    fn a_manual_switch_after_settling_is_heard() {
        let mut run = Run::new();
        run.connect_and_land();
        run.take();
        run.view(
            Voice {
                secured: true,
                muted: true,
                ..voice(Some("games"))
            },
            vec![member(2, Some("lobby")), member(ME, Some("games"))],
            5000,
        );
        assert_eq!(run.take(), ["channel_switched"]);
    }

    #[test]
    fn late_presence_after_the_tail_is_heard_and_a_stuck_join_gives_up() {
        let mut run = Run::new();
        // Joined, but the keys never settle: the tail closes the window.
        run.seq.expect_join();
        run.view(voice(None), vec![], 0);
        let mine = vec![member(ME, Some("lobby"))];
        run.view(voice(Some("lobby")), mine.clone(), 100);
        run.view(voice(Some("lobby")), mine, 2000);
        let two = vec![member(ME, Some("lobby")), member(2, Some("lobby"))];
        run.view(voice(Some("lobby")), two, 100);
        assert_eq!(run.take(), ["connected", "user_joined"]);
        // A join that is never confirmed does not silence things for ever.
        let mut run = Run::new();
        run.seq.expect_join();
        run.view(voice(None), vec![], 0);
        run.view(voice(None), vec![], 7000);
        run.view(voice(Some("lobby")), vec![member(ME, Some("lobby"))], 100);
        assert_eq!(run.take(), ["connected", "channel_switched"]);
    }

    /// A Server log line about someone, as the core writes it.
    fn log(view: &mut View, id: u64, kind: LogKind, icon: &'static str, text: &str) {
        let entries = Arc::make_mut(&mut view.board.log.entries);
        let seq = entries.back().map_or(1, |e| e.seq + 1);
        entries.push_back(LogEntry {
            seq,
            at: 0,
            kind,
            icon,
            who: Some(LogWho {
                id,
                name: format!("user {id}"),
            }),
            text: text.into(),
        });
    }

    /// Moves member `id` to `room` (None: off the server's channels; with
    /// `gone`, off the server).
    fn place(view: &mut View, id: u64, room: Option<&str>, gone: bool) {
        let members = Arc::make_mut(&mut view.members);
        members.retain(|m| m.id != id);
        if !gone {
            members.push(member(id, room));
        }
    }

    /// Connected, settled, in "lobby" with Ana (2) and Ben (3).
    fn settled() -> Run {
        let mut run = Run::new();
        run.connect_and_land();
        run.change(2000, |_| {});
        assert_eq!(run.take(), ["connected"]);
        run
    }

    /// What the sound was before 1.8: an event's parent, or itself.
    fn before(id: &'static str) -> &'static str {
        invid_core::sounds::event(id)
            .and_then(|e| e.parent())
            .map_or(id, |p| p.id)
    }

    #[test]
    fn people_coming_and_going_play_how_once_each_and_old_packs_hear_the_same() {
        let mut run = settled();
        // Ana drops off the server.
        run.change(100, |v| {
            log(v, 2, LogKind::People, "wifi_off", "lost connection");
            place(v, 2, None, true);
        });
        // Ben is kicked.
        run.change(100, |v| {
            log(v, 3, LogKind::People, "gavel", "was kicked by Mod");
            place(v, 3, None, true);
        });
        // Cara is moved in by a moderator, then out again.
        run.change(100, |v| {
            log(
                v,
                4,
                LogKind::Moves,
                "swap_horiz",
                "was moved to Lobby by Mod",
            );
            place(v, 4, Some("lobby"), false);
        });
        run.change(100, |v| {
            log(
                v,
                4,
                LogKind::Moves,
                "swap_horiz",
                "was removed from the channel by Mod",
            );
            place(v, 4, None, false);
        });
        // Dee comes and goes by herself, then comes back and leaves the server.
        run.change(100, |v| {
            log(v, 5, LogKind::Moves, "swap_horiz", "joined Lobby");
            place(v, 5, Some("lobby"), false);
        });
        run.change(100, |v| {
            log(v, 5, LogKind::Moves, "swap_horiz", "joined Games");
            place(v, 5, Some("games"), false);
        });
        run.change(100, |v| place(v, 5, Some("lobby"), false));
        run.change(100, |v| {
            log(v, 5, LogKind::People, "logout", "left the server");
            place(v, 5, None, true);
        });
        // Eve is banned; Fay goes without the server saying how.
        run.change(100, |v| {
            place(v, 6, Some("lobby"), false);
            place(v, 7, Some("lobby"), false);
        });
        run.change(100, |v| {
            log(v, 6, LogKind::People, "block", "was banned");
            place(v, 6, None, true);
        });
        run.change(100, |v| place(v, 7, None, true));
        // Nothing changed: nothing heard.
        run.change(100, |_| {});
        let heard = run.take();
        assert_eq!(
            heard,
            [
                "member_lost_connection",
                "member_kicked",
                "member_moved_in",
                "member_moved_out",
                "user_joined",
                "user_left",
                "user_joined",
                "member_disconnected",
                "user_joined",
                "member_banned",
                "member_disconnected",
            ]
        );
        // A pack from before has none of the new ones: each falls back to
        // what played for it before.
        let old: Vec<&str> = heard.iter().map(|e| before(e)).collect();
        assert_eq!(
            old,
            [
                "user_left",
                "user_left",
                "user_joined",
                "user_left",
                "user_joined",
                "user_left",
                "user_joined",
                "user_left",
                "user_joined",
                "user_left",
                "user_left",
            ]
        );
    }

    #[test]
    fn a_recording_in_this_channel_is_heard_starting_and_stopping() {
        let mut run = settled();
        fn record(v: &mut View, id: u64, on: bool) {
            for m in Arc::make_mut(&mut v.members) {
                if m.id == id {
                    m.recording = on;
                }
            }
        }
        // Someone else, then this device too, then both stop.
        for (id, on) in [(2, true), (ME, true), (2, false), (ME, false)] {
            run.change(100, |v| record(v, id, on));
            run.change(100, |_| {});
        }
        assert_eq!(
            run.take(),
            [
                "recording_started",
                "recording_started",
                "recording_stopped",
                "recording_stopped"
            ]
        );
        // Whoever records leaves: that it stopped is what is heard.
        run.change(100, |v| record(v, 3, true));
        run.change(100, |v| place(v, 3, Some("games"), false));
        assert_eq!(run.take(), ["recording_started", "recording_stopped"]);
        // Another channel's recording is not heard here.
        run.change(100, |v| record(v, 3, true));
        run.change(100, |v| record(v, 3, false));
        assert!(run.take().is_empty());
    }

    fn channel(id: &str, name: &str, topic: &str) -> Row {
        Row::Voice {
            id: id.into(),
            name: name.into(),
            details: invid_core::sidebar::Details {
                topic: topic.into(),
                ..Default::default()
            },
            can_connect: true,
            can_speak: true,
        }
    }

    fn answer(ticket: u64, kind: ChangeKind, error: Option<&'static str>) -> Box<ChangeResult> {
        Box::new(ChangeResult {
            ticket,
            kind,
            error,
            files: None,
        })
    }

    #[test]
    fn channel_changes_refusals_chat_status_and_roles_each_play_once() {
        let mut run = settled();
        run.change(100, |v| {
            v.channels = Arc::new(vec![channel("lobby", "Lobby", "")]);
        });
        run.take();
        // Answers to this device's channel changes.
        run.change(100, |v| {
            v.voice.channel_change = Some(answer(1, ChangeKind::Create, None))
        });
        run.change(100, |_| {});
        run.change(100, |v| {
            v.voice.channel_change = Some(answer(2, ChangeKind::Delete, None))
        });
        run.change(100, |v| {
            v.voice.channel_change = Some(answer(3, ChangeKind::Edit, None))
        });
        run.change(100, |v| {
            v.voice.channel_change = Some(answer(4, ChangeKind::Files, None))
        });
        let denied = Some("You do not have permission to manage channels.");
        run.change(100, |v| {
            v.voice.channel_change = Some(answer(5, ChangeKind::Edit, denied))
        });
        let stale = Some("The channel list changed. Reopen the editor.");
        run.change(100, |v| {
            v.voice.channel_change = Some(answer(6, ChangeKind::Edit, stale))
        });
        assert_eq!(
            run.take(),
            [
                "channel_created",
                "channel_deleted",
                "channel_edited",
                "no_permission",
                "error",
            ]
        );
        // Just after its own change, the channel changing is its own doing.
        run.change(100, |v| {
            v.channels = Arc::new(vec![channel("lobby", "Lobby", "mine")]);
        });
        assert!(run.take().is_empty());
        // Later, someone else's: heard once. Permissions alone are not an edit.
        run.change(5000, |v| {
            v.channels = Arc::new(vec![channel("lobby", "Lobby 2", "mine")]);
        });
        run.change(100, |v| {
            let mut row = channel("lobby", "Lobby 2", "mine");
            if let Row::Voice { can_speak, .. } = &mut row {
                *can_speak = false;
            }
            v.channels = Arc::new(vec![row]);
        });
        // And not after this device sent one, before the answer.
        run.seq.changing(run.at);
        run.change(100, |v| {
            v.channels = Arc::new(vec![channel("lobby", "Lobby 3", "mine")]);
        });
        assert_eq!(run.take(), ["your_channel_edited"]);
        // Refusals shown to the person.
        run.change(5000, |v| {
            v.board.result = Some((
                1,
                Outcome::Refused("You don't have permission to do that.".into()),
            ));
        });
        run.change(100, |v| {
            v.board.result = Some((2, Outcome::Refused("They are no longer connected.".into())));
        });
        run.change(100, |v| {
            v.board.result = Some((3, Outcome::Done("Moved.".into())))
        });
        run.change(100, |v| {
            v.community.result = Some((
                1,
                invid_core::community::Outcome {
                    kind: invid_core::community::Kind::CreateRole,
                    ok: false,
                    message: "The server refused that.".into(),
                    role: None,
                },
            ));
        });
        assert_eq!(run.take(), ["no_permission", "error", "error"]);
        // A message sent (an edit is not counted by the core).
        run.change(100, |v| v.text.channel = Some("chat".into()));
        run.change(100, |v| v.text.sent = 1);
        run.change(100, |v| v.text.sent = 1);
        // Away and back; manual to automatic is no change.
        use invid_core::away::Status;
        run.change(100, |v| v.voice.away = Status::Automatic);
        run.change(100, |v| v.voice.away = Status::Manual);
        run.change(100, |v| v.voice.away = Status::Here);
        // A role given, then taken.
        run.change(100, |v| {
            let me = Arc::make_mut(&mut v.members)
                .iter_mut()
                .find(|m| m.id == ME)
                .unwrap();
            me.roles = vec!["mods".into()];
        });
        run.change(100, |v| {
            let me = Arc::make_mut(&mut v.members)
                .iter_mut()
                .find(|m| m.id == ME)
                .unwrap();
            me.roles.clear();
        });
        assert_eq!(
            run.take(),
            [
                "message_sent",
                "away_on",
                "away_off",
                "role_added",
                "role_removed"
            ]
        );
    }

    #[test]
    fn nothing_new_plays_while_a_connection_settles() {
        let mut run = Run::new();
        run.seq.expect_join();
        run.view(
            voice(None),
            vec![member(2, Some("lobby")), member(3, Some("lobby"))],
            0,
        );
        assert!(run.seq.settling(run.at));
        // While settling: the joined channel's answer, a departure, away
        // and roles restored, a refusal, a message: all silent.
        run.change(100, |v| {
            v.voice.channel = Some("lobby".into());
            place(v, ME, Some("lobby"), false);
        });
        run.change(100, |v| {
            log(v, 2, LogKind::People, "wifi_off", "lost connection");
            place(v, 2, None, true);
            v.voice.away = invid_core::away::Status::Manual;
            v.voice.channel_change = Some(answer(9, ChangeKind::Create, None));
            v.board.result = Some((1, Outcome::Refused("No.".into())));
        });
        run.change(100, |v| {
            let me = Arc::make_mut(&mut v.members)
                .iter_mut()
                .find(|m| m.id == ME)
                .unwrap();
            me.roles = vec!["mods".into()];
            v.text.channel = Some("chat".into());
            v.text.sent = 3;
        });
        assert_eq!(run.take(), ["connected"]);
        assert!(run.seq.settling(run.at));
        // Settled (the tail has passed): the next change is heard.
        run.change(2000, |_| {});
        assert!(!run.seq.settling(run.at));
        run.change(100, |v| {
            log(v, 3, LogKind::People, "gavel", "was kicked");
            place(v, 3, None, true);
        });
        assert_eq!(run.take(), ["member_kicked"]);
        // After the connection ends, a cue waits for the next.
        run.seq.reset();
        assert!(run.seq.settling(run.at));
    }

    #[test]
    fn refusals_name_their_sound() {
        assert_eq!(
            refusal("You don't have permission to do that."),
            "no_permission"
        );
        assert_eq!(
            refusal("You do not have permission to manage channels."),
            "no_permission"
        );
        assert_eq!(refusal("Wait 3 s."), "error");
    }
}
