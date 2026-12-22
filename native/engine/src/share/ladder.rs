//! The screen share's quality ladder: once a second it looks at how the
//! share leaves this device (upload loss, the datagram send backlog, the
//! round trip) and, on a server with `share.feedback`, how it arrives for
//! the viewers, and moves one rung up or down a fixed ladder:
//!
//! 1. bitrate 100 % → 75 % → 60 % → 50 % of the cap for the chosen setting;
//! 2. frame rate: chosen → 30 → 15 (only rungs below the chosen rate);
//! 3. resolution: down to 720p (only when the source is taller);
//! 4. bitrate 35 % → 25 % → 20 % (the floor; 300 kbps at 720p15's cap).
//!
//! Down is fast: a bad second moves one rung within that second, a very bad
//! one two. Up is slow: one rung after 5 clean seconds in a row. A second
//! that is neither bad nor clean holds and restarts the count. Stepping
//! down within 10 s of stepping up doubles the clean seconds needed (up to
//! 30), so a link at its limit doesn't swing; a minute without stepping
//! down brings it back to 5.
//!
//! Viewers: each viewer's loss is the worse of the frames they lost and the
//! share of video datagrams the relay could not queue for them. One viewer
//! is taken to stand for everyone: with one or two viewers the worse, with
//! three the middle one (one bad viewer of three does not count), with four
//! or more the 75th percentile (nearest rank). So one very bad viewer never
//! drags a larger audience down; they get the periodic and requested IDRs.
use crate::encoding::Targets;
use std::collections::VecDeque;

/// One rung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// Percent of the cap.
    pub percent: u32,
    /// The most frames a second; 0 for the chosen rate.
    pub fps: u32,
    /// The tallest picture; 0 for the source's.
    pub height: u32,
}

/// The ladder for a share at `chosen_fps` from a source `source_height`
/// tall (0 while not known), best first.
pub fn steps(chosen_fps: u32, source_height: u32) -> Vec<Step> {
    let mut steps: Vec<Step> = [100, 75, 60, 50]
        .into_iter()
        .map(|percent| Step {
            percent,
            fps: 0,
            height: 0,
        })
        .collect();
    let mut fps = 0;
    for rate in [30, 15] {
        if chosen_fps > rate {
            fps = rate;
            steps.push(Step {
                percent: 50,
                fps,
                height: 0,
            });
        }
    }
    let mut height = 0;
    if source_height > 720 {
        height = 720;
        steps.push(Step {
            percent: 50,
            fps,
            height,
        });
    }
    for percent in [35, 25, 20] {
        steps.push(Step {
            percent,
            fps,
            height,
        });
    }
    steps
}

/// One viewer's figures for the last second (`share.reports`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Video frames completed and lost.
    pub received: u64,
    pub lost: u64,
    /// How late frames arrive against the share's clock (95th percentile).
    pub late_ms: u64,
    pub fps: u64,
    /// Video datagrams the relay could not queue for them.
    pub dropped: u64,
}

/// What one second looked like.
#[derive(Clone, Debug, Default)]
pub struct Second {
    /// Packets sent and lost on this device's path.
    pub sent: u64,
    pub lost: u64,
    /// Bytes of datagrams waiting to leave.
    pub backlog: usize,
    pub rtt_ms: u64,
    /// Video datagrams this device sent.
    pub datagrams: u64,
    pub viewers: Vec<Report>,
    /// Viewers reported lately but not this second: no news, which is
    /// not good news.
    pub viewers_late: bool,
}

/// Why the share is below its setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// This device's upload.
    Upload,
    /// How it arrives for viewers.
    Viewers,
}
impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Upload => "upload",
            Reason::Viewers => "viewers",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    Clean,
    Neutral,
    Bad,
    Severe,
}

/// Loss in percent: clean at or below, bad above, very bad from.
const LOSS: (f64, f64, f64) = (1., 3., 10.);
/// Send backlog in bytes (the video allowance is 256 KiB).
const BACKLOG: (usize, usize, usize) = (32 * 1024, 128 * 1024, 192 * 1024);
/// A viewer's lateness in ms.
const LATE: (u64, u64, u64) = (120, 250, 600);
/// Uplink packets and viewer frames needed for a second to tell anything.
const MIN_PACKETS: u64 = 20;
const MIN_FRAMES: u64 = 5;
/// Clean seconds for one rung up, and the most after backing off.
const CLEAN_SECONDS: u32 = 5;
const MOST_CLEAN_SECONDS: u32 = 30;
/// A step down this soon after a step up backs off.
const BACK_OFF_WITHIN: u32 = 10;
/// This long without a step down forgets the back-off.
const FORGET_AFTER: u32 = 60;
/// Round trips remembered for the floor.
const RTT_SAMPLES: usize = 10;

fn grade(value: f64, (clean, bad, severe): (f64, f64, f64)) -> Verdict {
    if value >= severe {
        Verdict::Severe
    } else if value > bad {
        Verdict::Bad
    } else if value <= clean {
        Verdict::Clean
    } else {
        Verdict::Neutral
    }
}

/// Which of `n` viewers, sorted best to worst, stands for them all.
pub fn representative(n: usize) -> Option<usize> {
    match n {
        0 => None,
        1 | 2 => Some(n - 1),
        3 => Some(1),
        _ => Some((n * 3).div_ceil(4) - 1),
    }
}

pub struct Ladder {
    level: usize,
    clean: u32,
    needed: u32,
    /// Seconds since the last step up and down.
    since_up: Option<u32>,
    since_down: u32,
    rtts: VecDeque<u64>,
    reason: Option<Reason>,
}

impl Default for Ladder {
    fn default() -> Self {
        Self::resume(0)
    }
}

impl Ladder {
    /// Carries on at `level` (a new voice group, the same link).
    pub fn resume(level: usize) -> Self {
        Self {
            level,
            clean: 0,
            needed: CLEAN_SECONDS,
            since_up: None,
            since_down: FORGET_AFTER,
            rtts: VecDeque::new(),
            reason: (level > 0).then_some(Reason::Upload),
        }
    }
    pub fn level(&self) -> usize {
        self.level
    }
    pub fn reason(&self) -> Option<Reason> {
        self.reason
    }

    /// How this device's upload looked.
    fn upload(&mut self, second: &Second) -> Verdict {
        let loss = if second.sent >= MIN_PACKETS {
            grade(second.lost as f64 * 100. / second.sent as f64, LOSS)
        } else {
            Verdict::Clean
        };
        let (clean, bad, severe) = BACKLOG;
        let backlog = match second.backlog {
            b if b > severe => Verdict::Severe,
            b if b > bad => Verdict::Bad,
            b if b < clean => Verdict::Clean,
            _ => Verdict::Neutral,
        };
        // A round trip well above the recent floor means queues are filling.
        let rtt = match self.rtts.iter().min() {
            Some(&floor) if self.rtts.len() >= 3 => {
                let rtt = second.rtt_ms;
                if rtt > floor + (floor / 2).max(60) {
                    Verdict::Bad
                } else if rtt <= floor + (floor / 4).max(30) {
                    Verdict::Clean
                } else {
                    Verdict::Neutral
                }
            }
            _ => Verdict::Clean,
        };
        if self.rtts.len() == RTT_SAMPLES {
            self.rtts.pop_front();
        }
        self.rtts.push_back(second.rtt_ms);
        loss.max(backlog).max(rtt)
    }

    /// How the share arrived for its viewers, as one of them.
    fn viewers(second: &Second) -> Verdict {
        let mut losses = Vec::new();
        let mut lates = Vec::new();
        for report in &second.viewers {
            let frames = report.received + report.lost;
            let lost = if frames >= MIN_FRAMES {
                report.lost as f64 * 100. / frames as f64
            } else {
                0.
            };
            let dropped = if second.datagrams > 0 {
                (report.dropped as f64 * 100. / second.datagrams as f64).min(100.)
            } else {
                0.
            };
            if frames < MIN_FRAMES && report.dropped == 0 {
                continue;
            }
            losses.push(lost.max(dropped));
            lates.push(report.late_ms);
        }
        losses.sort_by(f64::total_cmp);
        lates.sort_unstable();
        let Some(at) = representative(losses.len()) else {
            return if second.viewers_late {
                Verdict::Neutral
            } else {
                Verdict::Clean
            };
        };
        let late = lates[at];
        let (clean, bad, severe) = LATE;
        let late = if late >= severe {
            Verdict::Severe
        } else if late > bad {
            Verdict::Bad
        } else if late <= clean {
            Verdict::Clean
        } else {
            Verdict::Neutral
        };
        grade(losses[at], LOSS).max(late)
    }

    /// One second on a ladder of `rungs`. Returns whether the level changed.
    pub fn second(&mut self, second: &Second, rungs: usize) -> bool {
        let top = rungs.saturating_sub(1);
        let before = self.level;
        self.level = self.level.min(top);
        let upload = self.upload(second);
        let viewers = Self::viewers(second);
        let verdict = upload.max(viewers);
        self.since_up = self.since_up.map(|s| s.saturating_add(1));
        self.since_down = self.since_down.saturating_add(1);
        if self.since_down >= FORGET_AFTER {
            self.needed = CLEAN_SECONDS;
        }
        match verdict {
            Verdict::Bad | Verdict::Severe => {
                self.clean = 0;
                let rungs = if verdict == Verdict::Severe { 2 } else { 1 };
                if self.level < top {
                    self.level = (self.level + rungs).min(top);
                    self.reason = Some(if upload >= viewers {
                        Reason::Upload
                    } else {
                        Reason::Viewers
                    });
                    if self.since_up.is_some_and(|s| s <= BACK_OFF_WITHIN) {
                        self.needed = (self.needed * 2).min(MOST_CLEAN_SECONDS);
                    }
                    self.since_down = 0;
                }
            }
            Verdict::Neutral => self.clean = 0,
            Verdict::Clean => {
                self.clean += 1;
                if self.clean >= self.needed && self.level > 0 {
                    self.level -= 1;
                    self.clean = 0;
                    self.since_up = Some(0);
                }
            }
        }
        if self.level == 0 {
            self.reason = None;
        }
        self.level != before
    }

    /// What the encoder should do at this level, for a share at
    /// `chosen_fps` from a source `source_height` tall.
    pub fn targets(&self, chosen_fps: u32, source_height: u32) -> Targets {
        let steps = steps(chosen_fps, source_height);
        let step = steps[self.level.min(steps.len() - 1)];
        Targets {
            percent: step.percent,
            fps: step.fps,
            height: step.height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean() -> Second {
        Second {
            sent: 1000,
            lost: 0,
            backlog: 0,
            rtt_ms: 40,
            datagrams: 300,
            viewers: Vec::new(),
            viewers_late: false,
        }
    }
    fn lossy(percent: u64) -> Second {
        Second {
            lost: percent * 10,
            ..clean()
        }
    }
    fn viewer(lost_percent: u64) -> Report {
        Report {
            received: 100 - lost_percent,
            lost: lost_percent,
            late_ms: 20,
            fps: 30,
            dropped: 0,
        }
    }

    #[test]
    fn rungs_go_bitrate_then_frame_rate_then_resolution_then_bitrate() {
        let ladder = steps(60, 1080);
        let shape: Vec<_> = ladder
            .iter()
            .map(|s| (s.percent, s.fps, s.height))
            .collect();
        assert_eq!(
            shape,
            [
                (100, 0, 0),
                (75, 0, 0),
                (60, 0, 0),
                (50, 0, 0),
                (50, 30, 0),
                (50, 15, 0),
                (50, 15, 720),
                (35, 15, 720),
                (25, 15, 720),
                (20, 15, 720)
            ]
        );
        // Only the rungs below the chosen setting.
        assert_eq!(steps(30, 720).len(), 8);
        assert_eq!(steps(15, 720).len(), 7);
        assert!(steps(15, 720).iter().all(|s| s.fps == 0 && s.height == 0));
        assert_eq!(
            steps(30, 1080)[4],
            Step {
                percent: 50,
                fps: 15,
                height: 0
            }
        );
    }

    #[test]
    fn a_bad_second_steps_down_at_once_and_a_very_bad_one_two() {
        let mut ladder = Ladder::default();
        assert!(ladder.second(&lossy(5), 10));
        assert_eq!(ladder.level(), 1);
        assert_eq!(ladder.reason(), Some(Reason::Upload));
        ladder.second(&lossy(15), 10);
        assert_eq!(ladder.level(), 3);
        // Down to the floor and no further.
        for _ in 0..10 {
            ladder.second(&lossy(15), 10);
        }
        assert_eq!(ladder.level(), 9);
        assert_eq!(
            ladder.targets(60, 1080),
            Targets {
                percent: 20,
                fps: 15,
                height: 720
            }
        );
        // A backlog and a rising round trip count as bad too.
        let mut ladder = Ladder::default();
        ladder.second(
            &Second {
                backlog: 150 * 1024,
                ..clean()
            },
            10,
        );
        assert_eq!(ladder.level(), 1);
        let mut ladder = Ladder::default();
        for _ in 0..5 {
            ladder.second(&clean(), 10);
        }
        assert_eq!(ladder.level(), 0);
        ladder.second(
            &Second {
                rtt_ms: 200,
                ..clean()
            },
            10,
        );
        assert_eq!(ladder.level(), 1);
        // A little loss neither steps down nor counts as clean.
        let mut ladder = Ladder::resume(2);
        for _ in 0..20 {
            ladder.second(&lossy(2), 10);
        }
        assert_eq!(ladder.level(), 2);
    }

    #[test]
    fn up_one_rung_per_five_clean_seconds() {
        let mut ladder = Ladder::resume(3);
        let mut levels = Vec::new();
        for _ in 0..16 {
            ladder.second(&clean(), 10);
            levels.push(ladder.level());
        }
        assert_eq!(levels, [3, 3, 3, 3, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 0, 0]);
        assert_eq!(ladder.reason(), None);
    }

    #[test]
    fn stepping_down_soon_after_stepping_up_waits_longer() {
        let mut ladder = Ladder::resume(2);
        // A link that fails each time it is given more.
        let mut ups = Vec::new();
        for second in 0..120 {
            let level = ladder.level();
            ladder.second(&if level < 2 { lossy(5) } else { clean() }, 10);
            if ladder.level() < level {
                ups.push(second);
            }
        }
        let gaps: Vec<_> = ups.windows(2).map(|w| w[1] - w[0]).collect();
        // 5, then 10, 20, 30 and 30 clean seconds before trying again.
        assert_eq!(gaps, [11, 21, 31, 31], "{ups:?}");
    }

    #[test]
    fn one_viewer_in_four_does_not_drag_the_rest_down() {
        assert_eq!(representative(0), None);
        assert_eq!(representative(1), Some(0));
        assert_eq!(representative(2), Some(1));
        assert_eq!(representative(3), Some(1));
        assert_eq!(representative(4), Some(2));
        assert_eq!(representative(8), Some(5));
        let with = |losses: &[u64]| Second {
            viewers: losses.iter().map(|&l| viewer(l)).collect(),
            ..clean()
        };
        let moves = |second: Second| {
            let mut ladder = Ladder::default();
            ladder.second(&second, 10);
            ladder.level()
        };
        // Alone or with one other, a viewer's loss counts.
        assert_eq!(moves(with(&[20])), 2);
        assert_eq!(moves(with(&[0, 5])), 1);
        // One of three or of four does not; two of four do.
        assert_eq!(moves(with(&[0, 0, 40])), 0);
        assert_eq!(moves(with(&[0, 0, 0, 40])), 0);
        assert_eq!(moves(with(&[0, 0, 5, 40])), 1);
        let mut ladder = Ladder::default();
        ladder.second(&with(&[0, 5]), 10);
        assert_eq!(ladder.reason(), Some(Reason::Viewers));
        // Datagrams the relay dropped for a viewer count as their loss.
        let dropped = Second {
            viewers: vec![Report {
                dropped: 15,
                ..viewer(0)
            }],
            ..clean()
        };
        assert_eq!(moves(dropped), 1);
        // Lateness too.
        let late = Second {
            viewers: vec![Report {
                late_ms: 400,
                ..viewer(0)
            }],
            ..clean()
        };
        assert_eq!(moves(late), 1);
        // Too few frames to tell is no news.
        let quiet = Second {
            viewers: vec![Report {
                received: 1,
                lost: 2,
                ..viewer(0)
            }],
            ..clean()
        };
        assert_eq!(moves(quiet), 0);
        // A second without the reports that came before holds, rather than
        // count as clean.
        let mut ladder = Ladder::resume(1);
        for _ in 0..10 {
            ladder.second(
                &Second {
                    viewers_late: true,
                    ..clean()
                },
                10,
            );
        }
        assert_eq!(ladder.level(), 1);
    }
}
