//! Whispers (feature `voice.whisper` of the voice server): speech to chosen
//! people instead of the channel, and what others whisper here. The keys
//! come from outside, one for each media epoch (the voice server's
//! docs/e2ee.md, "Whispers"); no MLS group is involved, so whispers go on
//! while the channel's group changes.
use crate::{
    audio::ChannelAudio,
    groups::Result,
    media::{Sender, WHISPER},
    voice::{Aim, Mixer, StereoBlock, Whispering},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// Whispers' media epochs start here; a channel's are far below.
pub const EPOCHS: u32 = 0x8000_0000;
/// The most keys kept, to whisper with and to hear.
const KEYS: usize = 64;
const HEARD: usize = 512;
/// How long audio waits for its key, which comes over another stream, and
/// how many datagrams do: 640 ms of one person's.
const EARLY: Duration = Duration::from_secs(1);
const EARLY_MOST: usize = 64;
/// How long an older key of a whisper is kept for frames still on the way.
const GRACE: Duration = Duration::from_secs(1);
/// Someone is whispering until this long after their last frame.
const LINGER: Duration = Duration::from_millis(500);
/// The least time a whisper goes on after its key is let go: what was said
/// before that is still in the microphone's queue.
const TAIL: Duration = Duration::from_millis(60);

/// What core asks of whispers.
pub enum Order {
    /// A key of this device's: the next one of whisper `id`, or its first.
    /// `red` says that everyone it goes to reads RED.
    Own {
        id: u64,
        sender: u64,
        epoch: u32,
        key: Zeroizing<[u8; 32]>,
        red: bool,
    },
    /// This device's whisper `id` is over.
    Close(u64),
    /// A whisper key is held, or none.
    Hold(Option<Hold>),
    /// `user`, whose media sender number is `sender`, can whisper here. It
    /// takes the place of `last`, their key before it in the same whisper.
    Hear {
        user: u64,
        sender: u64,
        epoch: u32,
        key: Zeroizing<[u8; 32]>,
        last: Option<u32>,
    },
    /// No more under this key.
    Forget { sender: u64, epoch: u32 },
}

/// Where the microphone goes while a whisper key is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// Under the latest key of this whisper.
    Whisper(u64),
    /// To nobody, the channel included: the person means to whisper, and
    /// can't now.
    Nobody,
}

struct Heard {
    user: u64,
    /// The last frame that was theirs.
    at: Option<Instant>,
    /// The next key is there: this one ends then.
    until: Option<Instant>,
}

pub(crate) struct Whispers {
    /// What the keys live by.
    active: Arc<()>,
    /// This device's, the latest key of each whisper.
    own: BTreeMap<u64, Arc<Whispering>>,
    hold: Option<Hold>,
    /// Whom the microphone goes to, and after the key is let go until when.
    aim: Aim,
    tail: Option<Instant>,
    mixer: Mixer,
    heard: HashMap<(u64, u32), Heard>,
    early: VecDeque<(Instant, Vec<u8>)>,
    /// Who was last said to be whispering.
    told: BTreeSet<u64>,
}

impl Default for Whispers {
    fn default() -> Self {
        let active = Arc::new(());
        Self {
            mixer: Mixer::empty(Arc::downgrade(&active)),
            active,
            own: BTreeMap::new(),
            hold: None,
            aim: Aim::Channel,
            tail: None,
            heard: HashMap::new(),
            early: VecDeque::new(),
            told: BTreeSet::new(),
        }
    }
}

impl Whispers {
    /// `release` is how long push to talk goes on after its key.
    pub fn order(&mut self, order: Order, release: Duration, now: Instant) -> Result<()> {
        match order {
            Order::Own {
                id,
                sender,
                epoch,
                key,
                red,
            } => {
                if epoch < EPOCHS || (self.own.len() >= KEYS && !self.own.contains_key(&id)) {
                    return Err("invalid whisper".into());
                }
                let lease = Arc::downgrade(&self.active);
                let whispering = Whispering {
                    id,
                    sender: Mutex::new(Sender::whisper(sender, epoch, &key, lease)?),
                    red,
                };
                self.own.insert(id, Arc::new(whispering));
            }
            Order::Close(id) => {
                self.own.remove(&id);
            }
            Order::Hold(hold) => {
                if hold.is_none() && self.hold.is_some() {
                    self.tail = Some(now + release.max(TAIL));
                }
                self.hold = hold;
            }
            Order::Hear {
                user,
                sender,
                epoch,
                key,
                last,
            } => {
                if epoch < EPOCHS
                    || self.heard.len() >= HEARD
                    || self.heard.contains_key(&(sender, epoch))
                {
                    return Err("invalid whisper".into());
                }
                self.mixer.listen(sender, epoch, &key)?;
                let heard = Heard {
                    user,
                    at: None,
                    until: None,
                };
                self.heard.insert((sender, epoch), heard);
                if let Some(last) = last.and_then(|last| self.heard.get_mut(&(sender, last))) {
                    last.until = Some(now + GRACE);
                }
                // What came before the key. The rest waits on for its own.
                for (at, packet) in std::mem::take(&mut self.early) {
                    self.receive(&packet, at);
                }
            }
            Order::Forget { sender, epoch } => {
                self.heard.remove(&(sender, epoch));
                self.mixer.forget(sender, epoch);
            }
        }
        Ok(())
    }

    /// Whom the microphone goes to now.
    pub fn aim(&mut self, now: Instant) -> Aim {
        self.aim = match (self.hold, self.tail) {
            (Some(Hold::Whisper(id)), _) => match self.own.get(&id) {
                Some(whisper) => Aim::Whisper(whisper.clone()),
                None => Aim::Nobody,
            },
            (Some(Hold::Nobody), _) => Aim::Nobody,
            // Its own latest key, if one came since; closed, nobody.
            (None, Some(until)) if now < until => match &self.aim {
                Aim::Whisper(last) => match self.own.get(&last.id) {
                    Some(whisper) => Aim::Whisper(whisper.clone()),
                    None => Aim::Nobody,
                },
                aim => aim.clone(),
            },
            _ => {
                self.tail = None;
                Aim::Channel
            }
        };
        if self.hold.is_some() {
            self.tail = None;
        }
        self.aim.clone()
    }

    /// The time after a let go key is up: the microphone is the channel's
    /// again.
    pub fn due(&self, now: Instant) -> bool {
        self.tail.is_some_and(|until| until <= now)
    }

    /// A datagram of kind 4. One without a key yet waits a moment for it.
    pub fn receive(&mut self, packet: &[u8], now: Instant) {
        let part = |range| packet.get::<std::ops::Range<usize>>(range);
        let (Some(sender), Some(epoch)) = (
            part(8..16).and_then(|b| b.try_into().ok().map(u64::from_be_bytes)),
            part(16..20).and_then(|b| b.try_into().ok().map(u32::from_be_bytes)),
        ) else {
            return;
        };
        if packet[0] != WHISPER {
            return;
        }
        let Some(heard) = self.heard.get_mut(&(sender, epoch)) else {
            while (self.early.front()).is_some_and(|(at, _)| now.duration_since(*at) >= EARLY)
                || self.early.len() >= EARLY_MOST
            {
                self.early.pop_front();
            }
            if epoch >= EPOCHS && packet.len() <= 1152 {
                self.early.push_back((now, packet.to_vec()));
            }
            return;
        };
        if self.mixer.receive(packet, now).is_ok() {
            heard.at = Some(now);
        }
    }

    /// The choices that shape what is heard; `volume` is by user.
    pub fn configure(&mut self, red: bool, delay: Duration, volume: impl Fn(u64) -> f32) {
        self.mixer.red(red);
        self.mixer.jitter_target(delay);
        for (&(sender, epoch), heard) in &self.heard {
            (self.mixer).whisper_volume(sender, epoch, volume(heard.user));
        }
    }

    /// What is whispered here, a block of it, and before the output volume
    /// for a recording. `tell` hears who starts and stops.
    pub fn render(
        &mut self,
        now: Instant,
        gain: f32,
        mode: Option<ChannelAudio>,
        mut tell: impl FnMut(u64, bool),
    ) -> (StereoBlock, StereoBlock) {
        let mixer = &mut self.mixer;
        self.heard.retain(|&(sender, epoch), heard| {
            let keep = heard.until.is_none_or(|until| now < until);
            if !keep {
                mixer.forget(sender, epoch);
            }
            keep
        });
        let whispering: BTreeSet<u64> = (self.heard.values())
            .filter(|h| (h.at).is_some_and(|at| now.saturating_duration_since(at) < LINGER))
            .map(|h| h.user)
            .collect();
        for user in self.told.symmetric_difference(&whispering) {
            tell(*user, whispering.contains(user));
        }
        self.told = whispering;
        mixer.mono_voice(mode != Some(ChannelAudio::Music));
        let out = mixer.render(now, gain, |_, _| {});
        (out, *mixer.mixed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{FrameSize, VoiceEncoder};

    const ME: u64 = 7;
    const NONE: Duration = Duration::ZERO;

    fn key(n: u8) -> Zeroizing<[u8; 32]> {
        Zeroizing::new([n; 32])
    }

    fn hear(epoch: u32, last: Option<u32>) -> Order {
        Order::Hear {
            user: 40,
            sender: ME,
            epoch,
            key: key(epoch as u8),
            last,
        }
    }

    /// Someone who whispers a tone under one key.
    struct Voice {
        sender: Sender,
        encoder: VoiceEncoder,
        size: FrameSize,
        clock: u32,
        _active: Arc<()>,
    }

    impl Voice {
        fn new(epoch: u32, size: FrameSize) -> Self {
            let active = Arc::new(());
            let lease = Arc::downgrade(&active);
            Self {
                sender: Sender::whisper(ME, epoch, &key(epoch as u8), lease).unwrap(),
                encoder: VoiceEncoder::new(size, 64_000).unwrap(),
                size,
                clock: 0,
                _active: active,
            }
        }

        fn packet(&mut self) -> Vec<u8> {
            let n = self.size.samples();
            let tone: Vec<f32> = (0..n)
                .map(|i| ((self.clock as usize + i) as f32 * 0.08).sin() * 0.5)
                .collect();
            let mut frame = [0; 512];
            let len = self.encoder.encode(&tone, &mut frame).unwrap();
            let mut out = Vec::new();
            (self.sender)
                .seal(&frame[..len], self.clock, false, |packet| {
                    out = packet.to_vec();
                    Ok(())
                })
                .unwrap();
            self.clock += n as u32;
            out
        }
    }

    /// Plays `blocks` blocks of 5 ms from `start`, `voice` whispering
    /// meanwhile. Gives the loudest sample and who was told of.
    fn play(
        whispers: &mut Whispers,
        voice: Option<&mut Voice>,
        start: Instant,
        blocks: u64,
    ) -> (f32, Vec<(u64, bool)>) {
        let (mut loudest, mut told) = (0f32, Vec::new());
        let mut voice = voice;
        for n in 0..blocks {
            let now = start + Duration::from_millis(5 * n);
            if let Some(voice) = &mut voice
                && n % (voice.size.samples() as u64 / 240) == 0
            {
                let packet = voice.packet();
                whispers.receive(&packet, now);
            }
            let (out, mixed) = whispers.render(now, 1., None, |user, on| told.push((user, on)));
            assert_eq!(out, mixed);
            loudest = out.iter().fold(loudest, |most, s| most.max(s.abs()));
        }
        (loudest, told)
    }

    #[test]
    fn a_whisper_is_heard_and_told_of_and_ends_with_its_key() {
        let mut whispers = Whispers::default();
        let start = Instant::now();
        let mut voice = Voice::new(EPOCHS, FrameSize::Ten);
        whispers.order(hear(EPOCHS, None), NONE, start).unwrap();
        let (loudest, told) = play(&mut whispers, Some(&mut voice), start, 40);
        assert!(loudest > 0.3, "{loudest}");
        assert_eq!(told, [(40, true)]);
        // Silent for long enough, they have stopped.
        let later = start + Duration::from_millis(200);
        let (_, told) = play(&mut whispers, None, later, 110);
        assert_eq!(told, [(40, false)]);
        // Forgotten, what still comes is not heard.
        let forget = Order::Forget {
            sender: ME,
            epoch: EPOCHS,
        };
        let later = start + Duration::from_secs(2);
        whispers.order(forget, NONE, later).unwrap();
        let (loudest, told) = play(&mut whispers, Some(&mut voice), later, 40);
        assert_eq!((loudest, told.len()), (0., 0));
    }

    #[test]
    fn five_and_ten_ms_frames_play_and_may_change_within_a_whisper() {
        let mut whispers = Whispers::default();
        let start = Instant::now();
        whispers.order(hear(EPOCHS, None), NONE, start).unwrap();
        let mut voice = Voice::new(EPOCHS, FrameSize::Five);
        assert!(play(&mut whispers, Some(&mut voice), start, 40).0 > 0.3);
        // They moved to a channel with the other length: the same key goes on.
        voice.size = FrameSize::Ten;
        voice.encoder = VoiceEncoder::new(FrameSize::Ten, 64_000).unwrap();
        let later = start + Duration::from_millis(200);
        assert!(play(&mut whispers, Some(&mut voice), later, 40).0 > 0.3);
    }

    #[test]
    fn audio_before_its_key_waits_a_moment_and_never_grows_past_its_bound() {
        let mut whispers = Whispers::default();
        let start = Instant::now();
        let mut voice = Voice::new(EPOCHS + 1, FrameSize::Ten);
        for _ in 0..200 {
            let packet = voice.packet();
            whispers.receive(&packet, start);
        }
        assert_eq!(whispers.early.len(), EARLY_MOST);
        // Too old by the time the next comes.
        let later = start + EARLY;
        let first = voice.packet();
        whispers.receive(&first, later);
        assert_eq!(whispers.early.len(), 1);
        // Another whisper's key leaves it waiting, its own takes it.
        whispers.order(hear(EPOCHS, None), NONE, later).unwrap();
        assert_eq!(whispers.early.len(), 1);
        whispers.order(hear(EPOCHS + 1, None), NONE, later).unwrap();
        assert!(whispers.early.is_empty());
        assert!(whispers.heard[&(ME, EPOCHS + 1)].at.is_some());
        // Nothing that is not a whisper, or not whole, is kept.
        for odd in [&[4u8; 7][..], &[4; 19], &[1; 60], &[4, 0, 0, 0]] {
            whispers.receive(odd, later);
        }
        let mut channels = first;
        channels[16..20].copy_from_slice(&1u32.to_be_bytes());
        whispers.receive(&channels, later);
        assert!(whispers.early.is_empty());
    }

    #[test]
    fn frames_under_the_key_before_play_for_a_second_more() {
        let mut whispers = Whispers::default();
        let start = Instant::now();
        whispers.order(hear(EPOCHS, None), NONE, start).unwrap();
        let next = hear(EPOCHS + 1, Some(EPOCHS));
        whispers.order(next, NONE, start).unwrap();
        let mut old = Voice::new(EPOCHS, FrameSize::Ten);
        assert!(play(&mut whispers, Some(&mut old), start, 40).0 > 0.3);
        play(&mut whispers, None, start + GRACE, 1);
        assert_eq!(whispers.heard.len(), 1);
        let mut new = Voice::new(EPOCHS + 1, FrameSize::Ten);
        let later = start + GRACE * 2;
        assert!(play(&mut whispers, Some(&mut new), later, 40).0 > 0.3);
        // One key is not used twice: that would forget what was replayed.
        assert!(whispers.order(hear(EPOCHS + 1, None), NONE, later).is_err());
        assert!(whispers.order(hear(1, None), NONE, later).is_err());
    }

    #[test]
    fn a_silenced_person_is_not_played_but_shown() {
        let mut whispers = Whispers::default();
        let start = Instant::now();
        whispers.order(hear(EPOCHS, None), NONE, start).unwrap();
        whispers.configure(false, Duration::from_millis(25), |user| {
            assert_eq!(user, 40);
            0.
        });
        let mut voice = Voice::new(EPOCHS, FrameSize::Ten);
        let (loudest, told) = play(&mut whispers, Some(&mut voice), start, 40);
        assert_eq!((loudest, told), (0., vec![(40, true)]));
    }

    #[test]
    fn the_microphone_never_falls_back_to_the_channel_while_a_whisper_key_is_held() {
        let mut whispers = Whispers::default();
        let start = Instant::now();
        let own = |id, epoch| Order::Own {
            id,
            sender: ME,
            epoch,
            key: key(1),
            red: false,
        };
        let release = Duration::from_millis(200);
        let order = |whispers: &mut Whispers, order| whispers.order(order, release, start);
        let is = |aim: Aim, id| matches!(aim, Aim::Whisper(w) if w.id == id);
        assert!(matches!(whispers.aim(start), Aim::Channel));
        // Held before it is open, then open, a next key, and closed.
        order(&mut whispers, Order::Hold(Some(Hold::Whisper(5)))).unwrap();
        assert!(matches!(whispers.aim(start), Aim::Nobody));
        order(&mut whispers, own(5, EPOCHS)).unwrap();
        assert!(is(whispers.aim(start), 5));
        order(&mut whispers, own(5, EPOCHS + 1)).unwrap();
        assert!(is(whispers.aim(start), 5));
        order(&mut whispers, Order::Close(5)).unwrap();
        assert!(matches!(whispers.aim(start), Aim::Nobody));
        // Let go: the end of what was said goes where the rest went.
        order(&mut whispers, own(5, EPOCHS + 2)).unwrap();
        assert!(is(whispers.aim(start), 5));
        order(&mut whispers, Order::Hold(None)).unwrap();
        let end = start + release;
        let before = end - Duration::from_millis(1);
        assert!(is(whispers.aim(before), 5) && !whispers.due(before));
        assert!(whispers.due(end) && matches!(whispers.aim(end), Aim::Channel));
        assert!(!whispers.due(end));
        // The same after one that reached nobody, and for a time at least.
        order(&mut whispers, Order::Hold(Some(Hold::Nobody))).unwrap();
        assert!(matches!(whispers.aim(start), Aim::Nobody));
        whispers.order(Order::Hold(None), NONE, start).unwrap();
        assert!(matches!(whispers.aim(start), Aim::Nobody));
        assert!(matches!(whispers.aim(start + TAIL), Aim::Channel));
        // A channel's epoch is never a whisper's.
        assert!(order(&mut whispers, own(6, 1)).is_err());
    }
}
