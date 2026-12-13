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

#[derive(Clone, Copy)]
struct Stream {
    sender: u64,
    epoch: u32,
    kind: u8,
}
impl Stream {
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
        Ok(Self {
            active: group.lease()?,
            stream: Stream {
                sender,
                epoch: group.epoch()?,
                kind,
            },
            key: EncryptionKey::derive_from(SUITE, sender, &material[..])?,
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
struct PartialFrame {
    since: Instant,
    header: [u8; HEADER],
    parts: Vec<Option<Vec<u8>>>,
    missing: usize,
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
}
impl Receiver {
    pub fn new(group: &mut Group, device: &Device, sender: u64, kind: u8) -> Result<Self> {
        let material = Zeroizing::new(group.media_key(device, kind, sender)?);
        Ok(Self {
            active: group.lease()?,
            stream: Stream {
                sender,
                epoch: group.epoch()?,
                kind,
            },
            key: DecryptionKey::derive_from(SUITE, sender, &material[..])?,
            replay: ReplayAttackProtection::new(sender, Tolerance::new(128)),
            partial: BTreeMap::new(),
        })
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
            self.partial
                .retain(|_, f| now.saturating_duration_since(f.since) < Duration::from_millis(150));
            if self.partial.len() >= 4 && !self.partial.contains_key(&seq) {
                return Ok(None);
            }
            let f = self.partial.entry(seq).or_insert_with(|| PartialFrame {
                since: now,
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
