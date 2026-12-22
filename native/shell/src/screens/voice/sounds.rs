//! Voice event sounds (1.0.0's `sounds.ts`): played when something changes in
//! the live view, through the core's player and the chosen sound pack.
use invid_core::{
    migration::NativeProfile,
    moderation::Board,
    session::Member,
    sounds::{Player, Preferences},
    voice::Voice,
};
use std::{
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

    /// The automatic join of a new connection was sent.
    pub fn expect_join(&mut self) {
        self.join_sent = true;
    }

    /// The one sound for a new view, if any.
    pub fn step(
        &mut self,
        v: &Voice,
        members: &[Member],
        board: &Board,
        old: Option<(&Voice, &[Member])>,
        now: Instant,
    ) -> Option<&'static str> {
        let first = !self.ready;
        let event = feedback(v, members, board, old.filter(|_| self.ready), self.poke);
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
            && members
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
    pub fn voice_feedback(
        &mut self,
        v: &Voice,
        members: &[Member],
        board: &Board,
        old: Option<(&Voice, &[Member])>,
        quiet: bool,
    ) {
        self.output = v.audio.resolve_opt(v.devices.as_deref(), false).to_owned();
        let event = self.seq.step(v, members, board, old, Instant::now());
        if let Some(event) = event
            && !quiet
        {
            self.play(event);
        }
    }
}

/// Which event sound a change plays: the first that applies, as 1.0.0 did.
pub fn feedback(
    v: &Voice,
    members: &[Member],
    board: &Board,
    old: Option<(&Voice, &[Member])>,
    last_poke: u64,
) -> Option<&'static str> {
    let Some((old, old_members)) = old else {
        return Some("connected");
    };
    let poke = board.pokes.last().map_or(0, |p| p.id);
    if poke > last_poke {
        Some("poke")
    } else if v.server_muted && !old.server_muted {
        Some("server_muted")
    } else if let Some(sound) = super::mute::sound((old.muted, old.deafened), (v.muted, v.deafened))
    {
        Some(sound)
    } else if v.channel != old.channel {
        Some(
            if v.notice.as_deref() == Some("You were moved to another channel.") {
                "moved"
            } else {
                "channel_switched"
            },
        )
    } else if v
        .share
        .sharers
        .iter()
        .any(|id| !old.share.sharers.contains(id))
    {
        Some("share_started")
    } else if let Some(room) = &v.channel {
        let count = |list: &[Member]| {
            list.iter()
                .filter(|m| m.id != board.standing.me && m.channel_id.as_ref() == Some(room))
                .count()
        };
        match count(members).cmp(&count(old_members)) {
            std::cmp::Ordering::Greater => Some("user_joined"),
            std::cmp::Ordering::Less => Some("user_left"),
            _ => None,
        }
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_view_connects_then_changes_pick_one_sound() {
        let v = Voice::default();
        let b = Board::default();
        assert_eq!(feedback(&v, &[], &b, None, 0), Some("connected"));
        assert_eq!(feedback(&v, &[], &b, Some((&v, &[])), 0), None);
        let muted = Voice {
            muted: true,
            ..Default::default()
        };
        assert_eq!(
            feedback(&muted, &[], &b, Some((&v, &[])), 0),
            Some("mic_muted")
        );
        let deaf = Voice {
            deafened: true,
            muted: true,
            ..Default::default()
        };
        assert_eq!(
            feedback(&deaf, &[], &b, Some((&v, &[])), 0),
            Some("sound_muted")
        );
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
        last: Option<(Voice, Vec<Member>)>,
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
            self.at += Duration::from_millis(gap_ms);
            let old = self.last.as_ref().map(|(v, m)| (v, m.as_slice()));
            if let Some(e) = self.seq.step(&v, &members, &board(), old, self.at) {
                self.heard.push(e);
            }
            self.last = Some((v, members));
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
}
