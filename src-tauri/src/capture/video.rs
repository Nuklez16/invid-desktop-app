//! A screen or window's picture through Windows Graphics Capture.

use std::time::{Duration, Instant};

use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl};
use windows_capture::monitor::Monitor;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings,
    SecondaryWindowSettings, Settings,
};
use windows_capture::window::Window;

use super::convert::{Converter, fit};
use super::feed::Feed;
use super::sources::Target;

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// A running capture; it ends when stopped or when its source goes away.
pub struct Video(CaptureControl<Frames, Failure>);

#[derive(Clone)]
struct Setup {
    feed: Feed,
    bounds: (u32, u32),
    interval: Duration,
    window: bool,
}

/// Receives frames on the capture thread and passes them on to the encoder queue.
struct Frames {
    setup: Setup,
    last: Option<Instant>,
    converter: Converter,
    unpadded: Vec<u8>,
}

impl Video {
    /// Starts capturing and returns the size the first frames will have.
    pub fn start(target: Target, bounds: (u32, u32), fps: u32, feed: Feed) -> Result<(Self, (u32, u32)), String> {
        let failed = |error: &dyn std::fmt::Display| format!("Could not start screen capture: {error}");
        let source = match target {
            Target::Screen(monitor) => {
                let monitor = Monitor::from_raw_hmonitor(monitor.0);
                (monitor.width().map_err(|e| failed(&e))?, monitor.height().map_err(|e| failed(&e))?)
            }
            Target::Window(window) => {
                let window = Window::from_raw_hwnd(window.0);
                let width = window.width().map_err(|e| failed(&e))?;
                let height = window.height().map_err(|e| failed(&e))?;
                (width.max(1) as u32, height.max(1) as u32)
            }
        };
        let interval = Duration::from_secs(1) / fps;
        let setup = Setup { feed, bounds, interval, window: matches!(target, Target::Window(_)) };

        // No yellow border where Windows allows leaving it out (Windows 11);
        // Windows 10 always draws one. If leaving it out is refused, the
        // capture starts again with the border rather than failing.
        let supported = |check: Result<bool, _>| check.unwrap_or(false);
        let border = if supported(GraphicsCaptureApi::is_border_settings_supported()) {
            DrawBorderSettings::WithoutBorder
        } else {
            DrawBorderSettings::Default
        };
        let cursor = if supported(GraphicsCaptureApi::is_cursor_settings_supported()) {
            CursorCaptureSettings::WithCursor
        } else {
            CursorCaptureSettings::Default
        };
        let pacing = if supported(GraphicsCaptureApi::is_minimum_update_interval_supported()) {
            MinimumUpdateIntervalSettings::Custom(interval)
        } else {
            MinimumUpdateIntervalSettings::Default
        };

        let control = match capture(target, cursor, border, pacing, setup.clone()) {
            Err(_) if border != DrawBorderSettings::Default => {
                capture(target, cursor, DrawBorderSettings::Default, pacing, setup)
            }
            started => started,
        }
        .map_err(|error| failed(&error))?;
        Ok((Self(control), fit(source, bounds)))
    }

    pub fn stop(self) {
        let _ = self.0.stop();
    }
}

fn capture(
    target: Target,
    cursor: CursorCaptureSettings,
    border: DrawBorderSettings,
    pacing: MinimumUpdateIntervalSettings,
    setup: Setup,
) -> Result<CaptureControl<Frames, Failure>, String> {
    let started = match target {
        Target::Screen(monitor) => Frames::start_free_threaded(Settings::new(
            Monitor::from_raw_hmonitor(monitor.0),
            cursor,
            border,
            SecondaryWindowSettings::Default,
            pacing,
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            setup,
        )),
        Target::Window(window) => Frames::start_free_threaded(Settings::new(
            Window::from_raw_hwnd(window.0),
            cursor,
            border,
            SecondaryWindowSettings::Default,
            pacing,
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            setup,
        )),
    };
    started.map_err(|error| error.to_string())
}

impl GraphicsCaptureApiHandler for Frames {
    type Flags = Setup;
    type Error = Failure;

    fn new(context: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self {
            setup: context.flags,
            last: None,
            converter: Converter::default(),
            unpadded: Vec::new(),
        })
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, control: InternalCaptureControl) -> Result<(), Self::Error> {
        // Windows sends a frame for every change, up to the display's rate.
        // A frame a little early still counts, or 30 of a 60 Hz display's
        // frames would come out as 20.
        let now = Instant::now();
        if self.last.is_some_and(|last| now - last < self.setup.interval.mul_f32(0.85)) {
            return Ok(());
        }
        self.last = Some(now);
        if let Err(error) = self.send(frame) {
            self.setup.feed.end("Screen capture failed.");
            control.stop();
            return Err(error);
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        self.setup.feed.end(if self.setup.window { "The window was closed." } else { "The screen was disconnected." });
        Ok(())
    }
}

impl Frames {
    fn send(&mut self, frame: &mut Frame) -> Result<(), Failure> {
        let source = (frame.width(), frame.height());
        let size = fit(source, self.setup.bounds);
        // The crate copies the frame to a CPU texture; rows may be padded
        // past the width, which as_nopadding_buffer strips.
        let buffer = frame.buffer()?;
        let pixels = buffer.as_nopadding_buffer(&mut self.unpadded);
        let message = self.converter.video_message(pixels, source, size)?;
        self.setup.feed.video.send_replace(Some(std::sync::Arc::new(message)));
        Ok(())
    }
}
