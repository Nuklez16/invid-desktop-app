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
/// The app's registered connection to the desktop portal (Linux).
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub use invid_capture::portal_connection;
/// The ScreenCast portal's answers and the last capture's outcome, for the
/// diagnostics report; `probe_portal` reads the portal's (Linux).
pub use invid_capture::{Kind, Source, Sources, diagnostics as capture_diagnostics, probe_portal};
#[cfg(all(windows, feature = "desktop"))]
pub use invid_engine::video::set_frame_sink;
/// The window's side of watching on Linux: the engine's viewers decode
/// on their own threads and hand BGRA pictures to the installed presenter.
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub use invid_engine::video::{Presenter, Surface, last_error as viewer_last_error, set_presenter};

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
    /// Other people whose share is arriving, decrypted, now, the one
    /// that started most recently last.
    pub sharers: Vec<u64>,
    /// Those of `sharers` whose share was already on when this device
    /// arrived in the channel: it started within [`ALREADY_ON`] of joining
    /// or reconnecting. Their card says "is sharing", not "started".
    pub already: Vec<u64>,
    /// Whose share is shown (this person's own for a preview).
    pub watching: Option<u64>,
    /// Further shares shown at once, each in its own area
    /// (`voice::Command::Tile`), besides `watching`.
    pub tiles: Vec<u64>,
    /// The latest listing, once asked for.
    pub sources: Option<Sources>,
    /// The last thing that went wrong with sharing or watching.
    pub notice: Option<String>,
    /// Who watches each share in the channel, this person's own included:
    /// sharer to distinct user ids, sorted (`share.viewers`). Empty lists
    /// are not kept.
    pub viewers: std::collections::BTreeMap<u64, Vec<u64>>,
    /// This device's share as the engine's quality ladder sends it now;
    /// `None` when not sharing.
    pub sending: Option<Sending>,
    /// How each share shown here arrived over the last second, by sharer.
    pub arriving: std::collections::BTreeMap<u64, Arriving>,
}

/// What this device's share is sent at, and whether the quality ladder
/// lowered it below the person's setting (for "Reduced for connection").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sending {
    /// The encoder's target now, and the most for the chosen setting.
    pub kbps: u32,
    pub cap_kbps: u32,
    /// Frames a second now, and as chosen.
    pub fps: u32,
    pub chosen_fps: u32,
    /// Picture height now, and the source's (0 until the first frame).
    pub height: u32,
    pub source_height: u32,
    /// The ladder's rung: 0 is the chosen setting.
    pub level: u32,
    /// Why it is lower, when it is.
    pub reason: Option<Reduced>,
    /// The largest keyframe sent, in bytes.
    pub largest_keyframe: u32,
    /// Why viewers can't see the share, when for 5 s they couldn't.
    pub trouble: Option<Trouble>,
}

/// Why viewers can't see this device's share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// No keyframe has fit the upload: delta frames are held back.
    Keyframes,
    /// A viewer gets frames but no picture: no keyframe reaches them whole.
    Viewers,
}

impl Sending {
    /// Whether the share is below the chosen setting.
    pub fn reduced(&self) -> bool {
        self.level > 0
    }
}

/// What lowered a share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduced {
    /// This device's upload: loss, a send backlog or a growing round trip.
    Upload,
    /// Viewers' reports of loss and delay (servers with `share.feedback`).
    Viewers,
}

/// How a watched share arrived over the last second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Arriving {
    /// Pictures shown.
    pub fps: u32,
    /// Frames lost, in tenths of a percent.
    pub loss_tenths: u32,
    /// How late frames arrived against the sharer's clock (95th percentile).
    pub delay_ms: u32,
    /// Keyframes given up on, their datagrams not all in time.
    pub keyframes_expired: u32,
}

/// The engine's share figures in `native.stats` (`counters.share`): this
/// device's share, and the shares watched here by sharer.
pub(crate) fn figures(
    share: &serde_json::Value,
) -> (Option<Sending>, std::collections::BTreeMap<u64, Arriving>) {
    let n = |v: &serde_json::Value, key: &str| {
        v[key]
            .as_u64()
            .map_or(0, |n| n.min(u64::from(u32::MAX)) as u32)
    };
    let sending = &share["sending"];
    let sending = sending.is_object().then(|| Sending {
        kbps: n(sending, "kbps"),
        cap_kbps: n(sending, "capKbps"),
        fps: n(sending, "fps"),
        chosen_fps: n(sending, "chosenFps"),
        height: n(sending, "height"),
        source_height: n(sending, "sourceHeight"),
        level: n(sending, "level"),
        reason: match sending["reason"].as_str() {
            Some("upload") => Some(Reduced::Upload),
            Some("viewers") => Some(Reduced::Viewers),
            _ => None,
        },
        largest_keyframe: n(sending, "largestKeyframe"),
        trouble: match sending["trouble"].as_str() {
            Some("keyframes") => Some(Trouble::Keyframes),
            Some("viewers") => Some(Trouble::Viewers),
            _ => None,
        },
    });
    let arriving = (share["watching"].as_array().into_iter().flatten())
        .take(MAX_TILES + 1)
        .filter_map(|w| {
            let user = w["userId"].as_u64().filter(|id| *id > 0)?;
            let loss = w["lossPercent"].as_f64().filter(|l| l.is_finite())?;
            Some((
                user,
                Arriving {
                    fps: n(w, "fps"),
                    loss_tenths: (loss.clamp(0., 100.) * 10.).round() as u32,
                    delay_ms: n(w, "delayMs"),
                    keyframes_expired: n(w, "keyframesExpired"),
                },
            ))
        })
        .collect();
    (sending, arriving)
}

/// The diagnostics lines for share keyframes: those sent from here (their
/// largest, how many were made again smaller) and those that arrived too
/// slowly to show. Counts and sizes only.
pub fn keyframe_diagnostics() -> Vec<(&'static str, String)> {
    invid_engine::encoding::KEYFRAMES.lines()
}

impl ShareView {
    /// Who watches `sharer`'s share; empty when nobody or not known.
    pub fn viewers_of(&self, sharer: u64) -> &[u64] {
        self.viewers.get(&sharer).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn set_viewers(&mut self, sharer: u64, viewers: Vec<u64>) {
        if viewers.is_empty() {
            self.viewers.remove(&sharer);
        } else {
            self.viewers.insert(sharer, viewers);
        }
    }

    /// `user`'s share arrives (`native.share` active), `since_arrival`
    /// after this device joined or rejoined the channel. A share already
    /// arriving keeps its place and how it is counted.
    pub(crate) fn started(&mut self, user: u64, since_arrival: Option<std::time::Duration>) {
        if self.sharers.contains(&user) {
            return;
        }
        self.sharers.push(user);
        if since_arrival.is_some_and(|d| d <= ALREADY_ON) {
            self.already.push(user);
        }
    }

    /// `user`'s share stopped arriving.
    pub(crate) fn ended(&mut self, user: u64) {
        self.sharers.retain(|id| *id != user);
        self.already.retain(|id| *id != user);
    }

    /// Whose shares this device shows: watched, tiled or popped out.
    fn shown(&self, me: u64) -> std::collections::BTreeSet<u64> {
        (self.watching.iter().chain(&self.tiles))
            .copied()
            .filter(|user| *user != me)
            .collect()
    }
}

/// A share that starts arriving this soon after joining or reconnecting
/// was already on: the group announces the shares it has as it opens.
pub const ALREADY_ON: std::time::Duration = std::time::Duration::from_secs(3);

/// The most viewers kept for one share.
const MAX_VIEWERS: usize = 1000;

/// A `share.viewers` event: the sharer and who watches, sorted and distinct.
pub(crate) fn viewers(event: &serde_json::Value) -> Option<(u64, Vec<u64>)> {
    let sharer = event["userId"].as_u64().filter(|id| *id > 0)?;
    let mut list: Vec<u64> = (event["viewers"].as_array()?.iter())
        .filter_map(serde_json::Value::as_u64)
        .filter(|id| *id > 0 && *id != sharer)
        .take(MAX_VIEWERS)
        .collect();
    list.sort_unstable();
    list.dedup();
    Some((sharer, list))
}

/// Whose shares the server was told this device watches (`share.watch`).
#[derive(Default)]
pub(crate) struct Told {
    channel: Option<String>,
    users: std::collections::BTreeSet<u64>,
}

impl Told {
    /// The `share.watch` records that bring the server in line with the
    /// shares shown now. The server forgets a watcher who changes channel
    /// or disconnects, so those need none.
    pub(crate) fn sync(
        &mut self,
        enabled: bool,
        channel: Option<&str>,
        me: u64,
        view: &ShareView,
    ) -> Vec<serde_json::Value> {
        if self.channel.as_deref() != channel || !enabled {
            self.channel = channel.map(str::to_owned);
            self.users.clear();
        }
        if !enabled || channel.is_none() {
            return Vec::new();
        }
        let shown = view.shown(me);
        let record = |user: &u64, watching: bool| serde_json::json!({"op":"share.watch","userId":user,"watching":watching});
        let records = (self.users.difference(&shown))
            .map(|user| record(user, false))
            .chain(shown.difference(&self.users).map(|user| record(user, true)))
            .collect();
        self.users = shown;
        records
    }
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
        view.sending = None;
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
    fn a_share_starting_within_3_seconds_of_arriving_was_already_on() {
        use std::time::Duration;
        let mut share = ShareView::default();
        // Announced as the group opened, 1 s after joining.
        share.started(7, Some(Duration::from_secs(1)));
        // Exactly 3 s still counts; later is a new share.
        share.started(8, Some(Duration::from_secs(3)));
        share.started(9, Some(Duration::from_millis(3_001)));
        // Not in a channel this device arrived in.
        share.started(10, None);
        assert_eq!(share.sharers, [7, 8, 9, 10]);
        assert_eq!(share.already, [7, 8]);
        // Announced again later: it keeps its place and stays already on.
        share.started(7, Some(Duration::from_secs(60)));
        assert_eq!(share.sharers, [7, 8, 9, 10]);
        assert_eq!(share.already, [7, 8]);
        // It ends, then starts again long after: a new share.
        share.ended(7);
        assert_eq!(share.sharers, [8, 9, 10]);
        assert_eq!(share.already, [8]);
        share.started(7, Some(Duration::from_secs(60)));
        assert_eq!(share.sharers, [8, 9, 10, 7]);
        assert_eq!(share.already, [8]);
    }

    #[test]
    fn the_engines_share_figures_reach_the_view() {
        let counters = serde_json::json!({"sending":{"kbps":2000,"capKbps":4000,"fps":30,
            "chosenFps":30,"height":1080,"sourceHeight":1080,"level":3,"reason":"viewers",
            "largestKeyframe":109_083,"trouble":"viewers"},
            "watching":[{"userId":7,"fps":28,"lossPercent":1.26,"delayMs":45,"keyframesExpired":2},
                {"userId":0,"fps":1,"lossPercent":0.0,"delayMs":0},{"userId":8,"fps":1}]});
        let (sending, arriving) = figures(&counters);
        let sending = sending.unwrap();
        assert!(sending.reduced());
        assert_eq!(sending.reason, Some(Reduced::Viewers));
        assert_eq!(sending.trouble, Some(Trouble::Viewers));
        assert_eq!(sending.largest_keyframe, 109_083);
        assert_eq!(
            (sending.kbps, sending.cap_kbps, sending.height),
            (2000, 4000, 1080)
        );
        assert_eq!(arriving.len(), 1);
        assert_eq!(
            arriving[&7],
            Arriving {
                fps: 28,
                loss_tenths: 13,
                delay_ms: 45,
                keyframes_expired: 2,
            }
        );
        // Not sharing, nothing watched, or an engine without figures.
        let (sending, arriving) = figures(&serde_json::json!({"sending":null,"watching":[]}));
        assert!(sending.is_none() && arriving.is_empty());
        let (sending, arriving) = figures(&serde_json::Value::Null);
        assert!(sending.is_none() && arriving.is_empty());
        let level0 = figures(&serde_json::json!({"sending":{"level":0,"reason":null}})).0;
        assert!(!level0.unwrap().reduced());
        // An engine before keyframe figures: no trouble said.
        assert_eq!(level0.unwrap().trouble, None);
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
    fn the_server_hears_whose_shares_are_watched() {
        use serde_json::json;
        let me = 1;
        let watch = |user: u64, on: bool| json!({"op":"share.watch","userId":user,"watching":on});
        let mut told = Told::default();
        // Nothing for a server without the feature, or out of a channel.
        let mut view = ShareView {
            watching: Some(5),
            ..Default::default()
        };
        assert!(told.sync(false, Some("a"), me, &view).is_empty());
        assert!(told.sync(true, None, me, &view).is_empty());
        // Watching, then a second tile (picture-in-picture is a tile too).
        assert_eq!(told.sync(true, Some("a"), me, &view), [watch(5, true)]);
        assert!(told.sync(true, Some("a"), me, &view).is_empty());
        view.tiles = vec![5, 6];
        assert_eq!(told.sync(true, Some("a"), me, &view), [watch(6, true)]);
        // Your own preview is never counted.
        view.tiles.push(me);
        assert!(told.sync(true, Some("a"), me, &view).is_empty());
        // Stopping one; the share ending takes it off the same way.
        view.watching = None;
        view.tiles = vec![6];
        assert_eq!(told.sync(true, Some("a"), me, &view), [watch(5, false)]);
        // Another channel: the server forgot, so only new watching is sent.
        view.tiles = vec![7];
        assert_eq!(told.sync(true, Some("b"), me, &view), [watch(7, true)]);
        // A reconnect starts a new session with nothing told: the shares
        // shown are sent again.
        let mut again = Told::default();
        assert_eq!(again.sync(true, Some("b"), me, &view), [watch(7, true)]);
    }

    #[test]
    fn viewer_lists_are_read_and_cleared() {
        use serde_json::json;
        let event = json!({"event":"share.viewers","userId":5,"viewers":[9,3,3,5,"x",0]});
        assert_eq!(viewers(&event), Some((5, vec![3, 9])));
        assert_eq!(viewers(&json!({"userId":"5","viewers":[]})), None);
        assert_eq!(viewers(&json!({"userId":5})), None);
        let mut view = ShareView::default();
        view.set_viewers(5, vec![3, 9]);
        assert_eq!(view.viewers_of(5), [3, 9]);
        assert!(view.viewers_of(6).is_empty());
        view.set_viewers(5, Vec::new());
        assert!(view.viewers.is_empty());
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
