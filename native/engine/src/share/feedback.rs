//! A viewer's side of `share.feedback`: when to ask the sharer for a
//! keyframe, and the figures for its receiver report once a second.
use std::{
    collections::{BTreeSet, VecDeque},
    time::{Duration, Instant},
};

/// The first request of a stall waits at least this long after the last one.
pub const FIRST_GAP: Duration = Duration::from_millis(250);
/// Repeats while still waiting.
pub const REPEAT: Duration = Duration::from_millis(500);
/// Gives up after this long: the sharer's 10 s IDR is the fallback.
pub const GIVE_UP: Duration = Duration::from_secs(5);

/// Keyframe requests for one watched share: as soon as the viewer stalls
/// (a gap, a decode error, or no keyframe yet), at most one per 250 ms,
/// again every 500 ms while it still waits, for up to 5 s.
#[derive(Debug, Default)]
pub struct KeyRequests {
    /// When this stall began.
    since: Option<Instant>,
    last: Option<Instant>,
}

impl KeyRequests {
    /// Whether to ask now, the viewer `waiting` for an IDR or not.
    pub fn poll(&mut self, now: Instant, waiting: bool) -> bool {
        if !waiting {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if now.duration_since(since) > GIVE_UP {
            return false;
        }
        let gap = if self.last.is_some_and(|last| last >= since) {
            REPEAT
        } else {
            FIRST_GAP
        };
        let due = self.last.is_none_or(|last| now.duration_since(last) >= gap);
        if due {
            self.last = Some(now);
        }
        due
    }
}

/// Frames received and lost, from their sequence numbers: each report
/// covers the frames from the last one reported up to the highest seen.
/// Duplicates count once; a frame that arrives after its interval was
/// reported is late, and stays counted lost.
#[derive(Debug, Default)]
pub struct FrameCounter {
    /// The first sequence number not yet reported.
    start: Option<u64>,
    highest: u64,
    seen: BTreeSet<u64>,
}

/// A jump beyond this many frames starts counting again (a new stream).
const MAX_JUMP: u64 = 10_000;

impl FrameCounter {
    pub fn record(&mut self, seq: u64) {
        let Some(start) = self.start else {
            self.start = Some(seq);
            self.highest = seq;
            self.seen.insert(0);
            return;
        };
        // Signed distance, so the counter may wrap.
        let ahead = seq.wrapping_sub(start) as i64;
        if ahead < 0 {
            return;
        }
        if ahead as u64 > MAX_JUMP {
            self.start = Some(seq);
            self.highest = seq;
            self.seen.clear();
            self.seen.insert(0);
            return;
        }
        if (seq.wrapping_sub(self.highest) as i64) > 0 {
            self.highest = seq;
        }
        // Distances from `start`, so a wrapping counter keeps its order.
        self.seen.insert(ahead as u64);
    }

    /// Received and lost since the last report, and starts the next one.
    pub fn take(&mut self) -> (u64, u64) {
        let Some(start) = self.start else {
            return (0, 0);
        };
        if self.seen.is_empty() {
            return (0, 0);
        }
        let expected = self.highest.wrapping_sub(start) + 1;
        let received = self.seen.len() as u64;
        self.seen.clear();
        self.start = Some(self.highest.wrapping_add(1));
        (received, expected.saturating_sub(received))
    }
}

/// How late frames arrive against the sharer's clock: each frame's
/// arrival minus its timestamp, above the least of the last 5 seconds.
/// Reported as the 95th percentile over a second.
#[derive(Debug, Default)]
pub struct Lateness {
    epoch: Option<Instant>,
    /// The latest timestamp (90 kHz), and the clock it adds up to.
    last: u32,
    clock: i64,
    /// The least transit in each of the last seconds, newest last.
    floors: VecDeque<i64>,
    this_second: Vec<i64>,
}

impl Lateness {
    pub fn frame(&mut self, now: Instant, timestamp: u32) {
        let epoch = match self.epoch {
            Some(epoch) => epoch,
            None => {
                self.last = timestamp;
                *self.epoch.insert(now)
            }
        };
        self.clock += i64::from(timestamp.wrapping_sub(self.last) as i32);
        self.last = timestamp;
        let arrival = now.duration_since(epoch).as_micros() as i64;
        // Microseconds; the clock in 90 kHz ticks.
        self.this_second.push(arrival - self.clock * 1000 / 90);
        if self.this_second.len() > 1000 {
            self.this_second.swap_remove(0);
        }
    }

    /// The 95th percentile lateness of this second's frames in ms (0 when
    /// none came), and starts the next second.
    pub fn take(&mut self) -> u64 {
        let mut transits = std::mem::take(&mut self.this_second);
        if transits.is_empty() {
            return 0;
        }
        transits.sort_unstable();
        if self.floors.len() == 5 {
            self.floors.pop_front();
        }
        self.floors.push_back(transits[0]);
        let floor = self.floors.iter().copied().min().unwrap_or(transits[0]);
        let at = (transits.len() * 95).div_ceil(100) - 1;
        (transits[at] - floor).max(0) as u64 / 1000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn keyframe_requests_are_paced_and_give_up() {
        let start = Instant::now();
        let mut keys = KeyRequests::default();
        assert!(!keys.poll(start, false));
        let asked: Vec<u64> = (0..=6000)
            .step_by(5)
            .filter(|&ms| keys.poll(at(start, ms), true))
            .collect();
        // At once, then every 500 ms, and nothing after 5 s.
        let expected: Vec<u64> = (0..=5000).step_by(500).collect();
        assert_eq!(asked, expected);
        // Picture back, then a new gap soon after: 250 ms since the last ask.
        let mut keys = KeyRequests::default();
        assert!(keys.poll(start, true));
        assert!(!keys.poll(at(start, 100), false));
        assert!(!keys.poll(at(start, 150), true));
        assert!(!keys.poll(at(start, 249), true));
        assert!(keys.poll(at(start, 250), true));
        assert!(!keys.poll(at(start, 700), true));
        assert!(keys.poll(at(start, 750), true));
    }

    #[test]
    fn frames_are_counted_from_sequence_numbers() {
        let mut count = FrameCounter::default();
        assert_eq!(count.take(), (0, 0));
        for seq in [10, 11, 13, 14] {
            count.record(seq);
        }
        assert_eq!(count.take(), (4, 1));
        // Reordered and duplicated: each once; 12 came too late to count.
        for seq in [17, 15, 12, 16, 16, 15] {
            count.record(seq);
        }
        assert_eq!(count.take(), (3, 0));
        // A gap at the end is counted once a later frame shows it.
        count.record(20);
        assert_eq!(count.take(), (1, 2));
        assert_eq!(count.take(), (0, 0));
        count.record(21);
        assert_eq!(count.take(), (1, 0));
    }

    #[test]
    fn counting_survives_the_counter_wrapping() {
        let mut count = FrameCounter::default();
        for seq in [u64::MAX - 2, u64::MAX, 0, 1] {
            count.record(seq);
        }
        assert_eq!(count.take(), (4, 1));
        count.record(3);
        count.record(2);
        assert_eq!(count.take(), (2, 0));
        // A new stream far away starts again rather than counting a
        // billion lost frames.
        count.record(5_000_000_000);
        count.record(5_000_000_001);
        assert_eq!(count.take(), (2, 0));
    }

    #[test]
    fn lateness_is_against_the_best_transit() {
        let start = Instant::now();
        let mut late = Lateness::default();
        // 30 frames a second on time, one held 200 ms.
        for frame in 0..30u64 {
            let extra = if frame == 10 { 200 } else { 0 };
            late.frame(at(start, frame * 33 + extra), (frame * 33 * 90) as u32);
        }
        assert_eq!(late.take(), 0);
        let mut late = Lateness::default();
        // A queue building up: each frame 10 ms later than the last.
        for frame in 0..30u64 {
            late.frame(at(start, frame * 43), (frame * 33 * 90) as u32);
        }
        let ms = late.take();
        assert!((270..=290).contains(&ms), "{ms}");
        assert_eq!(late.take(), 0);
    }
}
