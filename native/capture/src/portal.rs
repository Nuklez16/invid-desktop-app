//! A screen or window's picture on Linux, through the desktop's ScreenCast
//! portal: the desktop asks the person what to share (on Wayland apps may
//! not list other windows themselves), then sends the picture as a PipeWire
//! stream, which a thread here reads, paces to the frame rate, scales and
//! converts like Windows' frames.
//!
//! Only plain pixel formats are offered, without GPU buffer modifiers, so
//! the desktop sends frames in shared memory the CPU can read.
//!
//! PipeWire through its C API (pipewire-sys): the Rust wrapper's libspa
//! doesn't build against Ubuntu 22.04's PipeWire 0.3.48, which the
//! packages are built on so they run on older systems too.
use std::{
    os::fd::OwnedFd,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use ashpd::desktop::{
    PersistMode, Session,
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use libspa_sys as spa;
use pipewire_sys as pw;

use super::convert::{Converter, fit};
use super::feed::Feed;

/// What the person picked in the desktop's picker.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Screen,
    Window,
}

/// A running capture; it ends when stopped, or when the desktop ends it (its
/// own "stop sharing" button, the window closing).
pub struct Video {
    /// The capture thread's main loop while it runs, to quit it.
    running: Arc<Mutex<Option<Running>>>,
    thread: Option<JoinHandle<()>>,
    portal: Option<(Screencast, Session<Screencast>)>,
}

impl Video {
    /// Asks the desktop what to share, then starts reading it. Returns the size
    /// the first frames will have and what was picked; `Ok(None)` when the
    /// person closed the picker.
    pub async fn start(bounds: (u32, u32), fps: u32, feed: Feed) -> Result<Option<(Self, (u32, u32), Kind)>, String> {
        let failed = |error: ashpd::Error| format!("Your desktop couldn't share the screen ({error}).");
        let proxy = match super::portal_connection().await {
            Some(connection) => Screencast::with_connection(connection).await,
            None => Screencast::new().await,
        };
        let proxy = proxy.map_err(|_| "Your desktop doesn't offer screen sharing to apps (no ScreenCast portal).".to_string())?;
        let session = proxy.create_session(Default::default()).await.map_err(failed)?;
        let cursor = proxy.available_cursor_modes().await.unwrap_or(CursorMode::HIDDEN);
        let options = SelectSourcesOptions::default()
            .set_cursor_mode(if cursor.contains(CursorMode::EMBEDDED) { CursorMode::EMBEDDED } else { CursorMode::HIDDEN })
            .set_sources(SourceType::MONITOR | SourceType::WINDOW)
            .set_multiple(false);
        // A headless check (scripts/smoke-kde-wayland.sh) has no one to answer
        // the desktop's picker: it stores the choice beforehand as a restore
        // token. People always get the picker.
        let options = match std::env::var("INVID_SCREENCAST_RESTORE_TOKEN") {
            Ok(token) if !token.is_empty() => options.set_persist_mode(PersistMode::Application).set_restore_token(token.as_str()),
            _ => options.set_persist_mode(PersistMode::DoNot),
        };
        proxy.select_sources(&session, options).await.map_err(failed)?;
        let streams = match proxy.start(&session, None, Default::default()).await.map_err(failed)?.response() {
            Ok(streams) => streams,
            // The person cancelled the desktop's picker.
            Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => {
                let _ = session.close().await;
                return Ok(None);
            }
            Err(error) => return Err(failed(error)),
        };
        let Some(stream) = streams.streams().first().cloned() else {
            let _ = session.close().await;
            return Ok(None);
        };
        let kind = if stream.source_type().is_some_and(|kind| kind.contains(SourceType::WINDOW)) { Kind::Window } else { Kind::Screen };
        let fd = proxy.open_pipe_wire_remote(&session, Default::default()).await.map_err(failed)?;
        let source = stream.size().map_or((1920, 1080), |(w, h)| (w.max(1) as u32, h.max(1) as u32));
        let node = stream.pipe_wire_node_id();
        let running = Arc::new(Mutex::new(None));
        let quit = running.clone();
        let (ready, started) = std::sync::mpsc::channel();
        let interval = Duration::from_secs(1) / fps;
        let seen = Arc::new(Seen::default());
        let (seen_by_thread, seen_by_check, feed_for_check) = (seen.clone(), seen.clone(), feed.clone());
        let thread = std::thread::Builder::new()
            .name("invid-capture".into())
            .spawn(move || {
                let window = kind == Kind::Window;
                let frames = Frames::new(bounds, interval, window, feed.clone(), seen_by_thread.clone());
                if let Err(error) = read(fd, node, frames, &quit, &ready) {
                    let _ = ready.send(Err(error));
                    feed.end("Screen capture failed.");
                }
                super::diagnostics::set_capture(seen_by_thread.summary());
            })
            .map_err(|error| error.to_string())?;
        // The stream is set up, or failed to be.
        started.recv_timeout(Duration::from_secs(10)).map_err(|_| "The screen capture didn't start.".to_string())??;
        // No usable picture soon after the stream started would otherwise
        // be a black share without a word: end it, saying what came.
        let checked = running.clone();
        let _ = std::thread::Builder::new().name("invid-capture-check".into()).spawn(move || {
            let deadline = Instant::now() + NO_PICTURE;
            while Instant::now() < deadline {
                if seen_by_check.used.load(Ordering::Relaxed) > 0 || checked.lock().map_or(true, |r| r.is_none()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let why = seen_by_check.no_picture();
            super::diagnostics::set_capture(format!("{why} {}", seen_by_check.summary()));
            feed_for_check.end(&why);
        });
        Ok(Some((Self { running, thread: Some(thread), portal: Some((proxy, session)) }, fit(source, bounds), kind)))
    }

    pub fn stop(mut self) {
        // Quitting signals the loop's event, which is safe from any thread.
        if let Some(running) = &*self.running.lock().unwrap() {
            unsafe { pw::pw_main_loop_quit(running.0) };
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // Ending the portal's session takes down the desktop's sharing indicator.
        if let Some((_proxy, session)) = self.portal.take() {
            super::spawn(async move {
                let _ = session.close().await;
            });
        }
    }
}

/// How long a share may go without a usable picture after its stream starts.
const NO_PICTURE: Duration = Duration::from_secs(10);

/// The negotiated format, when it isn't one asked for.
const UNREADABLE_FORMAT: &str = "a picture format Invid can't read";

/// What the desktop's stream delivered, counted on the capture thread: for
/// the no-picture check and the diagnostics.
#[derive(Default)]
struct Seen {
    /// Buffers that arrived.
    buffers: AtomicU64,
    /// Frames converted and sent on.
    used: AtomicU64,
    /// Buffers with an empty chunk (only the cursor moved, or nothing).
    empty: AtomicU64,
    /// Buffers in GPU memory (DMA-BUF), which the CPU can't read here.
    gpu: AtomicU64,
    /// Buffers of another kind, or not mapped.
    unreadable: AtomicU64,
    /// Buffers smaller than their picture, or with too short rows.
    bad_layout: AtomicU64,
    /// The negotiated picture, or why there is none.
    format: Mutex<Option<String>>,
    /// The stream's error, as PipeWire gave it.
    error: Mutex<Option<String>>,
}

impl Seen {
    fn count(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    fn get(counter: &AtomicU64) -> u64 {
        counter.load(Ordering::Relaxed)
    }

    /// Why no picture came, in words for the person.
    fn no_picture(&self) -> String {
        let start = "No picture came from your desktop's screen share";
        let format = self.format.lock().ok().and_then(|f| f.clone());
        if let Some(error) = self.error.lock().ok().and_then(|e| e.clone()) {
            return format!("{start}: {error}.");
        }
        match format.as_deref() {
            None => return format!("{start}: it and Invid found no picture format in common."),
            Some(UNREADABLE_FORMAT) => return format!("{start}: it chose {UNREADABLE_FORMAT}."),
            Some(_) => {}
        }
        if Self::get(&self.gpu) > 0 {
            return format!("{start}: it sent GPU buffers (DMA-BUF), which Invid can't read.");
        }
        if Self::get(&self.unreadable) > 0 || Self::get(&self.bad_layout) > 0 {
            return format!("{start}: Invid couldn't read the buffers it sent.");
        }
        if Self::get(&self.buffers) > 0 {
            return format!("{start}: it sent only empty frames.");
        }
        format!("{start}.")
    }

    /// The counts, for the diagnostics.
    fn summary(&self) -> String {
        let format = self.format.lock().ok().and_then(|f| f.clone()).unwrap_or_else(|| "no format".into());
        let error = self.error.lock().ok().and_then(|e| e.clone()).map(|e| format!(", error: {e}")).unwrap_or_default();
        format!(
            "[{format}; buffers {}, used {}, empty {}, GPU {}, unreadable {}, bad layout {}{error}]",
            Self::get(&self.buffers),
            Self::get(&self.used),
            Self::get(&self.empty),
            Self::get(&self.gpu),
            Self::get(&self.unreadable),
            Self::get(&self.bad_layout),
        )
    }
}

/// A running main loop, shared with `stop` until the thread destroys it.
struct Running(*mut pw::pw_main_loop);
// Only pw_main_loop_quit is called on it from elsewhere, which is thread safe.
unsafe impl Send for Running {}

/// What the stream's callbacks work with, on the capture thread.
struct Frames {
    stream: *mut pw::pw_stream,
    shape: Option<Shape>,
    bounds: (u32, u32),
    interval: Duration,
    window: bool,
    feed: Feed,
    converter: Converter,
    tight: Vec<u8>,
    last: Option<Instant>,
    seen: Arc<Seen>,
}

impl Frames {
    fn new(bounds: (u32, u32), interval: Duration, window: bool, feed: Feed, seen: Arc<Seen>) -> Self {
        Self { stream: std::ptr::null_mut(), shape: None, bounds, interval, window, feed, converter: Converter::default(), tight: Vec::new(), last: None, seen }
    }

    fn frame(&mut self, buffer: &spa::spa_buffer) {
        Seen::count(&self.seen.buffers);
        // A frame a little early still counts, as on Windows.
        let now = Instant::now();
        if self.last.is_some_and(|last| now - last < self.interval.mul_f32(0.85)) {
            return;
        }
        let Some(shape) = self.shape else { return };
        if buffer.n_datas == 0 || buffer.datas.is_null() {
            Seen::count(&self.seen.empty);
            return;
        }
        let data = unsafe { &*buffer.datas };
        // Mapped shared memory only (no GPU buffers were offered).
        if data.type_ == spa::SPA_DATA_DmaBuf {
            Seen::count(&self.seen.gpu);
            return;
        }
        if data.data.is_null() || data.chunk.is_null() || !matches!(data.type_, spa::SPA_DATA_MemPtr | spa::SPA_DATA_MemFd) {
            Seen::count(&self.seen.unreadable);
            return;
        }
        let chunk = unsafe { &*data.chunk };
        let (width, height) = (shape.width as usize, shape.height as usize);
        // An empty chunk is a frame where only the cursor moved.
        if width == 0 || height == 0 || chunk.size == 0 {
            Seen::count(&self.seen.empty);
            return;
        }
        let row = width * 4;
        let stride = if chunk.stride > 0 { chunk.stride as usize } else { row };
        let offset = (chunk.offset % data.maxsize.max(1)) as usize;
        let needed = stride * (height - 1) + row;
        if stride < row || offset + needed > data.maxsize as usize {
            Seen::count(&self.seen.bad_layout);
            return;
        }
        let pixels = unsafe { std::slice::from_raw_parts((data.data as *const u8).add(offset), needed) };
        self.last = Some(now);
        self.tight.resize(row * height, 0);
        for (to, from) in self.tight.chunks_exact_mut(row).zip(pixels.chunks(stride)) {
            to.copy_from_slice(&from[..row]);
            if shape.swap {
                for pixel in to.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
            }
        }
        let source = (shape.width, shape.height);
        match self.converter.video_message(&self.tight, source, fit(source, self.bounds)) {
            Ok(message) => {
                Seen::count(&self.seen.used);
                self.feed.video.send_replace(Some(Arc::new(message)));
            }
            Err(_) => self.feed.end("Screen capture failed."),
        }
    }
}

unsafe extern "C" fn state_changed(data: *mut std::ffi::c_void, _old: pw::pw_stream_state, state: pw::pw_stream_state, error: *const std::ffi::c_char) {
    let frames = unsafe { &mut *(data as *mut Frames) };
    match state {
        pw::pw_stream_state_PW_STREAM_STATE_ERROR => {
            // PipeWire's reason ("no more input formats", ...), kept for the
            // person and the diagnostics.
            let why = (!error.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(error) }.to_string_lossy().chars().take(200).collect::<String>());
            if let (Some(why), Ok(mut kept)) = (&why, frames.seen.error.lock()) {
                *kept = Some(why.clone());
            }
            frames.feed.end(&match why {
                Some(why) => format!("Screen capture failed (PipeWire: {why})."),
                None => "Screen capture failed.".into(),
            })
        }
        pw::pw_stream_state_PW_STREAM_STATE_UNCONNECTED => {
            frames.feed.end(if frames.window { "The window was closed." } else { "Screen sharing was stopped." })
        }
        _ => {}
    }
}

unsafe extern "C" fn param_changed(data: *mut std::ffi::c_void, id: u32, param: *const spa::spa_pod) {
    let frames = unsafe { &mut *(data as *mut Frames) };
    if id != spa::SPA_PARAM_Format || param.is_null() {
        return;
    }
    let size = unsafe { (*param).size } as usize + 8;
    let bytes = unsafe { std::slice::from_raw_parts(param as *const u8, size) };
    let shape = parse_format(bytes);
    if let Ok(mut format) = frames.seen.format.lock() {
        *format = Some(match shape {
            Some(shape) => format!("{}x{} {}", shape.width, shape.height, if shape.swap { "RGBx/RGBA" } else { "BGRx/BGRA" }),
            None => UNREADABLE_FORMAT.into(),
        });
    }
    if let Some(shape) = shape {
        frames.shape = Some(shape);
    }
}

unsafe extern "C" fn process(data: *mut std::ffi::c_void) {
    let frames = unsafe { &mut *(data as *mut Frames) };
    let buffer = unsafe { pw::pw_stream_dequeue_buffer(frames.stream) };
    if buffer.is_null() {
        return;
    }
    let spa_buffer = unsafe { (*buffer).buffer };
    if !spa_buffer.is_null() {
        frames.frame(unsafe { &*spa_buffer });
    }
    unsafe { pw::pw_stream_queue_buffer(frames.stream, buffer) };
}

fn read(
    fd: OwnedFd,
    node: u32,
    frames: Frames,
    running: &Mutex<Option<Running>>,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    use std::os::fd::IntoRawFd;
    let failed = |what: &str| format!("PipeWire: couldn't {what}.");
    let mut frames = Box::new(frames);
    let formats = format_pod();
    unsafe {
        pw::pw_init(std::ptr::null_mut(), std::ptr::null_mut());
        let mainloop = pw::pw_main_loop_new(std::ptr::null());
        if mainloop.is_null() {
            return Err(failed("start"));
        }
        let context = pw::pw_context_new(pw::pw_main_loop_get_loop(mainloop), std::ptr::null_mut(), 0);
        if context.is_null() {
            pw::pw_main_loop_destroy(mainloop);
            return Err(failed("start"));
        }
        // PipeWire owns the descriptor from here, and closes it.
        let core = pw::pw_context_connect_fd(context, fd.into_raw_fd(), std::ptr::null_mut(), 0);
        let mut result = Err(failed("connect to the desktop's stream"));
        if !core.is_null() {
            let props = pw::pw_properties_new_string(c"media.type=Video media.category=Capture media.role=Screen".as_ptr());
            let stream = pw::pw_stream_new(core, c"Invid Desktop screen share".as_ptr(), props);
            if !stream.is_null() {
                frames.stream = stream;
                let mut events: pw::pw_stream_events = std::mem::zeroed();
                events.version = pw::PW_VERSION_STREAM_EVENTS;
                events.state_changed = Some(state_changed);
                events.param_changed = Some(param_changed);
                events.process = Some(process);
                let mut hook: spa::spa_hook = std::mem::zeroed();
                pw::pw_stream_add_listener(stream, &mut hook, &events, &mut *frames as *mut Frames as *mut _);
                let mut params = [formats.as_ptr() as *const spa::spa_pod];
                let flags = pw::pw_stream_flags_PW_STREAM_FLAG_AUTOCONNECT | pw::pw_stream_flags_PW_STREAM_FLAG_MAP_BUFFERS;
                if pw::pw_stream_connect(stream, spa::SPA_DIRECTION_INPUT, node, flags, params.as_mut_ptr(), 1) >= 0 {
                    *running.lock().unwrap() = Some(Running(mainloop));
                    let _ = ready.send(Ok(()));
                    pw::pw_main_loop_run(mainloop);
                    *running.lock().unwrap() = None;
                    pw::pw_stream_disconnect(stream);
                    result = Ok(());
                }
                pw::pw_stream_destroy(stream);
            }
            pw::pw_core_disconnect(core);
        }
        *running.lock().unwrap() = None;
        pw::pw_context_destroy(context);
        pw::pw_main_loop_destroy(mainloop);
        result
    }
}

/// The negotiated picture: size and how its pixels are laid out.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Shape {
    width: u32,
    height: u32,
    /// Red and blue swapped from BGRA (RGBx, RGBA).
    swap: bool,
}

/// A SPA pod as bytes: its header (body size, type), then the body, padded
/// to 8 bytes. Pods are host-endian.
fn pod(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len() + 7);
    out.extend((body.len() as u32).to_ne_bytes());
    out.extend(kind.to_ne_bytes());
    out.extend(body);
    out.resize(out.len().next_multiple_of(8), 0);
    out
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_ne_bytes()).collect()
}

/// A choice of `values`, each `size` bytes of type `kind`; the first is the default.
fn choice(choice: u32, kind: u32, size: u32, values: &[u32]) -> Vec<u8> {
    let mut body = words(&[choice, 0, size, kind]);
    body.extend(words(values));
    pod(spa::SPA_TYPE_Choice, &body)
}

/// The formats asked for: 8-bit BGR or RGB with or without alpha, any size,
/// any rate. No modifiers, so no GPU-only (DMA-BUF) buffers.
fn format_pod() -> Vec<u8> {
    let property = |key: u32, value: Vec<u8>| {
        let mut out = words(&[key, 0]);
        out.extend(value);
        out
    };
    let mut body = words(&[spa::SPA_TYPE_OBJECT_Format, spa::SPA_PARAM_EnumFormat]);
    body.extend(property(spa::SPA_FORMAT_mediaType, pod(spa::SPA_TYPE_Id, &words(&[spa::SPA_MEDIA_TYPE_video]))));
    body.extend(property(spa::SPA_FORMAT_mediaSubtype, pod(spa::SPA_TYPE_Id, &words(&[spa::SPA_MEDIA_SUBTYPE_raw]))));
    let formats = [spa::SPA_VIDEO_FORMAT_BGRx, spa::SPA_VIDEO_FORMAT_BGRx, spa::SPA_VIDEO_FORMAT_BGRA, spa::SPA_VIDEO_FORMAT_RGBx, spa::SPA_VIDEO_FORMAT_RGBA];
    body.extend(property(spa::SPA_FORMAT_VIDEO_format, choice(spa::SPA_CHOICE_Enum, spa::SPA_TYPE_Id, 4, &formats)));
    body.extend(property(spa::SPA_FORMAT_VIDEO_size, choice(spa::SPA_CHOICE_Range, spa::SPA_TYPE_Rectangle, 8, &[1920, 1080, 1, 1, 8192, 8192])));
    body.extend(property(spa::SPA_FORMAT_VIDEO_framerate, choice(spa::SPA_CHOICE_Range, spa::SPA_TYPE_Fraction, 8, &[30, 1, 0, 1, 240, 1])));
    pod(spa::SPA_TYPE_Object, &body)
}

/// The size and pixel layout from a negotiated Format pod; None for anything
/// that isn't raw video in one of the formats asked for.
fn parse_format(bytes: &[u8]) -> Option<Shape> {
    let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_ne_bytes(b.try_into().unwrap()));
    let size = word(0)? as usize;
    if word(4)? != spa::SPA_TYPE_Object || bytes.len() < 8 + size || size < 8 {
        return None;
    }
    // A value, or a choice's first value: (type, body offset, body size).
    let value = |at: usize| -> Option<(u32, usize, usize)> {
        let (len, kind) = (word(at)? as usize, word(at + 4)?);
        if kind == spa::SPA_TYPE_Choice {
            let (child_size, child_kind) = (word(at + 16)? as usize, word(at + 20)?);
            return (len >= 16 + child_size).then_some((child_kind, at + 24, child_size));
        }
        Some((kind, at + 8, len))
    };
    let (mut format, mut dimensions, mut raw) = (None, None, false);
    let end = 8 + size;
    let mut at = 16;
    while at + 16 <= end {
        let key = word(at)?;
        let (len, (kind, body, body_size)) = (word(at + 8)? as usize, value(at + 8)?);
        if body + body_size > end {
            return None;
        }
        match key {
            spa::SPA_FORMAT_mediaSubtype if kind == spa::SPA_TYPE_Id => raw = word(body)? == spa::SPA_MEDIA_SUBTYPE_raw,
            spa::SPA_FORMAT_VIDEO_format if kind == spa::SPA_TYPE_Id => format = word(body),
            spa::SPA_FORMAT_VIDEO_size if kind == spa::SPA_TYPE_Rectangle => dimensions = Some((word(body)?, word(body + 4)?)),
            _ => {}
        }
        at += 16 + len.next_multiple_of(8);
    }
    let swap = match format? {
        spa::SPA_VIDEO_FORMAT_BGRx | spa::SPA_VIDEO_FORMAT_BGRA => false,
        spa::SPA_VIDEO_FORMAT_RGBx | spa::SPA_VIDEO_FORMAT_RGBA => true,
        _ => return None,
    };
    let (width, height) = dimensions?;
    (raw && width > 0 && height > 0).then_some(Shape { width, height, swap })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A negotiated format as a desktop sends it: fixed values, no choices.
    fn negotiated(format: u32, width: u32, height: u32) -> Vec<u8> {
        let property = |key: u32, value: Vec<u8>| {
            let mut out = words(&[key, 0]);
            out.extend(value);
            out
        };
        let mut body = words(&[spa::SPA_TYPE_OBJECT_Format, spa::SPA_PARAM_Format]);
        body.extend(property(spa::SPA_FORMAT_mediaType, pod(spa::SPA_TYPE_Id, &words(&[spa::SPA_MEDIA_TYPE_video]))));
        body.extend(property(spa::SPA_FORMAT_mediaSubtype, pod(spa::SPA_TYPE_Id, &words(&[spa::SPA_MEDIA_SUBTYPE_raw]))));
        body.extend(property(spa::SPA_FORMAT_VIDEO_format, pod(spa::SPA_TYPE_Id, &words(&[format]))));
        body.extend(property(spa::SPA_FORMAT_VIDEO_size, pod(spa::SPA_TYPE_Rectangle, &words(&[width, height]))));
        body.extend(property(spa::SPA_FORMAT_VIDEO_framerate, pod(spa::SPA_TYPE_Fraction, &words(&[0, 1]))));
        pod(spa::SPA_TYPE_Object, &body)
    }

    #[test]
    fn reads_the_negotiated_format() {
        assert_eq!(parse_format(&negotiated(spa::SPA_VIDEO_FORMAT_BGRx, 1280, 720)), Some(Shape { width: 1280, height: 720, swap: false }));
        assert_eq!(parse_format(&negotiated(spa::SPA_VIDEO_FORMAT_RGBA, 3840, 2160)), Some(Shape { width: 3840, height: 2160, swap: true }));
        // Not asked for, cut short, or not a format at all.
        assert_eq!(parse_format(&negotiated(spa::SPA_VIDEO_FORMAT_I420, 1280, 720)), None);
        let whole = negotiated(spa::SPA_VIDEO_FORMAT_BGRx, 1280, 720);
        assert_eq!(parse_format(&whole[..whole.len() - 16]), None);
        assert_eq!(parse_format(&pod(spa::SPA_TYPE_Id, &words(&[1]))), None);
    }

    #[test]
    fn a_share_without_a_picture_says_what_came() {
        let seen = Seen::default();
        assert!(seen.no_picture().ends_with("no picture format in common."));
        *seen.format.lock().unwrap() = Some(UNREADABLE_FORMAT.into());
        assert!(seen.no_picture().ends_with("it chose a picture format Invid can't read."));
        *seen.format.lock().unwrap() = Some("1920x1080 BGRx/BGRA".into());
        assert_eq!(seen.no_picture(), "No picture came from your desktop's screen share.");
        Seen::count(&seen.buffers);
        Seen::count(&seen.empty);
        assert!(seen.no_picture().ends_with("it sent only empty frames."));
        Seen::count(&seen.bad_layout);
        assert!(seen.no_picture().ends_with("Invid couldn't read the buffers it sent."));
        Seen::count(&seen.gpu);
        assert!(seen.no_picture().ends_with("it sent GPU buffers (DMA-BUF), which Invid can't read."));
        *seen.error.lock().unwrap() = Some("no more input formats".into());
        assert!(seen.no_picture().ends_with(": no more input formats."));
        assert_eq!(
            seen.summary(),
            "[1920x1080 BGRx/BGRA; buffers 1, used 0, empty 1, GPU 1, unreadable 0, bad layout 1, error: no more input formats]"
        );
    }

    #[test]
    fn asks_for_the_first_format_and_size_by_default() {
        // The request's choices read as their defaults: BGRx, 1920×1080.
        assert_eq!(parse_format(&format_pod()), Some(Shape { width: 1920, height: 1080, swap: false }));
        let request = format_pod();
        assert_eq!(request.len() % 8, 0);
        assert_eq!(u32::from_ne_bytes(request[0..4].try_into().unwrap()) as usize, request.len() - 8);
    }
}
