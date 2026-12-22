//! Encrypted H.264 access units and separate 10 ms stereo Opus packets.
//! Keep the SFrame streams across source switches for the lifetime of a group.
//! On a server with `share.feedback` viewers ask for keyframes and report
//! how the share arrives (feedback.rs); the quality ladder (ladder.rs) runs
//! on every server, from this device's upload and, when there are any, the
//! viewers' reports.
pub mod feedback;
pub mod ladder;

use crate::{
    encoding::Control,
    groups::{Device, Group, Result},
    media::{Receiver, Sender},
    transport::SEND_BUFFER,
};
#[cfg(devices)]
use invid_devices::video::{Surface, Viewer};
use opus::{Application, Bitrate, Channels, Encoder};
use quinn::Connection;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub struct Capture {
    pub channel: String,
    pub active: Weak<AtomicBool>,
    /// The share's encoder controls: the ladder's targets and keyframe requests.
    pub control: Arc<Control>,
    pub time: u32,
    pub keyframe: bool,
    pub video: bool,
    pub data: Vec<u8>,
}
impl Capture {
    pub fn valid(&self) -> bool {
        self.active
            .upgrade()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }
}
struct Remote {
    user: u64,
    rx: Receiver,
    last: Option<Instant>,
    pending: std::collections::BTreeMap<u64, (Instant, crate::media::Decoded)>,
    #[cfg(devices)]
    viewer: Option<Viewer>,
    /// Watching: keyframe requests and the figures for reports.
    keys: feedback::KeyRequests,
    frames: feedback::FrameCounter,
    late: feedback::Lateness,
    /// Pictures shown at the last report.
    shown: u64,
    /// Frames given up on this second, not all their datagrams in time.
    expired: crate::media::Expired,
    /// The last second's figures, for the view.
    figures: Option<Watched>,
}

/// How a watched share arrived in the last second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Watched {
    fps: u64,
    loss: f64,
    late_ms: u64,
}
/// The share's sound: 10 ms stereo Opus at 128 kbps, with in-band FEC once
/// loss is reported (`loss`). On a clean link Opus codes it as CELT, which
/// carries no FEC, exactly as before. Told of loss, it moves to hybrid
/// packets, which carry FEC for the frame before (in every other 10 ms
/// packet, as SILK codes 20 ms), when it judges the sound worth it: a
/// steady tone, which SILK's voice detector calls inactive, gets none.
fn sound_encoder() -> opus::Result<Encoder> {
    let mut encoder = Encoder::new(48000, Channels::Stereo, Application::Audio)?;
    encoder.set_bitrate(Bitrate::Bits(128000))?;
    encoder.set_complexity(10)?;
    encoder.set_inband_fec(true)?;
    encoder.set_packet_loss_perc(0)?;
    Ok(encoder)
}

/// The most video may hold of the datagram send buffer, as the relay
/// allows each receiver: voice queues behind no more than this.
pub const VIDEO_QUEUE: usize = 256 * 1024;

/// Bytes of datagrams waiting to leave.
pub fn queued(space: usize) -> usize {
    SEND_BUFFER.saturating_sub(space)
}

/// Whether a video frame of `len` bytes may join the send buffer with
/// `space` free. Sealing and fragmenting add up to a tenth. A frame larger
/// than the video allowance (a big keyframe) goes only into a near-empty
/// buffer, so the next one waits for it to drain.
fn video_fits(space: usize, len: usize) -> bool {
    let size = len * 110 / 100;
    let queued = queued(space);
    size + 65536 < space && (queued + size <= VIDEO_QUEUE || queued < 16 * 1024)
}

pub struct Shares {
    video: Sender,
    sound: Sender,
    encoder: Encoder,
    source: Weak<AtomicBool>,
    peers: HashMap<u64, Remote>,
    #[cfg(devices)]
    preview: Option<Viewer>,
    /// The preview's own keyframe requests, to this device's encoder.
    #[cfg(devices)]
    preview_keys: feedback::KeyRequests,
    #[cfg(devices)]
    sequence: u64,
    pub allowed: bool,
    need_keyframe: bool,
    /// The running share's encoder controls, once a frame came.
    control: Option<Arc<Control>>,
    ladder: Option<ladder::Ladder>,
    /// This second's upload figures (`adapt`) and video datagrams sent.
    upload: (u64, u64),
    datagrams: u64,
    /// The latest `share.reports`, for the next second, and seconds since
    /// the last one came.
    reports: Vec<ladder::Report>,
    reported: u32,
    /// The server relays keyframe requests and reports (`share.feedback`).
    pub feedback: bool,
    /// Everyone else in the channel declared `share.keyframe`: they ask
    /// for keyframes, so the encoder needn't make one every 2 s.
    pub viewers_ask: bool,
    /// Requests for the server: keyframes and reports.
    outbox: Vec<Value>,
    /// Since when delta frames have been held back for want of a keyframe
    /// that fits the send buffer, and the largest keyframe sent.
    keyframe_wait: Option<Instant>,
    largest_keyframe: usize,
    /// Seconds in a row that a viewer reported frames but no pictures.
    blind: u32,
}

/// How long keyframes may go wanting, or a viewer see no picture, before
/// the sharer is told viewers can't see the share.
const TROUBLE_AFTER: Duration = Duration::from_secs(5);
impl Shares {
    pub fn new(
        group: &mut Group,
        device: &Device,
        local: u64,
        members: &HashMap<u64, u64>,
    ) -> Result<Self> {
        let mut peers = HashMap::new();
        for (&handle, &user) in members {
            peers.insert(
                handle,
                Remote {
                    user,
                    rx: Receiver::new(group, device, handle, 3)?,
                    last: None,
                    pending: Default::default(),
                    #[cfg(devices)]
                    viewer: None,
                    keys: Default::default(),
                    frames: Default::default(),
                    late: Default::default(),
                    shown: 0,
                    expired: Default::default(),
                    figures: None,
                },
            );
        }
        Ok(Self {
            video: Sender::new(group, device, local, 3)?,
            sound: Sender::new(group, device, local, 2)?,
            encoder: sound_encoder()?,
            source: Weak::new(),
            peers,
            #[cfg(devices)]
            preview: None,
            #[cfg(devices)]
            preview_keys: Default::default(),
            #[cfg(devices)]
            sequence: 0,
            allowed: false,
            need_keyframe: true,
            control: None,
            ladder: None,
            upload: (0, 0),
            datagrams: 0,
            reports: Vec::new(),
            reported: u32::MAX,
            feedback: false,
            viewers_ask: false,
            outbox: Vec::new(),
            keyframe_wait: None,
            largest_keyframe: 0,
            blind: 0,
        })
    }

    /// Smoothed upload loss in percent, for the sound's in-band FEC. Unlike
    /// voice there is no 5 % minimum: on a clean link the sound spends
    /// nothing on FEC, as before.
    pub fn loss(&mut self, percent: i32) {
        let _ = self.encoder.set_packet_loss_perc(percent.clamp(0, 30));
    }

    /// This second's upload: packets sent and lost on the path. The ladder
    /// takes it with the rest in `second`.
    pub fn adapt(&mut self, sent: u64, lost: u64, _queued: bool) {
        self.upload = (sent, lost);
    }

    /// Once a second: moves the quality ladder, queues the receiver reports
    /// for shares watched here, and returns the figures for `native.stats`.
    pub fn second(&mut self, rtt: Duration, backlog: usize) -> Value {
        let sending = self.control.as_ref().filter(|_| self.source.upgrade().is_some());
        let mut local = Value::Null;
        if let Some(control) = sending {
            let (cap, fps, height) = control.chosen();
            let rungs = ladder::steps(fps, height).len();
            let ladder = self
                .ladder
                .get_or_insert_with(|| ladder::Ladder::resume(control.level() as usize));
            let (sent, lost) = self.upload;
            let viewers = std::mem::take(&mut self.reports);
            // A viewer who gets frames but shows no picture: no keyframe
            // has reached them whole.
            let blind = viewers.iter().any(|v| v.fps == 0 && v.received > 0);
            self.blind = if blind { self.blind.saturating_add(1) } else { 0 };
            let held = self.keyframe_wait.map_or(Duration::ZERO, |since| since.elapsed());
            let trouble = if held >= TROUBLE_AFTER {
                Some("keyframes")
            } else if Duration::from_secs(self.blind.into()) >= TROUBLE_AFTER {
                Some("viewers")
            } else {
                None
            };
            self.reported = if viewers.is_empty() {
                self.reported.saturating_add(1)
            } else {
                0
            };
            ladder.second(
                &ladder::Second {
                    sent,
                    lost,
                    backlog,
                    rtt_ms: rtt.as_millis() as u64,
                    datagrams: self.datagrams,
                    viewers,
                    // Reports come once a second, not always in step with
                    // this tick: one missing second after them is no news.
                    viewers_late: (1..=2).contains(&self.reported),
                },
                rungs,
            );
            let targets = ladder.targets(fps, height);
            control.set_targets(targets);
            control.set_level(ladder.level() as u32);
            let effective_fps = if targets.fps == 0 { fps } else { targets.fps.min(fps) };
            let effective_height = if targets.height == 0 || height <= targets.height {
                height
            } else {
                targets.height
            };
            local = json!({"kbps":kbps(cap, targets.percent),"capKbps":cap / 1000,
                "fps":effective_fps,"chosenFps":fps,"height":effective_height,"sourceHeight":height,
                "level":ladder.level(),"reason":ladder.reason().map(ladder::Reason::as_str),
                "largestKeyframe":self.largest_keyframe,"keyframeHeldMs":held.as_millis() as u64,
                "trouble":trouble});
        } else {
            self.reports.clear();
            self.blind = 0;
        }
        self.datagrams = 0;
        let mut watching = Vec::new();
        for remote in self.peers.values_mut() {
            #[cfg(devices)]
            let shown = remote.viewer.as_ref().map(|v| v.status().pictures());
            #[cfg(not(devices))]
            let shown: Option<u64> = None;
            let (received, lost) = remote.frames.take();
            let late_ms = remote.late.take();
            let expired = std::mem::take(&mut remote.expired);
            let Some(shown) = shown.filter(|_| remote.last.is_some()) else {
                remote.figures = None;
                remote.shown = 0;
                continue;
            };
            let fps = shown.saturating_sub(remote.shown);
            remote.shown = shown;
            let figures = Watched {
                fps,
                loss: if received + lost > 0 {
                    lost as f64 * 100. / (received + lost) as f64
                } else {
                    0.
                },
                late_ms,
            };
            remote.figures = Some(figures);
            watching.push(json!({"userId":remote.user,"fps":fps,
                "lossPercent":(figures.loss * 10.).round() / 10.,"delayMs":late_ms,
                "keyframesExpired":expired.keyframes,"deltasExpired":expired.deltas}));
            if self.feedback {
                self.outbox.push(json!({"op":"share.report","userId":remote.user,
                    "received":received.min(1_000_000),"lost":lost.min(1_000_000),
                    "lateMs":late_ms.min(60_000),"fps":fps.min(240)}));
            }
        }
        json!({"sending":local,"watching":watching})
    }

    /// A viewer asked for a keyframe (`share.keyframe`): the encoder forces
    /// one, at most two a second.
    pub fn keyframe_requested(&mut self) {
        if let Some(control) = &self.control {
            control.request_keyframe();
        }
    }

    /// How the share arrived for each viewer that reported (`share.reports`).
    pub fn reports(&mut self, event: &Value) {
        let n = |v: &Value, key: &str| v[key].as_u64().unwrap_or(0);
        self.reports = (event["viewers"].as_array().into_iter().flatten())
            .take(64)
            .map(|v| ladder::Report {
                received: n(v, "received"),
                lost: n(v, "lost"),
                late_ms: n(v, "lateMs"),
                fps: n(v, "fps"),
                dropped: n(v, "dropped"),
            })
            .collect();
    }

    /// Asks for keyframes for shares watched here that wait for one, paced,
    /// and for this device's own preview (opened while a share runs, it
    /// needs one too, which may otherwise be up to 10 s away).
    pub fn poll(&mut self, now: Instant) {
        #[cfg(devices)]
        {
            let waiting = self
                .preview
                .as_ref()
                .is_some_and(|viewer| viewer.status().is_waiting());
            if self.preview_keys.poll(now, waiting)
                && let Some(control) = &self.control
            {
                control.request_keyframe();
            }
        }
        if !self.feedback {
            return;
        }
        #[cfg(devices)]
        for remote in self.peers.values_mut() {
            let waiting = remote.last.is_some()
                && remote
                    .viewer
                    .as_ref()
                    .is_some_and(|viewer| viewer.status().is_waiting());
            if remote.keys.poll(now, waiting) {
                self.outbox
                    .push(json!({"op":"share.keyframe","userId":remote.user}));
            }
        }
        #[cfg(not(devices))]
        let _ = now;
    }

    /// Requests waiting to go to the server.
    pub fn take_requests(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outbox)
    }
    pub fn send(&mut self, frame: Capture, connection: &Connection) -> Result<()> {
        if !self.allowed || !frame.valid() {
            return Ok(());
        }
        if !self.source.ptr_eq(&frame.active) {
            self.encoder.reset_state()?;
            self.source = frame.active.clone();
            self.need_keyframe = true;
            self.keyframe_wait = None;
            self.largest_keyframe = 0;
        }
        let transmit = |bytes: &[u8]| -> Result<()> {
            if frame.valid() {
                connection.send_datagram(bytes.to_vec().into())?
            }
            Ok(())
        };
        if frame.video {
            if !self
                .control
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &frame.control))
            {
                // Another share: its own ladder, from its own level.
                self.control = Some(frame.control.clone());
                self.ladder = None;
            }
            frame.control.set_feedback(self.feedback);
            frame.control.set_viewers_ask(self.viewers_ask);
            if self.need_keyframe && !frame.keyframe {
                // A new group, a new source or a frame left out: viewers
                // need an IDR before the next delta means anything.
                frame.control.request_keyframe();
                self.keyframe_wait.get_or_insert_with(Instant::now);
                return Ok(());
            }
            if frame.data.len() < 2048 * 1120 - 64
                && video_fits(connection.datagram_send_buffer_space(), frame.data.len())
            {
                self.need_keyframe = false;
                if frame.keyframe {
                    self.keyframe_wait = None;
                    self.largest_keyframe = self.largest_keyframe.max(frame.data.len());
                }
                self.datagrams += (frame.data.len() as u64 + 64).div_ceil(1120);
                self.video
                    .seal(&frame.data, frame.time, frame.keyframe, transmit)?;
                #[cfg(devices)]
                if let Some(viewer) = &self.preview {
                    viewer.frame(self.sequence, frame.time, frame.keyframe, frame.data);
                    self.sequence = self.sequence.wrapping_add(1);
                }
            } else {
                // Deltas are left out until an IDR fits, so the send buffer
                // drains for it; ask for one rather than wait for the next.
                self.need_keyframe = true;
                self.keyframe_wait.get_or_insert_with(Instant::now);
                frame.control.request_keyframe();
            }
        } else if frame.data.len() == 960 * 4 && connection.datagram_send_buffer_space() > 16384 {
            let mut samples = [0.; 960];
            for (sample, bytes) in samples.iter_mut().zip(frame.data.chunks_exact(4)) {
                let value = f32::from_le_bytes(bytes.try_into()?);
                if value.is_finite() {
                    *sample = value.clamp(-1., 1.)
                }
            }
            let mut packet = [0; 1024];
            let n = self.encoder.encode_float(&samples, &mut packet)?;
            self.sound.seal(&packet[..n], frame.time, false, transmit)?;
        }
        Ok(())
    }
    pub fn receive(&mut self, bytes: &[u8], now: Instant, emit: &impl Fn(Value)) -> Result<()> {
        #[cfg(feature = "testing")]
        if test_loss::drop() {
            return Ok(());
        }
        let id = u64::from_be_bytes(bytes.get(8..16).ok_or("missing sender")?.try_into()?);
        let remote = self.peers.get_mut(&id).ok_or("unknown sender")?;
        let received = remote.rx.receive(bytes, now);
        let expired = remote.rx.take_expired();
        remote.expired.deltas += expired.deltas;
        if expired.keyframes > 0 {
            remote.expired.keyframes += expired.keyframes;
            crate::encoding::KEYFRAMES
                .expired
                .fetch_add(expired.keyframes, Ordering::Relaxed);
        }
        if let Some(_frame) = received? {
            if remote.last.replace(now).is_none() {
                emit(json!({"event":"native.share","user":remote.user,"active":true}));
            }
            remote.frames.record(_frame.sequence);
            remote.late.frame(now, _frame.timestamp);
            remote.pending.insert(_frame.sequence, (now, _frame));
            while remote.pending.len() > 6 {
                remote.pending.pop_first();
            }
        }
        Ok(())
    }
    pub fn expire(&mut self, mixer: &crate::voice::Mixer, emit: &impl Fn(Value)) {
        let now = Instant::now();
        for (&id, remote) in &mut self.peers {
            while let Some((_, (arrival, frame))) = remote.pending.first_key_value() {
                let age = now.saturating_duration_since(*arrival);
                // Align with the actual Opus playout clock. Fall back to a short
                // reorder window when sharing video without system sound.
                let wait = mixer
                    .timing(id)
                    .and_then(|(stamp, played)| {
                        let elapsed = now.saturating_duration_since(played);
                        if elapsed > Duration::from_millis(150) {
                            return None;
                        }
                        let audio90 = (u64::from(stamp) * 90 / 48) as u32;
                        let delta = frame.timestamp.wrapping_sub(audio90) as i32;
                        (delta.unsigned_abs() < 45000)
                            .then_some(i64::from(delta) > elapsed.as_micros() as i64 * 90 / 1000)
                    })
                    .unwrap_or(age < Duration::from_millis(25));
                if wait && age < Duration::from_millis(120) {
                    break;
                }
                let (_, (_, _frame)) = remote.pending.pop_first().unwrap();
                #[cfg(devices)]
                if let Some(viewer) = &remote.viewer {
                    viewer.frame(
                        _frame.sequence,
                        _frame.timestamp,
                        _frame.keyframe,
                        _frame.payload,
                    )
                }
            }
            if remote
                .last
                .is_some_and(|t| t.elapsed() > Duration::from_secs(3))
            {
                remote.last = None;
                #[cfg(devices)]
                {
                    remote.viewer = None;
                }
                emit(json!({"event":"native.share","user":remote.user,"active":false}));
            }
        }
    }
    #[cfg(devices)]
    pub fn display(&mut self, user: u64, rect: Option<Surface>) {
        let target = if user == 0 {
            &mut self.preview
        } else {
            let Some(remote) = self.peers.values_mut().find(|r| r.user == user) else {
                return;
            };
            &mut remote.viewer
        };
        match (&*target, rect) {
            (_, None) => *target = None,
            (Some(viewer), Some(rect)) => viewer.place(rect),
            (None, Some(rect)) => *target = Viewer::open(rect).ok(),
        }
    }
}

/// Test builds only: video datagrams this process drops on arrival, as a
/// lossy downlink would, so tests can turn loss on and off while a share runs.
#[cfg(feature = "testing")]
pub mod test_loss {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    static PERCENT: AtomicU32 = AtomicU32::new(0);
    static STATE: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    /// Drops `percent` of the video datagrams arriving in this process.
    pub fn set(percent: u32) {
        PERCENT.store(percent.min(100), Ordering::Relaxed);
    }
    pub(crate) fn drop() -> bool {
        let percent = PERCENT.load(Ordering::Relaxed);
        if percent == 0 {
            return false;
        }
        let mut x = STATE.load(Ordering::Relaxed);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        STATE.store(x, Ordering::Relaxed);
        (x % 100) < u64::from(percent)
    }
}

/// The target bitrate in kbps.
fn kbps(cap: u32, percent: u32) -> u32 {
    crate::encoding::Pacing::bitrate(cap, percent) / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_leaves_the_send_buffer_to_voice() {
        let empty = SEND_BUFFER;
        assert!(video_fits(empty, 100_000));
        // Up to the video allowance, then no more until it drains.
        assert!(video_fits(empty - 100_000, 100_000));
        assert!(!video_fits(empty - 200_000, 100_000));
        // A keyframe beyond the allowance waits for a near-empty buffer.
        assert!(video_fits(empty - 8_000, 600_000));
        assert!(!video_fits(empty - 40_000, 600_000));
        // Never beyond the buffer itself.
        assert!(!video_fits(empty, 1_000_000));
    }

    /// Frames of music-like sound from the share's encoder at `loss` percent:
    /// how many carried in-band FEC.
    fn sound_fec(loss: i32) -> usize {
        let mut encoder = sound_encoder().unwrap();
        encoder.set_packet_loss_perc(loss).unwrap();
        (0..200)
            .filter(|frame| {
                let pcm: Vec<f32> = (0..960)
                    .map(|i| {
                        let t = (frame * 480 + i / 2) as f32;
                        // Louder and softer every 200 ms, as music is.
                        let level = if frame / 20 % 2 == 0 { 1. } else { 0.6 };
                        ((t * 0.03).sin() * 0.3 + (t * 0.11).sin() * 0.1) * level
                    })
                    .collect();
                let mut out = [0; 1500];
                let n = encoder.encode_float(&pcm, &mut out).unwrap();
                let len = n as i32;
                unsafe { opusic_sys::opus_packet_has_lbrr(out.as_ptr(), len) > 0 }
            })
            .count()
    }

    #[test]
    fn share_sound_carries_fec_once_loss_is_high() {
        // A clean link: CELT, nothing spent on FEC.
        assert_eq!(sound_fec(0), 0);
        // Under heavy loss, hybrid with FEC in every other 10 ms packet
        // (of 200, once the encoder has settled).
        let fec = sound_fec(15);
        assert!(fec >= 80, "{fec}");
    }
}
