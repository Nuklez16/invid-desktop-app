//! Playout driven by synthetic network traces, on a simulated clock.
use super::{FrameSize, Playout, VoiceEncoder};
use std::time::{Duration, Instant};

/// A deterministic generator, so every run sees the same network.
struct Random(u64);
impl Random {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// One packet as sent: SFrame counter, Opus timestamp, send time in ms.
struct Sent {
    seq: u64,
    stamp: u32,
    at: f64,
    spurt: usize,
    packet: Vec<u8>,
}

/// Talk spurts as (start, length) in ms. The counter pauses between
/// spurts while the timestamp keeps the capture clock. Speech alternates
/// 250 ms of sound with 50 ms of near silence, as syllables and words do.
fn speech(size: FrameSize, spurts: &[(u64, u64)], always_loud: bool) -> Vec<Sent> {
    let samples = size.samples() as u64;
    let ms = samples / 48;
    let mut encoder = VoiceEncoder::new(size, 48_000).unwrap();
    let mut seq = 0;
    let mut sent = Vec::new();
    for (spurt, &(first, length)) in spurts.iter().enumerate() {
        for frame in first / ms..(first + length) / ms {
            let loud = always_loud || frame * ms % 300 < 250;
            let pcm: Vec<f32> = (0..samples)
                .map(|i| {
                    let x = (frame * samples + i) as f32;
                    if loud {
                        (x * 0.05).sin() * 0.3
                    } else {
                        (x * 0.9).sin() * 0.0005
                    }
                })
                .collect();
            let mut out = [0; 512];
            let n = encoder.encode(&pcm, &mut out).unwrap();
            sent.push(Sent {
                seq,
                stamp: (frame * samples) as u32,
                at: (frame * ms) as f64,
                spurt,
                packet: out[..n].to_vec(),
            });
            seq += 1;
        }
    }
    sent
}

#[derive(Debug, Default)]
struct Outcome {
    delivered: usize,
    /// Real frames heard.
    heard: usize,
    /// Delivered sound never heard (discarded as late or trimmed).
    skipped: usize,
    concealed: u64,
    /// Breaks in sound inside a talk spurt.
    breaks: usize,
    /// Playout delay above the network's fastest delivery, in ms.
    mean_delay: f64,
    max_delay: f64,
    /// Mean delay over the last two seconds.
    final_delay: f64,
}

/// Deliver `sent` with `delay(packet index, send ms)` (None for a lost
/// packet) and pull every frame until everything could have played.
fn run(
    size: FrameSize,
    sent: &[Sent],
    delay: impl Fn(usize, f64) -> Option<f64>,
    base_ms: u64,
) -> Outcome {
    let mut playout = Playout::new(size, true).unwrap();
    let frame_ms = size.samples() as f64 / 48.;
    playout.set_base(Duration::from_millis(base_ms));
    let start = Instant::now();
    let at = |ms: f64| start + Duration::from_secs_f64(ms / 1000.);
    let mut arrivals: Vec<(f64, usize)> = sent
        .iter()
        .enumerate()
        .filter_map(|(i, s)| delay(i, s.at).map(|d| (s.at + d, i)))
        .collect();
    let fastest = arrivals
        .iter()
        .map(|&(arrival, i)| arrival - sent[i].at)
        .fold(f64::INFINITY, f64::min);
    arrivals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let end = arrivals.last().map_or(0., |a| a.0) + 1000.;
    let mut outcome = Outcome {
        delivered: arrivals.len(),
        ..Outcome::default()
    };
    let mut pending = arrivals.into_iter().peekable();
    let mut out = vec![0.; size.samples() * 2];
    let by_stamp: std::collections::HashMap<u32, &Sent> =
        sent.iter().map(|s| (s.stamp, s)).collect();
    let mut last = None;
    let mut delays = Vec::new();
    let mut gap = false;
    let mut t = 3.;
    while t < end {
        while let Some(&(arrival, i)) = pending.peek()
            && arrival <= t
        {
            let s = &sent[i];
            playout.push(s.seq, s.stamp, s.packet.clone(), at(arrival));
            pending.next();
        }
        let before = playout.dropped;
        let (stretched, concealed) = (playout.stretched, playout.concealed);
        let n = playout.pull(at(t), &mut out).unwrap();
        // Planned stretching repeats quiet sound unheard.
        let planned = n > 0 && playout.stretched > stretched && playout.concealed == concealed;
        let played = playout.played.map(|(stamp, _)| stamp);
        let real = played.is_some() && played != last;
        if real {
            let dropped = (playout.dropped - before) as usize;
            outcome.heard += 1 + dropped;
            let stamp = played.unwrap();
            delays.push((t, t - by_stamp[&stamp].at - fastest));
            // Sound resumed within the spurt it stopped in.
            if gap
                && last.is_some_and(|previous| by_stamp[&previous].spurt == by_stamp[&stamp].spurt)
            {
                outcome.breaks += 1;
            }
            gap = false;
        } else if !planned {
            gap = true;
        }
        last = played;
        t += frame_ms;
    }
    outcome.skipped = outcome.delivered - outcome.heard;
    outcome.concealed = playout.concealed;
    outcome.mean_delay = delays.iter().map(|d| d.1).sum::<f64>() / delays.len().max(1) as f64;
    outcome.max_delay = delays.iter().map(|d| d.1).fold(0., f64::max);
    let tail = delays.last().map_or(0., |d| d.0) - 2000.;
    let late: Vec<f64> = delays.iter().filter(|d| d.0 >= tail).map(|d| d.1).collect();
    outcome.final_delay = late.iter().sum::<f64>() / late.len().max(1) as f64;
    outcome
}

fn report(name: &str, o: &Outcome) {
    println!(
        "TRACE | {name:<22} | delivered {:>5} | heard {:>5} | skipped {:>4} | concealed {:>4} | breaks {:>3} | delay mean {:>6.1} max {:>6.1} final {:>6.1} ms",
        o.delivered,
        o.heard,
        o.skipped,
        o.concealed,
        o.breaks,
        o.mean_delay,
        o.max_delay,
        o.final_delay
    );
}

const TEN: FrameSize = FrameSize::Ten;

/// One continuous spurt of `ms`.
fn continuous(ms: u64, loud: bool) -> Vec<Sent> {
    speech(TEN, &[(0, ms)], loud)
}

/// Uniform jitter of `low` to `high` ms per packet.
fn jitter(seed: u64, count: usize, low: f64, high: f64) -> Vec<f64> {
    let mut random = Random(seed);
    (0..count)
        .map(|_| low + random.next() * (high - low))
        .collect()
}

#[test]
fn steady_low_jitter_keeps_latency_low() {
    let sent = continuous(10_000, false);
    let jitter = jitter(1, sent.len(), 0., 2.);
    let o = run(TEN, &sent, |i, _| Some(20. + jitter[i]), 35);
    report("steady", &o);
    assert_eq!((o.skipped, o.breaks), (0, 0));
    // Only the end of the stream is concealed.
    assert!(o.concealed <= 4, "{o:?}");
    assert!(o.max_delay <= 45., "{o:?}");
}

#[test]
fn high_latency_with_heavy_jitter_plays_everything() {
    // 150 ms one way and 30 to 80 ms of jitter, so packets reorder too.
    for size in [TEN, FrameSize::Five] {
        let sent = speech(size, &[(0, 10_000)], false);
        let jitter = jitter(2, sent.len(), 30., 80.);
        let o = run(size, &sent, |i, _| Some(150. + jitter[i]), 35);
        report(&format!("rtt 300, jitter, {} ms", size.samples() / 48), &o);
        assert_eq!((o.skipped, o.breaks), (0, 0), "{o:?}");
        assert!(o.max_delay <= 100., "{o:?}");
    }
}

#[test]
fn bursts_after_stalls_are_played_not_skipped() {
    let sent = continuous(10_000, false);
    // Every two seconds the path stalls for 150 ms, then delivers what it
    // held in one clump.
    let o = run(
        TEN,
        &sent,
        |_, at| {
            let phase = at % 2000.;
            Some(if (1000. ..1150.).contains(&phase) {
                100. + 1150. - phase
            } else {
                100.
            })
        },
        35,
    );
    report("150 ms stalls", &o);
    assert_eq!(o.skipped, 0);
    // Only the first stall is heard: playout then holds enough for the next.
    assert_eq!(o.breaks, 1);
    assert!(o.max_delay <= 200., "{o:?}");
}

#[test]
fn reordered_packets_are_used() {
    let sent = continuous(10_000, false);
    // Every tenth packet arrives 25 ms after its successor.
    let o = run(
        TEN,
        &sent,
        |i, _| Some(if i % 10 == 5 { 60. } else { 30. }),
        35,
    );
    report("reordering", &o);
    assert_eq!((o.skipped, o.breaks), (0, 0), "{o:?}");
    assert!(o.max_delay <= 70., "{o:?}");
}

#[test]
fn isolated_loss_is_concealed_without_added_delay() {
    let sent = continuous(10_000, false);
    let mut random = Random(3);
    let lost: Vec<bool> = (0..sent.len()).map(|_| random.next() < 0.05).collect();
    let o = run(TEN, &sent, |i, _| (!lost[i]).then_some(25.), 35);
    report("5% loss", &o);
    let lost = lost.iter().filter(|l| **l).count() as u64;
    assert_eq!(o.skipped, 0);
    assert!(o.concealed <= lost + 4, "{o:?}");
    assert!(o.max_delay <= 45., "{o:?}");
}

#[test]
fn a_long_outage_recovers() {
    let sent = continuous(20_000, false);
    // Two seconds lost outright: playout starts again at the usual delay.
    let lost = run(
        TEN,
        &sent,
        |_, at| (!(3000. ..5000.).contains(&at)).then_some(40.),
        35,
    );
    report("2 s outage, lost", &lost);
    assert_eq!((lost.skipped, lost.breaks), (0, 1), "{lost:?}");
    assert!(lost.max_delay <= 45., "{lost:?}");
    // Two seconds held by the network, then delivered at once: what is
    // later than the ceiling is passed over, the rest plays, and the delay
    // comes down again once the path has been steady for a while.
    let held = run(
        TEN,
        &sent,
        |_, at| {
            Some(if (3000. ..5000.).contains(&at) {
                40. + 5000. - at
            } else {
                40.
            })
        },
        35,
    );
    report("2 s outage, held", &held);
    assert_eq!(held.breaks, 1, "{held:?}");
    assert!(held.skipped <= 175, "{held:?}");
    assert!(held.max_delay <= 310., "{held:?}");
    assert!(held.final_delay <= 60., "{held:?}");
}

#[test]
fn music_without_pauses_recovers_its_delay() {
    let sent = continuous(20_000, true);
    let o = run(
        TEN,
        &sent,
        |_, at| {
            Some(if (1000. ..1200.).contains(&at) {
                30. + 1200. - at
            } else {
                30.
            })
        },
        35,
    );
    report("music, one stall", &o);
    assert_eq!((o.skipped, o.breaks), (0, 1), "{o:?}");
    assert!(o.final_delay <= 60., "{o:?}");
}

#[test]
fn talk_spurts_at_high_latency_play_whole() {
    // Ten spurts of 0.8 s with 0.4 s pauses.
    let spurts: Vec<(u64, u64)> = (0..10).map(|i| (i * 1200, 800)).collect();
    let sent = speech(TEN, &spurts, false);
    let jitter = jitter(4, sent.len(), 30., 80.);
    let o = run(TEN, &sent, |i, _| Some(150. + jitter[i]), 35);
    report("spurts, rtt 300", &o);
    assert_eq!((o.skipped, o.breaks), (0, 0), "{o:?}");
    assert!(o.max_delay <= 100., "{o:?}");
}

#[test]
fn an_older_sender_pausing_its_clock_between_pushes_to_talk_is_heard() {
    // Older clients stop their timestamp clock while the key is up, so a
    // spurt follows on from the last as if no time had passed.
    for pause in [400., 3000.] {
        let mut sent = continuous(6_000, false);
        for s in &mut sent[300..] {
            s.at += pause;
        }
        let mut sent: Vec<Sent> = sent;
        for (i, s) in sent.iter_mut().enumerate() {
            s.spurt = usize::from(i >= 300);
        }
        let o = run(TEN, &sent, |_, _| Some(40.), 35);
        report(&format!("paused clock, {pause} ms"), &o);
        assert_eq!((o.skipped, o.breaks), (0, 0), "{o:?}");
        assert!(o.final_delay <= 60., "{o:?}");
    }
}
