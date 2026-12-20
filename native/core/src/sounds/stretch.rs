//! Playback speed with the pitch kept, as the website's voice notes do with
//! `playbackRate`: WSOLA (waveform-similarity overlap-add) over 48 kHz
//! interleaved stereo. Windows of [`WINDOW`] frames are taken from the source
//! about `rate` times faster than they are laid down, each nudged within
//! [`TOLERANCE`] to the place that best continues the sound already laid
//! down (judged on the mid channel), and cross-faded with Hann windows. Both
//! channels move together, so stereo stays aligned.
use std::collections::VecDeque;

/// Frames in a window: 24 ms.
const WINDOW: usize = 1152;
/// Frames laid down per window: half of one, so Hann windows sum to one.
const HOP: usize = WINDOW / 2;
/// How far, in frames, a window may move to line up: 8 ms either way.
const TOLERANCE: usize = 384;

pub struct Stretcher {
    /// Speed in use; frames taken per frame given.
    rate: f32,
    window: Vec<f32>,
    /// Source frames held (interleaved), from frame `base` on.
    buf: Vec<f32>,
    base: u64,
    /// Source frames taken from the input since the last reset (silence
    /// padded past the end is not counted).
    fed: u64,
    /// Source frames reported as played.
    credited: u64,
    /// Where the next window would start at exactly `rate`.
    nominal: f64,
    /// Where the last window started.
    previous: Option<u64>,
    /// Windows being added up (interleaved, a window long).
    sum: Vec<f32>,
    /// Finished frames not yet given out (interleaved).
    ready: VecDeque<f32>,
    /// Frames given out since the last reset.
    given: u64,
    finished: bool,
    template: Vec<f32>,
    mid: Vec<f32>,
}

impl Default for Stretcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Stretcher {
    pub fn new() -> Self {
        let window = (0..WINDOW)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos())
            .collect();
        Self {
            rate: 1.,
            window,
            buf: Vec::with_capacity(2 * (4 * WINDOW + 2 * TOLERANCE)),
            base: 0,
            fed: 0,
            credited: 0,
            nominal: 0.,
            previous: None,
            sum: vec![0.; 2 * WINDOW],
            ready: VecDeque::with_capacity(2 * (WINDOW + 2048)),
            given: 0,
            finished: false,
            template: Vec::with_capacity(WINDOW),
            mid: Vec::with_capacity(WINDOW + 2 * TOLERANCE + 1),
        }
    }

    /// Nothing held: fresh, or played to the end with every frame reported.
    pub fn idle(&self) -> bool {
        self.ready.is_empty() && self.credited == self.fed && (self.finished || self.fed == 0)
    }

    /// Drops everything held (for a seek).
    pub fn clear(&mut self) {
        self.buf.clear();
        self.base = 0;
        self.fed = 0;
        self.credited = 0;
        self.nominal = 0.;
        self.previous = None;
        self.sum.fill(0.);
        self.ready.clear();
        self.given = 0;
        self.finished = false;
    }

    /// Starts over at the frame now playing (for a change of speed): source
    /// frames taken but not yet played go back to the front of `input`.
    /// Returns frames to count as played that could not be given back (a few
    /// milliseconds at most).
    pub fn release(&mut self, input: &mut VecDeque<f32>) -> u64 {
        if self.fed == 0 && self.ready.is_empty() {
            self.clear();
            return 0;
        }
        let from = self.credited.max(self.base).min(self.fed);
        if from < self.fed {
            let start = 2 * (from - self.base) as usize;
            let end = 2 * (self.fed - self.base) as usize;
            for &x in self.buf[start..end].iter().rev() {
                input.push_front(x);
            }
        }
        let lost = from - self.credited;
        self.clear();
        lost
    }

    /// Fills `out` (interleaved stereo) at `rate`, taking source from
    /// `input`; `ended` says no more will come. Returns frames written (fewer
    /// at the end, or if `input` ran short) and source frames played by them.
    pub fn process(
        &mut self,
        rate: f32,
        input: &mut VecDeque<f32>,
        ended: bool,
        out: &mut [f32],
    ) -> (usize, u64) {
        let mut lost = 0;
        if rate != self.rate {
            lost = self.release(input);
            self.rate = rate;
        }
        while self.ready.len() < out.len() && !self.finished {
            if !self.hop(input, ended) {
                break;
            }
        }
        let n = self.ready.len().min(out.len()) & !1;
        for (o, x) in out.iter_mut().zip(self.ready.drain(..n)) {
            *o = x;
        }
        self.given += n as u64 / 2;
        let played = if self.finished && self.ready.is_empty() {
            self.fed
        } else {
            ((self.given as f64 * self.rate as f64) as u64).min(self.fed)
        };
        let step = played.saturating_sub(self.credited);
        self.credited = self.credited.max(played);
        (n / 2, step + lost)
    }

    /// Lays down one more window; false if it cannot (input short, or done).
    fn hop(&mut self, input: &mut VecDeque<f32>, ended: bool) -> bool {
        if ended && input.len() < 2 {
            // Every source frame is in: stop once the output is as long as
            // the source at this speed.
            let total = (self.fed as f64 / self.rate as f64).ceil() as u64;
            let have = self.given + self.ready.len() as u64 / 2;
            if have >= total {
                self.ready
                    .truncate(2 * (total.saturating_sub(self.given)) as usize);
                self.finished = true;
                return false;
            }
        }
        let nominal = self.nominal.round() as u64;
        let lo = nominal.saturating_sub(TOLERANCE as u64).max(self.base);
        let hi = nominal + TOLERANCE as u64;
        let mut need = hi + WINDOW as u64;
        if let Some(p) = self.previous {
            need = need.max(p + (HOP + WINDOW) as u64);
        }
        while self.base + ((self.buf.len() / 2) as u64) < need {
            if input.len() >= 2 {
                let (l, r) = (input.pop_front(), input.pop_front());
                self.buf.push(l.unwrap_or(0.));
                self.buf.push(r.unwrap_or(0.));
                self.fed += 1;
            } else if ended {
                input.clear();
                self.buf.push(0.);
                self.buf.push(0.);
            } else {
                return false;
            }
        }
        let start = match self.previous {
            None => nominal,
            Some(p) => self.best(p + HOP as u64, lo, hi, nominal),
        };
        let at = 2 * (start - self.base) as usize;
        for (i, w) in self.window.iter().enumerate() {
            self.sum[2 * i] += w * self.buf[at + 2 * i];
            self.sum[2 * i + 1] += w * self.buf[at + 2 * i + 1];
        }
        self.ready.extend(&self.sum[..2 * HOP]);
        self.sum.copy_within(2 * HOP.., 0);
        self.sum[2 * (WINDOW - HOP)..].fill(0.);
        self.previous = Some(start);
        self.nominal += HOP as f64 * self.rate as f64;
        // Keep what the next window may need.
        let keep = (start + HOP as u64)
            .min((self.nominal.floor() as u64).saturating_sub(TOLERANCE as u64))
            .max(self.base);
        let drop = (keep - self.base) as usize;
        self.buf.drain(..2 * drop);
        self.base = keep;
        true
    }

    /// The window start in `lo..=hi` that best continues the window
    /// starting at `natural`, judged on the mid channel.
    fn best(&mut self, natural: u64, lo: u64, hi: u64, nominal: u64) -> u64 {
        let frame = |buf: &[f32], base: u64, at: u64| {
            let i = 2 * (at - base) as usize;
            buf[i] + buf[i + 1]
        };
        self.template.clear();
        for i in 0..WINDOW as u64 {
            self.template.push(frame(&self.buf, self.base, natural + i));
        }
        self.mid.clear();
        for at in lo..hi + WINDOW as u64 {
            self.mid.push(frame(&self.buf, self.base, at));
        }
        let score = |offset: usize, stride: usize| {
            let (mut c, mut e) = (0f32, 0f32);
            for i in (0..WINDOW).step_by(stride) {
                let m = self.mid[offset + i];
                c += m * self.template[i];
                e += m * m;
            }
            c / (e + 1e-9).sqrt()
        };
        let span = (hi - lo) as usize;
        let mut best = (nominal - lo) as usize;
        let mut top = score(best, 4) + 1e-6;
        for offset in (0..=span).step_by(4) {
            let s = score(offset, 4);
            if s > top {
                (best, top) = (offset, s);
            }
        }
        let around = best;
        let mut top = score(around, 2);
        for offset in around.saturating_sub(3)..=(around + 3).min(span) {
            let s = score(offset, 2);
            if s > top {
                (best, top) = (offset, s);
            }
        }
        lo + best as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo(seconds: f32, left: f32, right: f32) -> VecDeque<f32> {
        let frames = (48_000. * seconds) as usize;
        let mut v = VecDeque::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / 48_000.;
            v.push_back(0.5 * (std::f32::consts::TAU * left * t).sin());
            v.push_back(0.5 * (std::f32::consts::TAU * right * t).sin());
        }
        v
    }

    /// Stretches all of `input`, in 240-frame blocks as the player does.
    fn stretch(mut input: VecDeque<f32>, rate: f32) -> (Vec<f32>, u64) {
        let mut s = Stretcher::new();
        let (mut out, mut played) = (Vec::new(), 0);
        let mut block = [0.; 480];
        for _ in 0..100_000 {
            if s.idle() && input.is_empty() && played > 0 {
                break;
            }
            let (n, p) = s.process(rate, &mut input, true, &mut block);
            out.extend_from_slice(&block[..2 * n]);
            played += p;
        }
        assert!(s.idle());
        (out, played)
    }

    fn crossings(channel: impl Iterator<Item = f32>) -> f32 {
        let v: Vec<f32> = channel.collect();
        let mid = &v[v.len() / 4..3 * v.len() / 4];
        let up = mid.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count();
        up as f32 * 48_000. / mid.len() as f32
    }

    #[test]
    fn length_follows_the_rate() {
        for rate in [1.5f32, 2.0, 0.5] {
            let (out, played) = stretch(stereo(2., 440., 440.), rate);
            let expected = 96_000. / rate;
            let got = out.len() as f32 / 2.;
            assert!(
                (got / expected - 1.).abs() < 0.03,
                "{rate}: {got} vs {expected}"
            );
            assert_eq!(played, 96_000);
        }
    }

    #[test]
    fn pitch_is_kept() {
        for rate in [1.5f32, 2.0] {
            let (out, _) = stretch(stereo(2., 440., 440.), rate);
            let hz = crossings(out.iter().step_by(2).copied());
            assert!((hz / 440. - 1.).abs() < 0.03, "{rate}: {hz} Hz");
        }
    }

    #[test]
    fn no_blowups() {
        for rate in [0.5f32, 1.25, 1.5, 2.0] {
            let (out, _) = stretch(stereo(2., 440., 330.), rate);
            assert!(out.iter().all(|x| x.is_finite()));
            let peak = out.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!(peak <= 0.5 * 1.05, "{rate}: {peak}");
            assert!(peak > 0.4, "{rate}: {peak}");
            // Joins are smooth: no step bigger than the sine's own (plus a little).
            let step = out
                .chunks(2)
                .zip(out.chunks(2).skip(1))
                .fold(0f32, |m, (a, b)| m.max((b[0] - a[0]).abs()));
            assert!(
                step < 0.5 * std::f32::consts::TAU * 440. / 48_000. * 1.5,
                "{rate}: {step}"
            );
        }
    }

    #[test]
    fn channels_stay_apart() {
        let input = stereo(2., 440., 0.);
        assert!(input.iter().skip(1).step_by(2).all(|x| *x == 0.));
        let (out, _) = stretch(input, 1.5);
        let right = out
            .iter()
            .skip(1)
            .step_by(2)
            .fold(0f32, |m, x| m.max(x.abs()));
        assert!(right < 1e-4, "{right}");
        let hz = crossings(out.iter().step_by(2).copied());
        assert!((hz / 440. - 1.).abs() < 0.03, "{hz} Hz");
    }

    #[test]
    fn a_change_of_speed_gives_back_what_has_not_played() {
        let mut input = stereo(1., 440., 440.);
        let mut s = Stretcher::new();
        let mut block = [0.; 480];
        let mut played = 0;
        for _ in 0..50 {
            played += s.process(1.5, &mut input, false, &mut block).1;
        }
        assert!(played > 0);
        played += s.release(&mut input);
        assert!(s.idle());
        assert_eq!(played + input.len() as u64 / 2, 48_000);
        // And by changing the rate in place.
        for _ in 0..50 {
            played += s.process(2.0, &mut input, false, &mut block).1;
        }
        played += s.process(1.25, &mut input, false, &mut block).1;
        let mut s2 = s;
        played += s2.release(&mut input);
        assert_eq!(played + input.len() as u64 / 2, 48_000);
    }
}
