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
    /// Of those, frames rebuilt from the next packet's in-band FEC.
    fec: u64,
    /// Lost frames played whole from a RED copy (not concealed).
    red: u64,
    /// Frames heard more than once: must never happen.
    twice: usize,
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
    let mut heard = std::collections::HashSet::new();
    let mut delays = Vec::new();
    let mut gap = false;
    let mut t = 3.;
    while t < end {
        while let Some(&(arrival, i)) = pending.peek()
            && arrival <= t
        {
            let s = &sent[i];
            // As the mixer does for a device that declared `voice.red`.
            playout.receive(s.seq, s.stamp, &s.packet, at(arrival), true);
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
            let samples = size.samples() as u32;
            for merged in 0..=dropped as u32 {
                if !heard.insert(stamp.wrapping_sub(merged * samples)) {
                    outcome.twice += 1;
                }
            }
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
    outcome.concealed = playout.concealed;
    outcome.fec = playout.fec_recovered;
    outcome.red = playout.red_recovered;
    // Frames heard from RED copies were never delivered themselves.
    outcome.skipped = outcome.delivered + outcome.red as usize - outcome.heard;
    outcome.mean_delay = delays.iter().map(|d| d.1).sum::<f64>() / delays.len().max(1) as f64;
    outcome.max_delay = delays.iter().map(|d| d.1).fold(0., f64::max);
    let tail = delays.last().map_or(0., |d| d.0) - 2000.;
    let late: Vec<f64> = delays.iter().filter(|d| d.0 >= tail).map(|d| d.1).collect();
    outcome.final_delay = late.iter().sum::<f64>() / late.len().max(1) as f64;
    outcome
}

fn report(name: &str, o: &Outcome) {
    println!(
        "TRACE | {name:<22} | delivered {:>5} | heard {:>5} | skipped {:>4} | concealed {:>4} (fec {:>3}) | red {:>4} | breaks {:>3} | delay mean {:>6.1} max {:>6.1} final {:>6.1} ms",
        o.delivered,
        o.heard,
        o.skipped,
        o.concealed,
        o.fec,
        o.red,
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

// Loss with protection: the sender as before this release (FEC told of the
// measured loss, and only 10 ms packets can carry it) against now (also the
// bitrate ladder and RED from 8 % smoothed loss), over the same network.

/// How the sender protects its packets.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Policy {
    /// Before this release: in-band FEC told of the measured loss.
    Before,
    /// This release: FEC, the bitrate ladder and RED, everyone capable.
    After,
    /// RED on every packet from the start.
    RedAlways,
}

/// The grant the traces' senders have.
const GRANT: u32 = 48_000;

/// Continuous speech of `ms`, sent as `policy` would over a path that loses
/// the packets marked in `lost`. The sender learns each second's loss a
/// second later, as QUIC reports it, and smooths it as the engine does.
fn protected(size: FrameSize, ms: u64, lost: &[bool], policy: Policy) -> Vec<Sent> {
    use crate::protection::{Protection, frame_bytes, red_bitrate, red_pack};
    let samples = size.samples() as u64;
    let frame_ms = (samples / 48) as u32;
    let per_second = (1000 / frame_ms) as usize;
    let mut encoder = VoiceEncoder::new(size, GRANT).unwrap();
    let mut protection = Protection::default();
    protection.set_grant(GRANT, frame_ms);
    protection.allow_red(true);
    let mut loss = 0.;
    let mut previous: Option<Vec<u8>> = None;
    let mut sent = Vec::new();
    for frame in 0..ms / u64::from(frame_ms) {
        let i = frame as usize;
        if i > 0 && i % per_second == 0 {
            let second = &lost[i - per_second..i];
            let measured = second.iter().filter(|l| **l).count() as f64 * 100. / per_second as f64;
            loss = crate::session::smoothed_loss(loss, measured);
            encoder.loss(loss.round() as i32);
            if policy == Policy::After {
                protection.second(loss, false);
                encoder.bitrate(protection.bitrate()).unwrap();
            }
        }
        let budget = match policy {
            Policy::Before => None,
            Policy::After => protection.red_budget(),
            Policy::RedAlways => {
                encoder
                    .bitrate(red_bitrate(GRANT, frame_ms).unwrap())
                    .unwrap();
                Some(frame_bytes(GRANT, frame_ms))
            }
        };
        let loud = frame * u64::from(frame_ms) % 300 < 250;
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
        let current = out[..n].to_vec();
        // No Opus packet of ours begins like a RED payload.
        assert_ne!(current[0], crate::protection::RED_MAGIC[0]);
        let packet = match (&previous, budget) {
            (Some(previous), Some(budget))
                if crate::protection::RED_HEADER + previous.len() + n <= budget =>
            {
                red_pack(previous, &current).unwrap()
            }
            _ => current.clone(),
        };
        // Every datagram fits the relay's bound: one frame of the grant.
        assert!(
            packet.len() <= frame_bytes(GRANT, frame_ms),
            "{}",
            packet.len()
        );
        previous = budget.map(|_| current);
        sent.push(Sent {
            seq: frame,
            stamp: (frame * samples) as u32,
            at: (frame * u64::from(frame_ms)) as f64,
            spurt: 0,
            packet,
        });
    }
    sent
}

/// Independent loss of `percent` per packet.
fn random_loss(seed: u64, count: usize, percent: f64) -> Vec<bool> {
    let mut random = Random(seed);
    (0..count).map(|_| random.next() * 100. < percent).collect()
}

/// Bursty loss (Gilbert-Elliott): every packet in the bad state is lost,
/// bursts last `burst` packets on average, and `percent` are lost overall.
fn bursty_loss(seed: u64, count: usize, percent: f64, burst: f64) -> Vec<bool> {
    let mut random = Random(seed);
    let leave = 1. / burst;
    let enter = leave * percent / (100. - percent);
    let mut bad = false;
    (0..count)
        .map(|_| {
            bad = random.next() < if bad { 1. - leave } else { enter };
            bad
        })
        .collect()
}

/// Lost packets with both neighbours delivered.
fn single_losses(lost: &[bool]) -> usize {
    (1..lost.len().saturating_sub(1))
        .filter(|&i| lost[i] && !lost[i - 1] && !lost[i + 1])
        .count()
}

/// The same network under each policy: 25 ms one way with up to 2 ms jitter.
fn compare(name: &str, size: FrameSize, lost: &[bool]) -> (Outcome, Outcome) {
    let ms = 20_000;
    let jitter = jitter(7, lost.len(), 0., 2.);
    let outcomes: Vec<Outcome> = [Policy::Before, Policy::After]
        .into_iter()
        .map(|policy| {
            let sent = protected(size, ms, lost, policy);
            let o = run(
                size,
                &sent,
                |i, _| (!lost[i]).then_some(25. + jitter[i]),
                35,
            );
            report(&format!("{name}, {policy:?}"), &o);
            assert_eq!(o.twice, 0, "{o:?}");
            assert_eq!(o.skipped, 0, "{o:?}");
            o
        })
        .collect();
    let [before, after] = <[Outcome; 2]>::try_from(outcomes).unwrap();
    let frame_ms = size.samples() as f64 / 48.;
    let total = lost.iter().filter(|l| **l).count();
    println!(
        "LOSS | {name:<26} | lost {total:>4} | concealed ms before {:>6.0} (plc {:>6.0}) after {:>6.0} (plc {:>6.0}) | red {:>4} fec {:>3}->{:>3}",
        before.concealed as f64 * frame_ms,
        (before.concealed - before.fec) as f64 * frame_ms,
        after.concealed as f64 * frame_ms,
        (after.concealed - after.fec) as f64 * frame_ms,
        after.red,
        before.fec,
        after.fec,
    );
    (before, after)
}

fn frames(size: FrameSize) -> usize {
    20_000 * 48 / size.samples()
}

#[test]
fn random_loss_conceals_less_with_protection() {
    for size in [TEN, FrameSize::Five] {
        for (seed, percent) in [(11, 5.), (12, 15.)] {
            let lost = random_loss(seed, frames(size), percent);
            let name = format!("{percent}% random, {} ms", size.samples() / 48);
            let (before, after) = compare(&name, size, &lost);
            if before.concealed > 0 && after.red > 0 {
                assert!(
                    after.concealed * 10 < before.concealed * 6,
                    "{before:?} {after:?}"
                );
            } else {
                // Steady 5 % on 5 ms packets: smoothed loss stays below 8 %,
                // so no RED, and CELT packets carry no FEC. As before.
                assert!(
                    (size.samples(), percent) == (240, 5.),
                    "{before:?} {after:?}"
                );
                assert_eq!(after.concealed, before.concealed);
            }
        }
    }
}

#[test]
fn bursty_loss_conceals_less_with_protection() {
    for size in [TEN, FrameSize::Five] {
        for (seed, percent) in [(13, 5.), (14, 15.)] {
            let lost = bursty_loss(seed, frames(size), percent, 2.5);
            let name = format!("{percent}% bursty, {} ms", size.samples() / 48);
            let (before, after) = compare(&name, size, &lost);
            // RED repairs the last frame of each burst, FEC (10 ms) some more.
            assert!(after.concealed < before.concealed, "{before:?} {after:?}");
        }
    }
}

#[test]
fn red_recovers_every_single_loss_and_plays_nothing_twice() {
    for size in [TEN, FrameSize::Five] {
        let lost = random_loss(15, frames(size), 15.);
        let sent = protected(size, 20_000, &lost, Policy::RedAlways);
        let jitter = jitter(8, lost.len(), 0., 2.);
        let o = run(
            size,
            &sent,
            |i, _| (!lost[i]).then_some(25. + jitter[i]),
            35,
        );
        report(&format!("RED always, {} ms", size.samples() / 48), &o);
        let singles = single_losses(&lost) as u64;
        assert_eq!(o.twice, 0, "{o:?}");
        assert_eq!(o.skipped, 0, "{o:?}");
        // Every lost packet whose successor came was played from its copy.
        let repairable = (0..lost.len() - 1)
            .filter(|&i| lost[i] && !lost[i + 1])
            .count() as u64;
        assert!(o.red >= singles, "{o:?} singles {singles}");
        assert_eq!(o.red, repairable, "{o:?}");
        // Only losses with a lost successor are concealed (and the end).
        let total = lost.iter().filter(|l| **l).count() as u64;
        assert!(o.concealed <= total - repairable + 4, "{o:?}");
    }
}

#[test]
fn red_copies_of_packets_that_came_are_ignored() {
    // Nothing lost, but every other packet is late by 5 ms, so copies often
    // arrive before the packets themselves: each frame still plays once,
    // from the packet, never a second time from its copy.
    let lost = vec![false; frames(TEN)];
    let sent = protected(TEN, 20_000, &lost, Policy::RedAlways);
    let o = run(
        TEN,
        &sent,
        |i, _| Some(if i % 2 == 0 { 30. } else { 25. }),
        35,
    );
    report("RED, reordered", &o);
    assert_eq!((o.twice, o.skipped, o.breaks), (0, 0, 0), "{o:?}");
    assert!(o.concealed <= 4, "{o:?}");
}

// A screen share's sound and picture on a bad link. The picture waits for
// the sound's playout clock, at most 120 ms after a frame arrives
// (`Shares::expire`); the sound waits at most its ceiling. Offsets are the
// picture's time less the sound's at the moment a frame is shown: positive
// when the picture leads.

/// Offsets in ms of every frame shown while sound was playing, how many
/// sound frames were concealed, and how many frames came too late to match.
fn share_sync(ceiling: Duration, loss: f64, stall: bool, seed: u64) -> (Vec<f64>, u64, usize) {
    let seconds = 20;
    let mut playout = Playout::new(TEN, true).unwrap();
    playout.set_ceiling(ceiling);
    let mut encoder = VoiceEncoder::with_channels(TEN, 128_000, true).unwrap();
    let mut random = Random(seed);
    // Sent at `at` ms; delivered with 40 ms of path, 30 to 80 ms of jitter
    // and, with `stall`, 200 ms held every two seconds.
    let mut delay = |at: f64| -> Option<f64> {
        let lose = random.next() * 100. < loss;
        let jitter = 30. + random.next() * 50.;
        let phase = at % 2000.;
        let held = if stall && (1000. ..1200.).contains(&phase) {
            1200. - phase
        } else {
            0.
        };
        (!lose).then_some(40. + jitter + held)
    };
    // (arrival ms, kind, index): kind 0 sound, 1 picture.
    let mut arrivals = Vec::new();
    let mut packets = Vec::new();
    for k in 0..seconds * 100u64 {
        let pcm: Vec<f32> = (0..960)
            .map(|i| ((k * 480 + i / 2) as f32 * 0.05).sin() * 0.3)
            .collect();
        let mut out = [0; 512];
        let n = encoder.encode(&pcm, &mut out).unwrap();
        packets.push(out[..n].to_vec());
        let at = k as f64 * 10.;
        if let Some(d) = delay(at) {
            arrivals.push((at + d, 0, k));
        }
    }
    // 30 frames a second, each a few datagrams: lost if any is.
    for j in 0..seconds * 30u64 {
        let at = j as f64 * 1000. / 30.;
        let parts: Vec<Option<f64>> = (0..3).map(|_| delay(at)).collect();
        if parts.iter().all(Option::is_some) {
            let last = parts.into_iter().flatten().fold(0., f64::max);
            arrivals.push((at + last, 1, j));
        }
    }
    arrivals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let start = Instant::now();
    let at = |ms: f64| start + Duration::from_secs_f64(ms / 1000.);
    let mut pending = std::collections::BTreeMap::<u64, f64>::new();
    let mut offsets = Vec::new();
    let mut stale = 0;
    let mut next = arrivals.into_iter().peekable();
    let mut out = [0.; 960];
    let mut t = 0.;
    while t < (seconds * 1000 + 1000) as f64 {
        while let Some(&(arrival, kind, index)) = next.peek()
            && arrival <= t
        {
            if kind == 0 {
                playout.push(
                    index,
                    (index * 480) as u32,
                    packets[index as usize].clone(),
                    at(arrival),
                );
            } else {
                pending.insert(index, arrival);
                while pending.len() > 6 {
                    pending.pop_first();
                }
            }
            next.next();
        }
        // The mixer pulls share sound 10 ms at a time.
        if (t as u64).is_multiple_of(10) {
            let _ = playout.pull(at(t), &mut out);
        }
        // Shares::expire, every 5 ms tick.
        let now = at(t);
        let timing = playout.played.and_then(|(stamp, played)| {
            let elapsed = now.saturating_duration_since(played);
            (elapsed <= Duration::from_millis(150)).then_some((stamp, elapsed))
        });
        while let Some((&index, &arrival)) = pending.first_key_value() {
            let age = t - arrival;
            let stamp90 = (index * 3000) as u32;
            let wait = timing
                .and_then(|(stamp, elapsed)| {
                    let audio90 = (u64::from(stamp) * 90 / 48) as u32;
                    let delta = stamp90.wrapping_sub(audio90) as i32;
                    (delta.unsigned_abs() < 45000)
                        .then_some(i64::from(delta) > elapsed.as_micros() as i64 * 90 / 1000)
                })
                .unwrap_or(age < 25.);
            if wait && age < 120. {
                break;
            }
            pending.pop_first();
            // Against the sound coming out now: a frame decoded within the
            // last 10 ms. While sound is concealed there is none to match.
            if let Some((stamp, elapsed)) = timing.filter(|t| t.1 < Duration::from_millis(10)) {
                let sound = f64::from(stamp) / 48. + elapsed.as_secs_f64() * 1000.;
                let frame = index as f64 * 1000. / 30.;
                // A frame that took longer to come than the sound is now
                // delayed (held in a stall) can only be late: not drift.
                if arrival - frame > t - sound + 5. {
                    stale += 1;
                } else {
                    offsets.push(frame - sound);
                }
            }
        }
        t += 5.;
    }
    (offsets, playout.concealed, stale)
}

fn sync_report(name: &str, (offsets, concealed, stale): &(Vec<f64>, u64, usize)) -> f64 {
    let worst = offsets.iter().map(|o| o.abs()).fold(0., f64::max);
    let mut sorted: Vec<f64> = offsets.iter().map(|o| o.abs()).collect();
    sorted.sort_by(f64::total_cmp);
    let p99 = sorted.get(sorted.len() * 99 / 100).copied().unwrap_or(0.);
    let mean = offsets.iter().sum::<f64>() / offsets.len().max(1) as f64;
    println!(
        "SYNC | {name:<30} | frames {:>4} (stale {stale:>3}) | offset mean {mean:>6.1} p99 {p99:>6.1} worst {worst:>6.1} ms | sound concealed {concealed:>4}",
        offsets.len()
    );
    worst
}

#[test]
fn share_sound_and_picture_stay_in_step_under_loss_and_jitter() {
    for (loss, seed) in [(5., 21), (15., 22)] {
        let sync = share_sync(super::SHARE_CEILING, loss, false, seed);
        let worst = sync_report(&format!("{loss}% loss, 30-80 ms jitter"), &sync);
        assert!(sync.0.len() > 250, "{}", sync.0.len());
        assert_eq!(sync.2, 0);
        assert!(worst <= 40., "{worst}");
    }
}

#[test]
fn share_sound_no_longer_drifts_behind_after_stalls() {
    // 200 ms stalls every two seconds deepen the sound's playout. Up to the
    // old 300 ms ceiling it fell behind a picture that waits 120 ms at most.
    for loss in [5., 15.] {
        let sync = share_sync(super::CEILING, loss, true, 23);
        let before = sync_report(&format!("{loss}%, stalls, 300 ms ceiling"), &sync);
        let sync = share_sync(super::SHARE_CEILING, loss, true, 23);
        let after = sync_report(&format!("{loss}%, stalls, 130 ms ceiling"), &sync);
        assert!(sync.0.len() > 250, "{}", sync.0.len());
        assert!(before > 80., "{before}");
        assert!(after <= 40., "{after}");
    }
}
