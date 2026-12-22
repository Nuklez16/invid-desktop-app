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

/// The largest keyframe sent at `bitrate`: a quarter second of it, from
/// 32 kB to 128 kB. Every datagram of a frame must arrive for it to show,
/// and earlier apps give a frame 150 ms from its first datagram, so a
/// keyframe has to cross the sharer's upload, the relay and each viewer's
/// link that fast; the relay also queues no more than 256 KiB of video for
/// a viewer. 128 kB is 115 datagrams: 100 ms at 10 Mbit/s.
pub fn keyframe_budget(bitrate: u32) -> usize {
    (bitrate as usize / 32).clamp(32_000, 128_000)
}

/// The finest quantiser any frame gets (OpenH264's own floor for screen
/// content), and the coarsest H.264 has.
pub const QP_FINEST: u8 = 26;
pub const QP_COARSEST: u8 = 51;
/// QP steps that halve a frame's size, about, for screen content.
const QP_HALVING: f64 = 8.;

/// Linux's rate control (OpenH264 runs with its own off): chooses each
/// frame's quantiser so that a keyframe always fits [`keyframe_budget`]
/// and delta frames keep to the bitrate. OpenH264's own rate control
/// can't: it starts a keyframe at a QP of 26 to 40 whatever the picture,
/// and a detailed 1080p screen then takes 300 kB or more.
///
/// A keyframe's QP comes from the last one's size, scaled to the picture's
/// pixels; one that comes out too large is made again coarser (the encoder
/// loop does that, a few times at most). After it, delta frames refine the
/// picture a QP step at a time while the bitrate allows, so detail comes
/// back within a second or so; a burst of change raises the QP again.
#[derive(Clone, Debug)]
pub struct Quantiser {
    bitrate: u32,
    fps: u32,
    /// The next delta frame's QP.
    qp: u8,
    /// The last keyframe tried: its QP, size and pixels.
    keyframe: Option<(u8, usize, u64)>,
    /// Bytes sent beyond the bitrate lately (a leaky bucket).
    fullness: i64,
}

impl Quantiser {
    pub fn new(bitrate: u32, fps: u32) -> Self {
        Self {
            bitrate: bitrate.max(1),
            fps: fps.max(1),
            qp: 32,
            keyframe: None,
            fullness: 0,
        }
    }
    /// The bitrate and frame rate to keep to.
    pub fn set_rate(&mut self, bitrate: u32, fps: u32) {
        self.bitrate = bitrate.max(1);
        self.fps = fps.max(1);
    }
    /// The largest keyframe (and so any frame) to send now.
    pub fn budget(&self) -> usize {
        keyframe_budget(self.bitrate)
    }
    fn per_frame(&self) -> i64 {
        i64::from(self.bitrate / 8 / self.fps)
    }
    /// Half a second of the bitrate: how far frames may run ahead of it.
    fn bucket(&self) -> i64 {
        i64::from(self.bitrate / 16).max(1)
    }
    /// The QP that should bring a keyframe of `pixels` to 85 % of the
    /// budget, from the last keyframe; 32 with none to go by.
    pub fn keyframe_qp(&self, pixels: u64) -> u8 {
        let Some((qp, bytes, seen)) = self.keyframe else {
            return 32;
        };
        let expected = bytes as f64 * pixels as f64 / seen.max(1) as f64;
        let target = self.budget() as f64 * 0.85;
        let qp = f64::from(qp) + QP_HALVING * (expected.max(1.) / target).log2();
        qp.ceil()
            .clamp(f64::from(QP_FINEST), f64::from(QP_COARSEST)) as u8
    }
    /// A keyframe of `pixels` came out `bytes` at `qp`. `Ok` when it fits
    /// the budget; otherwise the QP to make it again at, or `None` when it
    /// was already at the coarsest and only a smaller picture will do.
    pub fn keyframe_tried(&mut self, qp: u8, bytes: usize, pixels: u64) -> Result<(), Option<u8>> {
        self.keyframe = Some((qp, bytes, pixels));
        if bytes <= self.budget() {
            return Ok(());
        }
        if qp >= QP_COARSEST {
            return Err(None);
        }
        Err(Some(self.keyframe_qp(pixels).max(qp + 3).min(QP_COARSEST)))
    }
    /// A keyframe went out at `qp`: delta frames carry on from its QP.
    pub fn keyframe_sent(&mut self, qp: u8, bytes: usize) {
        self.qp = qp;
        self.fullness = (bytes as i64 - self.per_frame()).max(0);
    }
    /// The QP for the next delta frame.
    pub fn delta_qp(&self) -> u8 {
        self.qp
    }
    /// A delta frame came out `bytes`: whether it may go. One larger than
    /// the budget may not (the encoder loop makes a keyframe instead).
    pub fn delta_made(&mut self, bytes: usize) -> bool {
        if bytes > self.budget() {
            return false;
        }
        let bytes = bytes as i64;
        self.fullness = (self.fullness + bytes - self.per_frame()).max(0);
        let bucket = self.bucket();
        let step: i16 = if self.fullness * 10 > bucket * 6 {
            3
        } else if self.fullness * 10 > bucket * 3 {
            1
        } else if self.fullness * 10 < bucket && bytes < self.per_frame() {
            -1
        } else {
            0
        };
        self.qp =
            (i16::from(self.qp) + step).clamp(i16::from(QP_FINEST), i16::from(QP_COARSEST)) as u8;
        true
    }
}

/// How this process's shares have fared, for the app's diagnostics: the
/// sender's keyframes, and the keyframes viewers here gave up on.
#[derive(Debug, Default)]
pub struct KeyframeStats {
    /// The largest keyframe sent, in bytes.
    pub largest: std::sync::atomic::AtomicUsize,
    /// Keyframes sent, and those made again coarser (or smaller) first.
    pub sent: std::sync::atomic::AtomicU64,
    pub remade: std::sync::atomic::AtomicU64,
    /// The QP of the last keyframe sent.
    pub last_qp: AtomicU32,
    /// Pictures made smaller so a keyframe fits: the height, 0 when not.
    pub shrunk_to: AtomicU32,
    /// Keyframes that viewers here gave up on, not all their datagrams in time.
    pub expired: std::sync::atomic::AtomicU64,
}

/// This process's keyframe figures.
pub static KEYFRAMES: KeyframeStats = KeyframeStats {
    largest: std::sync::atomic::AtomicUsize::new(0),
    sent: std::sync::atomic::AtomicU64::new(0),
    remade: std::sync::atomic::AtomicU64::new(0),
    last_qp: AtomicU32::new(0),
    shrunk_to: AtomicU32::new(0),
    expired: std::sync::atomic::AtomicU64::new(0),
};

impl KeyframeStats {
    pub fn sent(&self, bytes: usize, qp: u8) {
        self.largest.fetch_max(bytes, Ordering::Relaxed);
        self.sent.fetch_add(1, Ordering::Relaxed);
        self.last_qp.store(u32::from(qp), Ordering::Relaxed);
    }
    /// The diagnostics lines.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        let sent = self.sent.load(Ordering::Relaxed);
        let mut lines = Vec::new();
        if sent > 0 {
            lines.push((
                "Share keyframes sent",
                format!(
                    "{sent}, largest {} kB, last at QP {}, {} made again smaller",
                    self.largest.load(Ordering::Relaxed).div_ceil(1000),
                    self.last_qp.load(Ordering::Relaxed),
                    self.remade.load(Ordering::Relaxed)
                ),
            ));
            let shrunk = self.shrunk_to.load(Ordering::Relaxed);
            if shrunk > 0 {
                lines.push((
                    "Share picture reduced to fit keyframes",
                    format!("{shrunk}p"),
                ));
            }
        }
        let expired = self.expired.load(Ordering::Relaxed);
        if expired > 0 {
            lines.push((
                "Share keyframes that arrived too slowly",
                expired.to_string(),
            ));
        }
        lines
    }
}

/// Frames waiting for a viewer's decoder. Frames held up behind a large
/// keyframe arrive together; one that found the queue full was lost, and
/// nothing decoded after it until the next keyframe (with 3, a viewer on a
/// 12 Mbit/s link saw a 1080p share stall after every keyframe), so the
/// queue takes a burst of them.
pub const VIEWER_QUEUE: usize = 16;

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

/// A detailed screen for tests and measurements, as I420 (no padding):
/// a code editor's worth of small text on a dark gradient, a window of
/// lighter text, a photograph's fine grain and a toolbar. The text scrolls
/// a line every `frame` multiple of 30 and a cursor blinks, so delta frames
/// stay small and keyframes are as hard as a busy desktop makes them. The
/// same arguments always give the same picture.
pub fn detailed_screen(width: u32, height: u32, frame: u32) -> Vec<u8> {
    let (w, h) = (width as usize & !1, height as usize & !1);
    let hash = |a: u64, b: u64| -> u64 {
        let mut z = a
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(b.wrapping_mul(0xbf58_476d_1ce4_e5b9));
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    // Glyph cells scale with the picture, as text does with the screen.
    let cell_w = (w / 240).max(4);
    let cell_h = cell_w * 2;
    let scroll = (frame / 30) as usize;
    let photo = (w * 5 / 8, h / 8, w * 15 / 16, h * 5 / 8);
    let window = (w / 2, h * 9 / 16, w * 31 / 32, h * 15 / 16);
    let mut out = vec![0u8; w * h * 3 / 2];
    let (luma, chroma) = out.split_at_mut(w * h);
    for y in 0..h {
        for x in 0..w {
            // The background: a dark vertical gradient.
            let mut value = 24 + (y * 40 / h) as i32;
            if y < h / 24 {
                // A toolbar with icons.
                value = 70
                    + ((x / (h / 24).max(1)) % 3) as i32
                        * 30
                        * i32::from((x % (h / 24).max(1)) > 3);
            } else if (photo.0..photo.2).contains(&x) && (photo.1..photo.3).contains(&y) {
                // A photograph: smooth shapes and fine grain.
                let (px, py) = ((x - photo.0) as f32, (y - photo.1) as f32);
                let smooth = ((px * 0.013).sin() * (py * 0.021).cos()
                    + (px * 0.004 + py * 0.007).sin())
                    * 50.;
                let grain = (hash(x as u64, y as u64) % 41) as f32 - 20.;
                value = (128. + smooth + grain) as i32;
            } else {
                let inside = (window.0..window.2).contains(&x) && (window.1..window.3).contains(&y);
                let (ink, paper) = if inside { (30, 225) } else { (205, value) };
                value = paper;
                let (row, col) = (y / cell_h + scroll, x / cell_w);
                let line = hash(row as u64, 7);
                // Lines of varied length and indent, words of 2 to 9 letters.
                let indent = (line % 6) as usize * 2;
                let length = 20 + (line >> 8) as usize % (w / cell_w).max(21);
                let word = hash(row as u64, (col / 6) as u64);
                let space = col % 6 >= 2 + (word % 4) as usize;
                if col >= indent && col < length && !space && row % 7 != 6 {
                    let glyph = hash(row as u64 * 977 + col as u64, 3);
                    let (gx, gy) = ((x % cell_w) * 5 / cell_w, (y % cell_h) * 10 / cell_h);
                    if (1..9).contains(&gy) && gx < 4 && glyph >> (gy * 4 + gx) & 1 == 1 {
                        value = ink;
                    }
                }
            }
            luma[y * w + x] = value.clamp(16, 235) as u8;
        }
    }
    // A blinking cursor.
    if (frame / 15).is_multiple_of(2) {
        for y in h / 3..(h / 3 + cell_h).min(h) {
            for x in w / 5..(w / 5 + 2).min(w) {
                luma[y * w + x] = 235;
            }
        }
    }
    let (u, v) = chroma.split_at_mut(w * h / 4);
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            // Syntax colours by word, a tinted photograph.
            let (cx, cy) = (x * 2, y * 2);
            let tint = hash((cy / cell_h + scroll) as u64, (cx / cell_w / 6) as u64) % 5;
            let (cu, cv) = if (photo.0..photo.2).contains(&cx) && (photo.1..photo.3).contains(&cy) {
                (110 + (cx % 37) as u8, 140 - (cy % 29) as u8)
            } else {
                [(128, 128), (100, 150), (150, 110), (128, 170), (170, 128)][tint as usize]
            };
            u[y * (w / 2) + x] = cu;
            v[y * (w / 2) + x] = cv;
        }
    }
    out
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
