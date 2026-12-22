//! Keeping speech through a lossy or congested uplink: a lower encode
//! bitrate under sustained trouble, and redundancy (RED) above 8 % loss.
//! Opus stays constant bitrate throughout: packet sizes follow the network,
//! never the speech. See docs/native/voice-redundancy.md.

use std::time::{Duration, Instant};

/// The lowest bitrate voice is ever encoded at, as the relay's grants.
pub const FLOOR: u32 = 16_000;
/// Smoothed loss at or above this is trouble: step down, and use RED.
pub const BAD_LOSS: f64 = 8.;
/// Below this the link is clean: step back up, and stop RED.
pub const CLEAN_LOSS: f64 = 3.;
/// 5 ms packets are CELT and carry no in-band FEC, so RED starts sooner.
pub const BAD_LOSS_5MS: f64 = 4.;
pub const CLEAN_LOSS_5MS: f64 = 2.;
/// Listeners' loss not heard again for this long counts as none.
pub const LISTENERS_STALE: Duration = Duration::from_secs(15);
/// A listener reporting this much loss or more is on a dying link that no
/// redundancy will save: the figure is ignored, not followed.
pub const LISTENER_IGNORED: f64 = 50.;
/// The most listeners' loss counts for, as own loss is smoothed to.
const LISTENER_CAP: f64 = 30.;
/// Percent of the grant at each step.
const STEPS: [u32; 3] = [100, 75, 50];
/// Seconds of trouble in a row before stepping down a level.
const DOWN_AFTER: u32 = 3;
/// Seconds clean in a row before stepping up a level.
const UP_AFTER: u32 = 10;

/// The encode bitrate as a fraction of the grant: down a level after three
/// troubled seconds in a row, up a level after ten clean ones. Seconds in
/// between (loss from 3 % up to 8 %) count toward neither, so a link that
/// hovers near one threshold does not move the level back and forth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ladder {
    level: usize,
    bad: u32,
    clean: u32,
}
impl Ladder {
    /// 0 at the full grant, then 1 (75 %) and 2 (50 %).
    pub fn level(&self) -> usize {
        self.level
    }
    /// One second's figures: smoothed loss in percent, and whether the
    /// datagram send buffer was backed up. Returns whether the level moved.
    pub fn second(&mut self, loss: f64, backlog: bool) -> bool {
        let before = self.level;
        if backlog || loss >= BAD_LOSS {
            self.clean = 0;
            self.bad += 1;
            if self.bad >= DOWN_AFTER && self.level + 1 < STEPS.len() {
                self.level += 1;
                self.bad = 0;
            }
        } else if loss < CLEAN_LOSS {
            self.bad = 0;
            self.clean += 1;
            if self.clean >= UP_AFTER && self.level > 0 {
                self.level -= 1;
                self.clean = 0;
            }
        } else {
            self.bad = 0;
            self.clean = 0;
        }
        self.level != before
    }
    /// The encode bitrate for `grant` at this level, never below `FLOOR`.
    pub fn bitrate(&self, grant: u32) -> u32 {
        (u64::from(grant) * u64::from(STEPS[self.level]) / 100).max(u64::from(FLOOR)) as u32
    }
}

/// The start of a RED payload, inside the sealed frame: "RED" and version 1.
/// As an Opus packet, 0x52 is the TOC of two 40 ms SILK frames (config 10,
/// code 2): 80 ms of sound, which no 5 or 10 ms stream ever sends and which
/// would not decode into a 5 or 10 ms playout frame anyway. So a voice
/// payload that starts with these bytes was never a playable packet.
pub const RED_MAGIC: [u8; 4] = [0x52, 0x45, 0x44, 0x01];
/// The magic and the previous frame's length.
pub const RED_HEADER: usize = 6;
/// The largest Opus packet (RFC 6716), and the most either part may be.
const MAX_FRAME: usize = 1275;

/// The bytes of one constant-bitrate frame of `bitrate` and `frame_ms`:
/// what the relay lets through per voice datagram besides its headers.
pub fn frame_bytes(bitrate: u32, frame_ms: u32) -> usize {
    (u64::from(bitrate) * u64::from(frame_ms)).div_ceil(8000) as usize
}

/// The bitrate that lets two frames and the RED header fit in one frame of
/// the grant, so the relay's size bound and rate limit pass RED unchanged.
/// None when that would be below `FLOOR`: the grant is too small for RED.
pub fn red_bitrate(grant: u32, frame_ms: u32) -> Option<u32> {
    if frame_ms == 0 {
        return None;
    }
    let each = frame_bytes(grant, frame_ms).checked_sub(RED_HEADER)? / 2;
    let bitrate = (each as u64 * 8000 / u64::from(frame_ms)) as u32;
    (bitrate >= FLOOR).then_some(bitrate)
}

/// A RED payload: `previous` then `current`. None if either part is empty
/// or too large for one Opus packet.
pub fn red_pack(previous: &[u8], current: &[u8]) -> Option<Vec<u8>> {
    if previous.is_empty()
        || current.is_empty()
        || previous.len() > MAX_FRAME
        || current.len() > MAX_FRAME
    {
        return None;
    }
    let mut out = Vec::with_capacity(RED_HEADER + previous.len() + current.len());
    out.extend_from_slice(&RED_MAGIC);
    out.extend_from_slice(&(previous.len() as u16).to_be_bytes());
    out.extend_from_slice(previous);
    out.extend_from_slice(current);
    Some(out)
}

/// What a voice payload holds, for a receiver that declared `voice.red`.
#[derive(Debug, PartialEq, Eq)]
pub enum Payload<'a> {
    /// A plain Opus packet.
    Plain(&'a [u8]),
    /// The previous frame and this one.
    Red(&'a [u8], &'a [u8]),
    /// Starts as RED but is not well formed: play nothing from it.
    Malformed,
}

/// Splits a voice payload. Only for a receiver that declared `voice.red`.
pub fn red_unpack(payload: &[u8]) -> Payload<'_> {
    let Some(rest) = payload.strip_prefix(&RED_MAGIC) else {
        return Payload::Plain(payload);
    };
    let Some((length, rest)) = rest.split_first_chunk::<2>() else {
        return Payload::Malformed;
    };
    let length = usize::from(u16::from_be_bytes(*length));
    if length == 0 || length > MAX_FRAME || length >= rest.len() {
        return Payload::Malformed;
    }
    let (previous, current) = rest.split_at(length);
    if current.len() > MAX_FRAME {
        return Payload::Malformed;
    }
    Payload::Red(previous, current)
}

/// The worst loss among the others in the channel, from the server's
/// `quality` broadcast (every 5 s), as core reports it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Listeners {
    loss: f64,
    at: Option<Instant>,
}
impl Listeners {
    pub fn report(&mut self, loss: f64, now: Instant) {
        self.loss = if loss.is_finite() && loss < LISTENER_IGNORED {
            loss.clamp(0., LISTENER_CAP)
        } else {
            0.
        };
        self.at = Some(now);
    }
    /// The figure now: none once it is `LISTENERS_STALE` old.
    pub fn loss(&self, now: Instant) -> f64 {
        match self.at {
            Some(at) if now.saturating_duration_since(at) < LISTENERS_STALE => self.loss,
            _ => 0.,
        }
    }
}

/// The loss Opus is told of for its in-band FEC: the talker's own uplink
/// or the worst listener's, whichever is worse.
pub fn fec_loss(own: f64, listeners: f64) -> f64 {
    own.max(listeners)
}

/// The sender's protection for one connection: the bitrate ladder, and
/// whether RED is wanted. Kept across voice generations, so a roster change
/// does not throw away what the link has shown.
#[derive(Clone, Copy, Debug)]
pub struct Protection {
    ladder: Ladder,
    /// The server lists `voice.red` and everyone else in the channel can read it.
    red_allowed: bool,
    /// Loss called for RED (on at `BAD_LOSS`, off below `CLEAN_LOSS`).
    red_wanted: bool,
    grant: u32,
    frame_ms: u32,
}
impl Default for Protection {
    fn default() -> Self {
        Self {
            ladder: Ladder::default(),
            red_allowed: false,
            red_wanted: false,
            grant: 64_000,
            frame_ms: 10,
        }
    }
}
impl Protection {
    pub fn set_grant(&mut self, grant: u32, frame_ms: u32) {
        self.grant = grant.clamp(FLOOR, 128_000);
        self.frame_ms = frame_ms;
    }
    pub fn allow_red(&mut self, allowed: bool) {
        self.red_allowed = allowed;
    }
    /// One measured second: own smoothed uplink loss, the listeners' loss
    /// (percent), and send-buffer backlog. Only own loss and backlog move
    /// the bitrate: a listener's bad downlink is no reason to encode less,
    /// and RED already halves the frame. RED follows the worse of the two.
    pub fn second(&mut self, own: f64, listeners: f64, backlog: bool) {
        self.ladder.second(own, backlog);
        let loss = fec_loss(own, listeners);
        let (on, off) = if self.frame_ms <= 5 {
            (BAD_LOSS_5MS, CLEAN_LOSS_5MS)
        } else {
            (BAD_LOSS, CLEAN_LOSS)
        };
        if loss >= on {
            self.red_wanted = true;
        } else if loss < off {
            self.red_wanted = false;
        }
    }
    pub fn step(&self) -> usize {
        self.ladder.level()
    }
    /// Whether each datagram should carry the previous frame too.
    pub fn red(&self) -> bool {
        self.red_allowed && self.red_wanted && red_bitrate(self.grant, self.frame_ms).is_some()
    }
    /// The bitrate to encode at now.
    pub fn bitrate(&self) -> u32 {
        let stepped = self.ladder.bitrate(self.grant);
        match red_bitrate(self.grant, self.frame_ms).filter(|_| self.red()) {
            Some(red) => stepped.min(red),
            None => stepped,
        }
    }
    /// With RED on: the most a payload may hold, one frame of the grant.
    pub fn red_budget(&self) -> Option<usize> {
        self.red().then(|| frame_bytes(self.grant, self.frame_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(ladder: &mut Ladder, seconds: usize, loss: f64, backlog: bool) -> Vec<usize> {
        (0..seconds)
            .map(|_| {
                ladder.second(loss, backlog);
                ladder.level()
            })
            .collect()
    }

    #[test]
    fn the_ladder_steps_down_after_three_bad_seconds_and_up_after_ten_clean() {
        let mut ladder = Ladder::default();
        assert_eq!(run(&mut ladder, 3, 10., false), [0, 0, 1]);
        assert_eq!(run(&mut ladder, 3, 10., false), [1, 1, 2]);
        // Never below the last step.
        assert_eq!(run(&mut ladder, 6, 30., false), [2; 6]);
        assert_eq!(
            run(&mut ladder, 10, 0., false),
            [2, 2, 2, 2, 2, 2, 2, 2, 2, 1]
        );
        assert_eq!(run(&mut ladder, 10, 1., false)[9], 0);
        assert_eq!(run(&mut ladder, 20, 0., false), [0; 20]);
    }

    #[test]
    fn backlog_counts_as_trouble() {
        let mut ladder = Ladder::default();
        assert_eq!(run(&mut ladder, 3, 0., true), [0, 0, 1]);
    }

    #[test]
    fn trouble_must_be_sustained_and_the_band_between_holds() {
        let mut ladder = Ladder::default();
        // Bad, bad, middling, bad, bad: never three in a row.
        for loss in [9., 9., 5., 9., 9., 5., 9., 9.] {
            ladder.second(loss, false);
        }
        assert_eq!(ladder.level(), 0);
        // Down, then loss hovering between the thresholds holds the level:
        // it neither recovers nor sinks further.
        run(&mut ladder, 3, 9., false);
        assert_eq!(ladder.level(), 1);
        assert_eq!(run(&mut ladder, 60, 5., false), [1; 60]);
        // Nine clean seconds interrupted by one middling one start over.
        run(&mut ladder, 9, 0., false);
        ladder.second(4., false);
        assert_eq!(run(&mut ladder, 9, 0., false), [1; 9]);
        assert_eq!(run(&mut ladder, 1, 0., false), [0]);
    }

    #[test]
    fn a_flapping_link_does_not_oscillate() {
        // Alternating 2 s bad and 2 s clean for a minute: no moves at all.
        let mut ladder = Ladder::default();
        let mut moves = 0;
        for second in 0..60 {
            let loss = if second % 4 < 2 { 12. } else { 0. };
            moves += usize::from(ladder.second(loss, false));
        }
        assert_eq!(moves, 0);
        // 3 s bad and 3 s clean: down once and down again, never back up.
        let mut ladder = Ladder::default();
        let levels: Vec<usize> = (0..60)
            .map(|second| {
                ladder.second(if second % 6 < 3 { 12. } else { 0. }, false);
                ladder.level()
            })
            .collect();
        assert!(levels.windows(2).all(|w| w[1] >= w[0]), "{levels:?}");
    }

    #[test]
    fn bitrates_follow_the_grant_with_a_floor() {
        let mut ladder = Ladder::default();
        assert_eq!(ladder.bitrate(64_000), 64_000);
        run(&mut ladder, 3, 10., false);
        assert_eq!(ladder.bitrate(64_000), 48_000);
        run(&mut ladder, 3, 10., false);
        assert_eq!(ladder.bitrate(64_000), 32_000);
        assert_eq!(ladder.bitrate(24_000), FLOOR);
        assert_eq!(ladder.bitrate(16_000), FLOOR);
    }

    #[test]
    fn red_fits_one_frame_of_the_grant() {
        for (grant, ms, expected) in [
            (64_000, 10, Some(29_600)),
            (48_000, 10, Some(21_600)),
            (64_000, 5, Some(27_200)),
            (128_000, 10, Some(61_600)),
            // Too small for two frames at the floor.
            (32_000, 10, None),
            (40_000, 5, None),
            (16_000, 10, None),
        ] {
            assert_eq!(red_bitrate(grant, ms), expected, "{grant} {ms}");
            if let Some(red) = expected {
                assert!(2 * frame_bytes(red, ms) + RED_HEADER <= frame_bytes(grant, ms));
            }
        }
        assert_eq!(red_bitrate(64_000, 0), None);
    }

    #[test]
    fn red_packs_and_unpacks() {
        let packed = red_pack(&[1, 2, 3], &[9, 8]).unwrap();
        assert_eq!(packed, [0x52, 0x45, 0x44, 0x01, 0, 3, 1, 2, 3, 9, 8]);
        assert_eq!(red_unpack(&packed), Payload::Red(&[1, 2, 3], &[9, 8]));
        assert_eq!(red_unpack(&[0x78, 1, 2]), Payload::Plain(&[0x78, 1, 2]));
        // Not quite the magic: plain.
        assert_eq!(
            red_unpack(&[0x52, 0x45, 0x44, 0x02, 0, 1, 5, 6]),
            Payload::Plain(&[0x52, 0x45, 0x44, 0x02, 0, 1, 5, 6])
        );
        assert_eq!(red_pack(&[], &[1]), None);
        assert_eq!(red_pack(&[1], &[]), None);
        assert_eq!(red_pack(&[0; 1276], &[1]), None);
        assert_eq!(red_pack(&[1], &[0; 1276]), None);
    }

    #[test]
    fn malformed_red_is_never_played() {
        let magic = RED_MAGIC.to_vec();
        let with = |rest: &[u8]| [magic.as_slice(), rest].concat();
        for bad in [
            magic.clone(),
            with(&[0]),
            // Zero length.
            with(&[0, 0, 1, 2]),
            // The length runs to the end: no current frame.
            with(&[0, 2, 1, 2]),
            // Past the end.
            with(&[0, 9, 1, 2]),
            with(&[0xff, 0xff, 1, 2]),
            // Oversized parts.
            with(&[&[0x04, 0xfc][..], &[0; 1300]].concat()),
            with(&[&[0, 1, 7][..], &[0; 1276]].concat()),
        ] {
            assert_eq!(
                red_unpack(&bad),
                Payload::Malformed,
                "{:?}",
                &bad[..bad.len().min(8)]
            );
        }
    }

    #[test]
    fn protection_turns_red_on_at_eight_percent_and_off_when_clean() {
        let mut p = Protection::default();
        p.set_grant(64_000, 10);
        p.second(9., 0., false);
        // Not allowed: no RED, the ladder alone.
        assert!(!p.red());
        assert_eq!(p.bitrate(), 64_000);
        p.allow_red(true);
        assert!(p.red());
        assert_eq!(p.bitrate(), 29_600);
        assert_eq!(p.red_budget(), Some(80));
        // Between the thresholds it stays on.
        p.second(5., 0., false);
        assert!(p.red());
        p.second(2., 0., false);
        assert!(!p.red());
        assert_eq!(p.red_budget(), None);
        // A grant too small for RED never uses it.
        p.set_grant(32_000, 10);
        p.second(20., 0., false);
        assert!(!p.red());
    }

    #[test]
    fn listeners_loss_drives_red_but_never_the_bitrate_step() {
        let mut p = Protection::default();
        p.set_grant(64_000, 10);
        p.allow_red(true);
        for _ in 0..30 {
            p.second(0., 20., false);
        }
        assert!(p.red());
        assert_eq!(p.step(), 0);
        // RED's own frame size, not a step.
        assert_eq!(p.bitrate(), 29_600);
        // Own loss does step down.
        for _ in 0..3 {
            p.second(20., 0., false);
        }
        assert_eq!(p.step(), 1);
        // The worse of the two counts for RED and FEC.
        assert_eq!(fec_loss(2., 9.), 9.);
        assert_eq!(fec_loss(12., 9.), 12.);
        p.second(0., 1., false);
        assert!(!p.red());
    }

    #[test]
    fn five_ms_channels_use_red_from_four_percent() {
        let mut p = Protection::default();
        p.set_grant(64_000, 5);
        p.allow_red(true);
        p.second(3.9, 0., false);
        assert!(!p.red());
        p.second(0., 4., false);
        assert!(p.red());
        // Held down to 2 %, off below it.
        p.second(2., 0., false);
        assert!(p.red());
        p.second(1.9, 0., false);
        assert!(!p.red());
        // 10 ms keeps 8 %: FEC already helps there.
        let mut p = Protection::default();
        p.set_grant(64_000, 10);
        p.allow_red(true);
        p.second(5., 0., false);
        assert!(!p.red());
    }

    #[test]
    fn listeners_loss_is_capped_ignored_when_absurd_and_forgotten_when_stale() {
        let now = Instant::now();
        let mut l = Listeners::default();
        assert_eq!(l.loss(now), 0.);
        l.report(12., now);
        assert_eq!(l.loss(now + Duration::from_secs(14)), 12.);
        assert_eq!(l.loss(now + Duration::from_secs(15)), 0.);
        l.report(45., now);
        assert_eq!(l.loss(now), 30.);
        for absurd in [50., 100., f64::NAN, f64::INFINITY] {
            l.report(absurd, now);
            assert_eq!(l.loss(now), 0.);
        }
        l.report(-3., now);
        assert_eq!(l.loss(now), 0.);
    }
}
