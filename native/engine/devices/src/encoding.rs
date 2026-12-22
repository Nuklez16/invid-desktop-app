//! What the share's encoder thread is told while it runs, the same on
//! Windows and Linux: the engine's quality ladder writes targets and
//! keyframe requests into a [`Control`]; the encoder thread reads them
//! through its [`Pacing`], which decides each frame whether to skip it,
//! rebuild the encoder or force an IDR, and when to change the bitrate live.
use std::{
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::{Duration, Instant},
};

/// Shared between the engine (writer of targets) and one share's encoder
/// thread (writer of what it was started with).
#[derive(Debug)]
pub struct Control {
    /// Target bitrate, percent of `cap_bps` (1 to 100).
    percent: AtomicU32,
    /// The most frames a second to encode; 0 for the chosen rate.
    fps: AtomicU32,
    /// The tallest picture to encode, scaling down to fit; 0 for the source's.
    height: AtomicU32,
    /// Bumped for each keyframe asked for (a viewer's request, a new group).
    keyframes: AtomicU32,
    /// The server relays keyframe requests (`share.feedback`).
    feedback: AtomicBool,
    /// Everyone else in the channel runs an app that asks for keyframes
    /// (cap `share.keyframe`). With `feedback` too: rebuild only for a size
    /// change, with an IDR every 10 s as a safety net. Otherwise a new
    /// encoder every 2 s, as before, so a viewer on an older app never
    /// waits long for a picture.
    viewers_ask: AtomicBool,
    /// The ladder's level, so a new voice group carries on from it.
    level: AtomicU32,
    /// What the encoder was started with, and the source's picture height.
    cap_bps: AtomicU32,
    chosen_fps: AtomicU32,
    source_height: AtomicU32,
}

impl Default for Control {
    fn default() -> Self {
        Self {
            percent: AtomicU32::new(100),
            fps: AtomicU32::new(0),
            height: AtomicU32::new(0),
            keyframes: AtomicU32::new(0),
            feedback: AtomicBool::new(false),
            viewers_ask: AtomicBool::new(false),
            level: AtomicU32::new(0),
            cap_bps: AtomicU32::new(0),
            chosen_fps: AtomicU32::new(0),
            source_height: AtomicU32::new(0),
        }
    }
}

/// What the ladder asks of the encoder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Targets {
    pub percent: u32,
    /// 0: as chosen.
    pub fps: u32,
    /// 0: as captured.
    pub height: u32,
}

impl Control {
    pub fn set_targets(&self, targets: Targets) {
        self.percent
            .store(targets.percent.clamp(1, 100), Ordering::Relaxed);
        self.fps.store(targets.fps, Ordering::Relaxed);
        self.height.store(targets.height, Ordering::Relaxed);
    }
    pub fn targets(&self) -> Targets {
        Targets {
            percent: self.percent.load(Ordering::Relaxed).clamp(1, 100),
            fps: self.fps.load(Ordering::Relaxed),
            height: self.height.load(Ordering::Relaxed),
        }
    }
    /// Asks for an IDR soon (the encoder allows two forced a second).
    pub fn request_keyframe(&self) {
        self.keyframes.fetch_add(1, Ordering::Relaxed);
    }
    pub fn keyframe_requests(&self) -> u32 {
        self.keyframes.load(Ordering::Relaxed)
    }
    pub fn set_feedback(&self, on: bool) {
        self.feedback.store(on, Ordering::Relaxed);
    }
    pub fn feedback(&self) -> bool {
        self.feedback.load(Ordering::Relaxed)
    }
    pub fn set_viewers_ask(&self, on: bool) {
        self.viewers_ask.store(on, Ordering::Relaxed);
    }
    /// Keyframes come when asked for, by everyone who may watch: one
    /// encoder for as long as the size holds, not a new one every 2 s.
    pub fn on_request(&self) -> bool {
        self.feedback() && self.viewers_ask.load(Ordering::Relaxed)
    }
    pub fn set_level(&self, level: u32) {
        self.level.store(level, Ordering::Relaxed);
    }
    pub fn level(&self) -> u32 {
        self.level.load(Ordering::Relaxed)
    }
    /// The encoder's settings as started: the most bitrate and the frame rate.
    pub fn started(&self, cap_bps: u32, fps: u32) {
        self.cap_bps.store(cap_bps, Ordering::Relaxed);
        self.chosen_fps.store(fps, Ordering::Relaxed);
    }
    pub fn set_source_height(&self, height: u32) {
        self.source_height.store(height, Ordering::Relaxed);
    }
    /// The most bitrate, the chosen frame rate and the source's height; 0
    /// until the encoder has seen a frame.
    pub fn chosen(&self) -> (u32, u32, u32) {
        (
            self.cap_bps.load(Ordering::Relaxed),
            self.chosen_fps.load(Ordering::Relaxed),
            self.source_height.load(Ordering::Relaxed),
        )
    }
}

/// Unless every viewer asks for keyframes (`Control::on_request`): a new
/// encoder this often, as always.
pub const REBUILD: Duration = Duration::from_secs(2);
/// When they do: an IDR this often at the least, for anyone who missed one.
pub const SAFETY_IDR: Duration = Duration::from_secs(10);
/// The most IDRs forced within a second.
pub const FORCED_PER_SECOND: usize = 2;

/// What to do with one picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Leave this picture out (the frame rate is capped lower).
    pub skip: bool,
    /// A new encoder (it starts with an IDR and parameter sets).
    pub rebuild: bool,
    /// The next frame an IDR from the running encoder.
    pub force: bool,
    /// The bitrate: for a new encoder, or to set on the running one.
    pub bitrate: Option<u32>,
    /// The frame rate to budget for, when it changed (and for a new encoder).
    pub fps: Option<u32>,
}

/// The encoder thread's decisions, apart from any codec so they can be tested.
#[derive(Debug, Default)]
pub struct Pacing {
    /// When the running encoder was made, and its size.
    born: Option<(Instant, (u32, u32))>,
    /// The last IDR sent out, forced or not.
    last_idr: Option<Instant>,
    /// When IDRs were last forced, the two latest.
    forced: [Option<Instant>; FORCED_PER_SECOND],
    /// Keyframe requests already served.
    served: u32,
    /// The bitrate the running encoder has.
    bitrate: u32,
    /// The frame rate the running encoder budgets for.
    rate: u32,
    /// The last picture's timestamp encoded (90 kHz), for the frame-rate cap.
    last_time: Option<u32>,
}

impl Pacing {
    /// The bitrate for `percent` of `cap`, within what the encoders take.
    pub fn bitrate(cap: u32, percent: u32) -> u32 {
        (u64::from(cap.min(6_000_000)) * u64::from(percent.clamp(1, 100)) / 100) as u32
    }

    /// Decides for a picture of `size` at `time` (90 kHz) under `control`,
    /// for an encoder started at `fps` with at most `cap` bits a second.
    pub fn plan(
        &mut self,
        now: Instant,
        size: (u32, u32),
        time: u32,
        fps: u32,
        cap: u32,
        control: &Control,
    ) -> Plan {
        let targets = control.targets();
        let mut plan = Plan::default();
        // Frame-rate cap: leave pictures out that come sooner than the
        // capped rate allows (a tenth early is close enough).
        let cap_fps = match targets.fps {
            0 => fps,
            n => n.min(fps),
        };
        if cap_fps < fps
            && let Some(last) = self.last_time
        {
            let gap = time.wrapping_sub(last);
            if gap < 90_000 / cap_fps * 9 / 10 {
                plan.skip = true;
                return plan;
            }
        }
        self.last_time = Some(time);
        let wanted = Self::bitrate(cap, targets.percent);
        let rebuild = match self.born {
            None => true,
            Some((_, built)) if built != size => true,
            Some((born, _)) => !control.on_request() && now.duration_since(born) >= REBUILD,
        };
        if rebuild {
            plan.rebuild = true;
            self.born = Some((now, size));
            self.last_idr = Some(now);
            self.bitrate = wanted;
            self.rate = cap_fps;
            plan.bitrate = Some(wanted);
            plan.fps = Some(cap_fps);
            // A new encoder serves every request so far.
            self.served = control.keyframe_requests();
            return plan;
        }
        if wanted != self.bitrate {
            plan.bitrate = Some(wanted);
            self.bitrate = wanted;
        }
        if cap_fps != self.rate {
            plan.fps = Some(cap_fps);
            self.rate = cap_fps;
        }
        let requested = control.keyframe_requests() != self.served;
        let safety = control.on_request()
            && self
                .last_idr
                .is_none_or(|at| now.duration_since(at) >= SAFETY_IDR);
        if (requested || safety) && self.may_force(now) {
            plan.force = true;
            self.served = control.keyframe_requests();
            self.forced.rotate_right(1);
            self.forced[0] = Some(now);
        }
        plan
    }

    /// Whether another IDR may be forced: at most two in any second.
    fn may_force(&self, now: Instant) -> bool {
        self.forced
            .iter()
            .any(|at| at.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(1)))
    }

    /// The encoder gave out an IDR (made, forced or its own).
    pub fn keyframe(&mut self, now: Instant) {
        self.last_idr = Some(now);
    }

    /// The live bitrate change failed: make a new encoder for the next picture.
    pub fn rebuild_next(&mut self) {
        self.born = None;
    }
}

/// How a share viewer is doing, read by the engine for keyframe requests
/// and receiver reports.
#[derive(Debug, Default)]
pub struct ViewerStatus {
    /// Pictures shown so far.
    pub shown: std::sync::atomic::AtomicU64,
    /// Delta frames are arriving that cannot be decoded: waiting for an IDR
    /// (after a gap, a decode error, or before the first keyframe).
    pub waiting: AtomicBool,
}

impl ViewerStatus {
    /// A delta frame came that the decoder cannot use.
    pub fn stalled(&self) {
        self.waiting.store(true, Ordering::Relaxed);
    }
    /// A picture was shown.
    pub fn shown(&self) {
        self.waiting.store(false, Ordering::Relaxed);
        self.shown.fetch_add(1, Ordering::Relaxed);
    }
    pub fn is_waiting(&self) -> bool {
        self.waiting.load(Ordering::Relaxed)
    }
    pub fn pictures(&self) -> u64 {
        self.shown.load(Ordering::Relaxed)
    }
}

/// The picture size for a cap on height: the source's shape, even sides.
pub fn fit_height(size: (u32, u32), height: u32) -> (u32, u32) {
    let (w, h) = size;
    if height == 0 || h <= height || h == 0 {
        return size;
    }
    let width = (u64::from(w) * u64::from(height) / u64::from(h)) as u32;
    ((width & !1).max(16), (height & !1).max(16))
}

/// Scales an I420 picture (no padding) down to `to`, bilinear, each plane
/// apart. `to` must be even and no larger than `from`.
pub fn scale_i420(planes: &[u8], from: (u32, u32), to: (u32, u32)) -> Option<Vec<u8>> {
    let (fw, fh) = (from.0 as usize, from.1 as usize);
    let (tw, th) = (to.0 as usize, to.1 as usize);
    if planes.len() != fw * fh * 3 / 2 || tw == 0 || th == 0 || tw > fw || th > fh {
        return None;
    }
    let mut out = vec![0u8; tw * th * 3 / 2];
    let (fy, fuv) = planes.split_at(fw * fh);
    let (fu, fv) = fuv.split_at(fw * fh / 4);
    let (ty, tuv) = out.split_at_mut(tw * th);
    let (tu, tv) = tuv.split_at_mut(tw * th / 4);
    scale_plane(fy, (fw, fh), ty, (tw, th));
    scale_plane(fu, (fw / 2, fh / 2), tu, (tw / 2, th / 2));
    scale_plane(fv, (fw / 2, fh / 2), tv, (tw / 2, th / 2));
    Some(out)
}

fn scale_plane(from: &[u8], (fw, fh): (usize, usize), to: &mut [u8], (tw, th): (usize, usize)) {
    if tw == 0 || th == 0 || fw == 0 || fh == 0 {
        return;
    }
    // 16.16 fixed point, sampling at pixel centres.
    let sx = ((fw << 16) / tw) as i64;
    let sy = ((fh << 16) / th) as i64;
    for y in 0..th {
        let cy = ((y as i64 * sy) + sy / 2 - (1 << 15)).max(0);
        let y0 = ((cy >> 16) as usize).min(fh - 1);
        let y1 = (y0 + 1).min(fh - 1);
        let wy = cy & 0xffff;
        let (r0, r1) = (&from[y0 * fw..y0 * fw + fw], &from[y1 * fw..y1 * fw + fw]);
        let row = &mut to[y * tw..y * tw + tw];
        for (x, out) in row.iter_mut().enumerate() {
            let cx = ((x as i64 * sx) + sx / 2 - (1 << 15)).max(0);
            let x0 = ((cx >> 16) as usize).min(fw - 1);
            let x1 = (x0 + 1).min(fw - 1);
            let wx = cx & 0xffff;
            let top = i64::from(r0[x0]) * (0x10000 - wx) + i64::from(r0[x1]) * wx;
            let bottom = i64::from(r1[x0]) * (0x10000 - wx) + i64::from(r1[x1]) * wx;
            let value = (top * (0x10000 - wy) + bottom * wy + (1 << 31)) >> 32;
            *out = value.clamp(0, 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1280, 720);

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn without_feedback_a_new_encoder_every_two_seconds_as_before() {
        let control = Control::default();
        let mut pacing = Pacing::default();
        let start = Instant::now();
        let mut rebuilds = Vec::new();
        for frame in 0..150u64 {
            let ms = frame * 33;
            let plan = pacing.plan(
                at(start, ms),
                SIZE,
                (ms * 90) as u32,
                30,
                4_000_000,
                &control,
            );
            assert!(!plan.skip && !plan.force);
            if plan.rebuild {
                rebuilds.push(ms);
            }
        }
        assert_eq!(rebuilds, [0, 2013, 4026]);
    }

    #[test]
    fn with_feedback_one_encoder_and_an_idr_every_ten_seconds() {
        let control = Control::default();
        control.set_feedback(true);
        control.set_viewers_ask(true);
        let mut pacing = Pacing::default();
        let start = Instant::now();
        let (mut rebuilds, mut forced) = (0, Vec::new());
        for frame in 0..=700u64 {
            let ms = frame * 33;
            let plan = pacing.plan(
                at(start, ms),
                SIZE,
                (ms * 90) as u32,
                30,
                4_000_000,
                &control,
            );
            rebuilds += usize::from(plan.rebuild);
            if plan.rebuild || plan.force {
                pacing.keyframe(at(start, ms));
            }
            if plan.force {
                forced.push(ms);
            }
        }
        assert_eq!(rebuilds, 1);
        assert_eq!(forced, [10032, 20064]);
    }

    #[test]
    fn a_viewer_who_never_asks_keeps_the_two_second_cadence() {
        let control = Control::default();
        // The server relays requests, but someone in the channel runs an
        // app that never sends them.
        control.set_feedback(true);
        let mut pacing = Pacing::default();
        let start = Instant::now();
        let mut rebuilds = Vec::new();
        let mut plan = |ms: u64| {
            let plan = pacing.plan(
                at(start, ms),
                SIZE,
                (ms * 90) as u32,
                30,
                4_000_000,
                &control,
            );
            if plan.rebuild || plan.force {
                pacing.keyframe(at(start, ms));
            }
            (plan.rebuild, plan.force)
        };
        for frame in 0..=130u64 {
            if plan(frame * 33).0 {
                rebuilds.push(frame * 33);
            }
        }
        assert_eq!(rebuilds, [0, 2013, 4026]);
        // They left: everyone asks, one encoder from here on.
        control.set_viewers_ask(true);
        for frame in 131..=300u64 {
            assert_eq!(plan(frame * 33), (false, false), "at {}", frame * 33);
        }
        // Someone who doesn't ask came in: a new encoder at once, the
        // last having run past 2 s.
        control.set_viewers_ask(false);
        assert_eq!(plan(301 * 33), (true, false));
        assert!(!control.on_request());
    }

    #[test]
    fn a_size_change_rebuilds_and_serves_waiting_requests() {
        let control = Control::default();
        control.set_feedback(true);
        control.set_viewers_ask(true);
        let mut pacing = Pacing::default();
        let start = Instant::now();
        assert!(pacing.plan(start, SIZE, 0, 30, 4_000_000, &control).rebuild);
        control.request_keyframe();
        let plan = pacing.plan(at(start, 33), (1920, 1080), 2970, 30, 4_000_000, &control);
        assert!(plan.rebuild && !plan.force);
        // Nothing left to force.
        assert!(
            !pacing
                .plan(at(start, 66), (1920, 1080), 5940, 30, 4_000_000, &control)
                .force
        );
    }

    #[test]
    fn requested_idrs_are_forced_at_most_twice_a_second() {
        let control = Control::default();
        control.set_feedback(true);
        control.set_viewers_ask(true);
        let mut pacing = Pacing::default();
        let start = Instant::now();
        pacing.plan(start, SIZE, 0, 30, 4_000_000, &control);
        pacing.keyframe(start);
        let mut forced = Vec::new();
        // A request before every picture for 2 s.
        for frame in 1..=60u64 {
            let ms = frame * 33;
            control.request_keyframe();
            if pacing
                .plan(
                    at(start, ms),
                    SIZE,
                    (ms * 90) as u32,
                    30,
                    4_000_000,
                    &control,
                )
                .force
            {
                forced.push(ms);
                pacing.keyframe(at(start, ms));
            }
        }
        assert_eq!(forced, [33, 66, 1056, 1089]);
        // Within any second, no more than two.
        for (i, a) in forced.iter().enumerate() {
            assert!(forced[i..].iter().filter(|b| **b < a + 1000).count() <= 2);
        }
        // A request held back by the limit is served once it allows.
        let mut pacing = Pacing::default();
        pacing.plan(start, SIZE, 0, 30, 4_000_000, &control);
        control.request_keyframe();
        assert!(
            pacing
                .plan(at(start, 10), SIZE, 900, 30, 4_000_000, &control)
                .force
        );
        control.request_keyframe();
        assert!(
            pacing
                .plan(at(start, 20), SIZE, 1800, 30, 4_000_000, &control)
                .force
        );
        control.request_keyframe();
        assert!(
            !pacing
                .plan(at(start, 30), SIZE, 2700, 30, 4_000_000, &control)
                .force
        );
        assert!(
            !pacing
                .plan(at(start, 900), SIZE, 81000, 30, 4_000_000, &control)
                .force
        );
        assert!(
            pacing
                .plan(at(start, 1010), SIZE, 90900, 30, 4_000_000, &control)
                .force
        );
    }

    #[test]
    fn bitrate_changes_go_to_the_running_encoder() {
        let control = Control::default();
        control.set_feedback(true);
        control.set_viewers_ask(true);
        let mut pacing = Pacing::default();
        let start = Instant::now();
        assert!(pacing.plan(start, SIZE, 0, 30, 4_000_000, &control).rebuild);
        control.set_targets(Targets {
            percent: 50,
            fps: 0,
            height: 0,
        });
        let plan = pacing.plan(at(start, 33), SIZE, 2970, 30, 4_000_000, &control);
        assert_eq!((plan.rebuild, plan.bitrate), (false, Some(2_000_000)));
        assert_eq!(
            pacing
                .plan(at(start, 66), SIZE, 5940, 30, 4_000_000, &control)
                .bitrate,
            None
        );
        // A lower frame rate is told once, with the pictures left out between.
        control.set_targets(Targets {
            percent: 50,
            fps: 15,
            height: 0,
        });
        assert!(
            pacing
                .plan(at(start, 99), SIZE, 8910, 30, 4_000_000, &control)
                .skip
        );
        let plan = pacing.plan(at(start, 132), SIZE, 11880, 30, 4_000_000, &control);
        assert_eq!((plan.skip, plan.fps), (false, Some(15)));
        assert!(
            pacing
                .plan(at(start, 165), SIZE, 14850, 30, 4_000_000, &control)
                .skip
        );
        let plan = pacing.plan(at(start, 198), SIZE, 17820, 30, 4_000_000, &control);
        assert_eq!((plan.skip, plan.fps), (false, None));
    }

    #[test]
    fn a_lower_frame_rate_leaves_pictures_out() {
        let control = Control::default();
        let mut pacing = Pacing::default();
        let start = Instant::now();
        control.set_targets(Targets {
            percent: 100,
            fps: 15,
            height: 0,
        });
        let kept = (0..60u64)
            .filter(|frame| {
                let ms = frame * 1000 / 60;
                !pacing
                    .plan(
                        at(start, ms),
                        SIZE,
                        (ms * 90) as u32,
                        60,
                        6_000_000,
                        &control,
                    )
                    .skip
            })
            .count();
        assert_eq!(kept, 15);
        // Never above what was chosen.
        control.set_targets(Targets {
            percent: 100,
            fps: 60,
            height: 0,
        });
        let mut pacing = Pacing::default();
        let kept = (0..30u64)
            .filter(|frame| {
                let ms = frame * 33;
                !pacing
                    .plan(
                        at(start, ms),
                        SIZE,
                        (ms * 90) as u32,
                        30,
                        4_000_000,
                        &control,
                    )
                    .skip
            })
            .count();
        assert_eq!(kept, 30);
    }

    #[test]
    fn scaling_keeps_the_shape_and_the_picture() {
        assert_eq!(fit_height((1920, 1080), 720), (1280, 720));
        assert_eq!(fit_height((1920, 804), 720), (1718, 720));
        assert_eq!(fit_height((1280, 720), 720), (1280, 720));
        assert_eq!(fit_height((1920, 1080), 0), (1920, 1080));
        let (w, h) = (1920usize, 1080usize);
        let mut planes = vec![0u8; w * h * 3 / 2];
        // Left half dark, right half bright; flat chroma.
        for y in 0..h {
            for x in 0..w {
                planes[y * w + x] = if x < w / 2 { 30 } else { 220 };
            }
        }
        planes[w * h..].fill(128);
        let out = scale_i420(&planes, (1920, 1080), (1280, 720)).unwrap();
        assert_eq!(out.len(), 1280 * 720 * 3 / 2);
        assert_eq!(out[360 * 1280 + 100], 30);
        assert_eq!(out[360 * 1280 + 1200], 220);
        assert!(out[1280 * 720..].iter().all(|&c| c == 128));
        assert!(scale_i420(&planes, (1920, 1080), (2560, 1440)).is_none());
    }
}
