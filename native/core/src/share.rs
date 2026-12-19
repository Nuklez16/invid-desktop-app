//! Screen sharing in voice: what the person may do and sees, and the running
//! share. The engine does all media work, as it did for the WebView app:
//! capture (capture.rs) goes through its encoder into the session's capture
//! queue, where it seals each frame with SFrame keys from the voice group
//! and drops frames the grant does not allow. Watching asks the engine for a
//! viewer, which decodes authenticated frames and hands pictures to the
//! window's presenter. Nothing here touches a key or sends a frame itself.
use std::path::PathBuf;
use tokio::sync::{mpsc, watch};

#[cfg(feature = "test-source")]
pub use invid_capture::TEST_SOURCE;
pub use invid_capture::{Kind, Source, Sources};
/// The window's side of watching on Linux: the engine's viewers decode
/// on their own threads and hand BGRA pictures to the installed presenter.
#[cfg(target_os = "linux")]
pub use invid_engine::video::{Presenter, Surface, set_presenter};
#[cfg(windows)]
pub use invid_engine::video::set_frame_sink;

/// How to share, as the WebView app's share popover offered it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// A screen or window from the listing; `None` where the desktop picks.
    pub source: Option<String>,
    /// Linux: the app whose sound goes with the share.
    pub sound_from: Option<String>,
    /// 720 or 1080: the share is scaled to fit 16:9 of it.
    pub height: u32,
    /// 15, 30 or 60.
    pub fps: u32,
    /// Whether to send sound (Windows: the window's app, or the screen's).
    pub audio: bool,
}
impl Default for Choice {
    fn default() -> Self {
        Self {
            source: None,
            sound_from: None,
            height: 1080,
            fps: 30,
            audio: true,
        }
    }
}
impl Choice {
    /// The largest frame, or `None` for settings the app never offers.
    fn bounds(&self) -> Option<(u32, u32)> {
        matches!(self.height, 720 | 1080)
            .then(|| ((self.height * 16).div_ceil(9), self.height))
            .filter(|_| matches!(self.fps, 15 | 30 | 60))
    }
    /// The most it is encoded at: 4 Mbps for 1080p at 30, as always.
    fn bitrate(&self) -> u32 {
        match (self.height, self.fps) {
            (720, 15) => 1_500_000,
            (720, 30) | (1080, 15) => 2_500_000,
            (720, _) => 3_500_000,
            (_, 30) => 4_000_000,
            _ => 6_000_000,
        }
    }
}

/// This device's own share.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Local {
    #[default]
    Idle,
    /// Getting the codec, or waiting for the desktop's picker.
    Starting,
    Sharing {
        /// "Your screen", "A window" or the source's name.
        name: String,
        /// Whether sound goes with it.
        audio: bool,
    },
}

/// Where a share is shown, in the window's device pixels. `parent` is the
/// window's handle on Windows, where the engine draws into a child window;
/// elsewhere the window's presenter draws and it is ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub parent: isize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareView {
    /// Why this device may not share now; `None` when it may.
    pub refusal: Option<String>,
    pub local: Local,
    /// Other people whose share is arriving, decrypted, now.
    pub sharers: Vec<u64>,
    /// Whose share is shown (this person's own for a preview).
    pub watching: Option<u64>,
    /// Further shares shown at once, each in its own area
    /// (`voice::Command::Tile`), besides `watching`.
    pub tiles: Vec<u64>,
    /// The latest listing, once asked for.
    pub sources: Option<Sources>,
    /// The last thing that went wrong with sharing or watching.
    pub notice: Option<String>,
}

/// Where voice stands, for whether this device may share.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Permit {
    pub in_channel: bool,
    pub secured: bool,
    /// The current grant's screenshare permission, once a grant arrived.
    pub grant: Option<bool>,
    /// The channel's own screenshare setting, when the server listed it.
    pub channel: Option<bool>,
}

/// Why not, and whether a running share must stop for it (a wait does not:
/// the engine sends nothing until the group is secured and granted).
pub(crate) fn refusal(permit: Permit) -> Option<(&'static str, bool)> {
    if !cfg!(any(windows, target_os = "linux")) {
        return Some((
            "Screen sharing is only available on Windows and Linux.",
            true,
        ));
    }
    if !permit.in_channel {
        return Some(("Join a voice channel to share your screen.", true));
    }
    if permit.channel == Some(false) {
        return Some(("Screen sharing is turned off in this channel.", true));
    }
    match permit.grant {
        Some(false) => Some((
            "You don't have permission to share your screen in this channel.",
            true,
        )),
        _ if !permit.secured => Some(("Voice is still being secured.", false)),
        None => Some(("Voice is still being secured.", false)),
        Some(true) => None,
    }
}

/// Results of work done away from the session's loop.
pub(crate) enum Event {
    Listed(Result<Sources, String>),
    Started(u64, Result<Option<(String, bool)>, String>),
    Ended(u64, Option<String>),
    Codec(u64, Result<(), String>),
}

/// The share being started or running. Dropping it stops it: the capture
/// threads, then the encoder, and the engine drops frames already queued.
struct Handle {
    serial: u64,
    _cancel: watch::Sender<bool>,
}

pub(crate) struct Sharing {
    events: mpsc::Sender<Event>,
    capture: mpsc::Sender<invid_engine::share::Capture>,
    folder: Option<PathBuf>,
    serial: u64,
    current: Option<Handle>,
    /// Windows: only the latest listing's screens and windows can start.
    listed: Vec<String>,
    /// The codec download a watch waits for.
    watch_serial: u64,
}

impl Sharing {
    pub(crate) fn new(
        events: mpsc::Sender<Event>,
        capture: mpsc::Sender<invid_engine::share::Capture>,
        folder: Option<PathBuf>,
    ) -> Self {
        Self {
            events,
            capture,
            folder,
            serial: 0,
            current: None,
            listed: Vec::new(),
            watch_serial: 0,
        }
    }

    /// Lists what can be shared, off the loop.
    pub(crate) fn list(&self) {
        let events = self.events.clone();
        tokio::spawn(async move {
            let found = tokio::task::spawn_blocking(invid_capture::list)
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            let _ = events.send(Event::Listed(found)).await;
        });
    }

    pub(crate) fn listed(&mut self, view: &mut ShareView, found: Result<Sources, String>) {
        match found {
            Ok(sources) => {
                self.listed = sources.screens.iter().map(|s| s.id.clone()).collect();
                view.sources = Some(sources);
            }
            Err(error) => view.notice = Some(error),
        }
    }

    /// Starts sharing in `channel`, replacing a share already running.
    pub(crate) fn start(&mut self, view: &mut ShareView, choice: Choice, channel: String) {
        let Some(bounds) = choice.bounds() else {
            view.notice = Some("Those screen share settings are not valid.".into());
            return;
        };
        if cfg!(windows)
            && !(choice.source.as_ref()).is_some_and(|source| self.listed.contains(source))
        {
            view.notice = Some("That screen or window is no longer available.".into());
            return;
        }
        self.serial += 1;
        let serial = self.serial;
        let (cancel, mut cancelled) = watch::channel(false);
        self.current = Some(Handle {
            serial,
            _cancel: cancel,
        });
        view.local = Local::Starting;
        view.notice = None;
        let (events, capture, folder) = (
            self.events.clone(),
            self.capture.clone(),
            self.folder.clone(),
        );
        let bitrate = choice.bitrate();
        let fps = choice.fps;
        // A screen brings its sound unless the person turned it off; on
        // Linux only a chosen app's sound goes with it.
        let sound = (choice.audio).then(|| choice.sound_from.clone().unwrap_or_default());
        let sound = if cfg!(target_os = "linux") {
            sound.filter(|app| !app.is_empty())
        } else {
            sound
        };
        tokio::spawn(async move {
            let started = async {
                crate::video_codec::prepare(folder).await?;
                let (feed, receivers) = invid_capture::feed::feed();
                let ended = feed.ended.subscribe();
                let media = invid_capture::start(choice.source, sound, bounds, fps, feed).await?;
                Ok(media.map(|media| (media, receivers, ended)))
            }
            .await;
            let (media, receivers, ended) = match started {
                Ok(Some(running)) => running,
                Ok(None) => {
                    let _ = events.send(Event::Started(serial, Ok(None))).await;
                    return;
                }
                Err(error) => {
                    let _ = events.send(Event::Started(serial, Err(error))).await;
                    return;
                }
            };
            let stop = |media: invid_capture::Media| async move {
                let _ = tokio::task::spawn_blocking(move || media.stop()).await;
            };
            // Stopped while the picker was open.
            if *cancelled.borrow() || cancelled.has_changed().is_err() {
                return stop(media).await;
            }
            let info = (media.name.clone(), media.audio);
            let _ = events.send(Event::Started(serial, Ok(Some(info)))).await;
            let options = invid_capture::session::Native::new(channel, bitrate);
            let stopped = tokio::select! {
                _ = invid_capture::publish(capture, options, fps, receivers) => false,
                _ = cancelled.changed() => true,
            };
            stop(media).await;
            if !stopped {
                let reason = ended.borrow().clone();
                let _ = events.send(Event::Ended(serial, reason)).await;
            }
        });
    }

    /// Stops this device's share, or the start in progress.
    pub(crate) fn stop(&mut self, view: &mut ShareView) {
        self.current = None;
        view.local = Local::Idle;
    }

    pub(crate) fn sharing(&self) -> bool {
        self.current.is_some()
    }

    pub(crate) fn started(
        &mut self,
        view: &mut ShareView,
        serial: u64,
        result: Result<Option<(String, bool)>, String>,
    ) {
        if self.current.as_ref().is_none_or(|h| h.serial != serial) {
            return;
        }
        match result {
            Ok(Some((name, audio))) => view.local = Local::Sharing { name, audio },
            // The person closed the desktop's picker.
            Ok(None) => self.stop(view),
            Err(error) => {
                self.stop(view);
                view.notice = Some(error);
            }
        }
    }

    pub(crate) fn ended(&mut self, view: &mut ShareView, serial: u64, reason: Option<String>) {
        if self.current.as_ref().is_none_or(|h| h.serial != serial) {
            return;
        }
        self.stop(view);
        view.notice = Some(reason.unwrap_or_else(|| "Screen sharing stopped.".into()));
    }

    /// Gets the codec for watching, if it is missing. True when it is ready.
    pub(crate) fn codec(&mut self) -> bool {
        if crate::video_codec::ready() {
            return true;
        }
        self.watch_serial += 1;
        let (events, folder, serial) =
            (self.events.clone(), self.folder.clone(), self.watch_serial);
        tokio::spawn(async move {
            let result = crate::video_codec::prepare(folder).await;
            let _ = events.send(Event::Codec(serial, result)).await;
        });
        false
    }

    /// Whether a codec result is for the latest watch.
    pub(crate) fn current_watch(&self, serial: u64) -> bool {
        serial == self.watch_serial
    }
}

/// Decode a listed source's thumbnail (`Sources::thumbnails`) with the
/// same bounds as other pictures.
pub fn thumbnail(jpeg: &[u8]) -> Option<crate::avatars::Avatar> {
    crate::avatars::picture(jpeg).ok()
}

/// The most shares shown at once.
pub const MAX_TILES: usize = 8;

#[cfg(test)]
mod tests {
    use super::*;

    fn permit() -> Permit {
        Permit {
            in_channel: true,
            secured: true,
            grant: Some(true),
            channel: Some(true),
        }
    }

    #[test]
    fn only_a_secured_granted_channel_may_share() {
        assert_eq!(refusal(permit()), None);
        let cases = [
            (
                Permit {
                    in_channel: false,
                    ..permit()
                },
                "Join a voice channel to share your screen.",
                true,
            ),
            (
                Permit {
                    channel: Some(false),
                    ..permit()
                },
                "Screen sharing is turned off in this channel.",
                true,
            ),
            (
                Permit {
                    grant: Some(false),
                    ..permit()
                },
                "You don't have permission to share your screen in this channel.",
                true,
            ),
            (
                Permit {
                    grant: None,
                    ..permit()
                },
                "Voice is still being secured.",
                false,
            ),
            (
                Permit {
                    secured: false,
                    ..permit()
                },
                "Voice is still being secured.",
                false,
            ),
        ];
        for (permit, reason, stops) in cases {
            assert_eq!(refusal(permit), Some((reason, stops)), "{permit:?}");
        }
        // A channel the server did not describe still follows the grant.
        assert_eq!(
            refusal(Permit {
                channel: None,
                ..permit()
            }),
            None
        );
    }

    #[test]
    fn settings_are_the_ones_the_app_offers() {
        let choice = Choice::default();
        assert_eq!(choice.bounds(), Some((1920, 1080)));
        assert_eq!(choice.bitrate(), 4_000_000);
        let small = Choice {
            height: 720,
            fps: 15,
            ..Choice::default()
        };
        assert_eq!(small.bounds(), Some((1280, 720)));
        assert_eq!(small.bitrate(), 1_500_000);
        for (height, fps) in [(480, 30), (1080, 24), (4320, 60)] {
            assert_eq!(
                Choice {
                    height,
                    fps,
                    ..Choice::default()
                }
                .bounds(),
                None
            );
        }
    }

    #[tokio::test]
    async fn a_start_or_end_from_a_replaced_share_changes_nothing() {
        let (events, _rx) = mpsc::channel(8);
        let (capture, _frames) = mpsc::channel(8);
        let mut sharing = Sharing::new(events, capture, None);
        let mut view = ShareView::default();
        // As if a start were under way (without a capture source here).
        sharing.serial = 2;
        let (cancel, _) = watch::channel(false);
        sharing.current = Some(Handle {
            serial: 2,
            _cancel: cancel,
        });
        view.local = Local::Starting;
        sharing.started(&mut view, 1, Ok(Some(("Old".into(), false))));
        assert_eq!(view.local, Local::Starting);
        sharing.started(&mut view, 2, Ok(Some(("Your screen".into(), true))));
        assert_eq!(
            view.local,
            Local::Sharing {
                name: "Your screen".into(),
                audio: true
            }
        );
        sharing.ended(&mut view, 1, Some("old".into()));
        assert!(sharing.sharing() && view.notice.is_none());
        sharing.ended(&mut view, 2, Some("The window was closed.".into()));
        assert_eq!(view.local, Local::Idle);
        assert_eq!(view.notice.as_deref(), Some("The window was closed."));
        assert!(!sharing.sharing());
        // A closed picker leaves nothing behind and says nothing.
        let (cancel, _) = watch::channel(false);
        sharing.current = Some(Handle {
            serial: 3,
            _cancel: cancel,
        });
        view.notice = None;
        sharing.started(&mut view, 3, Ok(None));
        assert_eq!(
            (view.local.clone(), view.notice.clone()),
            (Local::Idle, None)
        );
    }

    #[tokio::test]
    async fn invalid_settings_are_refused_before_capture() {
        let (events, _rx) = mpsc::channel(8);
        let (capture, _frames) = mpsc::channel(8);
        let mut sharing = Sharing::new(events, capture, None);
        let mut view = ShareView::default();
        let choice = Choice {
            fps: 24,
            ..Choice::default()
        };
        sharing.start(&mut view, choice, "c".into());
        assert_eq!(view.local, Local::Idle);
        assert!(!sharing.sharing());
        assert!(view.notice.is_some());
    }
}
