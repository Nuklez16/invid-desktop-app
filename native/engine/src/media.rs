//! SFrame protection above datagram fragmentation. One sender or receiver
//! per (group, epoch, sender, kind). Never reset its counter on a device change.
use crate::groups::{Device, Group, Result};
use sframe::{
    CipherSuite,
    frame::{
        EncryptedFrameView, MediaFrameView, MonotonicCounter,
        validation::{ReplayAttackProtection, Tolerance},
    },
    header::SframeHeader,
    key::{DecryptionKey, EncryptionKey},
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const SUITE: CipherSuite = CipherSuite::AesGcm256Sha512;
const HEADER: usize = 32;
const BODY: usize = 1120;
const MAX_PARTS: usize = 2048;
/// The datagram kind of whispered microphone audio.
pub(crate) const WHISPER: u8 = 4;

#[derive(Clone, Copy)]
struct Stream {
    sender: u64,
    epoch: u32,
    kind: u8,
}
impl Stream {
    fn whisper(sender: u64, epoch: u32) -> Self {
        Self {
            sender,
            epoch,
            kind: WHISPER,
        }
    }
    fn header(&self, seq: u64, time: u32, keyframe: bool, count: u16) -> [u8; HEADER] {
        let mut h = [0; HEADER];
        h[0] = self.kind;
        h[1] = u8::from(keyframe);
        h[4..6].copy_from_slice(&count.to_be_bytes());
        h[8..16].copy_from_slice(&self.sender.to_be_bytes());
        h[16..20].copy_from_slice(&self.epoch.to_be_bytes());
        h[20..28].copy_from_slice(&seq.to_be_bytes());
        h[28..32].copy_from_slice(&time.to_be_bytes());
        h
    }
}

pub struct Sender {
    active: std::sync::Weak<()>,
    stream: Stream,
    key: EncryptionKey,
    counter: MonotonicCounter,
}
impl Sender {
    pub fn new(group: &mut Group, device: &Device, sender: u64, kind: u8) -> Result<Self> {
        let material = Zeroizing::new(group.media_key(device, kind, sender)?);
        let stream = Stream {
            sender,
            epoch: group.epoch()?,
            kind,
        };
        Self::with_key(stream, &material, group.lease()?)
    }
    /// A whisper's: its key comes from outside a group (docs/e2ee.md of the
    /// voice server, "Whispers"). Make one for each key and keep it: a second
    /// would use the same counters again.
    pub(crate) fn whisper(
        sender: u64,
        epoch: u32,
        key: &[u8; 32],
        active: std::sync::Weak<()>,
    ) -> Result<Self> {
        Self::with_key(Stream::whisper(sender, epoch), key, active)
    }
    fn with_key(stream: Stream, material: &[u8], active: std::sync::Weak<()>) -> Result<Self> {
        Ok(Self {
            active,
            key: EncryptionKey::derive_from(SUITE, stream.sender, material)?,
            stream,
            counter: MonotonicCounter::default(),
        })
    }
    pub fn seal(
        &mut self,
        payload: &[u8],
        time: u32,
        keyframe: bool,
        mut send: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        if self.active.strong_count() == 0 {
            return Err("expired media keys".into());
        }
        if payload.is_empty() || payload.len() > BODY * MAX_PARTS {
            return Err("invalid media length".into());
        }
        let seq = self.counter.current();
        let size = payload.len() + SframeHeader::new(self.stream.sender, seq).len() + 16;
        let parts = size.div_ceil(BODY);
        if parts > MAX_PARTS || (self.stream.kind != 3 && (parts != 1 || keyframe)) {
            return Err("invalid media type or size".into());
        }
        let aad = self.stream.header(seq, time, keyframe, parts as u16);
        let frame = MediaFrameView::try_with_meta_data(&mut self.counter, &payload, &aad)?
            .encrypt(&self.key)?;
        let sealed = frame.sframe_cipher_text();
        if sealed.len() != size {
            return Err("unexpected SFrame size".into());
        }
        let mut packet = [0; HEADER + BODY];
        packet[..HEADER].copy_from_slice(&aad);
        for (part, chunk) in sealed.chunks(BODY).enumerate() {
            packet[2..4].copy_from_slice(&(part as u16).to_be_bytes());
            packet[HEADER..HEADER + chunk.len()].copy_from_slice(chunk);
            if self.active.strong_count() == 0 {
                return Err("expired media keys".into());
            }
            send(&packet[..HEADER + chunk.len()])?;
        }
        Ok(())
    }
}
/// The most frames put together at once.
const MAX_PARTIAL: usize = 6;

/// How long the datagrams of a frame in `count` parts may take to arrive,
/// from the first: 150 ms, all that earlier apps allow any frame, and 2 ms
/// more a part, up to a second, so a large keyframe that a link spreads
/// out still completes. A keyframe of 128 kB (115 parts) gets 380 ms.
pub fn window(count: u16) -> Duration {
    #[cfg(feature = "testing")]
    if test_window::is_old() {
        return Duration::from_millis(150);
    }
    Duration::from_millis((150 + 2 * u64::from(count)).min(1000))
}

/// Test builds only: receive as earlier apps do, every frame given
/// 150 ms to arrive whatever its size.
#[cfg(feature = "testing")]
pub mod test_window {
    use std::sync::atomic::{AtomicBool, Ordering};
    static OLD: AtomicBool = AtomicBool::new(false);
    pub fn old_viewer(on: bool) {
        OLD.store(on, Ordering::Relaxed);
    }
    pub(crate) fn is_old() -> bool {
        OLD.load(Ordering::Relaxed)
    }
}

struct PartialFrame {
    deadline: Instant,
    keyframe: bool,
    header: [u8; HEADER],
    parts: Vec<Option<Vec<u8>>>,
    missing: usize,
}

/// Frames given up on before all their datagrams came: past their window,
/// or pushed out by newer ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Expired {
    pub keyframes: u64,
    pub deltas: u64,
}
impl Expired {
    fn count(&mut self, frame: &PartialFrame) {
        if frame.keyframe {
            self.keyframes += 1;
        } else {
            self.deltas += 1;
        }
    }
}
pub struct Decoded {
    pub sequence: u64,
    pub timestamp: u32,
    pub keyframe: bool,
    pub payload: Vec<u8>,
}
pub struct Receiver {
    active: std::sync::Weak<()>,
    stream: Stream,
    key: DecryptionKey,
    replay: ReplayAttackProtection,
    partial: BTreeMap<u64, PartialFrame>,
    expired: Expired,
}
impl Receiver {
    pub fn new(group: &mut Group, device: &Device, sender: u64, kind: u8) -> Result<Self> {
        let material = Zeroizing::new(group.media_key(device, kind, sender)?);
        let stream = Stream {
            sender,
            epoch: group.epoch()?,
            kind,
        };
        Self::with_key(stream, &material, group.lease()?)
    }
    /// A whisper's (`Sender::whisper`).
    pub(crate) fn whisper(
        sender: u64,
        epoch: u32,
        key: &[u8; 32],
        active: std::sync::Weak<()>,
    ) -> Result<Self> {
        Self::with_key(Stream::whisper(sender, epoch), key, active)
    }
    fn with_key(stream: Stream, material: &[u8], active: std::sync::Weak<()>) -> Result<Self> {
        Ok(Self {
            active,
            key: DecryptionKey::derive_from(SUITE, stream.sender, material)?,
            replay: ReplayAttackProtection::new(stream.sender, Tolerance::new(128)),
            stream,
            partial: BTreeMap::new(),
            expired: Expired::default(),
        })
    }
    /// Frames given up on since the last call.
    pub fn take_expired(&mut self) -> Expired {
        std::mem::take(&mut self.expired)
    }
    pub fn receive(&mut self, packet: &[u8], now: Instant) -> Result<Option<Decoded>> {
        if self.active.strong_count() == 0 {
            return Err("expired media keys".into());
        }
        if !(HEADER + 1..=HEADER + BODY).contains(&packet.len()) {
            return Err("invalid datagram size".into());
        }
        let mut header: [u8; HEADER] = packet[..HEADER].try_into()?;
        let part = u16::from_be_bytes(header[2..4].try_into()?) as usize;
        header[2..4].fill(0);
        let count = u16::from_be_bytes(header[4..6].try_into()?);
        let seq = u64::from_be_bytes(header[20..28].try_into()?);
        let time = u32::from_be_bytes(header[28..].try_into()?);
        let keyframe = header[1] == 1;
        if header != self.stream.header(seq, time, keyframe, count)
            || part >= count as usize
            || count as usize > MAX_PARTS
            || (part + 1 < count as usize && packet.len() != HEADER + BODY)
            || (self.stream.kind != 3 && (count != 1 || keyframe))
        {
            return Err("invalid media header".into());
        }
        let fragment = &packet[HEADER..];
        let assembled;
        let body = if count == 1 {
            fragment
        } else {
            let expired = &mut self.expired;
            self.partial.retain(|_, f| {
                let keep = now < f.deadline;
                if !keep {
                    expired.count(f);
                }
                keep
            });
            if self.partial.len() >= MAX_PARTIAL && !self.partial.contains_key(&seq) {
                // Room for it: a delta frame goes first, the oldest; a
                // delta never pushes out a keyframe.
                let oldest = |key: bool| {
                    self.partial
                        .iter()
                        .find(|(_, f)| f.keyframe == key)
                        .map(|(s, _)| *s)
                };
                let Some(out) =
                    oldest(false).or_else(|| if keyframe { oldest(true) } else { None })
                else {
                    return Ok(None);
                };
                if let Some(f) = self.partial.remove(&out) {
                    self.expired.count(&f);
                }
            }
            let f = self.partial.entry(seq).or_insert_with(|| PartialFrame {
                deadline: now + window(count),
                keyframe,
                header,
                parts: vec![None; count as usize],
                missing: count as usize,
            });
            if f.header != header || f.parts[part].is_some() {
                return Ok(None);
            }
            f.parts[part] = Some(fragment.to_vec());
            f.missing -= 1;
            if f.missing != 0 {
                return Ok(None);
            }
            let f = self.partial.remove(&seq).unwrap();
            assembled = f.parts.into_iter().flatten().flatten().collect::<Vec<_>>();
            &assembled[..]
        };
        let frame = EncryptedFrameView::try_with_meta_data(&body, &header)?;
        if frame.header().counter() != seq || frame.header().key_id() != self.stream.sender {
            return Err("SFrame identity mismatch".into());
        }
        let clear = frame.validated_decrypt(&self.key, &mut self.replay)?;
        Ok(Some(Decoded {
            sequence: seq,
            timestamp: time,
            keyframe,
            payload: clear.payload().to_vec(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_in_more_datagrams_gets_longer_to_arrive() {
        // A delta frame of a few datagrams: about what it always had.
        assert_eq!(window(2), Duration::from_millis(154));
        // A keyframe at the budget's 128 kB, 115 datagrams.
        assert_eq!(window(115), Duration::from_millis(380));
        // Never more than a second.
        assert_eq!(window(2048), Duration::from_secs(1));
        // Within the relay's video allowance, a keyframe always completes
        // inside its window at 3 Mbit/s and above.
        let parts = 128_000usize.div_ceil(BODY) as u16;
        let at_3_mbit = Duration::from_secs_f64((parts as usize * (HEADER + BODY)) as f64 * 8. / 3e6);
        assert!(at_3_mbit < window(parts), "{at_3_mbit:?}");
    }
}
