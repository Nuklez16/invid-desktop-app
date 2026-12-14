//! A share's sound on Linux: the sound of one app the person picks, from the
//! apps playing sound now. Windows shares a window's own app, or everything
//! but Invid; Linux can't tell which app owns a shared window, and sharing
//! everything would send the call back to everyone in it.
//!
//! Each of the app's playback streams is recorded on its own through
//! PulseAudio's per-stream monitor (which PipeWire also serves), and the
//! streams are mixed into the 10 ms stereo packets Windows sends.
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use libpulse_binding::{
    callbacks::ListResult,
    context::{Context, FlagSet, State},
    def::BufferAttr,
    mainloop::standard::{IterateResult, Mainloop},
    sample::{Format, Spec},
    stream::{FlagSet as StreamFlagSet, PeekResult, Stream},
};
use serde::Serialize;
use tokio::sync::mpsc;

use super::feed::{audio_message, sound_ended_message};

/// 10 ms of 48 kHz stereo.
const PACKET: usize = 960;

/// An app playing sound, as the share menu lists it.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct App {
    /// What picks it: the app's program, or its name.
    pub id: String,
    pub name: String,
}

struct Playback {
    /// The sink input (playback stream) and the sink it plays to.
    input: u32,
    sink: u32,
    app: App,
}

fn connect(mainloop: &mut Mainloop) -> Result<Context, String> {
    let mut context = Context::new(mainloop, "Invid Desktop").ok_or("no sound server")?;
    context.connect(None, FlagSet::NOAUTOSPAWN, None).map_err(|error| format!("{error}"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let IterateResult::Quit(_) | IterateResult::Err(_) = mainloop.iterate(false) {
            return Err("the sound server's connection failed".into());
        }
        match context.get_state() {
            State::Ready => return Ok(context),
            State::Failed | State::Terminated => return Err("no sound server".into()),
            _ if Instant::now() > deadline => return Err("the sound server did not answer".into()),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// Runs the main loop until `done` says so, five seconds at most.
fn until(mainloop: &mut Mainloop, done: impl Fn() -> bool) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        if let IterateResult::Quit(_) | IterateResult::Err(_) = mainloop.iterate(false) {
            return Err("the sound server's connection failed".into());
        }
        if Instant::now() > deadline {
            return Err("the sound server did not answer".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

fn playbacks(mainloop: &mut Mainloop, context: &Context) -> Result<Vec<Playback>, String> {
    let found = Rc::new(RefCell::new(Vec::new()));
    let done = Rc::new(RefCell::new(false));
    let (list, finished) = (found.clone(), done.clone());
    let own = std::process::id().to_string();
    context.introspect().get_sink_input_info_list(move |result| match result {
        ListResult::Item(input) => {
            let props = &input.proplist;
            // Not Invid's own sound: that is the call.
            if props.get_str("application.process.id").as_deref() == Some(own.as_str()) {
                return;
            }
            let name = props.get_str("application.name").or_else(|| input.name.as_deref().map(str::to_owned));
            let Some(name) = name.filter(|name| !name.is_empty()) else { return };
            let id = props.get_str("application.process.binary").filter(|binary| !binary.is_empty()).unwrap_or_else(|| name.clone());
            list.borrow_mut().push(Playback { input: input.index, sink: input.sink, app: App { id, name } });
        }
        ListResult::End | ListResult::Error => *finished.borrow_mut() = true,
    });
    until(mainloop, || *done.borrow())?;
    Ok(found.take())
}

/// The apps playing sound now, each once, Invid left out.
pub fn apps() -> Result<Vec<App>, String> {
    let mut mainloop = Mainloop::new().ok_or("no sound server")?;
    let context = connect(&mut mainloop)?;
    let mut apps: Vec<App> = playbacks(&mut mainloop, &context)?.into_iter().map(|playback| playback.app).collect();
    apps.sort();
    apps.dedup_by(|a, b| a.id == b.id);
    Ok(apps)
}

/// The running capture of an app's sound.
pub struct Audio {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Audio {
    /// Starts recording app `id`'s sound into `sound`. `None` when the app
    /// plays nothing now, or recording can't start: the share goes on
    /// without sound, as on Windows.
    pub fn start(id: &str, sound: mpsc::Sender<Vec<u8>>) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, started) = std::sync::mpsc::channel();
        let (id, stopping) = (id.to_owned(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("invid-share-sound".into())
            .spawn(move || {
                if record(&id, &sound, &stopping, &ready).is_err() {
                    let _ = ready.send(false);
                }
                let _ = sound.try_send(sound_ended_message());
            })
            .ok()?;
        if started.recv_timeout(Duration::from_secs(6)).unwrap_or(false) {
            Some(Self { stop, thread: Some(thread) })
        } else {
            stop.store(true, Ordering::Relaxed);
            None
        }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// How far the stream furthest ahead may lead before streams with less are
/// taken as quiet (paused, or ending) and filled with silence: 50 ms.
const LEAD: usize = PACKET * 5;

/// Mixes the next 10 ms of every stream into `mixed`, once every stream has
/// it, or once one stream is `LEAD` ahead. Each packet takes 10 ms from every
/// stream, so two streams playing at once keep real time rather than each
/// making packets of its own. False when there is nothing to send yet.
fn mix(buffers: &mut [&mut Vec<f32>], mixed: &mut [f32]) -> bool {
    let most = buffers.iter().map(|buffer| buffer.len()).max().unwrap_or(0);
    let least = buffers.iter().map(|buffer| buffer.len()).min().unwrap_or(0);
    if most < PACKET || (least < PACKET && most < LEAD) {
        return false;
    }
    mixed.fill(0.);
    for buffer in buffers.iter_mut() {
        let take = buffer.len().min(PACKET);
        for (sum, sample) in mixed.iter_mut().zip(buffer.drain(..take)) {
            *sum += sample;
        }
    }
    true
}

/// One of the app's playback streams being recorded.
struct Recording {
    input: u32,
    stream: Stream,
    samples: Vec<f32>,
}

/// Starts recording the app's playback streams not yet recorded, and drops
/// the ones that ended. Apps open new streams as they go (a new track, a new
/// video, another browser tab), so this runs again every second.
fn follow(mainloop: &mut Mainloop, context: &mut Context, id: &str, recordings: &mut Vec<Recording>) -> Result<(), String> {
    use libpulse_binding::stream::State as StreamState;
    recordings.retain(|recording| !matches!(recording.stream.get_state(), StreamState::Failed | StreamState::Terminated));
    let new: Vec<Playback> = playbacks(mainloop, context)?
        .into_iter()
        .filter(|playback| playback.app.id == id && !recordings.iter().any(|recording| recording.input == playback.input))
        .collect();
    // Each sink's monitor, by sink.
    let monitors = Rc::new(RefCell::new(BTreeMap::new()));
    let pending = Rc::new(RefCell::new(0usize));
    for sink in new.iter().map(|playback| playback.sink).collect::<std::collections::BTreeSet<_>>() {
        *pending.borrow_mut() += 1;
        let (monitors, pending) = (monitors.clone(), pending.clone());
        context.introspect().get_sink_info_by_index(sink, move |result| match result {
            ListResult::Item(info) => {
                if let Some(name) = &info.monitor_source_name {
                    monitors.borrow_mut().insert(sink, name.to_string());
                }
            }
            ListResult::End | ListResult::Error => *pending.borrow_mut() -= 1,
        });
    }
    until(mainloop, || *pending.borrow() == 0)?;
    let spec = Spec { format: Format::F32le, rate: 48000, channels: 2 };
    // Ask for 10 ms at a time.
    let attr = BufferAttr { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: (PACKET * 4) as u32 };
    for playback in &new {
        let Some(monitor) = monitors.borrow().get(&playback.sink).cloned() else { continue };
        let Some(mut stream) = Stream::new(context, "Invid Desktop screen share sound", &spec, None) else { continue };
        if stream.set_monitor_stream(playback.input).is_err() {
            continue;
        }
        if stream.connect_record(Some(&monitor), Some(&attr), StreamFlagSet::ADJUST_LATENCY | StreamFlagSet::DONT_MOVE).is_ok() {
            recordings.push(Recording { input: playback.input, stream, samples: Vec::new() });
        }
    }
    Ok(())
}

fn record(id: &str, sound: &mpsc::Sender<Vec<u8>>, stop: &AtomicBool, ready: &std::sync::mpsc::Sender<bool>) -> Result<(), String> {
    let mut mainloop = Mainloop::new().ok_or("no sound server")?;
    let mut context = connect(&mut mainloop)?;
    let mut recordings = Vec::new();
    follow(&mut mainloop, &mut context, id, &mut recordings)?;
    if recordings.is_empty() {
        return Err("that app plays no sound now".into());
    }
    let _ = ready.send(true);
    let mut followed = Instant::now();
    let mut mixed = vec![0f32; PACKET];
    while !stop.load(Ordering::Relaxed) && !sound.is_closed() {
        if let IterateResult::Quit(_) | IterateResult::Err(_) = mainloop.iterate(false) {
            return Err("the sound server's connection failed".into());
        }
        if followed.elapsed() >= Duration::from_secs(1) {
            followed = Instant::now();
            follow(&mut mainloop, &mut context, id, &mut recordings)?;
        }
        for Recording { stream, samples, .. } in &mut recordings {
            loop {
                match stream.peek() {
                    Ok(PeekResult::Data(bytes)) => {
                        samples.extend(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
                        let _ = stream.discard();
                    }
                    Ok(PeekResult::Hole(_)) => {
                        let _ = stream.discard();
                    }
                    Ok(PeekResult::Empty) | Err(_) => break,
                }
            }
            // Never more than 200 ms behind.
            let excess = samples.len().saturating_sub(PACKET * 20);
            samples.drain(..excess);
        }
        let mut buffers: Vec<&mut Vec<f32>> = recordings.iter_mut().map(|recording| &mut recording.samples).collect();
        while mix(&mut buffers, &mut mixed) {
            let bytes: Vec<u8> = mixed.iter().flat_map(|sample| sample.clamp(-1., 1.).to_le_bytes()).collect();
            let _ = sound.try_send(audio_message(48000, 2, &bytes));
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    for mut recording in recordings {
        let _ = recording.stream.disconnect();
    }
    context.disconnect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packets(buffers: &mut [Vec<f32>]) -> Vec<Vec<f32>> {
        let mut mixed = vec![0f32; PACKET];
        let mut out = Vec::new();
        let mut refs: Vec<&mut Vec<f32>> = buffers.iter_mut().collect();
        while mix(&mut refs, &mut mixed) {
            out.push(mixed.clone());
        }
        out
    }

    #[test]
    fn two_streams_keep_real_time() {
        // 30 ms from each of two streams playing at once: 3 packets, not 6.
        let mut buffers = [vec![0.25; PACKET * 3], vec![0.5; PACKET * 3]];
        let mixed = packets(&mut buffers);
        assert_eq!(mixed.len(), 3);
        assert!(mixed.iter().flatten().all(|&sample| sample == 0.75));
    }

    #[test]
    fn waits_for_a_stream_behind_then_fills_a_quiet_one_with_silence() {
        // One stream has 20 ms, the other none yet: wait.
        let mut buffers = [vec![0.5; PACKET * 2], Vec::new()];
        assert!(packets(&mut buffers).is_empty());
        assert_eq!(buffers[0].len(), PACKET * 2);
        // 50 ms ahead: the quiet stream adds what it has, then silence, and
        // the sound goes on 10 ms at a time, 40 ms behind, in real time.
        let mut buffers = [vec![0.5; LEAD], vec![0.25; PACKET / 2]];
        let mixed = packets(&mut buffers);
        assert_eq!(mixed.len(), 1);
        assert_eq!((mixed[0][0], mixed[0][PACKET - 1]), (0.75, 0.5));
        assert_eq!((buffers[0].len(), buffers[1].len()), (LEAD - PACKET, 0));
        buffers[0].extend([0.5; PACKET]);
        assert_eq!(packets(&mut buffers).len(), 1);
    }

    #[test]
    fn one_stream_sends_each_packet_as_it_comes() {
        let mut buffers = [vec![0.5; PACKET * 2 + 10]];
        assert_eq!(packets(&mut buffers).len(), 2);
        assert_eq!(buffers[0].len(), 10);
    }
}
