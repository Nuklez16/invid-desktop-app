//! A screen or window's picture on Linux, through the desktop's ScreenCast
//! portal: the desktop asks the person what to share (on Wayland apps may
//! not list other windows themselves), then sends the picture as a PipeWire
//! stream, which a thread here reads, paces to the frame rate, scales and
//! converts like Windows' frames.
//!
//! Only plain pixel formats are offered, without GPU buffer modifiers, so
//! the desktop sends frames in shared memory the CPU can read.
use std::{
    os::fd::OwnedFd,
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use ashpd::desktop::{
    PersistMode, Session,
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use pipewire as pw;
use pw::spa;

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
    quit: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
    portal: Option<(Screencast, Session<Screencast>)>,
}

impl Video {
    /// Asks the desktop what to share, then starts reading it. Returns the size
    /// the first frames will have and what was picked; `Ok(None)` when the
    /// person closed the picker.
    pub async fn start(bounds: (u32, u32), fps: u32, feed: Feed) -> Result<Option<(Self, (u32, u32), Kind)>, String> {
        let failed = |error: ashpd::Error| format!("Your desktop couldn't share the screen ({error}).");
        crate::portal::register_app().await;
        let proxy = Screencast::new().await.map_err(|_| "Your desktop doesn't offer screen sharing to apps (no ScreenCast portal).".to_string())?;
        let session = proxy.create_session(Default::default()).await.map_err(failed)?;
        let cursor = proxy.available_cursor_modes().await.unwrap_or(CursorMode::HIDDEN);
        let options = SelectSourcesOptions::default()
            .set_cursor_mode(if cursor.contains(CursorMode::EMBEDDED) { CursorMode::EMBEDDED } else { CursorMode::HIDDEN })
            .set_sources(SourceType::MONITOR | SourceType::WINDOW)
            .set_multiple(false)
            .set_persist_mode(PersistMode::DoNot);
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
        let (quit, quit_rx) = pw::channel::channel();
        let (ready, started) = std::sync::mpsc::channel();
        let interval = Duration::from_secs(1) / fps;
        let thread = std::thread::Builder::new()
            .name("invid-capture".into())
            .spawn(move || {
                let window = kind == Kind::Window;
                if let Err(error) = read(fd, node, bounds, interval, window, &feed, quit_rx, &ready) {
                    let _ = ready.send(Err(error));
                    feed.end("Screen capture failed.");
                }
            })
            .map_err(|error| error.to_string())?;
        // The stream is set up, or failed to be.
        started.recv_timeout(Duration::from_secs(10)).map_err(|_| "The screen capture didn't start.".to_string())??;
        Ok(Some((Self { quit, thread: Some(thread), portal: Some((proxy, session)) }, fit(source, bounds), kind)))
    }

    pub fn stop(mut self) {
        let _ = self.quit.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // Ending the portal's session takes down the desktop's sharing indicator.
        if let Some((_proxy, session)) = self.portal.take() {
            tauri::async_runtime::spawn(async move {
                let _ = session.close().await;
            });
        }
    }
}

/// The negotiated picture: size and how its pixels are laid out.
#[derive(Default)]
struct Shape {
    width: u32,
    height: u32,
    /// Red and blue swapped from BGRA (RGBx, RGBA).
    swap: bool,
}

#[allow(clippy::too_many_arguments)]
fn read(
    fd: OwnedFd,
    node: u32,
    bounds: (u32, u32),
    interval: Duration,
    window: bool,
    feed: &Feed,
    quit: pw::channel::Receiver<()>,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    pw::init();
    let failed = |error: pw::Error| format!("PipeWire: {error}");
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(failed)?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(failed)?;
    let core = context.connect_fd_rc(fd, None).map_err(failed)?;
    let stream = pw::stream::StreamRc::new(
        core,
        "Invid Desktop screen share",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(failed)?;

    let shape = Arc::new(Mutex::new(Shape::default()));
    let mut converter = Converter::default();
    let mut tight = Vec::new();
    let mut last: Option<Instant> = None;
    let ended = feed.clone();
    let frames = feed.clone();
    let negotiated = shape.clone();
    let quitting = mainloop.clone();
    let _listener = stream
        .add_local_listener_with_user_data(())
        .state_changed(move |_, _, _, now| match now {
            pw::stream::StreamState::Error(_) => ended.end("Screen capture failed."),
            pw::stream::StreamState::Unconnected => {
                ended.end(if window { "The window was closed." } else { "Screen sharing was stopped." })
            }
            _ => {}
        })
        .param_changed(move |_, _, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let mut info = spa::param::video::VideoInfoRaw::default();
            if info.parse(param).is_err() {
                return;
            }
            let size = info.size();
            let swap = matches!(info.format(), spa::param::video::VideoFormat::RGBx | spa::param::video::VideoFormat::RGBA);
            *negotiated.lock().unwrap() = Shape { width: size.width, height: size.height, swap };
        })
        .process(move |stream, _| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            // A frame a little early still counts, as on Windows.
            let now = Instant::now();
            if last.is_some_and(|last| now - last < interval.mul_f32(0.85)) {
                return;
            }
            let shape = shape.lock().unwrap();
            let (width, height) = (shape.width, shape.height);
            let datas = buffer.datas_mut();
            let Some(data) = datas.first_mut() else { return };
            let chunk = data.chunk();
            let (offset, size, stride) = (chunk.offset() as usize, chunk.size() as usize, chunk.stride().max(0) as usize);
            // An empty chunk is a frame where only the cursor moved.
            if width == 0 || height == 0 || size == 0 {
                return;
            }
            let row = width as usize * 4;
            let stride = if stride == 0 { row } else { stride };
            let Some(pixels) = data.data() else { return };
            let Some(pixels) = pixels.get(offset..offset + stride * (height as usize - 1) + row) else { return };
            last = Some(now);
            tight.resize(row * height as usize, 0);
            for (to, from) in tight.chunks_exact_mut(row).zip(pixels.chunks(stride)) {
                to.copy_from_slice(&from[..row]);
                if shape.swap {
                    for pixel in to.chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                    }
                }
            }
            let source = (width, height);
            match converter.video_message(&tight, source, fit(source, bounds)) {
                Ok(message) => {
                    frames.video.send_replace(Some(Arc::new(message)));
                }
                Err(_) => frames.end("Screen capture failed."),
            }
        })
        .register()
        .map_err(failed)?;

    let formats = format_pod().map_err(|error| format!("PipeWire: {error}"))?;
    let mut params = [spa::pod::Pod::from_bytes(&formats).ok_or("PipeWire: no format")?];
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(failed)?;
    let _quit = quit.attach(mainloop.loop_(), move |()| quitting.quit());
    let _ = ready.send(Ok(()));
    mainloop.run();
    let _ = stream.disconnect();
    Ok(())
}

/// The formats asked for: 8-bit BGR or RGB with or without alpha, any size,
/// any rate. No modifiers, so no GPU-only (DMA-BUF) buffers.
fn format_pod() -> Result<Vec<u8>, String> {
    use spa::param::{format::*, video::VideoFormat};
    let object = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle { width: 1920, height: 1080 },
            spa::utils::Rectangle { width: 1, height: 1 },
            spa::utils::Rectangle { width: 8192, height: 8192 }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: 30, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction { num: 240, denom: 1 }
        ),
    );
    Ok(spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(object))
        .map_err(|error| format!("{error:?}"))?
        .0
        .into_inner())
}
