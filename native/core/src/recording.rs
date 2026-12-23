//! Recording the voice channel this device is in (feature `voice.record`):
//! asking the server first, so that everyone there is told, and ending the
//! recording for every reason one can end. The sound is taken and written
//! by the engine (`invid_engine::recording`).
use invid_engine::recording::{Finished, Tap};
use serde_json::Value;
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// The server feature, and the permission, for recording.
pub(crate) const RECORD: &str = "voice.record";
/// The capability this app declares: it shows when someone records.
pub(crate) const NOTICE: &str = "record.notice";

/// Starting a recording: where to, and who is told what became of it. The
/// connection may be over by then.
#[derive(Clone, Debug)]
pub struct Start {
    pub folder: PathBuf,
    pub told: mpsc::UnboundedSender<Told>,
}

impl Start {
    /// With where to hear what became of it, which ends with the recording.
    pub fn new(folder: PathBuf) -> (Self, mpsc::UnboundedReceiver<Told>) {
        let (told, news) = mpsc::unbounded_channel();
        (Self { folder, told }, news)
    }
}

/// What became of a recording.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    /// Nothing was recorded, and why, in words for the person.
    Failed(String),
    /// It ended and its file is kept.
    Saved {
        path: PathBuf,
        seconds: f64,
        why: Why,
    },
}

/// Why a recording ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The person stopped it.
    Stopped,
    /// This device left the channel, or was moved.
    Left,
    /// The right to record there was taken away.
    Permission,
    /// Someone is there whose app can't show that this person records.
    Notice,
    /// The server ended it without a reason this app knows.
    Server,
    /// The connection to the server was lost.
    Lost,
    /// The file couldn't be written any more.
    File(String),
}

impl Why {
    /// The server's `reason` in `recording.stopped`.
    pub(crate) fn from_reason(reason: Option<&str>) -> Self {
        match reason {
            Some("left") => Self::Left,
            Some("permission") => Self::Permission,
            Some("notice") => Self::Notice,
            _ => Self::Server,
        }
    }

    /// In words for the person.
    pub fn words(&self) -> String {
        match self {
            Self::Stopped => "Recording saved.",
            Self::Left => "Recording stopped because you left the channel.",
            Self::Permission => {
                "Recording stopped because you can't record in this channel any more."
            }
            Self::Notice => {
                "Recording stopped because someone here has an older version of Invid, which can't show that you are recording."
            }
            Self::Server => "The server stopped the recording.",
            Self::Lost => "Recording stopped because the connection was lost.",
            Self::File(why) => return format!("Recording stopped. {why}"),
        }
        .to_owned()
    }
}

/// This device's recording, for the window.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct RecordingView {
    /// The server has recording and lets this person record here.
    pub can: bool,
    /// Asked for, not yet running.
    pub starting: bool,
    /// Running since.
    pub since: Option<Instant>,
}

impl RecordingView {
    pub fn on(&self) -> bool {
        self.since.is_some()
    }
}

/// What the tasks and threads of a recording tell the session.
pub(crate) enum Event {
    /// The file for request `0` is ready, or can't be made.
    Opened(u64, Result<Opened, String>),
    /// Its file can't be written any more.
    Broken(u64),
}

/// A file being written, with nothing in it yet. Dropping it before
/// `ending` is set deletes the file.
pub(crate) struct Opened {
    tap: Tap,
    ending: Ending,
}

/// Why the recording ends once its tap is dropped; None deletes the file.
type Ending = Arc<Mutex<Option<Why>>>;

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Opening {
        channel: String,
        told: mpsc::UnboundedSender<Told>,
    },
    Asking {
        channel: String,
        told: mpsc::UnboundedSender<Told>,
        request: u64,
        file: Opened,
    },
    On {
        channel: String,
        since: Instant,
        ending: Ending,
    },
}

#[derive(Default)]
pub(crate) struct Recorder {
    stage: Stage,
    /// Counts recordings, so news of an old one is dropped.
    serial: u64,
    /// The server has said that this device records. A `presence` sent
    /// before it knew doesn't end the recording.
    seen: bool,
}

/// What stopping leaves to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Nothing was running.
    Nothing,
    /// The engine's tap is to be dropped.
    Engine,
    /// The server hasn't answered this request; its answer is ignored.
    Asked(u64),
}

/// The answer to asking the server.
pub(crate) enum Answer {
    /// Not an answer to this.
    Other,
    /// Give this to the engine.
    Record(Tap),
    Refused,
}

impl Recorder {
    pub fn view(&self, can: bool) -> RecordingView {
        RecordingView {
            can,
            starting: matches!(self.stage, Stage::Opening { .. } | Stage::Asking { .. }),
            since: match self.stage {
                Stage::On { since, .. } => Some(since),
                _ => None,
            },
        }
    }

    pub fn idle(&self) -> bool {
        matches!(self.stage, Stage::Idle)
    }

    /// The channel being recorded or about to be.
    pub fn channel(&self) -> Option<&str> {
        match &self.stage {
            Stage::Idle => None,
            Stage::Opening { channel, .. }
            | Stage::Asking { channel, .. }
            | Stage::On { channel, .. } => Some(channel),
        }
    }

    /// A recording of `channel` is wanted: its file comes first, so that
    /// nobody is told of one that can't be kept. Gives the number to open
    /// it with.
    pub fn begin(&mut self, channel: String, told: mpsc::UnboundedSender<Told>) -> u64 {
        self.serial += 1;
        self.seen = false;
        self.stage = Stage::Opening { channel, told };
        self.serial
    }

    /// The file is there, or not. True to ask the server now, with the
    /// request then given to [`Self::asked`].
    pub fn opened(&mut self, serial: u64, file: Result<Opened, String>) -> Option<Opened> {
        // Stopped meanwhile: dropping it deletes it.
        if serial != self.serial || !matches!(self.stage, Stage::Opening { .. }) {
            return None;
        }
        match file {
            Ok(file) => Some(file),
            Err(why) => {
                self.refuse(why);
                None
            }
        }
    }

    pub fn asked(&mut self, request: u64, file: Opened) {
        if let Stage::Opening { channel, told } = std::mem::take(&mut self.stage) {
            self.stage = Stage::Asking {
                channel,
                told,
                request,
                file,
            };
        }
    }

    fn refuse(&mut self, why: String) {
        if let Stage::Opening { told, .. } | Stage::Asking { told, .. } =
            std::mem::take(&mut self.stage)
        {
            let _ = told.send(Told::Failed(why));
        }
    }

    /// The server's answer. `name` gives the name shown for a person.
    pub fn answered(&mut self, reply: &Value, name: impl Fn(u64) -> Option<String>) -> Answer {
        if !matches!(self.stage, Stage::Asking { request, .. } if reply["re"] == request) {
            return Answer::Other;
        }
        if reply["ok"] != true {
            self.refuse(refusal(reply, name));
            return Answer::Refused;
        }
        let Stage::Asking { channel, file, .. } = std::mem::take(&mut self.stage) else {
            return Answer::Other;
        };
        // From here the file is kept, whatever ends it.
        set(&file.ending, Why::Lost);
        self.stage = Stage::On {
            channel,
            since: Instant::now(),
            ending: file.ending,
        };
        Answer::Record(file.tap)
    }

    /// Ends the recording, or a start in progress.
    pub fn stop(&mut self, why: Why) -> Stop {
        match std::mem::take(&mut self.stage) {
            Stage::Idle => Stop::Nothing,
            Stage::Opening { told, .. } => {
                if why != Why::Stopped {
                    let _ = told.send(Told::Failed(why.words()));
                }
                Stop::Nothing
            }
            Stage::Asking { told, request, .. } => {
                if why != Why::Stopped {
                    let _ = told.send(Told::Failed(why.words()));
                }
                Stop::Asked(request)
            }
            Stage::On { ending, .. } => {
                set(&ending, why);
                Stop::Engine
            }
        }
    }

    /// Whether the server shows this device recording. False when it did
    /// and doesn't any more: the recording has to stop.
    pub fn shown(&mut self, recording: bool) -> bool {
        self.seen |= recording && !self.idle();
        recording || !self.seen || !matches!(self.stage, Stage::On { .. })
    }

    /// The file of recording `serial` can't be written any more: whether
    /// that is the one running.
    pub fn broken(&self, serial: u64) -> bool {
        serial == self.serial && matches!(self.stage, Stage::On { .. })
    }
}

fn set(ending: &Ending, why: Why) {
    *ending.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
}

/// Why the server refused, in words for the person.
fn refusal(reply: &Value, name: impl Fn(u64) -> Option<String>) -> String {
    match reply["error"].as_str() {
        Some("unsupported") => {
            let ids = reply["userIds"].as_array();
            let people: Vec<String> = (ids.into_iter().flatten())
                .filter_map(Value::as_u64)
                .map(|id| name(id).unwrap_or_else(|| "someone".into()))
                .collect();
            let (people, has) = match people.as_slice() {
                [] => ("someone here".to_owned(), "has"),
                [one] => (one.clone(), "has"),
                [most @ .., last] if most.len() < 5 => {
                    (format!("{} and {last}", most.join(", ")), "have")
                }
                all => (
                    format!("{} and {} others", all[..4].join(", "), all.len() - 4),
                    "have",
                ),
            };
            format!(
                "Can't record: {people} {has} an older version of Invid, which can't show that you are recording."
            )
        }
        Some("forbidden") => "You can't record in this channel.".into(),
        Some("not_found") => "Join a voice channel to record it.".into(),
        _ => Some(crate::community::display(&reply["message"], 200))
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| "The server refused the recording.".into()),
    }
}

/// Why a file can't be written, in words for the person.
fn trouble(error: &io::Error) -> &'static str {
    use io::ErrorKind::*;
    match error.kind() {
        StorageFull | QuotaExceeded => "The disk is full.",
        PermissionDenied | ReadOnlyFilesystem => "Invid isn't allowed to save in that folder.",
        NotFound | NotADirectory => "The folder isn't there.",
        _ => "The file couldn't be written.",
    }
}

/// A recording's file name: server, channel and the local time.
fn file_name(server: &str, channel: &str, at: &jiff::Zoned) -> String {
    // The whole name has to fit the 255 bytes file systems give it.
    let part = |name: &str| {
        let mut name = crate::file_list::save_name(name);
        name.truncate(name.floor_char_boundary(90));
        name.trim().to_owned()
    };
    format!(
        "{} - {} - {}",
        part(server),
        part(channel),
        at.strftime("%Y-%m-%d %H.%M.%S")
    )
}

/// A new file in `folder`, which is made if it isn't there. One of that
/// name is never written over.
fn create(folder: &Path, name: &str) -> io::Result<(File, PathBuf)> {
    std::fs::create_dir_all(folder)?;
    for n in 1..100 {
        let path = folder.join(if n == 1 {
            format!("{name}.ogg")
        } else {
            format!("{name} ({n}).ogg")
        });
        match File::create_new(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Makes the file and starts its writer. Blocks on the disk.
pub(crate) fn open(
    start: Start,
    server: &str,
    channel_name: &str,
    channel: String,
    serial: u64,
    events: mpsc::Sender<Event>,
) -> Result<Opened, String> {
    let at = jiff::Zoned::now().with_time_zone(crate::local_time::system_zone());
    let cannot = |e: io::Error| {
        let folder = start.folder.display();
        format!("Can't save a recording in {folder}. {}", trouble(&e))
    };
    let (file, path) =
        create(&start.folder, &file_name(server, channel_name, &at)).map_err(cannot)?;
    let ending = Ending::default();
    let (told, end, kept) = (start.told.clone(), ending.clone(), path.clone());
    let done = move |finished: Finished| {
        let why = end.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(outcome) = outcome(why, &kept, &finished) {
            let _ = told.send(outcome);
        }
        if finished.error.is_some() {
            let _ = events.try_send(Event::Broken(serial));
        }
    };
    match invid_engine::recording::start(file, channel, done) {
        Ok(tap) => Ok(Opened { tap, ending }),
        Err(e) => {
            let _ = std::fs::remove_file(path);
            Err(cannot(e))
        }
    }
}

/// What to say of a finished file, which is deleted if nothing is in it or
/// it was never to be kept (`why` is None).
fn outcome(why: Option<Why>, path: &Path, finished: &Finished) -> Option<Told> {
    if finished.lost > Duration::ZERO {
        eprintln!("recording: {:?} without sound", finished.lost);
    }
    if why.is_none() || finished.seconds <= 0. {
        let _ = std::fs::remove_file(path);
    }
    let why = match &finished.error {
        Some(error) => Why::File(trouble(error).into()),
        None => why.clone()?,
    };
    Some(if finished.seconds > 0. {
        Told::Saved {
            path: path.to_owned(),
            seconds: finished.seconds,
            why,
        }
    } else if why == Why::Stopped {
        Told::Failed("Nothing was recorded.".into())
    } else {
        Told::Failed(why.words())
    })
}

/// The folder recordings go to unless the person chose another: Invid
/// Recordings in their Music folder, else Documents, else their home.
pub fn default_folder() -> Option<PathBuf> {
    dirs::audio_dir()
        .or_else(dirs::document_dir)
        .or_else(dirs::home_dir)
        .map(|dir| dir.join("Invid Recordings"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Rig {
        recorder: Recorder,
        folder: tempfile::TempDir,
        told: mpsc::UnboundedReceiver<Told>,
        start: Start,
        events: mpsc::Sender<Event>,
        news: mpsc::Receiver<Event>,
    }

    impl Rig {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let (tell, told) = mpsc::unbounded_channel();
            let (events, news) = mpsc::channel(8);
            Self {
                recorder: Recorder::default(),
                start: Start {
                    folder: folder.path().join("Invid Recordings"),
                    told: tell,
                },
                folder,
                told,
                events,
                news,
            }
        }

        fn open(&self, serial: u64) -> Result<Opened, String> {
            let start = self.start.clone();
            open(
                start,
                "Den",
                "Lobby",
                "lobby".into(),
                serial,
                self.events.clone(),
            )
        }

        /// Up to the request, number 9.
        fn ask(&mut self) {
            let serial = (self.recorder).begin("lobby".into(), self.start.told.clone());
            let file = self.open(serial);
            let file = self.recorder.opened(serial, file).unwrap();
            self.recorder.asked(9, file);
        }

        /// Up to a recording that runs.
        fn on(&mut self) -> Tap {
            self.ask();
            match (self.recorder).answered(&json!({"re":9,"ok":true}), |_| None) {
                Answer::Record(tap) => tap,
                _ => panic!("not recording"),
            }
        }

        fn files(&self) -> Vec<PathBuf> {
            std::fs::read_dir(&self.start.folder)
                .map(|dir| dir.map(|e| e.unwrap().path()).collect())
                .unwrap_or_default()
        }

        fn gone(&self) {
            for _ in 0..500 {
                if self.files().is_empty() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("{:?} is still there", self.files());
        }
    }

    #[test]
    fn a_recording_asks_first_and_keeps_its_file_whatever_ends_it() {
        let mut rig = Rig::new();
        assert_eq!(rig.recorder.view(true), {
            RecordingView {
                can: true,
                ..Default::default()
            }
        });
        rig.ask();
        let view = rig.recorder.view(true);
        assert!(view.starting && !view.on());
        // Someone else's answer isn't its own.
        let other = json!({"re":8,"ok":true});
        assert!(matches!(
            rig.recorder.answered(&other, |_| None),
            Answer::Other
        ));
        let mut rig = Rig::new();
        for why in [Why::Stopped, Why::Left, Why::Permission, Why::Notice] {
            let tap = rig.on();
            assert!(rig.recorder.view(true).on());
            assert_eq!(rig.recorder.channel(), Some("lobby"));
            assert_eq!(rig.recorder.stop(why.clone()), Stop::Engine);
            assert!(rig.recorder.idle());
            // No sound at all: no file, and the person is told.
            drop(tap);
            let expected = if why == Why::Stopped {
                "Nothing was recorded.".to_owned()
            } else {
                why.words()
            };
            assert_eq!(rig.told.blocking_recv(), Some(Told::Failed(expected)));
            rig.gone();
        }
        assert_eq!(rig.recorder.stop(Why::Stopped), Stop::Nothing);
        assert!(rig.folder.path().exists());
    }

    #[test]
    fn a_finished_file_is_kept_with_why_and_an_unwanted_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.ogg");
        let finished = |seconds, error: Option<io::ErrorKind>| Finished {
            seconds,
            lost: Duration::ZERO,
            error: error.map(Into::into),
        };
        let saved = |why| Told::Saved {
            path: path.clone(),
            seconds: 2.,
            why,
        };
        std::fs::write(&path, "x").unwrap();
        // The connection went: what there is stays.
        for why in [Why::Stopped, Why::Lost, Why::Notice] {
            assert_eq!(
                outcome(Some(why.clone()), &path, &finished(2., None)),
                Some(saved(why))
            );
        }
        // The disk's own trouble is the reason, whatever came after it.
        assert_eq!(
            outcome(
                Some(Why::Lost),
                &path,
                &finished(2., Some(io::ErrorKind::StorageFull))
            ),
            Some(saved(Why::File("The disk is full.".into())))
        );
        assert!(path.exists());
        // Never allowed to record: gone, without a word (the refusal was told).
        assert_eq!(outcome(None, &path, &finished(0., None)), None);
        assert!(!path.exists());
    }

    #[test]
    fn a_refusal_leaves_no_file_and_names_who_is_in_the_way() {
        let mut rig = Rig::new();
        rig.ask();
        assert_eq!(rig.files().len(), 1);
        let refused = json!({"re":9,"ok":false,"error":"unsupported","userIds":[4,5]});
        let name = |id| (id == 4).then(|| "Benny".to_owned());
        assert!(matches!(
            rig.recorder.answered(&refused, name),
            Answer::Refused
        ));
        assert_eq!(
            rig.told.try_recv(),
            Ok(Told::Failed(
                "Can't record: Benny and someone have an older version of Invid, which can't show that you are recording."
                    .into()
            ))
        );
        assert!(rig.recorder.idle());
        rig.gone();
        let words = |ids: &[u64]| {
            refusal(&json!({"error":"unsupported","userIds":ids}), |id| {
                Some(format!("u{id}"))
            })
        };
        assert!(words(&[1]).starts_with("Can't record: u1 has an older"));
        assert!(words(&[1, 2, 3]).starts_with("Can't record: u1, u2 and u3 have"));
        assert!(
            words(&[1, 2, 3, 4, 5, 6, 7])
                .starts_with("Can't record: u1, u2, u3, u4 and 3 others have")
        );
        assert!(words(&[]).starts_with("Can't record: someone here has"));
        let other = |error: &str| refusal(&json!({"error":error}), |_| None);
        assert_eq!(other("forbidden"), "You can't record in this channel.");
        assert_eq!(other("odd"), "The server refused the recording.");
    }

    #[test]
    fn stopping_before_it_runs_calls_it_off() {
        let mut rig = Rig::new();
        // While the file is made: it is dropped when it comes.
        let serial = rig.recorder.begin("lobby".into(), rig.start.told.clone());
        assert_eq!(rig.recorder.stop(Why::Stopped), Stop::Nothing);
        let file = rig.open(serial);
        assert!(rig.recorder.opened(serial, file).is_none());
        rig.gone();
        // While the server is asked: its answer is to be ignored.
        rig.ask();
        assert_eq!(rig.recorder.stop(Why::Stopped), Stop::Asked(9));
        rig.gone();
        let late = json!({"re":9,"ok":true});
        assert!(matches!(
            rig.recorder.answered(&late, |_| None),
            Answer::Other
        ));
        // Neither says anything, as the person did it.
        assert!(rig.told.try_recv().is_err());
        // Leaving meanwhile does.
        rig.ask();
        rig.recorder.stop(Why::Left);
        assert_eq!(rig.told.try_recv(), Ok(Told::Failed(Why::Left.words())));
    }

    #[test]
    fn the_server_no_longer_showing_it_ends_it_but_an_older_presence_does_not() {
        let mut rig = Rig::new();
        assert!(rig.recorder.shown(false) && rig.recorder.shown(true));
        let _tap = rig.on();
        // Sent before the server had started it.
        assert!(rig.recorder.shown(false));
        assert!(rig.recorder.shown(true));
        assert!(!rig.recorder.shown(false));
        rig.recorder.stop(Why::Server);
        // Shown before the answer came, too; and the last one doesn't count.
        rig.ask();
        assert!(rig.recorder.shown(false) && rig.recorder.shown(true));
        let ok = json!({"re":9,"ok":true});
        assert!(matches!(
            rig.recorder.answered(&ok, |_| None),
            Answer::Record(_)
        ));
        assert!(!rig.recorder.shown(false));
        assert_eq!(Why::from_reason(Some("notice")), Why::Notice);
        assert_eq!(Why::from_reason(Some("new")), Why::Server);
    }

    #[test]
    fn a_folder_that_cannot_be_used_is_said_before_anyone_is_asked() {
        let mut rig = Rig::new();
        std::fs::write(&rig.start.folder, "a file").unwrap();
        let serial = rig.recorder.begin("lobby".into(), rig.start.told.clone());
        let file = rig.open(serial);
        assert!(rig.recorder.opened(serial, file).is_none());
        let Ok(Told::Failed(words)) = rig.told.try_recv() else {
            panic!("not told");
        };
        assert!(words.starts_with("Can't save a recording in "), "{words}");
        assert!(rig.recorder.idle());
        assert!(rig.news.try_recv().is_err());
        assert!(!rig.recorder.broken(serial));
        assert_eq!(
            trouble(&io::ErrorKind::PermissionDenied.into()),
            "Invid isn't allowed to save in that folder."
        );
    }

    #[test]
    fn files_are_named_by_server_channel_and_time_and_never_replaced() {
        let at: jiff::Zoned = "2026-12-24T05:10:33[Australia/Sydney]".parse().unwrap();
        assert_eq!(
            file_name("The Den", "Lobby", &at),
            "The Den - Lobby - 2026-12-24 05.10.33"
        );
        assert_eq!(
            file_name("a/b: \"c\"?", "..\\up", &at),
            "a_b_ _c__ - _up - 2026-12-24 05.10.33"
        );
        for odd in ["x", "\u{e9}", "\u{1f600}"] {
            let long = file_name(&odd.repeat(100), &odd.repeat(100), &at);
            assert!((190..=210).contains(&long.len()), "{}", long.len());
            assert!(long.ends_with(" - 2026-12-24 05.10.33"));
        }
        let dir = tempfile::tempdir().unwrap();
        let first = create(dir.path(), "a").unwrap().1;
        let second = create(dir.path(), "a").unwrap().1;
        assert_eq!(first, dir.path().join("a.ogg"));
        assert_eq!(second, dir.path().join("a (2).ogg"));
    }
}
