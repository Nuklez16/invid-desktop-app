//! A recording of a voice channel: what this device plays, with its own
//! microphone mixed in, written to an Ogg Opus file as it goes.
//!
//! The voice worker gives a [`Tap`] every 5 ms block it mixes for playback
//! and the microphone as it is sent (after the gate). Both are put on one
//! clock, the worker's: the microphone waits in a short queue that evens out
//! how its device delivers it, about 40 ms, and a block of it is added to
//! each block played. The tap only copies into a bounded queue; a thread of
//! its own encodes and writes, a whole page each second, so a file is good
//! up to its last second however the app ends.
use crate::{
    audio::RATE,
    ogg::{EOS, Ogg},
};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Write},
    sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    time::{Duration, Instant},
};

/// 5 ms of 48 kHz stereo.
pub type Block = [f32; 480];

const BLOCK: Duration = Duration::from_millis(5);
/// One Opus packet: 20 ms of stereo.
const FRAME: usize = 1920;
const BITRATE: i32 = 96_000;
/// Blocks waiting for the writer at most: 4 s, for a disk that stalls.
const QUEUE: usize = 800;
/// Further behind real time than this (100 ms), silence fills the time in.
const BEHIND: u64 = 20;
/// The most silence put in at once: a minute.
const LONGEST: u64 = 12_000;

/// The microphone's samples held before the first is used, and the most
/// held: 40 and 100 ms of stereo. Devices give up to 20 ms at a time.
const PRIME: usize = 3840;
const MOST: usize = 9600;

struct Piece {
    /// Blocks of silence that come before this one.
    silence: u64,
    block: Block,
}

/// How a recording ended.
#[derive(Debug)]
pub struct Finished {
    /// Its length.
    pub seconds: f64,
    /// Time that is silence because the disk couldn't keep up.
    pub lost: Duration,
    /// Why it couldn't go on, if it couldn't.
    pub error: Option<io::Error>,
}

/// The microphone, waiting to be added to what is played.
#[derive(Default)]
struct Microphone {
    samples: VecDeque<f32>,
    flowing: bool,
}

impl Microphone {
    fn add(&mut self, samples: impl IntoIterator<Item = f32>) {
        self.samples.extend(samples);
        // Its device runs fast, or the worker stalled.
        if self.samples.len() > MOST {
            self.samples.drain(..self.samples.len() - PRIME);
        }
    }

    fn quiet(&self) -> bool {
        self.samples.iter().take(480).all(|s| *s == 0.)
    }

    /// The next block to go with one played.
    fn block(&mut self) -> Block {
        let mut out = [0.; 480];
        if !self.flowing {
            if self.samples.len() < PRIME {
                return out;
            }
            self.flowing = true;
        }
        // The two clocks drift: made up for where nothing is heard.
        if self.samples.len() > PRIME + PRIME / 2 && self.quiet() {
            self.samples.drain(..480);
        } else if (480..PRIME / 4).contains(&self.samples.len()) && self.quiet() {
            return out;
        }
        let have = self.samples.len().min(480);
        for (out, sample) in out.iter_mut().zip(self.samples.drain(..have)) {
            *out = sample;
        }
        self.flowing = have == 480;
        out
    }
}

/// The voice worker's end. Dropping it finishes the file.
pub struct Tap {
    channel: String,
    writer: SyncSender<Piece>,
    microphone: Microphone,
    began: Option<Instant>,
    /// Blocks handed over, silence included.
    blocks: u64,
}

impl Tap {
    /// The only channel it takes sound from.
    pub fn channel(&self) -> &str {
        &self.channel
    }

    /// The microphone as it is sent, 48 kHz stereo.
    pub(crate) fn microphone(&mut self, samples: impl IntoIterator<Item = f32>) {
        self.microphone.add(samples)
    }

    /// The next block played. Never waits: when the writer is behind the
    /// block is left out, and silence keeps its place.
    pub(crate) fn played(&mut self, played: &Block, now: Instant) {
        let began = *self.began.get_or_insert(now);
        let due = (now.saturating_duration_since(began).as_millis() / BLOCK.as_millis()) as u64;
        let behind = due.saturating_sub(self.blocks);
        let silence = if behind > BEHIND { behind } else { 0 };
        let microphone = self.microphone.block();
        let block = std::array::from_fn(|i| {
            let sample = played[i] + microphone[i];
            if sample.is_finite() {
                sample.clamp(-1., 1.)
            } else {
                0.
            }
        });
        let piece = Piece {
            silence: silence.min(LONGEST),
            block,
        };
        match self.writer.try_send(piece) {
            Ok(()) => self.blocks += silence + 1,
            // Its place stays empty: `behind` grows until silence fills it.
            Err(TrySendError::Full(_)) => {}
            // The writer said why through `done`.
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

/// Starts a recording of `channel` into `file`, which is empty. The header
/// is written before this returns, so a file that can't be written fails
/// here. `done` is called once, from the writer's thread, when the tap is
/// dropped or the file can't be written any more.
pub fn start(
    mut file: File,
    channel: String,
    done: impl FnOnce(Finished) + Send + 'static,
) -> io::Result<Tap> {
    let mut encoder = Encoder::new()?;
    encoder.save(&mut file)?;
    let (writer, pieces) = sync_channel(QUEUE);
    std::thread::Builder::new()
        .name("invid-recording".into())
        .spawn(move || {
            let error = write(&mut encoder, &mut file, &pieces).err();
            if error.is_some() {
                // Leave no half page behind; the rest still plays.
                let _ = file.set_len(encoder.saved);
            }
            drop(file);
            done(Finished {
                seconds: encoder.kept(error.is_some()) as f64 / f64::from(RATE),
                lost: BLOCK * u32::try_from(encoder.lost).unwrap_or(u32::MAX),
                error,
            });
        })?;
    Ok(Tap {
        channel,
        writer,
        microphone: Microphone::default(),
        began: None,
        blocks: 0,
    })
}

fn write(encoder: &mut Encoder, file: &mut File, pieces: &Receiver<Piece>) -> io::Result<()> {
    while let Ok(piece) = pieces.recv() {
        encoder.lost += piece.silence;
        for _ in 0..piece.silence {
            encoder.add(&[0.; 480])?;
            encoder.save(file)?;
        }
        encoder.add(&piece.block)?;
        encoder.save(file)?;
    }
    encoder.end()?;
    encoder.save(file)?;
    file.sync_all()
}

struct Encoder {
    opus: opus::Encoder,
    ogg: Ogg,
    pre_skip: u64,
    pending: Vec<f32>,
    /// Samples taken, and samples in finished packets, for each channel.
    samples: u64,
    packed: u64,
    /// Bytes written, and the samples in them.
    saved: u64,
    safe: u64,
    /// Blocks that are silence because the sound was missing.
    lost: u64,
}

impl Encoder {
    fn new() -> io::Result<Self> {
        let mut opus = opus::Encoder::new(RATE, opus::Channels::Stereo, opus::Application::Audio)
            .map_err(io::Error::other)?;
        opus.set_bitrate(opus::Bitrate::Bits(BITRATE))
            .map_err(io::Error::other)?;
        let pre_skip = (opus.get_lookahead().ok())
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(312);
        Ok(Self {
            opus,
            ogg: Ogg::opus(2, pre_skip),
            pre_skip: pre_skip.into(),
            pending: Vec::with_capacity(2 * FRAME),
            samples: 0,
            packed: 0,
            saved: 0,
            safe: 0,
            lost: 0,
        })
    }

    /// The file's length in samples; after a failed write, what is safe.
    fn kept(&self, failed: bool) -> u64 {
        if failed {
            self.safe.saturating_sub(self.pre_skip)
        } else {
            self.samples
        }
    }

    fn pack(&mut self) -> io::Result<()> {
        let mut packet = [0; 4000];
        let n = (self.opus)
            .encode_float(&self.pending[..FRAME], &mut packet)
            .map_err(io::Error::other)?;
        self.ogg.packet(&packet[..n]);
        self.pending.drain(..FRAME);
        self.packed += FRAME as u64 / 2;
        Ok(())
    }

    fn add(&mut self, block: &Block) -> io::Result<()> {
        self.pending.extend_from_slice(block);
        self.samples += 240;
        if self.pending.len() >= FRAME {
            self.pack()?;
            if self.ogg.full() {
                self.ogg.flush(self.packed, 0);
            }
        }
        Ok(())
    }

    /// The last page: enough packets that a player, after leaving out the
    /// first samples, has them all.
    fn end(&mut self) -> io::Result<()> {
        let end = self.samples + self.pre_skip;
        while self.packed < end {
            self.pending.resize(FRAME, 0.);
            self.pack()?;
            if self.packed < end && self.ogg.full() {
                self.ogg.flush(self.packed, 0);
            }
        }
        self.ogg.flush(end, EOS);
        Ok(())
    }

    fn save(&mut self, file: &mut File) -> io::Result<()> {
        if !self.ogg.out.is_empty() {
            file.write_all(&self.ogg.out)?;
            self.saved += self.ogg.out.len() as u64;
            self.ogg.out.clear();
            self.safe = self.packed;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{f32::consts::TAU, path::Path, sync::mpsc};

    fn begin(path: &Path) -> (Tap, mpsc::Receiver<Finished>) {
        let (tell, told) = mpsc::channel();
        let tap = start(File::create(path).unwrap(), "lobby".into(), move |f| {
            let _ = tell.send(f);
        });
        (tap.unwrap(), told)
    }

    /// Pages as (granule, last, packets), up to the first that isn't whole.
    fn pages(mut data: &[u8]) -> Vec<(u64, bool, Vec<Vec<u8>>)> {
        let mut out = Vec::new();
        while data.len() > 27 && data.starts_with(b"OggS") {
            let segments = data[26] as usize;
            let Some(laces) = data.get(27..27 + segments) else {
                break;
            };
            let body: usize = laces.iter().map(|&v| v as usize).sum();
            let Some(mut body) = data.get(27 + segments..27 + segments + body) else {
                break;
            };
            let mut packets = vec![Vec::new()];
            for lace in laces {
                let (part, rest) = body.split_at(*lace as usize);
                packets.last_mut().unwrap().extend_from_slice(part);
                body = rest;
                if *lace < 255 {
                    packets.push(Vec::new());
                }
            }
            assert!(packets.pop().unwrap().is_empty(), "a packet spans pages");
            let granule = u64::from_le_bytes(data[6..14].try_into().unwrap());
            out.push((granule, data[5] & EOS != 0, packets));
            data = &data[27 + segments + laces.iter().map(|&v| v as usize).sum::<usize>()..];
        }
        out
    }

    /// The left and right channels as a player gives them.
    fn decode(data: &[u8]) -> (Vec<f32>, Vec<f32>) {
        let pages = pages(data);
        let head = &pages[0].2[0];
        assert_eq!((&head[..8], head[9]), (&b"OpusHead"[..], 2));
        let skip = u16::from_le_bytes(head[10..12].try_into().unwrap()) as usize;
        let mut decoder = opus::Decoder::new(RATE, opus::Channels::Stereo).unwrap();
        let mut pcm = Vec::new();
        for packet in pages[2..].iter().flat_map(|p| &p.2) {
            let mut frame = [0.; 2 * 5760];
            let n = decoder.decode_float(packet, &mut frame, false).unwrap();
            pcm.extend_from_slice(&frame[..2 * n]);
        }
        pcm.truncate(2 * pages.last().unwrap().0 as usize);
        let side = |at: usize| pcm.iter().skip(2 * skip + at).step_by(2).copied().collect();
        (side(0), side(1))
    }

    /// How loud `hz` is in `sound`: the amplitude of that tone.
    fn level(sound: &[f32], hz: f32) -> f32 {
        let (mut re, mut im) = (0f64, 0f64);
        for (i, s) in sound.iter().enumerate() {
            let angle = f64::from(i as f32 * hz * TAU / RATE as f32);
            re += f64::from(*s) * angle.cos();
            im += f64::from(*s) * angle.sin();
        }
        (2. * (re * re + im * im).sqrt() / sound.len() as f64) as f32
    }

    fn tone(block: u64, hz: f32) -> [f32; 240] {
        std::array::from_fn(|i| {
            let at = (block * 240 + i as u64) % u64::from(RATE);
            (at as f32 * hz * TAU / RATE as f32).sin() * 0.3
        })
    }

    fn stereo(mono: [f32; 240]) -> Block {
        std::array::from_fn(|i| mono[i / 2])
    }

    #[test]
    fn both_sides_of_a_conversation_are_in_time_in_a_stereo_file() {
        let dir = std::env::temp_dir().join(format!("invid-recording-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("both.ogg");
        let (mut tap, done) = begin(&path);
        let start = Instant::now();
        // What is played has 1000 Hz, on the left only, in the second second;
        // the microphone gives 400 Hz then too, 10 ms at a time.
        for block in 0..600 {
            let on = (200..400).contains(&block);
            let mut played = [0.; 480];
            if on {
                for (frame, s) in played.chunks_exact_mut(2).zip(tone(block, 1000.)) {
                    frame[0] = s;
                }
            }
            if block % 2 == 0 {
                for part in [block, block + 1] {
                    let on = (200..400).contains(&part);
                    let voice = if on { tone(part, 400.) } else { [0.; 240] };
                    tap.microphone(stereo(voice));
                }
            }
            tap.played(&played, start + BLOCK * block as u32);
        }
        drop(tap);
        let finished = done.recv().unwrap();
        assert!(finished.error.is_none() && finished.lost.is_zero());
        assert_eq!(finished.seconds, 3.);
        let data = std::fs::read(&path).unwrap();
        assert!(pages(&data).last().unwrap().1);
        let (left, right) = decode(&data);
        assert_eq!((left.len(), right.len()), (3 * 48_000, 3 * 48_000));
        let part = |side: &[f32], from: usize, ms: usize, hz| {
            level(&side[from * 48..(from + ms) * 48], hz)
        };
        // Both are there, each at its own strength.
        assert!((part(&left, 1200, 600, 1000.) - 0.3).abs() < 0.03);
        assert!(part(&right, 1200, 600, 1000.) < 0.02);
        for side in [&left, &right] {
            assert!((part(side, 1200, 600, 400.) - 0.3).abs() < 0.03);
            // Neither before, and the microphone within 50 ms of its time.
            assert!(part(side, 500, 400, 400.) < 0.01);
            assert!(part(side, 1050, 20, 400.) > 0.2);
            assert!(part(side, 2060, 200, 400.) < 0.01);
        }
        assert!(part(&left, 2010, 200, 1000.) < 0.01);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_cut_off_mid_recording_plays_up_to_its_last_page() {
        let path = std::env::temp_dir().join(format!("invid-cut-{}.ogg", std::process::id()));
        let (mut tap, done) = begin(&path);
        let start = Instant::now();
        for block in 0..900 {
            tap.played(&stereo(tone(block, 500.)), start + BLOCK * block as u32);
        }
        // Four whole seconds of four and a half are on the disk by now or
        // soon, with the tap still open: as an app killed here leaves it.
        let mut data = Vec::new();
        for _ in 0..500 {
            data = std::fs::read(&path).unwrap();
            if pages(&data).len() == 6 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (left, _) = decode(&data);
        assert!((3.9..=4.).contains(&(left.len() as f32 / 48_000.)));
        assert!((level(&left[4_800..left.len() - 4_800], 500.) - 0.3).abs() < 0.03);
        // Cut in the middle of a page, the pages before it still play.
        let (left, _) = decode(&data[..data.len() - 100]);
        assert!((2.9..=3.).contains(&(left.len() as f32 / 48_000.)));
        drop(tap);
        done.recv().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn time_without_sound_is_silence_so_the_rest_keeps_its_place() {
        let path = std::env::temp_dir().join(format!("invid-gap-{}.ogg", std::process::id()));
        let (mut tap, done) = begin(&path);
        let start = Instant::now();
        for block in (0..100).chain(400..500) {
            tap.played(&stereo(tone(block, 500.)), start + BLOCK * block as u32);
        }
        drop(tap);
        let finished = done.recv().unwrap();
        assert_eq!(finished.seconds, 2.5);
        assert_eq!(finished.lost, Duration::from_millis(1500));
        let (left, _) = decode(&std::fs::read(&path).unwrap());
        assert!(level(&left[24_000 + 2_400..96_000 - 2_400], 500.) < 0.01);
        assert!(level(&left[96_000 + 2_400..], 500.) > 0.25);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_microphone_queue_stays_short_and_loses_only_silence_to_drift() {
        let mut mic = Microphone::default();
        assert_eq!(mic.block(), [0.; 480]);
        // 1% fast, silent half the time: never more than the most, and
        // every loud sample comes out.
        let (mut given, mut heard) = (0, 0);
        for block in 0..20_000u32 {
            let voice = if block % 400 < 200 { 0.5 } else { 0. };
            let count = 480 + if block % 10 == 0 { 48 } else { 0 };
            given += if voice > 0. { count } else { 0 };
            mic.add(std::iter::repeat_n(voice, count));
            heard += mic.block().iter().filter(|s| **s > 0.).count();
            assert!(mic.samples.len() <= MOST);
        }
        assert!(given - heard <= mic.samples.len(), "{given} {heard}");
        assert!(mic.samples.iter().all(|s| *s == 0.));
        // The device stopped: what is left comes out, then silence until it
        // has given enough again.
        mic.samples.clear();
        mic.add([0.5; PRIME]);
        for _ in 0..PRIME / 480 {
            assert_eq!(mic.block(), [0.5; 480]);
        }
        assert_eq!(mic.block(), [0.; 480]);
        mic.add([0.5; 480]);
        assert_eq!(mic.block(), [0.; 480]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_fails_at_once_and_a_stalled_one_never_holds_up_the_sound() {
        let full = File::options().write(true).open("/dev/full").unwrap();
        let error = start(full, "lobby".into(), |_| {}).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);

        // A pipe nobody reads stalls the writer; closed, it fails it.
        let (reader, writer) = io::pipe().unwrap();
        let (tell, told) = mpsc::channel();
        let file = File::from(std::os::fd::OwnedFd::from(writer));
        let mut tap = start(file, "lobby".into(), move |f| {
            let _ = tell.send(f);
        })
        .unwrap();
        let start = Instant::now();
        for block in 0..6_000 {
            tap.played(&stereo(tone(block, 500.)), start + BLOCK * block as u32);
        }
        assert!(tap.blocks < 6_000);
        assert!(told.try_recv().is_err());
        drop(reader);
        let finished = told.recv().unwrap();
        assert_eq!(finished.error.unwrap().kind(), io::ErrorKind::BrokenPipe);
        assert!(finished.seconds > 1. && finished.seconds < 10.);
        // Nothing left to write to: the sound goes on.
        tap.played(&[0.; 480], start);
    }
}
