//! The registered session: channel and member lists, and encrypted voice.
//! The engine owns MLS, media keys and audio. This module decides when it
//! may form a group: only in a channel the server admitted this device to,
//! and only with devices whose signing keys are pinned here.
use crate::recording::{Answer, Event as RecordEvent, NOTICE, RECORD, Recorder, Stop, Why};
use crate::{
    audio_profile::{AudioDevice, AudioPrefs},
    pins::Verdict,
    session::{Connected, Error, Held, Member, Update, View, apply_event, members},
    share::{Area, Choice, Event as ShareEvent, Permit, ShareView, Sharing},
    sidebar::{Row, snapshot},
    whisper::{Act, CAPABILITY, Done, Plan, Scene, WHISPER, Whispers},
};
use invid_engine::session::{Input, Queues, attach};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

const AWAY_LOCKED: &str = "Come back from Away before changing mute or deafen.";
const ELSEWHERE_LOCKED: &str =
    "Voice is on your other device. Move it here to change mute or deafen here.";

pub enum Command {
    ManageChannels {
        snapshot: std::sync::Arc<Vec<Row>>,
        ticket: u64,
        change: crate::sidebar::Change,
    },
    /// The Files dialog opened on a channel (or asked again), or closed
    /// (None): core lists the channel, keeps the list current as the server
    /// reports changes and decrypts the names. See `Voice::files`.
    WatchFiles(Option<String>),
    ChannelFileNames {
        channel: String,
        files: Vec<crate::sidebar::ChannelFile>,
        reply: tokio::sync::oneshot::Sender<std::collections::HashMap<String, String>>,
    },
    ChannelFileTransfer {
        transfer: crate::sidebar::FileTransfer,
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    Reorder(
        std::sync::Arc<Vec<Row>>,
        String,
        crate::sidebar::Destination,
    ),
    Away(crate::away::Status, bool),
    /// The person is at the computer, talking or sharing: sent to a server
    /// with `channel.afk`, so it doesn't move them to the AFK channel.
    Activity,
    Meter(std::sync::Weak<std::sync::atomic::AtomicU32>),
    /// Join a voice channel, with its password when it has one. The password
    /// is kept in memory only, to go back in after a lost connection.
    Join(String, Option<zeroize::Zeroizing<String>>),
    Leave,
    /// The person's own mute and deafen. Deafened implies no microphone.
    State {
        muted: bool,
        deafened: bool,
    },
    /// The audio choices (devices, volumes, filters, activation), saved and
    /// applied at once.
    Audio(AudioPrefs),
    /// Record the voice channel this device is in, or stop.
    Record(Option<crate::recording::Start>),
    /// The whisper lists or their keys changed, or whether others may
    /// whisper to this person (`VoiceSettings::whisper_plan`).
    Whispers(Plan),
    /// Hands out the engine's own queue, for a probe to give it tones and
    /// record what it plays (examples/whisper_probe.rs).
    #[cfg(feature = "test-audio")]
    Engine(tokio::sync::oneshot::Sender<mpsc::Sender<Input>>),
    /// The endpoints now present, as the shell listed them. A chosen device
    /// that is not among them is replaced by the default meanwhile.
    Devices(Vec<AudioDevice>),
    /// Show a text channel: its history, then its new messages.
    OpenText(String),
    WriteText(String, String, crate::text::Write),
    Attach(String, String, crate::text::Write, Vec<std::path::PathBuf>),
    SaveAttachment(String, u64, usize, std::path::PathBuf),
    /// Search the text of every channel this person can view (1.0.0's
    /// search box, with from:, in:, has:, mentions:, before:, after: and
    /// pinned:). Progress and results arrive in `TextView::search`.
    Search(String),
    StopSearch,
    ClearSearch,
    /// This server's notification settings changed: save them and follow
    /// them for unread highlights and notifications from now on.
    Notify(crate::voice_settings::ServerNotify),
    /// See `Command::picture`.
    Picture(
        crate::text::ServerPicture,
        tokio::sync::oneshot::Sender<Result<std::sync::Arc<crate::avatars::Avatar>, String>>,
    ),
    /// See `Command::server_icon`.
    ServerIcon(
        Option<crate::server_icon::Picked>,
        tokio::sync::oneshot::Sender<Result<(), String>>,
    ),
    /// See `Command::media`.
    Media(
        String,
        u64,
        usize,
        tokio::sync::oneshot::Sender<Result<crate::text::Media, String>>,
    ),
    ActText(String, u64, crate::text::Action),
    /// See `asked::ask`.
    Asked(crate::asked::Asked),
    /// Post a poll in a text channel.
    Poll(String, crate::text::NewPoll),
    /// Ask something of Watch together in this device's voice channel.
    Together(crate::watch::Op),
    /// Send a recorded voice message to a text channel.
    SendVoice(String, crate::text::Write, crate::text::VoiceUpload),
    /// A new message or reply followed by its number, whichever channel is
    /// open meanwhile (`TextView::sends`).
    Post(crate::text::Post),
    /// Ask a bot for something: a message like `Post`, whose `body` the core
    /// writes from what was chosen (`Post::body` and what else a message can
    /// carry are left aside). Refused where it doesn't fit what the bot takes.
    /// A bot that isn't connected (`session::View::online`) never answers, but
    /// can be asked.
    Invoke(crate::text::Post, crate::command::Invocation),
    OlderText(String),
    /// Open a channel or thread at one of its messages.
    ShowText(crate::text::Show),
    TextPins(String, bool),
    Threads(String, crate::text::Threads),
    MarkRead(String, u64),
    /// Mark a channel read up to its newest message, open or not.
    MarkChannelRead(String),
    /// Edit a message to `body` and take its link preview away.
    RemovePreview {
        channel: String,
        id: u64,
        body: String,
    },
    /// Encrypt and send a message to the open text channel.
    SendText {
        channel: String,
        body: String,
    },
    /// Act on another member: poke, mute, move, kick, ban, time out, info.
    Moderate {
        user: u64,
        action: crate::moderation::Action,
    },
    /// List the screens, windows and apps that can be shared.
    ShareSources,
    /// Share a screen or window into the voice channel, replacing a share
    /// already running. Refused here when the grant does not allow it.
    StartShare(Choice),
    /// Stop this device's share, or the start in progress.
    StopShare,
    /// Show someone's share (this person's own for a preview), or nothing.
    /// `area` is where, when the window's layout changed.
    Watch {
        user: Option<u64>,
        area: Option<Area>,
    },
    /// Show or stop showing this device's own share as the engine decodes
    /// it (the share popover's preview), without watching it on the stage.
    Preview(bool),
    /// Show or hide an additional share. Its area can arrive after layout.
    Tile {
        user: u64,
        shown: bool,
        area: Option<Area>,
    },
    /// Roles, members, bans, keys, leaving, typing, away message, developer
    /// figures: see `community::Request`. Answers arrive in `View::community`.
    Community(crate::community::Request),
}

impl Command {
    pub fn file_names(
        channel: String,
        files: Vec<crate::sidebar::ChannelFile>,
    ) -> (
        Self,
        tokio::sync::oneshot::Receiver<std::collections::HashMap<String, String>>,
    ) {
        let (reply, result) = tokio::sync::oneshot::channel();
        (
            Self::ChannelFileNames {
                channel,
                files,
                reply,
            },
            result,
        )
    }

    /// Fetch and decrypt an attachment of a message in the open text
    /// channel, in memory, for showing a picture or playing a sound or video.
    pub fn media(
        channel: String,
        id: u64,
        index: usize,
    ) -> (
        Self,
        tokio::sync::oneshot::Receiver<Result<crate::text::Media, String>>,
    ) {
        let (reply, result) = tokio::sync::oneshot::channel();
        (Self::Media(channel, id, index, reply), result)
    }

    /// Fetch a custom emoji or category picture over the session.
    pub fn picture(
        picture: crate::text::ServerPicture,
    ) -> (
        Self,
        tokio::sync::oneshot::Receiver<Result<std::sync::Arc<crate::avatars::Avatar>, String>>,
    ) {
        let (reply, result) = tokio::sync::oneshot::channel();
        (Self::Picture(picture, reply), result)
    }

    /// Set the server's icon, or remove it with None (`server_icon::FEATURE`,
    /// for those with `server_icon::MANAGE`). The error is for the person.
    /// The new icon arrives in `ServerInfo::icon`, as for everyone.
    pub fn server_icon(
        picked: Option<crate::server_icon::Picked>,
    ) -> (Self, tokio::sync::oneshot::Receiver<Result<(), String>>) {
        let (reply, result) = tokio::sync::oneshot::channel();
        (Self::ServerIcon(picked, reply), result)
    }

    pub fn transfer_file(
        transfer: crate::sidebar::FileTransfer,
    ) -> (Self, tokio::sync::oneshot::Receiver<Result<(), String>>) {
        let (reply, result) = tokio::sync::oneshot::channel();
        (Self::ChannelFileTransfer { transfer, reply }, result)
    }
}

/// A voice channel wants its password (`channel.password`): the shell asks
/// for it. Numbered so each refusal opens the prompt once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordAsk {
    pub seq: u64,
    pub channel: String,
    /// Why the last one didn't work, in the server's words where it gave
    /// them: wrong, too many attempts, or not checked. None when the
    /// server only said one is needed.
    pub error: Option<String>,
}

/// Numbers `PasswordAsk`.
static PASSWORD_ASKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A join refused for its password: what to ask the person.
fn password_ask(reply: &Value, channel: &str, passworded: bool) -> Option<PasswordAsk> {
    let message =
        || Some(crate::community::display(&reply["message"], 200)).filter(|m| !m.trim().is_empty());
    let error = match reply["error"].as_str()? {
        "password_required" => None,
        "wrong_password" => Some("That password isn't right.".to_owned()),
        // Too many attempts, or the check couldn't run: said in the prompt.
        "busy" | "unavailable" if passworded => Some(message().unwrap_or_else(|| {
            "The server could not check that password. Try again in a moment.".to_owned()
        })),
        _ => return None,
    };
    let seq = PASSWORD_ASKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    Some(PasswordAsk {
        seq,
        channel: channel.to_owned(),
        error,
    })
}

/// The `channel.join` request, with the password when one was given.
fn join_record(channel: &str, password: Option<&str>) -> Value {
    let mut record = json!({"op":"channel.join","channelId":channel});
    if let Some(password) = password {
        record["password"] = json!(password);
    }
    record
}

/// Going back to the voice channel this device was in, on launch or after
/// a lost connection.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Return {
    /// Still to be decided or answered.
    pub pending: bool,
    /// It didn't work, in words for the person; numbered so each is told once.
    pub failed: Option<(u64, String)>,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Voice {
    /// The latest channel-management answer and its local form ticket.
    pub channel_change: Option<Box<crate::sidebar::ChangeResult>>,
    /// The open Files dialog's channel and list (`Command::WatchFiles`).
    pub files: Option<Box<crate::file_list::FilesView>>,
    pub away: crate::away::Status,
    /// The channel this device is in, once the server has admitted it.
    pub channel: Option<String>,
    /// Mode actually in use by the audio engine.
    pub audio_mode: Option<crate::sidebar::ChannelAudio>,
    /// A join request is waiting for the server's answer.
    pub joining: bool,
    /// Every member confirmed the same group and media keys are in use.
    pub secured: bool,
    pub muted: bool,
    pub deafened: bool,
    pub server_muted: bool,
    /// This device's microphone is sending speech.
    pub talking: bool,
    /// Push to talk is on: the key is held, or latched on by a press when
    /// it works as a switch (`AudioPrefs::ptt_toggle`).
    pub ptt_open: bool,
    /// Other people heard speaking now.
    pub speaking: Vec<u64>,
    /// The last thing that went wrong, in words for the person.
    pub notice: Option<String>,
    /// Going back to the voice channel this device was in.
    pub back: Box<Return>,
    /// The latest join refused for a missing or wrong channel password.
    pub password: Option<Box<PasswordAsk>>,
    /// The audio choices in effect.
    pub audio: Box<AudioPrefs>,
    /// The last device list given, if any.
    pub devices: Option<Vec<AudioDevice>>,
    /// Screen sharing: whether this device may share and why not, its own
    /// share, and whose shares arrive.
    pub share: Box<ShareView>,
    /// Watch together in this voice channel.
    pub watch: Box<crate::watch::View>,
    /// This device's recording of the channel.
    pub recording: Box<crate::recording::RecordingView>,
    /// The server has priority speakers and lets this person be one here.
    pub can_priority: bool,
    /// Whispers from and to this device.
    pub whisper: Box<crate::whisper::View>,
    /// The media connection's smoothed round trip in ms, from the engine's
    /// figures once a second while in voice.
    pub rtt_ms: Option<u32>,
    /// Which connection this view is from: each one opened, a reconnect
    /// included, has a new number (from 1). The numbers that tell things
    /// once (alerts, results, pokes, the Server log, Watch together's
    /// notices and refusals) start again with each connection.
    pub connection: u64,
}

/// Numbers `Voice::connection`.
static CONNECTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long a roster may wait for the device list that names its members.
const PINS: Duration = Duration::from_secs(5);

/// How long going back to voice waits for the member list to say whether
/// another of this person's devices has voice.
const SETTLE: Duration = Duration::from_secs(3);

/// Numbers `Return::failed`.
static NOT_BACK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The voice channel to go back to, on launch or after a lost connection.
struct Rejoin {
    channel: String,
    /// On launch any refusal is told; after a lost connection only a full
    /// channel, as 1.0.0.
    launch: bool,
    /// When to stop waiting for the member list.
    until: Instant,
}

/// What to do about going back to a voice channel.
#[derive(Debug, PartialEq, Eq)]
enum Back {
    Join,
    /// The member list hasn't come since this connection opened (the
    /// server sends it just after), or lists this person in voice as this
    /// device's own old connection, which the server is replacing: wait.
    Wait,
    /// Quietly stay out: voice is offline, the channel is gone, or another
    /// of this person's devices has voice (joining would take it).
    Skip,
}

/// The server feature that has the member list give the mute and deafen of
/// the device in voice. An older server gives those of whichever device was
/// used last, which says nothing sure about the other one.
pub const VOICE_DEVICE: &str = "voice.device";

/// What mute and deafen are when voice comes here: the other device's. On a
/// server that can't be sure whose it lists, closed if either says so.
fn arriving(sure: bool, listed: (bool, bool), own: (bool, bool)) -> (bool, bool) {
    if sure {
        listed
    } else {
        (listed.0 || own.0, listed.1 || own.1)
    }
}

/// The mute and deafen of the person's other device, when it has voice: the
/// server lists them in a channel, by that device, while this one is in none.
fn other_device(view: &View, me: u64) -> Option<(bool, bool)> {
    if view.voice.channel.is_some() {
        return None;
    }
    (view.members.iter())
        .find(|m| m.id == me && m.channel_id.is_some())
        .map(|m| (m.muted, m.deafened))
}

/// 1.0.0's rules for going back to voice (`connectOnStartup` and
/// `reconnect`). `settled` says the member list has come since this
/// connection opened, or waiting for it is over.
fn back(view: &View, me: u64, channel: &str, settled: bool) -> Back {
    let exists =
        (view.channels.iter()).any(|row| matches!(row, Row::Voice { id, .. } if id == channel));
    if view.community.service != crate::community::Service::Running || !exists {
        return Back::Skip;
    }
    let listed = view
        .members
        .iter()
        .any(|m| m.id == me && m.channel_id.is_some());
    match (listed, settled) {
        (_, false) => Back::Wait,
        (false, true) => Back::Join,
        (true, true) => Back::Skip,
    }
}

/// A channel's file list with its names, from the task that opened them.
struct Named {
    channel: String,
    seq: u64,
    list: crate::sidebar::ChannelFiles,
    names: std::collections::HashMap<String, String>,
}

/// The server feature, and the capability this app declares, for voice
/// redundancy (`docs/native/voice-redundancy.md`).
pub(crate) const RED: &str = "voice.red";

/// What this app tells a server it can do, right after hello: only to a
/// server that lists the feature.
/// This device's clock, in ms since 1970.
fn local_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// `whispers` is whether this person takes any.
fn caps_record(server: &crate::community::ServerInfo, whispers: bool) -> Option<Value> {
    let every = [
        (RED, RED),
        (FEEDBACK, KEYFRAMES),
        (RECORD, NOTICE),
        (WHISPER, CAPABILITY),
        (crate::watch::TWITCH, crate::watch::TWITCH),
        (crate::text::webhook::FEATURE, crate::text::webhook::FEATURE),
    ];
    let caps: Vec<&str> = (every.into_iter())
        .filter(|(feature, _)| server.has(feature))
        .filter(|(feature, _)| whispers || *feature != WHISPER)
        .map(|(_, cap)| cap)
        .collect();
    (!caps.is_empty()).then(|| json!({"op":"client.caps","caps":caps}))
}

/// What a server is told about this app, once on each connection.
fn opening(
    server: &crate::community::ServerInfo,
    whispers: bool,
    client: Option<&crate::client_info::Client>,
) -> impl Iterator<Item = Value> + use<> {
    let info = client.and_then(|c| c.record(server));
    caps_record(server, whispers).into_iter().chain(info)
}

/// The server feature for share keyframe requests and reports.
const FEEDBACK: &str = "share.feedback";
/// The capability this app declares on such a server: as a viewer it asks
/// for keyframes (`share.keyframe`), so a sharer whose viewers all declared
/// it may drop the 2 s encoder rebuild. Older apps never ask.
const KEYFRAMES: &str = "share.keyframe";

/// Whether everyone else in `channel` declared `cap`.
fn peers_declared(members: &[Member], me: u64, channel: &str, cap: &str) -> bool {
    members
        .iter()
        .filter(|m| m.id != me && m.channel_id.as_deref() == Some(channel))
        .all(|m| m.caps.iter().any(|c| c == cap))
}

/// Whether everyone else in `channel` declared `voice.red`, so RED sent
/// there can be read by all who hear it.
/// What a push-to-talk key event leaves the microphone at. Held (`toggle`
/// off) it follows the key; as a switch each press flips it and the release
/// changes nothing. None (the shortcut was revoked) always closes it.
fn latch(toggle: bool, now: Option<bool>, key: Option<bool>) -> Option<bool> {
    match key {
        Some(true) if toggle => Some(now != Some(true)),
        Some(false) if toggle => now,
        other => other,
    }
}

#[test]
fn a_push_to_talk_switch_flips_on_each_press_and_ignores_the_release() {
    // Held: the key's own state.
    assert_eq!(latch(false, None, Some(true)), Some(true));
    assert_eq!(latch(false, Some(true), Some(false)), Some(false));
    // A switch: on, stays on over the release, off on the next press.
    let on = latch(true, None, Some(true));
    assert_eq!(on, Some(true));
    assert_eq!(latch(true, on, Some(false)), on);
    let off = latch(true, on, Some(true));
    assert_eq!(off, Some(false));
    assert_eq!(latch(true, off, Some(false)), off);
    assert_eq!(latch(true, off, Some(true)), Some(true));
    // Muting and the like drop it (None); the release after that opens nothing.
    assert_eq!(latch(true, None, Some(false)), None);
    assert_eq!(latch(true, on, None), None);
}

/// The server feature, and the permission, for priority speakers.
const PRIORITY: &str = "voice.priority";

/// Whose voices the others in `channel` give way to here. This person's own
/// turns nobody down for them: they hear the rest as before.
fn priority_speakers(members: &[Member], me: u64, channel: &str) -> Vec<u64> {
    let mut ids: Vec<u64> = (members.iter())
        .filter(|m| m.priority && m.id != me && m.channel_id.as_deref() == Some(channel))
        .map(|m| m.id)
        .collect();
    ids.sort_unstable();
    ids
}

fn red_peers(members: &[Member], me: u64, channel: &str) -> bool {
    peers_declared(members, me, channel, RED)
}

/// Whether everyone else in `channel` declared `share.keyframe`, so all who
/// may watch this device's share ask for the keyframes they miss.
fn keyframe_peers(members: &[Member], me: u64, channel: &str) -> bool {
    peers_declared(members, me, channel, KEYFRAMES)
}

/// The worst loss (percent) the server reports among the others in
/// `channel`: what the people hearing this device may be losing. The
/// server's figure is per connection and the worse of both directions.
fn listener_loss(
    quality: &std::collections::HashMap<u64, crate::community::Quality>,
    members: &[Member],
    me: u64,
    channel: &str,
) -> f64 {
    members
        .iter()
        .filter(|m| m.id != me && m.channel_id.as_deref() == Some(channel))
        .filter_map(|m| quality.get(&m.id)?.loss)
        .map(f64::from)
        .fold(0., f64::max)
}

/// The server as this device's whispers see it. `refusal` as
/// `Session::whisper_refusal` gives it.
fn scene<'a>(view: &'a View, me: u64, sender: Option<u64>, refusal: Option<String>) -> Scene<'a> {
    let afk = view.channels.iter().find_map(|row| match row {
        Row::Voice { id, details, .. } if details.afk.is_some() => Some(id.as_str()),
        _ => None,
    });
    Scene {
        me,
        refusal,
        members: &view.members,
        afk,
        sender,
    }
}

struct Session<'a> {
    reorder: Option<u64>,
    change: Option<(u64, u64, &'static str, crate::sidebar::Change)>,
    /// The channel whose Files dialog is open.
    files: Option<crate::file_list::Watch>,
    /// Where decrypted file names come back from.
    named: mpsc::Sender<Named>,
    away: &'a mut crate::away::Away,
    /// Whether voice is here or on another server.
    place: &'a mut crate::connections::VoicePlace,
    hold: Option<bool>,
    /// The push-to-mute key is held.
    push_mute: bool,
    /// The priority speaker key is held.
    priority: bool,
    /// The server was told this device is a priority speaker, and has not
    /// been told, or ended it itself, since.
    priority_told: bool,
    /// This device's recording.
    recorder: Recorder,
    /// Where news of a recording's file comes from.
    record_events: mpsc::Sender<RecordEvent>,
    whispers: Whispers,
    /// Where commits made or opened for whispers come back from.
    whisper_done: mpsc::Sender<Done>,
    /// Who is whispering to this person now.
    whispered: Vec<u64>,
    /// This device's media sender number, once a grant has said it.
    sender: Option<u64>,
    hello: &'a mut Value,
    pins: Option<&'a mut crate::pins::Pins>,
    device: Option<&'a crate::device::Device>,
    profile: Option<&'a crate::migration::NativeProfile>,
    tx: &'a watch::Sender<Option<Update>>,
    control: mpsc::Sender<String>,
    local: mpsc::Sender<Input>,
    view: View,
    me: u64,
    server: String,
    next: u64,
    /// This device's own mute and deafen, while `view.voice` shows those of
    /// the person's other device, which has voice.
    own_mute: Option<(bool, bool)>,
    /// The request ID and channel of a join the server has not answered.
    asked: Option<(u64, String)>,
    /// The password sent with that join.
    asked_password: Option<zeroize::Zeroizing<String>>,
    /// The channel this device is in and the password it joined with, to
    /// go back in after a lost connection. Memory only.
    password: Option<(String, zeroize::Zeroizing<String>)>,
    /// Who the server was told this device watches (`share.watch`).
    told: crate::share::Told,
    /// `share.watch`, `client.caps` and `client.info` requests not yet
    /// answered: their answers are ignored.
    watch_requests: std::collections::HashSet<u64>,
    /// `client.caps` was sent on this connection.
    declared: bool,
    /// Watch together requests waiting for an answer.
    together: std::collections::HashMap<u64, crate::watch::Op>,
    /// Requests whose answer somebody waits for, by number.
    answers: std::collections::HashMap<u64, Waiting>,
    /// Viewer lists that came while a join was being answered, applied
    /// once it is (the server may send them before its answer).
    early_viewers: Vec<(u64, Vec<u64>)>,
    /// The voice channel to go back to, until it is joined or skipped.
    rejoin: Option<Rejoin>,
    /// Going back was asked: what to say if the server refuses.
    rejoining: Option<Rejoin>,
    /// When this device last joined, rejoined or was moved into its voice
    /// channel: shares arriving soon after were already on.
    arrived: Option<Instant>,
    /// A roster whose devices are not all listed yet, and when to give up.
    roster: Option<(Value, Instant)>,
    /// Channels, categories and grants arrive separately: when an
    /// inconsistent set must have settled.
    settling: Option<Instant>,
    /// Encrypted text, when this device has a registered identity.
    text: Option<crate::text::Text>,
    moderation: crate::moderation::Moderation,
    /// Keeps the Server log on this computer, if the person has it kept.
    saver: Option<crate::moderation::Saver>,
    sharing: Sharing,
    /// The generation of the last roster handed to the engine.
    generation: Option<String>,
    /// The screenshare permission of the last grant for it.
    grant: Option<bool>,
    /// Where shares are shown, as the window last said.
    area: Option<Area>,
    /// Where each further share is shown (`Command::Tile`).
    tiles: std::collections::HashMap<u64, Area>,
    community: crate::community::Tracker,
    /// The last media counters from the engine, for `stats.report`.
    counters: Option<(std::time::Instant, Value)>,
    /// What passed over the last ten seconds, by those counters.
    losses: crate::loss::Window,
}

/// Who waits for the answer to a request (`asked::Asked`).
enum Waiting {
    Moderation(crate::moderation::Action, crate::asked::Answer<()>),
    Community(crate::asked::Answer<Value>),
}

impl Waiting {
    /// Nobody may be there any more.
    fn answer(self, reply: &Value) {
        use crate::asked::Denied;
        let ok = reply["ok"] == true;
        match self {
            Self::Moderation(action, to) => drop(to.send(match ok {
                true => Ok(()),
                false => Err(Denied::refused(
                    reply,
                    crate::moderation::refusal(
                        reply["error"].as_str().unwrap_or(""),
                        reply["retryAfter"].as_u64(),
                        &action,
                    ),
                )),
            })),
            Self::Community(to) => drop(to.send(match ok {
                true => Ok(reply.clone()),
                false => Err(Denied::refused(reply, crate::community::refusal(reply))),
            })),
        }
    }
}

impl Session<'_> {
    fn publish(&mut self) -> Result<(), Error> {
        if let Some(saver) = &mut self.saver {
            saver.follow(&self.view.board.log);
        }
        if let Some(channel) = &self.view.text.channel {
            let grant_channel = self.view.text.parent.as_ref().unwrap_or(channel);
            let grants = self.hello["channelPermissions"][grant_channel].as_array();
            let has = |permission: &str| grants.is_some_and(|p| p.iter().any(|v| v == permission));
            self.view.text.can_create =
                self.view.text.parent.is_none() && has("thread.create") && has("text.send");
            self.view.text.can_manage = has("text.manage");
            self.view.text.can_attach = has("text.attach") && has("text.send");
            self.view.text.can_react = has("text.react");
            self.view.text.can_poll = has("poll.create")
                && has("text.send")
                && self.view.community.server.has("poll.create");
            self.view.text.can_command = has(crate::command::USE)
                && has("text.send")
                && self.view.community.server.has(crate::command::FEATURE)
                && !self.view.community.is_bot;
        }
        let watch = self.view.voice.channel.as_ref().map(|channel| {
            let grants = self.hello["channelPermissions"][channel].as_array();
            let has = |permission: &str| grants.is_some_and(|p| p.iter().any(|v| v == permission));
            let start = has("watch.start") && self.view.community.server.has("watch");
            (start, start && has("member.mute"))
        });
        let (can_start, can_take) = watch.unwrap_or_default();
        self.view.voice.watch.can_start = can_start;
        self.view.voice.watch.can_take = can_take;
        // Leaving or changing channel ends a recording of the old one.
        if (self.recorder.channel()).is_some_and(|c| Some(c) != self.view.voice.channel.as_deref())
        {
            self.end_recording(Why::Left)?;
        }
        if self.view.voice.channel.is_some() {
            // Where a later choice has voice this changes nothing: that
            // change is on its way here, and has this session leave.
            self.place.hold();
        } else if self.asked.is_none() && self.rejoin.is_none() {
            self.place.release();
        }
        *self.view.voice.recording = self.recorder.view(self.may(RECORD));
        self.view.voice.can_priority = self.may(PRIORITY);
        self.tell_priority()?;
        self.step_whispers()?;
        self.refresh_share();
        self.tell_watching()?;
        self.view.voice.back.pending = self.rejoin.is_some() || self.rejoining.is_some();
        let ptt = self.view.voice.audio.activation == crate::audio_profile::Activation::Ptt;
        self.view.voice.ptt_open =
            self.hold == Some(true) || (ptt && (self.priority || self.whispers.talks()));
        let update = if self.settling.is_some() {
            Update::Synchronising
        } else {
            Update::Ready(self.view.clone())
        };
        self.tx.send(Some(update)).map_err(|_| Error::Transport)
    }

    /// Whether this person holds a channel permission of a feature named the
    /// same, in the voice channel this device is in.
    fn may(&self, permission: &str) -> bool {
        self.view.voice.channel.as_ref().is_some_and(|channel| {
            let grants = self.hello["channelPermissions"][channel].as_array();
            grants.is_some_and(|p| p.iter().any(|v| v == permission))
        }) && self.view.community.server.has(permission)
    }

    /// Whether a held key may open the microphone now.
    fn may_hold(&self) -> bool {
        let v = &self.view.voice;
        v.secured
            && !v.joining
            && !v.muted
            && !v.deafened
            && !v.server_muted
            && self.settling.is_none()
            && (v.channel.as_deref().and_then(|id| self.row(id))).is_some_and(|(_, talk)| talk)
    }

    /// Why nobody can be whispered to from here, in words, if so. The
    /// server closes this device's whispers for the same reasons.
    fn whisper_refusal(&self) -> Option<String> {
        let refusal = if !self.view.community.server.has(WHISPER) {
            "This server doesn't have whispers."
        } else if self.view.voice.channel.is_none() {
            "Join a voice channel to whisper."
        } else if (self.view.board.standing).timed_out(crate::community::now_ms()) {
            "You are timed out and can't whisper for now."
        } else if !self.may(WHISPER) {
            "You can't whisper from this channel."
        } else {
            return None;
        };
        Some(refusal.into())
    }

    /// The push-to-mute key was pressed or let go.
    fn push_mute_key(&mut self, held: bool) -> Result<(), Error> {
        if self.push_mute == held {
            return Ok(());
        }
        self.push_mute = held;
        self.reconfigure()?;
        self.publish()
    }

    /// The priority speaker key was pressed or let go.
    fn priority_key(&mut self, held: bool) -> Result<(), Error> {
        // As push to talk: a press that can't talk does nothing.
        let held = held && self.may_hold();
        if self.priority == held {
            return Ok(());
        }
        self.priority = held;
        // Let go, the microphone closes as it does after push to talk.
        self.hold = self.hold.or(Some(false));
        self.reconfigure()?;
        self.publish()
    }

    /// The whisper keys held changed.
    fn whisper_keys(&mut self, down: Vec<String>) -> Result<(), Error> {
        let v = &self.view.voice;
        let refusal = if self.may_hold() {
            None
        } else if v.server_muted {
            Some("You are muted on this server and can't whisper.")
        } else if v.muted || v.deafened {
            Some("Unmute to whisper.")
        } else if !v.secured || v.joining || self.settling.is_some() {
            Some("Voice isn't ready yet. Try again in a moment.")
        } else {
            Some("You can't speak in this channel.")
        };
        let blocked = self.whisper_refusal();
        let scene = scene(&self.view, self.me, self.sender, blocked);
        (self.whispers).keys(down, refusal.map(str::to_owned), &scene);
        if self.whispers.talks() {
            // As the priority speaker key.
            self.hold = self.hold.or(Some(false));
        }
        // Where the microphone goes changes before it opens or closes.
        self.step_whispers()?;
        self.reconfigure()?;
        self.publish()
    }

    /// Whispers follow whatever changed.
    fn step_whispers(&mut self) -> Result<(), Error> {
        let refusal = self.whisper_refusal();
        let can = refusal.is_none();
        let scene = scene(&self.view, self.me, self.sender, refusal);
        let acts = self.whispers.step(&scene, Instant::now());
        self.carry(acts)?;
        let offered = self.view.community.server.has(WHISPER);
        *self.view.voice.whisper = self.whispers.view(offered, can, &self.whispered);
        Ok(())
    }

    /// Carries out what whispers ask for.
    fn carry(&mut self, acts: impl IntoIterator<Item = Act>) -> Result<(), Error> {
        for act in acts {
            match act {
                Act::Ask(record) => {
                    let id = self.request(record)?;
                    self.whispers.asked(id);
                }
                Act::Tell(record) => {
                    let id = self.request(record)?;
                    self.watch_requests.insert(id);
                }
                Act::Engine(order) => {
                    (self.local.try_send(Input::Whisper(order))).map_err(|_| Error::Transport)?
                }
                Act::Seal(seal) => self.away(|keys| seal.run(keys)),
                Act::Open(opening) => self.away(|keys| opening.run(keys)),
            }
        }
        Ok(())
    }

    /// Runs `work` with this device's keys on a thread of its own: the key
    /// store may be slow, or ask for its password.
    fn away(&self, work: impl FnOnce(&crate::e2ee::Protected) -> Done + Send + 'static) {
        // Without an identity there is no voice, so nothing to whisper.
        let Some(device) = self.device else {
            return;
        };
        let keys = crate::e2ee::Protected::of(device);
        let done = self.whisper_done.clone();
        tokio::task::spawn_blocking(move || {
            let _ = done.blocking_send(work(&keys));
        });
    }

    fn whisper_done(&mut self, done: Done) -> Result<(), Error> {
        let acts = match done {
            Done::Sealed(serial, commit) => self.whispers.sealed(serial, commit, Instant::now()),
            Done::Opened(opening, secret) => {
                self.whispers.opened(opening, secret).into_iter().collect()
            }
        };
        self.carry(acts)?;
        self.publish()
    }

    /// Lets go of the held keys: whatever ends them (a mute, another
    /// channel), they have to be pressed again.
    fn let_go(&mut self) {
        self.hold = None;
        self.priority = false;
        self.whispers.let_go();
    }

    /// Tells the server when this device starts or stops being a priority
    /// speaker. A refusal is quiet: the key still talks as usual.
    fn tell_priority(&mut self) -> Result<(), Error> {
        let on = self.priority && self.view.voice.can_priority;
        if on != self.priority_told {
            self.priority_told = on;
            let id = self.request(json!({"op":"voice.priority","on":on}))?;
            self.watch_requests.insert(id);
        }
        Ok(())
    }

    /// Asks for `recording` to change, on its own: a refusal applies
    /// nothing else in the request.
    fn tell_recording(&mut self, on: bool) -> Result<u64, Error> {
        let v = &self.view.voice;
        self.request(
            json!({"op":"voice.state","muted":v.muted,"deafened":v.deafened,"recording":on}),
        )
    }

    /// Ends this device's recording, or a start in progress, and tells the
    /// server unless it knows.
    fn end_recording(&mut self, why: Why) -> Result<(), Error> {
        let tell = matches!(why, Why::Stopped | Why::File(_));
        let stopped = self.recorder.stop(why);
        if stopped == Stop::Engine {
            (self.local.try_send(Input::Record(None))).map_err(|_| Error::Transport)?;
        }
        if let Stop::Asked(id) = stopped {
            self.watch_requests.insert(id);
        }
        if stopped != Stop::Nothing && (tell || matches!(stopped, Stop::Asked(_))) {
            let id = self.tell_recording(false)?;
            self.watch_requests.insert(id);
        }
        Ok(())
    }

    fn start_recording(&mut self, start: crate::recording::Start) {
        let named = self.view.voice.channel.clone().and_then(|channel| {
            let name = self.view.channels.iter().find_map(|row| match row {
                Row::Voice { id, name, .. } if *id == channel => Some(name.clone()),
                _ => None,
            })?;
            Some((channel, name))
        });
        let refuse = |why: &str| {
            let _ = (start.told).send(crate::recording::Told::Failed(why.into()));
        };
        let Some((channel, name)) = named else {
            return refuse("Join a voice channel to record it.");
        };
        if !self.may(RECORD) {
            return refuse("You can't record in this channel.");
        }
        if !self.recorder.idle() {
            return;
        }
        let serial = (self.recorder).begin(channel.clone(), start.told.clone());
        let server = self.view.community.server.name.clone();
        let events = self.record_events.clone();
        // The disk may be slow, or a share that is not there.
        tokio::task::spawn_blocking(move || {
            let file =
                crate::recording::open(start, &server, &name, channel, serial, events.clone());
            let _ = events.blocking_send(RecordEvent::Opened(serial, file));
        });
    }

    fn record_event(&mut self, event: RecordEvent) -> Result<(), Error> {
        match event {
            RecordEvent::Opened(serial, file) => {
                if let Some(file) = self.recorder.opened(serial, file) {
                    let id = self.tell_recording(true)?;
                    self.recorder.asked(id, file);
                }
            }
            RecordEvent::Broken(serial) => {
                if self.recorder.broken(serial) {
                    self.end_recording(Why::File(String::new()))?;
                }
            }
        }
        self.publish()
    }

    /// Before going into voice: mute, deafen and the audio choices as they
    /// were last set in this run, on whatever server that was. Voice taken
    /// from the person's other device keeps that device's mute and deafen, so
    /// moving never opens a microphone they had closed. The server is told
    /// before it is asked to join.
    fn catch_up(&mut self) -> Result<(), Error> {
        let sure = self.view.community.server.has(VOICE_DEVICE);
        let own = (self.own_mute.take())
            .or_else(|| self.profile.and_then(|p| p.voice_now().0))
            .unwrap_or((self.view.voice.muted, self.view.voice.deafened));
        let moved = other_device(&self.view, self.me).map(|listed| arriving(sure, listed, own));
        let Some(profile) = self.profile else {
            return match moved {
                Some((muted, deafened)) => self.take_mute(muted, deafened),
                None => Ok(()),
            };
        };
        let (mute, audio) = profile.voice_now();
        if let Some(audio) = audio {
            *self.view.voice.audio = audio;
        }
        if let Some((muted, deafened)) = moved {
            return self.take_mute(muted, deafened);
        }
        let voice = &mut self.view.voice;
        if let Some((muted, deafened)) = mute
            && !self.away.locked()
            && (voice.muted, voice.deafened) != (muted, deafened)
        {
            (voice.muted, voice.deafened) = (muted, deafened);
            self.request(json!({"op":"voice.state","muted":muted,"deafened":deafened}))?;
        }
        Ok(())
    }

    /// Mute and deafen come here with voice from the person's other device.
    fn take_mute(&mut self, muted: bool, deafened: bool) -> Result<(), Error> {
        self.away.carry(muted, deafened);
        if !self.away.locked() {
            (self.view.voice.muted, self.view.voice.deafened) = (muted, deafened);
        }
        if let Some(profile) = self.profile {
            profile.remember_mute(muted, deafened);
        }
        let v = &self.view.voice;
        let record = json!({"op":"voice.state","muted":v.muted,"deafened":v.deafened});
        self.request(record)?;
        Ok(())
    }

    /// The member list that came while connecting: whether voice is on the
    /// person's other device, which `presence` says from then on.
    fn find_voice(&mut self) {
        if self.view.voice.channel.is_none() && self.asked.is_none() {
            self.view.community.elsewhere = (self.view.members.iter())
                .find(|m| m.id == self.me)
                .and_then(|m| m.channel_id.clone());
            self.mirror_mute();
        }
    }

    /// While the person's other device has voice, the buttons here show its
    /// mute and deafen; this device's own come back when it leaves.
    fn mirror_mute(&mut self) {
        if self.away.locked() {
            return;
        }
        let sure = self.view.community.server.has(VOICE_DEVICE);
        let theirs = (sure && self.view.community.elsewhere.is_some())
            .then(|| other_device(&self.view, self.me))
            .flatten();
        let voice = &mut self.view.voice;
        if let Some(theirs) = theirs {
            self.own_mute.get_or_insert((voice.muted, voice.deafened));
            (voice.muted, voice.deafened) = theirs;
        } else if let Some(own) = self.own_mute.take() {
            (voice.muted, voice.deafened) = own;
            if voice.notice.as_deref() == Some(ELSEWHERE_LOCKED) {
                voice.notice = None;
            }
        }
    }

    /// Keep the custom status for the next connection.
    fn save_status(&self) {
        if let Some(profile) = self.profile {
            let status = self.view.community.status.clone();
            let _ = profile.change_voice_settings(|saved| saved.status = status);
        }
    }

    /// Forget the saved custom status once its time passed. Another server's
    /// session may have saved a newer one, which stays.
    fn drop_status(&self) {
        if let Some(profile) = self.profile {
            let now = crate::community::now_ms();
            let _ = profile.change_voice_settings(|saved| {
                saved.status.take_if(|s| s.over(now));
            });
        }
    }

    /// Send the custom status to a server that has them. The server reads
    /// a missing `muted` or `deafened` as off, so both always go along.
    /// `asked` is whether the person just set or cleared it.
    fn tell_status(&mut self, asked: bool) -> Result<(), Error> {
        self.community.status_settled();
        let community = &self.view.community;
        if !community.server.has("member.status") {
            return Ok(());
        }
        let status = community.status_here();
        let v = &self.view.voice;
        let id = self.request(
            json!({"op":"voice.state","muted":v.muted,"deafened":v.deafened,
            "status":status.map(|s| s.to_json())}),
        )?;
        let pending = if asked {
            crate::community::Pending::Plain(crate::community::Kind::Status)
        } else {
            crate::community::Pending::SavedStatus
        };
        self.community.sent(id, pending);
        Ok(())
    }

    /// The custom status ends once its time passes, here as on the server.
    fn expire_status(&mut self) -> Result<(), Error> {
        let status = &mut self.view.community.status;
        if status
            .take_if(|s| s.over(crate::community::now_ms()))
            .is_some()
        {
            self.community.status_settled();
            self.drop_status();
            self.publish()?;
        }
        Ok(())
    }

    fn request(&mut self, mut record: Value) -> Result<u64, Error> {
        // Watch together refuses a channel's Twitch link for someone in it
        // who hasn't said that their app plays them.
        if record["op"] == "client.caps" {
            self.declared = true;
        } else if record["op"] == "channel.join" {
            debug_assert!(
                self.declared || caps_record(&self.view.community.server, false).is_none(),
                "client.caps goes before channel.join"
            );
        }
        self.next += 1;
        record["id"] = json!(self.next);
        self.control
            .try_send(record.to_string())
            .map_err(|_| Error::Transport)?;
        Ok(self.next)
    }

    /// Tells the server whose shares this device shows now, quietly, so
    /// everyone sees how many watch (`share.viewers`).
    fn tell_watching(&mut self) -> Result<(), Error> {
        let enabled = self.view.community.server.has("share.viewers");
        let channel = self.view.voice.channel.clone();
        let records = self
            .told
            .sync(enabled, channel.as_deref(), self.me, &self.view.voice.share);
        for record in records {
            let id = self.request(record)?;
            self.watch_requests.insert(id);
        }
        Ok(())
    }

    fn engine(&self, record: Value) -> Result<(), Error> {
        self.local
            .try_send(Input::Local(record.to_string()))
            .map_err(|_| Error::Transport)
    }

    fn row(&self, channel: &str) -> Option<(bool, bool)> {
        self.view.channels.iter().find_map(|row| match row {
            Row::Voice {
                id,
                can_connect,
                can_speak,
                ..
            } if id == channel => Some((*can_connect, *can_speak)),
            _ => None,
        })
    }

    /// Tell the engine what it may capture and play. The relay enforces the
    /// same microphone rule; this keeps the device closed as well.
    fn configure(&self, channel: &str) -> Result<(), Error> {
        let voice = &self.view.voice;
        let may_talk = self.settling.is_none()
            && self.row(channel).is_some_and(|(_, speak)| speak)
            && !voice.server_muted;
        let red_caps = self.view.community.server.has(RED);
        let red_peers = red_caps && red_peers(&self.view.members, self.me, channel);
        let feedback = self.view.community.server.has(FEEDBACK);
        let mut config = json!({"op":"local.config","channelId":channel,
        "muted":voice.muted,"deafened":voice.deafened,"mayTalk":may_talk,
        // Voice redundancy: read it (this device declared it), and send
        // it (everyone else in the channel declared it too).
        "redCaps":red_caps,"redPeers":red_peers,
        // The priority speaker and whisper keys talk too.
        "held":self.hold == Some(true) || self.priority || self.whispers.talks(),"pushMuted":self.push_mute || (voice.audio.activation == crate::audio_profile::Activation::Ptt && self.hold.is_none()),
        // The figures stay on this computer, for Copy diagnostics.
        "debug":true,
        // Viewers ask for keyframes and report how shares arrive.
        "shareFeedback":feedback,
        // And every one who may watch here does: no 2 s rebuild.
        "shareKeyframePeers":feedback && keyframe_peers(&self.view.members, self.me, channel),
        // Who the others here give way to, if this person wants that.
        "priority":if voice.audio.duck_priority {
            priority_speakers(&self.view.members, self.me, channel)
        } else {
            Vec::new()
        }});
        if let (Some(base), Some(audio)) = (
            config.as_object_mut(),
            voice
                .audio
                .engine_fields(voice.devices.as_deref())
                .as_object(),
        ) {
            base.extend(audio.clone());
        }
        self.engine(config)
    }

    /// Out of voice on this device: stop capture and playback and drop keys.
    fn silence(&mut self, notice: Option<String>) -> Result<(), Error> {
        self.roster = None;
        self.asked = None;
        self.asked_password = None;
        self.password = None;
        self.rejoining = None;
        self.let_go();
        self.counters = None;
        self.losses.clear();
        self.view.community.loss_now = None;
        let voice = &mut self.view.voice;
        voice.channel = None;
        voice.watch.left();
        voice.rtt_ms = None;
        voice.audio_mode = None;
        voice.joining = false;
        voice.secured = false;
        voice.talking = false;
        voice.speaking.clear();
        self.whispers.left();
        self.whispered.clear();
        if notice.is_some() {
            voice.notice = notice;
        }
        self.leave_group();
        self.engine(json!({"op":"local.leave"}))
    }

    /// The group is gone: its grant, its shares and this device's own.
    fn leave_group(&mut self) {
        self.generation = None;
        self.grant = None;
        self.end_shares();
    }

    /// Another channel: this device's share belongs to the one it started
    /// in, and the shares there are not this channel's. The new channel's
    /// roster and grant may already have arrived, so they stay.
    fn end_shares(&mut self) {
        let share = &mut self.view.voice.share;
        if self.sharing.sharing() {
            self.sharing.stop(share);
        }
        share.sharers.clear();
        share.already.clear();
        share.watching = None;
        share.tiles.clear();
        share.viewers.clear();
        share.arriving.clear();
        self.area = None;
        self.tiles.clear();
    }

    fn end_remote_share(&mut self, user: u64) -> Result<(), Error> {
        let share = &mut self.view.voice.share;
        share.ended(user);
        share.arriving.remove(&user);
        let watching = share.watching == Some(user);
        let tiled = share.tiles.contains(&user);
        if watching {
            share.watching = None;
            self.area = None;
        }
        share.tiles.retain(|id| *id != user);
        self.tiles.remove(&user);
        if watching || tiled {
            self.surface(user, false)?;
        }
        Ok(())
    }

    /// Whether this device may share now, from the grant and the channel.
    fn permit(&self) -> Permit {
        let voice = &self.view.voice;
        let channel = voice.channel.as_deref().and_then(|id| {
            (self.hello["channels"].as_array()?.iter())
                .find(|ch| ch["id"] == id)
                .and_then(|ch| ch["screenshare"].as_bool())
        });
        Permit {
            in_channel: voice.channel.is_some(),
            secured: voice.secured,
            grant: self.grant,
            channel,
        }
    }

    /// Says why sharing is refused, and stops a share that may not go on.
    fn refresh_share(&mut self) {
        let refusal = crate::share::refusal(self.permit());
        let share = &mut self.view.voice.share;
        share.refusal = refusal.map(|(reason, _)| reason.to_owned());
        if let Some((reason, true)) = refusal
            && self.sharing.sharing()
        {
            self.sharing.stop(share);
            if self.view.voice.channel.is_some() {
                share.notice = Some(reason.to_owned());
            }
        }
    }

    /// Asks the engine to show or stop showing `user`'s share. This
    /// person's own share is the engine's preview.
    fn surface(&self, user: u64, shown: bool) -> Result<(), Error> {
        #[cfg(any(windows, target_os = "linux"))]
        {
            let area = if self.view.voice.share.watching == Some(user) {
                self.area
            } else {
                self.tiles.get(&user).copied()
            };
            let area = area.unwrap_or(Area {
                width: 1280,
                height: 720,
                ..Default::default()
            });
            // A Windows viewer needs a real parent HWND. The stage reports it
            // after the tile is laid out.
            #[cfg(windows)]
            let native_window = !invid_engine::video::has_frame_sink();
            #[cfg(not(windows))]
            let native_window = false;
            if native_window && shown && area.parent == 0 {
                return Ok(());
            }
            // Only Windows takes a parent window. Elsewhere the presenter
            // learns whose share a tile shows from it.
            let parent = if native_window {
                area.parent
            } else {
                user as isize
            };
            let surface = shown.then_some(invid_engine::video::Surface {
                parent,
                x: area.x,
                y: area.y,
                width: area.width.max(1),
                height: area.height.max(1),
            });
            let user = if user == self.me { 0 } else { user };
            self.local
                .try_send(Input::Surface(user, surface))
                .map_err(|_| Error::Transport)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (user, shown);
            Ok(())
        }
    }

    /// Shows the share being watched, once the codec is ready.
    fn show(&mut self) -> Result<(), Error> {
        let share = &self.view.voice.share;
        let shown: Vec<u64> = share
            .watching
            .into_iter()
            .chain(share.tiles.iter().copied())
            .collect();
        if shown.is_empty() || self.view.voice.channel.is_none() {
            return Ok(());
        }
        if self.sharing.codec() {
            for user in shown {
                self.surface(user, true)?;
            }
            Ok(())
        } else {
            self.view.voice.share.notice = Some("Getting the video codec…".into());
            Ok(())
        }
    }

    fn share_event(&mut self, event: ShareEvent) -> Result<(), Error> {
        let share = &mut self.view.voice.share;
        match event {
            ShareEvent::Listed(found) => self.sharing.listed(share, found),
            ShareEvent::Started(serial, result) => self.sharing.started(share, serial, result),
            ShareEvent::Ended(serial, reason) => self.sharing.ended(share, serial, reason),
            ShareEvent::Codec(serial, result) => {
                if !self.sharing.current_watch(serial) {
                    return Ok(());
                }
                match result {
                    Ok(()) => {
                        share.notice = None;
                        self.show()?;
                    }
                    Err(error) => share.notice = Some(error),
                }
            }
        }
        self.publish()
    }

    fn command(&mut self, command: Command) -> Result<(), Error> {
        match command {
            Command::Meter(slot) => {
                return self
                    .local
                    .try_send(Input::Meter(slot))
                    .map_err(|_| Error::Transport);
            }
            Command::Join(channel, password) => {
                if self.asked.is_some() || self.view.voice.channel.as_deref() == Some(&channel) {
                    return Ok(());
                }
                if self.view.community.is_bot {
                    self.view.voice.notice = Some("A bot can't join voice.".into());
                    return self.publish();
                }
                if !self.device.is_some_and(|d| d.has_voice()) || self.pins.is_none() {
                    self.view.voice.notice = Some("This device cannot join voice.".into());
                    return self.publish();
                }
                if !self.row(&channel).is_some_and(|(connect, _)| connect) {
                    self.view.voice.notice = Some("You cannot join this channel.".into());
                    return self.publish();
                }
                self.let_go();
                if self.view.voice.channel.is_none() {
                    self.catch_up()?;
                }
                // The engine has its settings before any roster can arrive.
                self.configure(&channel)?;
                let id = self.request(join_record(
                    &channel,
                    password.as_deref().map(String::as_str),
                ))?;
                self.asked = Some((id, channel));
                self.asked_password = password;
                self.early_viewers.clear();
                self.view.voice.joining = true;
                self.view.voice.notice = None;
            }
            Command::Leave => {
                self.rejoin = None;
                self.password = None;
                if self.view.voice.channel.is_none() && self.asked.is_none() {
                    return Ok(());
                }
                self.request(json!({"op":"channel.leave"}))?;
                self.silence(None)?;
            }
            Command::ManageChannels {
                snapshot,
                ticket,
                change,
            } => {
                let request = if change.requires_channel_manager()
                    && !self.view.board.standing.can_manage_channels()
                {
                    Err("You do not have permission to manage channels.")
                } else if self.settling.is_some()
                    || !std::sync::Arc::ptr_eq(&snapshot, &self.view.channels)
                {
                    Err("The channel list changed. Reopen the editor.")
                } else if self.change.is_some() || self.reorder.is_some() {
                    Err("Wait for the current channel change to finish.")
                } else {
                    change.record(&self.view.channels)
                };
                match request {
                    Ok((request, success)) => {
                        self.change = Some((self.request(request)?, ticket, success, change));
                    }
                    Err(error) => {
                        self.view.voice.channel_change =
                            Some(Box::new(crate::sidebar::ChangeResult {
                                ticket,
                                kind: change.kind(),
                                error: Some(error),
                                files: None,
                            }));
                    }
                }
            }
            Command::WatchFiles(channel) => self.watch_files(channel)?,
            Command::ChannelFileNames {
                channel,
                files,
                reply,
            } => {
                let visible = self.view.channels.iter().any(|row| {
                    matches!(row,
                    Row::Voice { id, .. } | Row::Text { id, .. } if id == &channel)
                });
                if let Some(text) = &mut self.text
                    && visible
                    && self.settling.is_none()
                    && files.iter().all(|file| file.channel_id == channel)
                {
                    text.file_names(channel, files, reply);
                }
            }
            Command::ChannelFileTransfer { transfer, reply } => {
                let channel = transfer.channel();
                let permitted = (self.view.channels.iter()).any(|row| match row {
                    Row::Voice { id, details, .. } | Row::Text { id, details, .. }
                        if id == channel =>
                    {
                        !matches!(transfer, crate::sidebar::FileTransfer::Upload { .. })
                            || details.can_upload_files
                    }
                    _ => false,
                });
                if let Some(text) = &mut self.text
                    && permitted
                    && self.settling.is_none()
                {
                    text.channel_file(transfer, reply);
                } else {
                    let _ = reply.send(Err("Channel file transfer is unavailable.".into()));
                }
            }
            Command::Reorder(snapshot, source, to) => {
                if !self.view.board.standing.can_manage_channels() {
                    self.view.voice.notice = Some("You cannot reorder channels.".into());
                } else if self.settling.is_some()
                    || !std::sync::Arc::ptr_eq(&snapshot, &self.view.channels)
                    || self.reorder.is_some()
                    || self.change.is_some()
                {
                    self.view.voice.notice =
                        Some("The channel list changed or is updating. Try again.".into());
                } else if let Some(ids) =
                    crate::sidebar::reordered(&self.hello["channels"], &source, to)
                {
                    self.reorder = Some(self.request(json!({"op":"channel.reorder","ids":ids}))?);
                    self.view.voice.notice = Some("Updating channel order…".into());
                } else {
                    self.view.voice.notice =
                        Some("Move within the same channel type and category.".into());
                }
            }
            // The shell decides when (`idle::activity_due`); only a server
            // with an AFK channel to move people to is told.
            Command::Activity => {
                if self.view.community.server.has("channel.afk") {
                    self.request(json!({"op":"activity"}))?;
                }
                return Ok(());
            }
            Command::Away(status, mute) => {
                self.let_go();
                if self.view.voice.notice.as_deref() == Some(AWAY_LOCKED) {
                    self.view.voice.notice = None;
                }
                self.away.set(&mut self.view.voice, status, mute);
                self.reconfigure()?;
                let v = &self.view.voice;
                let away = status != crate::away::Status::Here;
                let message = if away {
                    self.view.community.away_message.clone()
                } else {
                    String::new()
                };
                self.request(json!({"op":"voice.state","away":away,"awayMessage":message,"muted":v.muted,"deafened":v.deafened}))?;
            }
            Command::State { muted, deafened } => {
                if self.away.locked() {
                    self.view.voice.notice = Some(AWAY_LOCKED.into());
                    return self.publish();
                }
                if self.own_mute.is_some() {
                    self.view.voice.notice = Some(ELSEWHERE_LOCKED.into());
                    return self.publish();
                }
                let voice = &self.view.voice;
                if (voice.muted, voice.deafened) == (muted, deafened) {
                    return Ok(());
                }
                self.let_go();
                let voice = &mut self.view.voice;
                (voice.muted, voice.deafened) = (muted, deafened);
                self.request(json!({"op":"voice.state","muted":muted,"deafened":deafened}))?;
                if let Some(profile) = self.profile {
                    profile.remember_mute(muted, deafened);
                }
                self.reconfigure()?;
            }
            Command::Whispers(plan) => {
                let was = self.whispers.allow();
                let acts = self.whispers.set(plan);
                self.carry(acts)?;
                let allow = self.whispers.allow();
                if allow != was
                    && self.view.community.server.has(WHISPER)
                    && let Some(record) = caps_record(&self.view.community.server, allow)
                {
                    let id = self.request(record)?;
                    self.watch_requests.insert(id);
                }
            }
            #[cfg(feature = "test-audio")]
            Command::Engine(to) => {
                let _ = to.send(self.local.clone());
                return Ok(());
            }
            Command::Record(start) => match start {
                Some(start) => self.start_recording(start),
                None => self.end_recording(Why::Stopped)?,
            },
            Command::Threads(channel, action) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Threads(channel, action));
                }
            }
            Command::TextPins(channel, show) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Pins(channel, show));
                }
            }
            Command::OlderText(channel) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Older(channel))
                }
            }
            Command::ShowText(show) => {
                let required = show.parent.as_ref().unwrap_or(&show.channel);
                let readable = self.view.channels.iter().any(|row| match row {
                    Row::Text { id, .. } | Row::Voice { id, .. } => id == required,
                    Row::Category { .. } => false,
                });
                match self.text.as_mut() {
                    Some(text) if readable => text.request(crate::text::Request::Show(show)),
                    _ => self.view.text.reached = show.number,
                }
            }
            Command::MarkRead(channel, id) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Mark(channel, id))
                }
            }
            Command::MarkChannelRead(channel) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::MarkLatest(channel))
                }
            }
            Command::Attach(channel, body, mode, paths) => {
                if let Some(text) = self.text.as_mut()
                    && self.view.text.channel.as_ref() == Some(&channel)
                    && self.view.text.can_attach
                {
                    text.request(crate::text::Request::Send {
                        channel,
                        body,
                        mode,
                        paths,
                        voice: None,
                        drop_preview: false,
                    });
                }
                return Ok(());
            }
            Command::Notify(settings) => {
                let id = self.view.community.server.id.clone();
                if let Some(profile) = self.profile
                    && profile.save_server_notify(&id, &settings).is_err()
                {
                    self.view.voice.notice =
                        Some("The notification settings could not be saved.".into());
                    return self.publish();
                }
                self.view.community.notify = std::sync::Arc::new(settings.clone());
                if let Some(text) = self.text.as_mut() {
                    text.notify(settings);
                }
                return self.publish();
            }
            Command::Search(input) => {
                let channels = self
                    .view
                    .channels
                    .iter()
                    .filter_map(|row| match row {
                        Row::Voice { id, name, .. } | Row::Text { id, name, .. } => {
                            Some((id.clone(), name.clone()))
                        }
                        Row::Category { .. } => None,
                    })
                    .collect();
                let community = &self.view.community;
                let users = self.view.names();
                let accounts = self.view.accounts_behind();
                let roles = community
                    .roles
                    .iter()
                    .map(|r| (r.id.clone(), r.name.clone()))
                    .collect();
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Search(
                        input,
                        crate::text::search::Scope {
                            channels,
                            users,
                            accounts,
                            roles,
                        },
                    ));
                }
            }
            Command::StopSearch => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::StopSearch);
                }
            }
            Command::ClearSearch => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::ClearSearch);
                }
            }
            Command::Picture(picture, answer) => match self.text.as_mut() {
                Some(text) => text.request(crate::text::Request::Picture(picture, answer)),
                None => {
                    let _ = answer.send(Err("The connection was lost.".into()));
                }
            },
            Command::ServerIcon(picked, answer) => match self.text.as_mut() {
                Some(text) => text.request(crate::text::Request::ServerIcon(picked, answer)),
                None => {
                    let _ = answer.send(Err("The connection was lost.".into()));
                }
            },
            Command::Media(channel, id, index, answer) => match self.text.as_mut() {
                Some(text) => text.request(crate::text::Request::Media(channel, id, index, answer)),
                None => {
                    let _ = answer.send(Err("The connection was lost.".into()));
                }
            },
            Command::SaveAttachment(channel, id, index, path) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Save(channel, id, index, path));
                }
                return Ok(());
            }
            Command::RemovePreview { channel, id, body } => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Send {
                        paths: Vec::new(),
                        channel,
                        body,
                        mode: crate::text::Write::Edit(id),
                        voice: None,
                        drop_preview: true,
                    });
                }
                return Ok(());
            }
            Command::WriteText(channel, body, mode) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Send {
                        paths: Vec::new(),
                        channel,
                        body,
                        mode,
                        voice: None,
                        drop_preview: false,
                    });
                }
                return Ok(());
            }
            Command::ActText(channel, id, action) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Act(channel, id, action));
                }
                return Ok(());
            }
            Command::Asked(asked) => return self.asked(asked),
            Command::SendVoice(channel, mode, voice) => {
                if let Some(text) = self.text.as_mut()
                    && self.view.text.channel.as_ref() == Some(&channel)
                    && self.view.text.can_attach
                {
                    text.request(crate::text::Request::Send {
                        channel,
                        body: String::new(),
                        mode,
                        paths: Vec::new(),
                        voice: Some(voice),
                        drop_preview: false,
                    });
                }
                return Ok(());
            }
            Command::Post(post) => {
                match self.text.as_mut() {
                    Some(text) => text.request(crate::text::Request::Post(post)),
                    None => {
                        let sends = std::sync::Arc::make_mut(&mut self.view.text.sends);
                        sends.insert(
                            post.nonce,
                            crate::text::Sending::Failed(
                                "Encrypted text is unavailable on this device.".into(),
                            ),
                        );
                        return self.publish();
                    }
                }
                return Ok(());
            }
            Command::Invoke(post, command) => {
                let refused = self.uninvokable(&command);
                let post = crate::text::Post {
                    body: command.words(&self.view),
                    paths: Vec::new(),
                    voice: None,
                    preview: None,
                    ..post
                };
                match (refused, self.text.as_mut()) {
                    (None, Some(text)) => {
                        text.request(crate::text::Request::Invoke(post, command));
                    }
                    (Some(why), Some(text)) => text.refuse(post.nonce, why),
                    (_, None) => return self.command(Command::Post(post)),
                }
                return Ok(());
            }
            Command::Poll(channel, poll) => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Poll(channel, poll));
                }
                return Ok(());
            }
            Command::Together(op) => {
                if self.view.voice.channel.is_none() {
                    self.view
                        .voice
                        .watch
                        .refused("Join a voice channel to watch together.".into());
                    return self.publish();
                }
                let id = self.request(op.record())?;
                self.view.voice.watch.asked(&op, local_ms());
                self.together.insert(id, op);
                return Ok(());
            }
            Command::OpenText(channel) => {
                let parent = self
                    .view
                    .text
                    .threads
                    .as_ref()
                    .and_then(|list| list.iter().find(|t| t.id == channel))
                    .map(|t| t.parent_id.clone());
                let required = parent.as_ref().unwrap_or(&channel);
                let readable = self.view.channels.iter().any(|row| match row {
                    Row::Text { id, .. } | Row::Voice { id, .. } => id == required,
                    Row::Category { .. } => false,
                });
                match self.text.as_mut() {
                    Some(text) if readable => {
                        text.request(crate::text::Request::Open(channel, parent))
                    }
                    _ => {
                        *self.view.text = crate::text::TextView {
                            channel: Some(channel),
                            notice: Some("Encrypted text is unavailable on this device.".into()),
                            ..Default::default()
                        };
                    }
                }
            }
            Command::SendText { channel, body } => {
                if let Some(text) = self.text.as_mut() {
                    text.request(crate::text::Request::Send {
                        paths: Vec::new(),
                        channel,
                        body,
                        mode: crate::text::Write::New,
                        voice: None,
                        drop_preview: false,
                    });
                }
                return Ok(());
            }
            Command::Moderate { user, action } => {
                self.moderate(user, action)?;
                return self.publish();
            }
            Command::Community(crate::community::Request::SecurityCode(user)) => {
                self.security(Some(user));
            }
            Command::Community(crate::community::Request::ConfirmCode(user, code)) => {
                self.confirm_code(user, &code)?;
            }
            Command::Community(request) => {
                let developer = matches!(request, crate::community::Request::DeveloperStats(_));
                let away = matches!(request, crate::community::Request::AwayMessage(_));
                let status = matches!(request, crate::community::Request::Status(_));
                if let (crate::community::Request::AwayMessage(text), Some(profile)) =
                    (&request, self.profile)
                {
                    let text = crate::inbox::display_text(text.trim(), crate::community::AWAY_MAX);
                    let _ = profile.change_voice_settings(|saved| saved.away_message = text);
                }
                if let Some((record, pending)) =
                    self.community.prepare(&mut self.view.community, request)
                {
                    let id = self.request(record)?;
                    self.community.sent(id, pending);
                }
                if developer {
                    self.reconfigure()?;
                }
                if status {
                    self.save_status();
                    self.tell_status(true)?;
                }
                // A new message while away is sent at once.
                if away && self.view.voice.away != crate::away::Status::Here {
                    let v = &self.view.voice;
                    self.request(json!({"op":"voice.state","away":true,
                        "awayMessage":self.view.community.away_message,"muted":v.muted,"deafened":v.deafened}))?;
                }
            }
            Command::ShareSources => {
                self.sharing.list();
                return Ok(());
            }
            Command::StartShare(choice) => {
                let refusal = crate::share::refusal(self.permit());
                match (refusal, self.view.voice.channel.clone()) {
                    (None, Some(channel)) => {
                        self.sharing
                            .start(&mut self.view.voice.share, choice, channel)
                    }
                    (refusal, _) => {
                        self.view.voice.share.notice = Some(
                            refusal
                                .map_or("Join a voice channel to share your screen.", |r| r.0)
                                .into(),
                        )
                    }
                }
            }
            Command::StopShare => {
                self.sharing.stop(&mut self.view.voice.share);
                self.view.voice.share.notice = None;
            }
            Command::Watch { user, area } => {
                let share = &mut self.view.voice.share;
                let previous = share.watching.filter(|old| Some(*old) != user);
                share.watching = user;
                if previous.is_some() || area.is_some() {
                    self.area = area;
                }
                if let Some(old) = previous.filter(|old| !share.tiles.contains(old)) {
                    self.surface(old, false)?;
                }
                self.show()?;
            }
            Command::Preview(on) => {
                let share = &self.view.voice.share;
                let me = self.me;
                if on {
                    if matches!(share.local, crate::share::Local::Sharing { .. })
                        && self.sharing.codec()
                    {
                        self.surface(me, true)?;
                    }
                } else if share.watching != Some(me) && !share.tiles.contains(&me) {
                    self.surface(me, false)?;
                }
            }
            Command::Tile { user, shown, area } => {
                let share = &mut self.view.voice.share;
                match shown {
                    true => {
                        if !share.tiles.contains(&user) {
                            if share.tiles.len() >= crate::share::MAX_TILES {
                                share.notice = Some(format!(
                                    "Up to {} screen shares can be shown at once.",
                                    crate::share::MAX_TILES
                                ));
                                return self.publish();
                            }
                            share.tiles.push(user);
                        }
                        if let Some(area) = area {
                            self.tiles.insert(user, area);
                        }
                        self.show()?;
                    }
                    false => {
                        share.tiles.retain(|id| *id != user);
                        self.tiles.remove(&user);
                        if share.watching != Some(user) {
                            self.surface(user, false)?;
                        }
                    }
                }
            }
            Command::Audio(audio) => {
                let audio = audio.sanitised();
                if *self.view.voice.audio == audio {
                    return Ok(());
                }
                if self.view.voice.audio.activation != audio.activation
                    || self.view.voice.audio.ptt_key != audio.ptt_key
                    || self.view.voice.audio.ptt_toggle != audio.ptt_toggle
                {
                    self.let_go();
                }
                *self.view.voice.audio = audio;
                if let Some(saved) = self.profile
                    && saved.save_audio_prefs(&self.view.voice.audio).is_err()
                {
                    self.view.voice.notice =
                        Some("Audio settings apply until Invid closes.".into());
                }
                self.reconfigure()?;
            }
            Command::Devices(list) => {
                if self.view.voice.devices.as_ref() == Some(&list) {
                    return Ok(());
                }
                self.view.voice.devices = Some(list);
                // Reapply even if both IDs still resolve to the system default.
                // A previously absent default may now be available.
                self.reconfigure()?;
                self.local
                    .try_send(Input::DevicesChanged)
                    .map_err(|_| Error::Transport)?;
            }
        }
        self.publish()
    }

    /// Why a command can't be asked for, as far as this app can tell. That its
    /// bot isn't connected is no reason: the server takes it all the same.
    fn uninvokable(&self, asked: &crate::command::Invocation) -> Option<&'static str> {
        let community = &self.view.community;
        if !community.server.has(crate::command::FEATURE) {
            return Some("This server doesn't have bot commands.");
        }
        if community.is_bot {
            return Some("A bot can't use commands.");
        }
        let bot = community.commands.iter().find(|b| b.id == asked.bot);
        let command = bot.and_then(|b| b.commands.iter().find(|c| c.name == asked.name));
        match command {
            Some(command) => asked.fits(command).err(),
            None => Some("That command is gone."),
        }
    }

    /// Send the current settings to the channel this device is in or is
    /// joining (a join waiting for its answer already has the old ones).
    fn reconfigure(&self) -> Result<(), Error> {
        let channel = (self.view.voice.channel.clone())
            .or_else(|| self.asked.as_ref().map(|(_, c)| c.clone()));
        match channel {
            Some(channel) => self.configure(&channel),
            None => Ok(()),
        }
    }

    /// The number of the request, or None for one refused here.
    fn moderate(
        &mut self,
        user: u64,
        action: crate::moderation::Action,
    ) -> Result<Option<u64>, Error> {
        use crate::e2ee::seal_poke;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let (me, device, pins) = (self.me, self.device, self.pins.as_deref());
        let seal = |to: u64, text: &str| {
            let (device, pins) = (device?, pins?);
            let keys = crate::e2ee::Protected::of(device);
            let trust = pins.trust();
            let recipients: Vec<_> = (trust.devices.values())
                .filter(|b| b.user_id == to)
                .collect();
            seal_poke(&keys, me, to, &recipients, text, now).ok()
        };
        if let Some((record, name, action)) =
            self.moderation
                .prepare(&mut self.view, user, action, now, seal)
        {
            let id = self.request(record)?;
            self.moderation.sent(id, name, action);
            return Ok(Some(id));
        }
        Ok(None)
    }

    fn asked(&mut self, asked: crate::asked::Asked) -> Result<(), Error> {
        use crate::asked::{Asked, Denied};
        match asked {
            Asked::Moderate {
                user,
                action,
                answer,
            } => {
                let done = action.clone();
                match self.moderate(user, action)? {
                    Some(id) => {
                        self.answers.insert(id, Waiting::Moderation(done, answer));
                    }
                    None => {
                        let _ = answer.send(Err(self.moderation.denied(&self.view)));
                    }
                }
            }
            Asked::Community(request, answer) => {
                let last = |view: &View| view.community.result.as_ref().map(|r| r.0);
                let before = last(&self.view);
                let prepared = self.community.prepare(&mut self.view.community, request);
                match prepared {
                    Some((record, pending)) => {
                        let id = self.request(record)?;
                        self.community.sent(id, pending);
                        self.answers.insert(id, Waiting::Community(answer));
                    }
                    None => {
                        let words = (self.view.community.result.as_ref())
                            .filter(|_| last(&self.view) != before)
                            .map_or("That can't be asked for.", |(_, o)| &o.message);
                        let _ = answer.send(Err(words.into()));
                    }
                }
            }
            written => match self.text.as_mut() {
                Some(text) => text.request(crate::text::Request::Asked(written)),
                None => {
                    let why = "Encrypted text is unavailable on this device.";
                    let denied = Denied::not_yet(why);
                    match written {
                        Asked::Post(_, answer) => drop(answer.send(Err(denied))),
                        Asked::Act(_, _, answer) | Asked::Edit { answer, .. } => {
                            drop(answer.send(Err(denied)));
                        }
                        Asked::History { answer, .. } => drop(answer.send(Err(denied))),
                        Asked::Moderate { .. } | Asked::Community(..) => {}
                    }
                }
            },
        }
        self.publish()
    }

    /// A `poke` event: open its note, if any, with this device's keys.
    fn poked(&mut self, event: &Value) {
        use crate::e2ee::open_poke;
        let (me, device, pins) = (self.me, self.device, self.pins.as_deref());
        let open = |sealed: &crate::e2ee::SealedPoke| {
            let (device, pins) = (device?, pins?);
            let keys = crate::e2ee::Protected::of(device);
            let trust = pins.trust();
            let sender = (trust.pinned.get(&sealed.device)).filter(|b| b.user_id == sealed.from);
            open_poke(sealed, &keys, me, sender).ok()
        };
        self.moderation.poked(&mut self.view, event, open);
    }

    /// Own code and devices, and `user`'s code and trust when asked.
    fn security(&mut self, user: Option<u64>) {
        let Some(pins) = self.pins.as_deref() else {
            return;
        };
        let security = &mut self.view.community.security;
        security.own_code = pins.code(self.me);
        security.own_devices = pins.own_devices();
        if let Some(user) = user.or(security.code.as_ref().map(|c| c.0)) {
            security.code = Some((user, pins.code(user), pins.standing(user)));
        }
    }

    fn confirm_code(&mut self, user: u64, code: &str) -> Result<(), Error> {
        use crate::community::Kind;
        let Some(pins) = self.pins.as_deref_mut() else {
            return Ok(());
        };
        let stale = "The devices changed. Compare the new security code.";
        let change = match pins.confirm(user, code) {
            Ok(change) => change,
            Err(_) => {
                self.community
                    .local(&mut self.view.community, Kind::ConfirmCode, false, stale);
                self.security(Some(user));
                return self.publish();
            }
        };
        let trust = pins.trust();
        if let Some(profile) = self.profile
            && profile.save_pins(change.writes).is_err()
        {
            // Not saved: the confirmation would be lost on restart.
            return Err(Error::Credential);
        }
        if let Some(text) = self.text.as_mut() {
            text.trust(trust);
        }
        self.community.local(
            &mut self.view.community,
            Kind::ConfirmCode,
            true,
            "Security code confirmed.",
        );
        self.security(Some(user));
        self.publish()?;
        self.approve()
    }

    /// After `member.leave`: delete this computer's device and text keys
    /// for the account on this server, as 1.0.0's `forgetAccount` did, and
    /// the password saved for it.
    fn forget_account(&mut self) {
        if let (Some(profile), Some(pins)) = (self.profile, self.pins.as_deref()) {
            let _ = profile.forget_account(pins.server(), self.me);
            let _ = profile.forget_password(pins.server(), Some(self.me));
        }
    }

    /// The engine's media counters: report them to the server as 1.0.0's
    /// StatsReporter did, and keep the developer figures when asked.
    fn stats(&mut self, counters: &Value) -> Result<(), Error> {
        self.view.voice.audio_mode = serde_json::from_value(counters["audioMode"].clone()).ok();
        self.view.voice.rtt_ms = counters["rttMs"]
            .as_u64()
            .filter(|ms| *ms > 0)
            .map(|ms| ms.min(60_000) as u32);
        let (sending, arriving) = crate::share::figures(&counters["share"]);
        let share = &mut self.view.voice.share;
        share.sending =
            sending.filter(|_| matches!(share.local, crate::share::Local::Sharing { .. }));
        share.arriving = arriving;
        let now = std::time::Instant::now();
        let n = |key: &str| counters[key].as_u64().unwrap_or(0);
        let last = self.counters.replace((now, counters.clone()));
        self.view.community.developer = counters["diagnostics"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| {
                let value = v
                    .as_f64()
                    .or_else(|| v.as_bool().map(|b| f64::from(u8::from(b))))?;
                (k.len() <= 32 && value.is_finite()).then(|| (k.clone(), value))
            })
            .take(32)
            .collect();
        let Some((at, last)) = last else {
            return Ok(());
        };
        let l = |key: &str| last[key].as_u64().unwrap_or(0);
        // Totals that went down mean a new media connection: start again.
        if n("bytesSent") < l("bytesSent") || n("bytesReceived") < l("bytesReceived") {
            self.losses.clear();
            return Ok(());
        }
        let seconds = now.duration_since(at).as_secs_f64();
        if seconds <= 0. {
            return Ok(());
        }
        let passed = |key: &str| n(key).saturating_sub(l(key));
        let second = crate::loss::Traffic {
            sent: passed("packetsSent"),
            lost_sent: passed("lostSent"),
            received: passed("packetsReceived"),
            lost_received: passed("lostReceived"),
        };
        let (out, into) = second.loss();
        self.view.community.loss_now = Some(out.max(into));
        let (loss_sent, loss_received) = self.losses.add(now, second).loss();
        let stats = crate::community::MediaStats {
            bytes_sent: n("bytesSent"),
            bytes_received: n("bytesReceived"),
            rate_sent: n("bytesSent").saturating_sub(l("bytesSent")) as f64 / seconds,
            rate_received: n("bytesReceived").saturating_sub(l("bytesReceived")) as f64 / seconds,
            loss_sent,
            loss_received,
            voice_bitrate: n("voiceBitrate"),
        };
        self.view.community.stats = Some(stats);
        self.request(json!({"op":"stats.report","bytesSent":stats.bytes_sent,
            "bytesReceived":stats.bytes_received,"rateSent":stats.rate_sent,
            "rateReceived":stats.rate_received,"lossSent":stats.loss_sent,
            "lossReceived":stats.loss_received,"voiceBitrate":stats.voice_bitrate}))?;
        Ok(())
    }

    /// The round trip to the server in ms, for Watch together's clock: the
    /// engine's smoothed figure, else the server's ping of this person, else
    /// nothing known (0).
    fn round_trip(&self) -> u32 {
        self.view
            .voice
            .rtt_ms
            .or_else(|| (self.view.community.quality.get(&self.me)).and_then(|q| q.ping))
            .unwrap_or(0)
    }

    fn standing(&mut self) {
        self.view.board.standing = crate::moderation::Standing::read(self.hello, self.me);
    }

    /// Starts or ends watching a channel's files.
    fn watch_files(&mut self, channel: Option<String>) -> Result<(), Error> {
        let Some(channel) = channel else {
            self.files = None;
            self.view.voice.files = None;
            return self.publish();
        };
        let visible = self.view.channels.iter().any(
            |row| matches!(row, Row::Voice { id, .. } | Row::Text { id, .. } if id == &channel),
        );
        if !visible {
            self.files = None;
            self.view.voice.files = Some(Box::new(crate::file_list::FilesView {
                channel,
                files: None,
                error: Some("The channel is no longer available."),
            }));
            return self.publish();
        }
        if self
            .view
            .voice
            .files
            .as_ref()
            .is_none_or(|f| f.channel != channel)
        {
            self.view.voice.files = Some(Box::new(crate::file_list::FilesView {
                channel: channel.clone(),
                files: None,
                error: None,
            }));
        } else if let Some(view) = self.view.voice.files.as_mut() {
            view.error = None;
        }
        if self.files.as_ref().is_none_or(|w| w.channel != channel) {
            self.files = Some(crate::file_list::Watch::new(channel));
        }
        self.list_files()?;
        self.publish()
    }

    /// Asks the server for the watched channel's files.
    fn list_files(&mut self) -> Result<(), Error> {
        let Some(channel) = self.files.as_ref().map(|w| w.channel.clone()) else {
            return Ok(());
        };
        let id = self.request(json!({"op":"files.list","channelId":channel}))?;
        if let Some(watch) = &mut self.files {
            watch.sent(id, Instant::now());
        }
        Ok(())
    }

    /// The answer to `list_files`: the names are opened before the list is shown.
    fn files_answered(&mut self, reply: &Value) -> Result<(), Error> {
        let Some(watch) = &mut self.files else {
            return Ok(());
        };
        watch.answered(Instant::now());
        let (channel, seq) = (watch.channel.clone(), watch.seq);
        let listed = (reply["ok"] == true)
            .then(|| serde_json::from_value::<crate::sidebar::ChannelFiles>(reply.clone()).ok())
            .flatten()
            .filter(|l| l.files.iter().all(|f| f.channel_id == channel));
        let Some(list) = listed else {
            let error = if reply["ok"] == true {
                "The server returned an invalid file list."
            } else {
                crate::sidebar::refusal(reply)
            };
            self.view.voice.files = Some(Box::new(crate::file_list::FilesView {
                channel,
                files: self.view.voice.files.take().and_then(|f| f.files),
                error: Some(error),
            }));
            return self.publish();
        };
        let (done, names) = tokio::sync::oneshot::channel();
        match self.text.as_mut() {
            Some(text) if list.files.iter().any(|f| !f.meta.is_null()) => {
                text.file_names(channel.clone(), list.files.clone(), done);
            }
            _ => drop(done),
        }
        let back = self.named.clone();
        tokio::spawn(async move {
            let names = names.await.unwrap_or_default();
            let _ = back
                .send(Named {
                    channel,
                    seq,
                    list,
                    names,
                })
                .await;
        });
        Ok(())
    }

    /// Names are open: the list is shown, unless the dialog moved on.
    fn files_named(&mut self, named: Named) -> Result<(), Error> {
        if self
            .files
            .as_ref()
            .is_none_or(|w| w.channel != named.channel || w.seq != named.seq)
        {
            return Ok(());
        }
        self.view.voice.files = Some(Box::new(crate::file_list::FilesView {
            channel: named.channel,
            files: Some(crate::file_list::named(named.list, &named.names)),
            error: None,
        }));
        self.publish()
    }

    fn answered(&mut self, reply: &Value) -> Result<(), Error> {
        if self
            .files
            .as_ref()
            .is_some_and(|w| w.inflight.is_some() && w.inflight == reply["re"].as_u64())
        {
            return self.files_answered(reply);
        }
        if let Some((_, ticket, success, change)) =
            self.change.take_if(|(id, _, _, _)| reply["re"] == *id)
        {
            let mut error =
                (reply["ok"] != true).then(|| match (&change, reply["error"].as_str()) {
                    (crate::sidebar::Change::DeleteFile { .. }, Some("forbidden")) => {
                        "You do not have permission to delete this file."
                    }
                    (crate::sidebar::Change::DeleteFile { .. }, Some("not_found")) => {
                        "This file is no longer available."
                    }
                    _ => crate::sidebar::refusal(reply),
                });
            let files = if error.is_none()
                && let crate::sidebar::Change::ListFiles { channel } = &change
            {
                let listed = serde_json::from_value::<crate::sidebar::ChannelFiles>(reply.clone())
                    .ok()
                    .filter(|files| files.files.iter().all(|file| &file.channel_id == channel));
                if listed.is_none() {
                    error = Some("The server returned an invalid file list.");
                }
                listed
            } else {
                None
            };
            self.view.voice.channel_change = Some(Box::new(crate::sidebar::ChangeResult {
                ticket,
                kind: change.kind(),
                error,
                files,
            }));
            self.view.voice.notice = Some(error.unwrap_or(success).into());
            return self.publish();
        }
        if self.reorder.take_if(|id| reply["re"] == *id).is_some() {
            self.view.voice.notice = Some(
                if reply["ok"] == true {
                    "Channel order updated."
                } else {
                    "The server refused the channel order."
                }
                .into(),
            );
            return self.publish();
        }
        let Some((id, channel)) = self.asked.take_if(|(id, _)| reply["re"] == *id) else {
            return Ok(());
        };
        let _ = id;
        self.view.voice.joining = false;
        let rejoining = self.rejoining.take().filter(|r| r.channel == channel);
        let password = self.asked_password.take();
        if reply["ok"] == true {
            self.end_shares();
            self.arrived = Some(Instant::now());
            // The server tells the new channel's viewers before its answer.
            self.early_viewed();
            self.password = password.map(|p| (channel.clone(), p));
            self.view.community.elsewhere = None;
            if self.view.voice.watch.channel.as_ref() != Some(&channel) {
                self.view.voice.watch.left();
            }
            self.view.voice.channel = Some(channel);
            self.view.voice.secured = false;
            if !self.place.hold() {
                return self.command(Command::Leave);
            }
            return self.publish();
        }
        // Not let in: whatever came for that channel isn't ours to show.
        self.early_viewers.clear();
        let passworded = password.is_some()
            || self.view.channels.iter().any(|row| {
                matches!(row, Row::Voice { id, details, .. } if *id == channel && details.has_password)
            });
        if let Some(ask) = password_ask(reply, &channel, passworded) {
            self.view.voice.password = Some(Box::new(ask));
            if let Some(rejoin) = rejoining {
                self.not_back(&rejoin, false);
            }
            match self.view.voice.channel.clone() {
                Some(current) => self.configure(&current)?,
                None => {
                    self.whispers.left();
                    self.engine(json!({"op":"local.leave"}))?;
                }
            }
            return self.publish();
        }
        let notice = match reply["error"].as_str() {
            Some("full") => "This channel is full.".to_owned(),
            Some("forbidden") => "You cannot join this channel.".to_owned(),
            Some("not_found") => "This channel no longer exists.".to_owned(),
            Some("busy") => match reply["retryAfter"].as_u64() {
                Some(seconds) => format!("Voice could not be secured. Try again in {seconds} s."),
                None => Some(crate::community::display(&reply["message"], 200))
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or_else(|| "Voice is busy. Try again shortly.".to_owned()),
            },
            _ => "The server refused the join.".to_owned(),
        };
        if let Some(rejoin) = rejoining {
            self.not_back(&rejoin, reply["error"] == "full");
        }
        self.view.voice.notice = Some(notice);
        // A refused switch leaves this device where it was.
        match self.view.voice.channel.clone() {
            Some(current) => self.configure(&current)?,
            None => {
                self.whispers.left();
                self.engine(json!({"op":"local.leave"}))?;
            }
        }
        self.publish()
    }

    fn devices(&mut self, list: &Value) -> Result<(), Error> {
        let Some(pins) = self.pins.as_deref_mut() else {
            return Ok(());
        };
        let change = pins.set(list)?;
        for (user, device) in &change.refused {
            eprintln!(
                "The server listed other keys for a device this bot knows, {device} of {user}. They are refused."
            );
        }
        let trust = pins.trust();
        self.security(None);
        if let Some(profile) = self.profile {
            // An unsaved pin would be trusted again as new after a restart.
            profile
                .save_pins(change.writes)
                .map_err(|_| Error::Credential)?;
        }
        if let Some(text) = self.text.as_mut() {
            text.trust(trust);
        }
        self.whispers.trusted(Instant::now());
        // A person's app trusts changed keys as they come (see `Pins::apply`),
        // so nothing here asks anyone to check them.
        self.approve()
    }

    /// The server's webhook device and the channels with a webhook: the
    /// device is pinned when first seen, before it is relied on.
    fn webhooks(&mut self, event: &Value) -> Result<(), Error> {
        let Some(pins) = self.pins.as_deref_mut() else {
            return Ok(());
        };
        let (pin, writes) = pins.webhook(&self.server, &event["device"]);
        if let Some(profile) = self.profile {
            profile.save_pins(writes).map_err(|_| Error::Credential)?;
        }
        if pin.changed {
            self.moderation.log_webhook_key(&mut self.view);
        }
        if let Some(text) = self.text.as_mut() {
            text.webhooks(pin, &event["channels"]);
        }
        self.listed();
        Ok(())
    }

    /// The channel list was read and is whole: only its channels can have a
    /// webhook.
    fn rooms(&mut self) {
        if let Some(text) = self.text.as_mut() {
            text.rooms(&self.view.channels);
        }
        self.listed();
    }

    /// Puts channels that got a webhook in the Server log.
    fn listed(&mut self) {
        let new = (self.text.as_ref()).map_or_else(Vec::new, |t| t.listed());
        for channel in new {
            self.moderation.log_webhook_listed(&mut self.view, &channel);
        }
    }

    /// Hand a roster to the engine once every member's key is pinned.
    fn approve(&mut self) -> Result<(), Error> {
        let Some((event, until)) = self.roster.take() else {
            return Ok(());
        };
        let (Some(pins), Some(device)) = (self.pins.as_deref(), self.device) else {
            return Ok(());
        };
        match pins.approves(&event["roster"]) {
            Verdict::Approved => {
                self.generation = event["generation"].as_str().map(str::to_owned);
                self.engine(json!({"op":"local.roster","server":self.server,
                "channelId":event["channelId"],"generation":event["generation"],
                "roster":event["roster"],"device":device.bundle.device_id,
                "credential":device.credential}))
            }
            Verdict::Waiting if Instant::now() < until => {
                self.roster = Some((event, until));
                Ok(())
            }
            _ => {
                self.request(json!({"op":"channel.leave"}))?;
                self.silence(Some("A voice device could not be verified.".into()))?;
                self.publish()
            }
        }
    }

    fn record(&mut self, data: &str) -> Result<(), Error> {
        let mut event: Value = serde_json::from_str(data).map_err(|_| Error::Invalid)?;
        if event.get("re").is_some() {
            // Whatever was asked, and whoever the answer goes to below.
            if (self.community).need_token(&mut self.view.community, &event) {
                self.publish()?;
            }
            // Quiet: a refusal only means the share or the channel changed.
            if let Some(id) = event["re"].as_u64()
                && self.watch_requests.remove(&id)
            {
                return Ok(());
            }
            {
                let refusal = self.whisper_refusal();
                let scene = scene(&self.view, self.me, self.sender, refusal);
                let pins = self.pins.as_deref();
                let known = |id: &str| pins?.device(id).cloned();
                let answered = (self.whispers).reply(&event, &scene, known, Instant::now());
                if let Some(acts) = answered {
                    self.carry(acts)?;
                    return self.publish();
                }
            }
            if let Some(waiting) = (event["re"].as_u64()).and_then(|id| self.answers.remove(&id)) {
                waiting.answer(&event);
            }
            let names = |id| self.view.name_of(id).map(str::to_owned);
            match self.recorder.answered(&event, names) {
                Answer::Other => {}
                Answer::Refused => return self.publish(),
                Answer::Record(tap) => {
                    (self.local.try_send(Input::Record(Some(tap))))
                        .map_err(|_| Error::Transport)?;
                    return self.publish();
                }
            }
            if let Some(op) = event["re"]
                .as_u64()
                .and_then(|id| self.together.remove(&id))
            {
                if event["ok"] == true {
                    return Ok(());
                }
                let name = |id| self.view.name_of(id).map(str::to_owned);
                let words = op.refusal(&event, self.me, name);
                self.view.voice.watch.unasked(&op);
                self.view.voice.watch.refused(words);
                return self.publish();
            }
            if self.text.as_mut().is_some_and(|text| text.reply(&event)) {
                return Ok(());
            }
            if let Some(text) = self.text.as_mut() {
                text.webhook_answered(&event);
            }
            if self.moderation.reply(&mut self.view, &event) {
                return self.publish();
            }
            let status = self.view.community.status.is_some();
            if let Some(follow) = self.community.reply(&mut self.view.community, &event) {
                // Refused: not sent again with every connection.
                if status && self.view.community.status.is_none() {
                    self.save_status();
                }
                match follow {
                    crate::community::Follow::Nothing => {}
                    crate::community::Follow::Send(record, pending) => {
                        let id = self.request(record)?;
                        self.community.sent(id, pending);
                    }
                    crate::community::Follow::Left => self.forget_account(),
                }
                return self.publish();
            }
            return self.answered(&event);
        }
        if let Some(text) = self.text.as_mut()
            && let Some(name) = event["event"].as_str()
            && (name.starts_with("text.")
                || name.starts_with("e2ee.")
                || matches!(
                    name,
                    "message"
                        | "message.updated"
                        | "thread"
                        | "thread.deleted"
                        | "pins"
                        | "read"
                        | "history"
                        | "roles"
                        | "overrides"
                        | "presence"
                        | "channels"
                ))
        {
            text.event(event.clone());
        }
        if event["event"] == "webhooks" {
            self.webhooks(&event)?;
            self.publish()?;
        }
        let reason = || event["reason"].as_str().unwrap_or("").to_owned();
        let here = |voice: &Voice| {
            voice.channel.is_some() && event["channelId"].as_str() == voice.channel.as_deref()
        };
        let mut relist = false;
        let community = self
            .community
            .event(&mut self.view.community, &event, &mut relist);
        if relist
            && let Some((record, pending)) = self.community.prepare(
                &mut self.view.community,
                crate::community::Request::ListMembers,
            )
        {
            let id = self.request(record)?;
            self.community.sent(id, pending);
        }
        let logged = self
            .moderation
            .log_event(&mut self.view, &event, self.settling.is_none());
        match event["event"].as_str().unwrap_or("") {
            "presence" => {
                let next = members(&event["members"])?;
                let peers_before = self.view.voice.channel.as_deref().map(|channel| {
                    (
                        red_peers(&self.view.members, self.me, channel),
                        keyframe_peers(&self.view.members, self.me, channel),
                        priority_speakers(&self.view.members, self.me, channel),
                    )
                });
                if let Some(channel) = &self.view.voice.channel {
                    let ended: Vec<_> =
                        self.view
                            .voice
                            .share
                            .sharers
                            .iter()
                            .copied()
                            .filter(|user| {
                                self.view.members.iter().any(|m| {
                                    m.id == *user && m.channel_id.as_ref() == Some(channel)
                                }) && !next.iter().any(|m| {
                                    m.id == *user && m.channel_id.as_ref() == Some(channel)
                                })
                            })
                            .collect();
                    for user in ended {
                        self.end_remote_share(user)?;
                    }
                }
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                self.community.presence(
                    &mut self.view.community,
                    &self.view.members,
                    &next,
                    now_ms,
                );
                // Listed in voice while this device is in none and is not
                // joining: another of this person's devices is (as 1.0.0).
                let theirs = next
                    .iter()
                    .find(|m| m.id == self.me)
                    .and_then(|m| m.channel_id.clone());
                let voice = &self.view.voice;
                self.view.community.elsewhere = theirs.filter(|c| {
                    Some(c.as_str()) != voice.channel.as_deref()
                        && (self.view.community.elsewhere.is_some()
                            || (voice.channel.is_none() && self.asked.is_none()))
                });
                // Counts of people who left this channel are stale.
                let channel = self.view.voice.channel.clone();
                self.view.voice.share.viewers.retain(|sharer, _| {
                    channel.is_some()
                        && next
                            .iter()
                            .any(|m| m.id == *sharer && m.channel_id == channel)
                });
                self.moderation.log_presence(&mut self.view, next, &event);
                self.mirror_mute();
                self.rejoin(true)?;
                let me = self.view.members.iter().find(|m| m.id == self.me);
                let muted = me.is_some_and(|m| m.server_muted);
                let recording = me.is_some_and(|m| m.recording);
                let peers_after = self.view.voice.channel.as_deref().map(|channel| {
                    (
                        red_peers(&self.view.members, self.me, channel),
                        keyframe_peers(&self.view.members, self.me, channel),
                        priority_speakers(&self.view.members, self.me, channel),
                    )
                });
                if muted != self.view.voice.server_muted {
                    self.let_go();
                    self.view.voice.server_muted = muted;
                    if let Some(channel) = self.view.voice.channel.clone() {
                        self.configure(&channel)?;
                    }
                } else if peers_after != peers_before
                    && let Some(channel) = self.view.voice.channel.clone()
                {
                    // Someone who can't read RED (or doesn't ask for share
                    // keyframes) came in, or the last left; or someone is a
                    // priority speaker now, or no longer.
                    self.configure(&channel)?;
                }
                if !self.recorder.shown(recording) {
                    self.end_recording(Why::Server)?;
                }
            }
            // Every 5 s: the worst loss among the others in this channel,
            // for the engine's FEC and RED (it forgets it after 15 s).
            "quality" => {
                if let Some(channel) = self.view.voice.channel.as_deref() {
                    let loss = listener_loss(
                        &self.view.community.quality,
                        &self.view.members,
                        self.me,
                        channel,
                    );
                    self.engine(json!({"op":"local.listeners","loss":loss}))?;
                }
            }
            "share.viewers" => {
                let Some((sharer, viewers)) = crate::share::viewers(&event) else {
                    return Ok(());
                };
                if self.asked.is_some() {
                    self.early_viewers.push((sharer, viewers));
                    return Ok(());
                }
                self.view.voice.share.set_viewers(sharer, viewers);
            }
            "watch.state" => {
                // A joining device hears its new channel's state before the
                // server's answer.
                let channel = self
                    .asked
                    .as_ref()
                    .map(|(_, c)| c.clone())
                    .or_else(|| self.view.voice.channel.clone());
                let rtt = self.round_trip();
                self.view
                    .voice
                    .watch
                    .state(&event, channel.as_deref(), self.me, local_ms(), rtt);
            }
            "watch.sync" => {
                // Not while this device's own play, pause or seek is on its
                // way: the state that answers it is newer.
                let changing = (self.together.values()).any(|op| {
                    matches!(
                        op,
                        crate::watch::Op::Play(_)
                            | crate::watch::Op::Pause(_)
                            | crate::watch::Op::Seek(_)
                    )
                });
                let rtt = self.round_trip();
                let channel = self.view.voice.channel.clone();
                self.view
                    .voice
                    .watch
                    .sync(&event, channel.as_deref(), local_ms(), rtt, changing);
            }
            "recording.stopped" => {
                self.end_recording(Why::from_reason(event["reason"].as_str()))?;
            }
            "whisper.key" => {
                // None can arrive out of voice, and leaving forgot them all.
                if self.view.voice.channel.is_some() || self.asked.is_some() {
                    let pins = self.pins.as_deref();
                    let known = |id: &str| pins?.device(id).cloned();
                    let own = (self.device).map_or("", |d| d.bundle.device_id.as_str());
                    let act = self.whispers.offered(&event, self.me, own, known);
                    self.carry(act)?;
                }
                return Ok(());
            }
            "whisper.closed" => {
                let acts = self.whispers.closed(&event);
                return self.carry(acts);
            }
            "whisper.changed" => {
                self.whispers.changed(&event, Instant::now());
                return Ok(());
            }
            "watch.notice" => self.view.voice.watch.notice(&event),
            "devices" => return self.devices(&event["devices"]),
            "poke" => self.poked(&event),
            "me" => {
                self.hello["me"] = event["me"].take();
                self.standing();
                if self.view.board.standing.timeout_until.is_none() {
                    self.community.timeout_over();
                }
            }
            "roles" => {
                self.hello["roles"] = event["roles"].take();
                self.standing();
            }
            "voice.roster" => {
                // Only for the channel this device asked for or is in.
                let wanted = self.asked.as_ref().map(|(_, channel)| channel.as_str());
                let channel = event["channelId"].as_str();
                if channel.is_none()
                    || (channel != wanted && channel != self.view.voice.channel.as_deref())
                {
                    return Ok(());
                }
                // The engine keeps the confirmed group in use while the
                // next is agreed, and reports only a change.
                self.roster = Some((event, Instant::now() + PINS));
                self.approve()?;
            }
            "voice.elsewhere" => {
                self.view.community.elsewhere = event["channelId"].as_str().map(str::to_owned);
                self.silence(Some("Voice moved to your other device.".into()))?;
            }
            "voice" if self.view.community.service != crate::community::Service::Running => {
                // Everyone is out of their channel while voice is not running.
                if self.view.voice.channel.is_some() || self.asked.is_some() {
                    self.silence(Some(
                        "The server's voice service stopped. Text chat still works.".into(),
                    ))?;
                }
            }
            "left" => {
                self.forget_account();
                return Err(Error::Left);
            }
            "too_many_devices" => {
                let message = crate::community::display(&event["message"], 300);
                return Err(Error::TooManyDevices(if message.trim().is_empty() {
                    "You can be connected from up to 5 devices at once. Disconnect one first."
                        .into()
                } else {
                    message
                }));
            }
            "native.stats" => {
                if here(&self.view.voice) {
                    self.stats(&event["counters"])?;
                }
            }
            "moved" => match event["channelId"].as_str() {
                Some(channel) => {
                    self.end_shares();
                    self.arrived = Some(Instant::now());
                    self.password = None;
                    self.asked_password = None;
                    self.asked = None;
                    self.rejoining = None;
                    self.view.voice.joining = false;
                    self.let_go();
                    self.view.voice.audio_mode = None;
                    if self.view.voice.watch.channel.as_deref() != Some(channel) {
                        self.view.voice.watch.left();
                    }
                    self.view.voice.channel = Some(channel.to_owned());
                    self.view.voice.secured = false;
                    self.view.voice.notice = Some("You were moved to another channel.".into());
                    self.configure(channel)?;
                }
                None => {
                    let reason = reason();
                    self.silence(Some(if reason.is_empty() {
                        "You were removed from the channel.".into()
                    } else {
                        format!("You were removed from the channel: {reason}")
                    }))?;
                }
            },
            "kicked" => return Err(Error::Kicked(reason())),
            "banned" => {
                return Err(Error::Banned(crate::community::display(
                    &event["reason"],
                    200,
                )));
            }
            "replaced" => return Err(Error::Replaced),
            "closing" => {
                self.publish()?;
                return Err(crate::session::closing(&event));
            }
            "files" => {
                if let Some(watch) = &mut self.files
                    && event["channelId"].as_str() == Some(watch.channel.as_str())
                    && watch.changed(Instant::now())
                {
                    self.list_files()?;
                }
            }
            "voice" if logged => {}
            "native.secured" => {
                if !here(&self.view.voice) {
                    return Ok(());
                }
                self.view.voice.secured = event["active"] == true;
                if !self.view.voice.secured
                    && (self.hold.is_some() || self.priority || self.whispers.talks())
                {
                    self.let_go();
                    self.reconfigure()?;
                }
                if self.view.voice.secured {
                    self.view.voice.notice = None;
                }
            }
            "native.speech" => {
                if !here(&self.view.voice) {
                    return Ok(());
                }
                let speaking = event["speaking"] == true;
                let voice = &mut self.view.voice;
                if event["local"] == true {
                    voice.talking = speaking;
                } else if let Some(user) = event["user"].as_u64() {
                    voice.speaking.retain(|id| *id != user);
                    if speaking {
                        voice.speaking.push(user);
                    }
                }
            }
            "native.whisper" => {
                if !here(&self.view.voice) {
                    return Ok(());
                }
                if let Some(user) = event["user"].as_u64() {
                    self.whispered.retain(|id| *id != user);
                    if event["active"] == true {
                        self.whispered.push(user);
                    }
                }
            }
            "voice.grant" => {
                // The same for as long as the connection lasts.
                self.sender = event["sender"].as_u64().or(self.sender);
                let room = event["room"].as_str();
                if event["epoch"] == 1 {
                    // A held generation's grant is the engine's business.
                    if room.is_some() && room == self.generation.as_deref() {
                        self.grant = Some(event["screenshare"] == true);
                    }
                } else if (event["expired"].as_str())
                    .is_none_or(|expired| Some(expired) == self.generation.as_deref())
                {
                    self.grant = None;
                }
            }
            "native.share" => {
                if !here(&self.view.voice) {
                    return Ok(());
                }
                let Some(user) = event["user"].as_u64() else {
                    return Ok(());
                };
                let share = &mut self.view.voice.share;
                if event["active"] == true {
                    share.started(user, self.arrived.map(|at| at.elapsed()));
                    // The engine opens a viewer only when asked, and a new
                    // group starts without one.
                    if share.watching == Some(user) || share.tiles.contains(&user) {
                        self.show()?;
                    }
                } else {
                    self.end_remote_share(user)?;
                }
            }
            "native.failure" => {
                if !here(&self.view.voice) {
                    return Ok(());
                }
                // A failed group is retried by the server with a new roster.
                self.view.voice.notice = Some(
                    if event["group"] == true {
                        "Securing voice again."
                    } else if event["input"] == true {
                        "The microphone could not be opened."
                    } else {
                        "The speakers could not be opened."
                    }
                    .into(),
                );
            }
            name if name.starts_with("native.") => return Ok(()),
            _ if community => {}
            _ => {
                if !apply_event(self.hello, event.take())? {
                    return Ok(());
                }
                let allowed = |s: &Self| {
                    s.settling.is_none()
                        && s.view
                            .voice
                            .channel
                            .as_deref()
                            .and_then(|id| s.row(id))
                            .is_some_and(|(_, talk)| talk)
                };
                let was = allowed(self);
                match snapshot(self.hello, &[]) {
                    Ok(rows) => {
                        self.settling = None;
                        self.view.channels = rows.into();
                        self.rooms();
                    }
                    // Hide the previous view until the set is consistent.
                    Err(_) => {
                        self.settling
                            .get_or_insert_with(|| Instant::now() + Duration::from_secs(3));
                    }
                }
                if was != allowed(self) {
                    self.let_go();
                    self.reconfigure()?;
                }
            }
        }
        self.publish()
    }

    fn deadline(&self) -> Option<Instant> {
        [
            self.settling,
            self.roster.as_ref().map(|(_, until)| *until),
            self.rejoin.as_ref().map(|r| r.until),
            self.files.as_ref().and_then(|w| w.deadline()),
            self.whispers.next(),
            self.community.status_again().map(Into::into),
            // By the clock on the wall, worked out again on each wake.
            (self.view.community.status.as_ref())
                .and_then(|s| s.until)
                .map(|until| {
                    let left = until.saturating_sub(crate::community::now_ms());
                    Instant::now() + Duration::from_millis(left)
                }),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn overdue(&mut self) -> Result<(), Error> {
        self.expire_status()?;
        if (self.community.status_again()).is_some_and(|at| at <= std::time::Instant::now()) {
            self.tell_status(false)?;
        }
        if self.files.as_ref().is_some_and(|w| w.ready(Instant::now())) {
            self.list_files()?;
        }
        if (self.whispers.next()).is_some_and(|at| at <= Instant::now()) {
            self.publish()?;
        }
        if self.settling.is_some_and(|at| at <= Instant::now()) {
            return Err(Error::Invalid);
        }
        if self
            .rejoin
            .as_ref()
            .is_some_and(|r| r.until <= Instant::now())
        {
            self.rejoin(true)?;
        }
        self.approve()
    }

    /// Goes back to the voice channel this device was in, by `back`'s
    /// rules. A join made meanwhile by the person wins.
    fn rejoin(&mut self, settled: bool) -> Result<(), Error> {
        let Some(rejoin) = &self.rejoin else {
            return Ok(());
        };
        if self.asked.is_some() || self.view.voice.channel.is_some() {
            self.rejoin = None;
            return Ok(());
        }
        let settled = settled || rejoin.until <= Instant::now();
        match back(&self.view, self.me, &rejoin.channel, settled) {
            Back::Wait => return Ok(()),
            Back::Skip => {
                self.rejoin = None;
                self.find_voice();
                return self.publish();
            }
            Back::Join => {
                let Some(rejoin) = self.rejoin.take() else {
                    return Ok(());
                };
                let password = (self.password.take())
                    .filter(|(channel, _)| *channel == rejoin.channel)
                    .map(|(_, password)| password);
                self.command(Command::Join(rejoin.channel.clone(), password))?;
                if self.asked.is_some() {
                    self.rejoining = Some(rejoin);
                } else {
                    // Refused here: no device, or no right to connect.
                    self.not_back(&rejoin, false);
                    return self.publish();
                }
            }
        }
        Ok(())
    }

    /// Applies viewer lists that came while a join was being answered.
    fn early_viewed(&mut self) {
        for (sharer, viewers) in std::mem::take(&mut self.early_viewers) {
            self.view.voice.share.set_viewers(sharer, viewers);
        }
    }

    /// Says that going back to voice didn't work: on launch always, after
    /// a lost connection only when the channel is full (1.0.0).
    fn not_back(&mut self, rejoin: &Rejoin, full: bool) {
        if !full && !rejoin.launch {
            return;
        }
        let name = (self.view.channels.iter())
            .find_map(|row| match row {
                Row::Voice { id, name, .. } if *id == rejoin.channel => Some(name.as_str()),
                _ => None,
            })
            .unwrap_or("your voice channel");
        let words = if full {
            format!("{name} is full, so you weren't put back in voice.")
        } else {
            format!("Couldn't rejoin {name}.")
        };
        let seq = NOT_BACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.view.voice.back.failed = Some((seq, words));
    }
}

impl Connected {
    /// Run the registered connection until it ends or the feed is dropped.
    pub(crate) async fn follow(
        &mut self,
        tx: &watch::Sender<Option<Update>>,
        commands: &mut mpsc::Receiver<Command>,
        held: &mut Held,
        away: &mut crate::away::Away,
        place: &mut crate::connections::VoicePlace,
    ) -> Result<(), Error> {
        // Voice went to another server meanwhile: it isn't taken back.
        if place.elsewhere() {
            self.rejoin = None;
            self.rejoin_password = None;
        }
        let initial = std::mem::take(&mut self.initial_events);
        let me = self.hello["me"]["id"].as_u64().ok_or(Error::Invalid)?;
        let server = (self.hello["server"]["id"].as_str())
            .ok_or(Error::Invalid)?
            .to_owned();
        // A reconnect keeps mute and deafen as they were (1.0.0's `kept`);
        // a new connection takes them from last time when that is remembered.
        let (muted, deafened) = self.kept.take().unwrap_or_else(|| {
            (self.profile.as_deref()).map_or((false, false), |p| p.starts_muted())
        });
        let audio = (self.profile.as_deref()).map_or_else(AudioPrefs::default, |p| p.audio_prefs());
        let (control, control_rx) = mpsc::channel(256);
        let (text_tx, text_rx) = mpsc::channel(256);
        let (named, mut named_rx) = mpsc::channel::<Named>(8);
        let (record_events, mut recordings) = mpsc::channel::<RecordEvent>(8);
        let (whisper_done, mut whisper_work) = mpsc::channel::<Done>(64);
        let (local, local_rx) = mpsc::channel(1024);
        let (capture, capture_rx) = mpsc::channel(8);
        let (share_events, mut shares) = mpsc::channel(16);
        let codec = crate::video_codec::folder(self.profile.as_deref().map(|p| &*p.root));
        let (events, mut records) = mpsc::channel::<String>(1024);
        let (text, mut text_view) = match (self.device.as_ref(), self.pins.as_ref()) {
            (Some(device), Some(pins)) => {
                let (text, view) = crate::text::Text::start(crate::text::Setup {
                    media: self.media.clone(),
                    keys: std::sync::Arc::new(crate::e2ee::Protected::of(device)),
                    credential: zeroize::Zeroizing::new(device.credential.clone()),
                    protection: device.protection.clone(),
                    me,
                    server: server.clone(),
                    address: pins.server().to_owned(),
                    profile: self.profile.clone(),
                    trust: pins.trust(),
                    kept: std::mem::take(&mut self.epochs),
                    control: control.clone(),
                    text: text_tx,
                    listener: self.listener.clone(),
                });
                (Some(text), Some(view))
            }
            _ => (None, None),
        };
        let saver = (self.profile.as_deref())
            .map(|profile| crate::moderation::Saver::new(profile, &server, me));
        let mut session = Session {
            reorder: None,
            change: None,
            away,
            place,
            hold: None,
            // Held through a reconnection, it still closes the microphone.
            push_mute: *held.push_mute.borrow_and_update(),
            priority: false,
            priority_told: false,
            recorder: Recorder::default(),
            record_events,
            whispers: Whispers::new(
                (self.profile.as_deref())
                    .map(|p| p.voice_settings().whisper_plan(&server))
                    .unwrap_or_default(),
                held.whisper.borrow_and_update().clone(),
            ),
            whisper_done,
            whispered: Vec::new(),
            sender: None,
            hello: &mut self.hello,
            pins: self.pins.as_mut(),
            device: self.device.as_ref(),
            profile: self.profile.as_deref(),
            tx,
            control: control.clone(),
            local: local.clone(),
            view: View {
                channels: Default::default(),
                members: Default::default(),
                text: Default::default(),
                board: Default::default(),
                community: Default::default(),
                voice: Voice {
                    muted,
                    deafened,
                    audio: Box::new(audio),
                    connection: CONNECTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
                    ..Default::default()
                },
            },
            me,
            server,
            next: 1,
            files: None,
            named,
            own_mute: None,
            asked: None,
            asked_password: None,
            password: self
                .rejoin_password
                .take()
                .zip(self.rejoin.clone())
                .map(|(password, channel)| (channel, password)),
            told: Default::default(),
            watch_requests: Default::default(),
            declared: false,
            together: Default::default(),
            answers: Default::default(),
            early_viewers: Vec::new(),
            rejoin: self.rejoin.take().map(|channel| Rejoin {
                channel,
                launch: self.first,
                until: Instant::now() + SETTLE,
            }),
            rejoining: None,
            arrived: None,
            roster: None,
            settling: None,
            text,
            moderation: Default::default(),
            saver,
            sharing: Sharing::new(share_events, capture, codec),
            generation: None,
            grant: None,
            area: None,
            tiles: Default::default(),
            community: Default::default(),
            counters: None,
            losses: Default::default(),
        };
        if let Some(text) = session.text.as_mut() {
            text.hello(session.hello);
        }
        if let Some(list) = session.hello.get("devices").cloned() {
            session.devices(&list)?;
        }
        for event in initial {
            // Device registration can supply roles and overrides missing from hello.
            if let Some(text) = session.text.as_mut()
                && matches!(
                    event["event"].as_str(),
                    Some(
                        "roles"
                            | "presence"
                            | "channels"
                            | "overrides"
                            | "history"
                            | "read"
                            | "reads"
                    )
                )
            {
                text.event(event.clone());
            }
            if event["event"] == "devices" {
                session.devices(&event["devices"])?;
            } else if matches!(event["event"].as_str(), Some("me" | "roles")) {
                let key = event["event"].as_str().unwrap_or_default().to_owned();
                session.hello[&key] = event[&key].clone();
            } else {
                apply_event(session.hello, event)?;
            }
        }
        session.standing();
        session
            .community
            .hello(&mut session.view.community, session.hello);
        session.view.community.reached = Some(self.media.reached());
        session.view.community.invite_channel = self.invite_channel.take();
        for record in opening(
            &session.view.community.server,
            session.whispers.allow(),
            crate::client_info::client(),
        ) {
            // The answers say nothing worth showing.
            let id = session.request(record)?;
            session.watch_requests.insert(id);
        }
        if let Some(profile) = session.profile {
            let id = &session.view.community.server.id;
            session.view.community.notify = std::sync::Arc::new(profile.server_notify(id));
            let saved = profile.voice_settings();
            session.view.community.away_message = saved.away_message;
            // One that ended meanwhile is forgotten.
            let over = (saved.status.as_ref()).is_some_and(|s| s.over(crate::community::now_ms()));
            session.view.community.status = saved.status.filter(|_| !over);
            if over {
                session.drop_status();
            }
            session.view.community.developer_on = saved.developer_stats;
        }
        session.view.channels = snapshot(session.hello, &[])?.into();
        if let Some(list) = session.hello.get("members") {
            session.view.members = members(list)?;
        }
        session
            .moderation
            .log_start(&mut session.view, session.hello, self.log.take());
        // After the log starts, which may have something to say of it.
        session.rooms();
        if let Some(event) = session.hello.get("webhooks").cloned() {
            session.webhooks(&event)?;
        }
        session.view.voice.server_muted =
            (session.view.members.iter()).any(|m| m.id == me && m.server_muted);
        session.away.restore(&mut session.view.voice);
        let v = &session.view.voice;
        if v.away != crate::away::Status::Here {
            session.request(json!({"op":"voice.state","away":true,
                "awayMessage":session.view.community.away_message,
                "muted":v.muted,"deafened":v.deafened}))?;
        } else if muted || deafened {
            session.request(json!({"op":"voice.state","muted":muted,"deafened":deafened}))?;
        }
        if session.view.community.status_here().is_some() {
            session.tell_status(false)?;
        }
        // Back where this device was before the first view is shown, so
        // the shell never sees it out of voice on the way.
        session.rejoin(false)?;
        // Going back waits to know whose voice is listed; otherwise it is
        // another device's, or this one's old connection, whose end is told.
        if session.rejoin.is_none() {
            session.find_voice();
        }
        if let Some((record, pending)) = session.community.opening(&mut session.view.community) {
            let id = session.request(record)?;
            session.community.sent(id, pending);
        }
        session.publish()?;
        let queues = Queues {
            local,
            local_rx,
            capture_rx,
            control,
            control_rx,
            text_rx,
        };
        // A full queue means this loop stalled: end rather than lose a record.
        let engine = attach(&mut self.transport, queues, move |record| {
            events
                .try_send(record)
                .map_err(|_| "session stalled".into())
        });
        tokio::pin!(engine);
        // These have to be pressed again on a new connection.
        held.talk.borrow_and_update();
        held.priority.borrow_and_update();
        let result = async {
            loop {
                let wake = session.deadline();
                tokio::select! {
                    biased;
                    change = held.talk.changed() => {
                        if change.is_err() { break Ok(()) }
                        let next = *held.talk.borrow_and_update();
                        let v = &session.view.voice;
                        if v.audio.activation == crate::audio_profile::Activation::Ptt && session.may_hold() {
                            let hold = latch(v.audio.ptt_toggle, session.hold, next);
                            if session.hold != hold {
                                session.hold = hold;
                                session.reconfigure()?;
                                session.publish()?;
                            }
                        }
                    }
                    change = held.push_mute.changed() => {
                        if change.is_err() { break Ok(()) }
                        let down = *held.push_mute.borrow_and_update();
                        session.push_mute_key(down)?;
                    }
                    change = held.priority.changed() => {
                        if change.is_err() { break Ok(()) }
                        let down = *held.priority.borrow_and_update();
                        session.priority_key(down)?;
                    }
                    change = held.whisper.changed() => {
                        if change.is_err() { break Ok(()) }
                        let down = held.whisper.borrow_and_update().clone();
                        session.whisper_keys(down)?;
                    }
                    record = records.recv() => match record {
                        Some(record) => session.record(&record)?,
                        None => break Err(Error::Transport),
                    },
                    // Records already queued are handled first, so a kick or ban
                    // is reported as itself and not as a lost connection.
                    _ = &mut engine => {
                        while let Ok(record) = records.try_recv() {
                            session.record(&record)?;
                        }
                        break Err(Error::Transport);
                    }
                    Ok(()) = async {
                        match text_view.as_mut() {
                            Some(view) => view.changed().await.map_err(|_| ()),
                            None => std::future::pending().await,
                        }
                    } => {
                        if let Some(view) = text_view.as_mut() {
                            *session.view.text = view.borrow_and_update().clone();
                        }
                        session.publish()?;
                    }
                    Some(event) = shares.recv() => session.share_event(event)?,
                    Some(event) = recordings.recv() => session.record_event(event)?,
                    Some(done) = whisper_work.recv() => session.whisper_done(done)?,
                    Some(named) = named_rx.recv() => session.files_named(named)?,
                    _ = session.place.changed() => {
                        // On one server at a time: a later choice took voice.
                        let here = session.view.voice.channel.is_some() || session.rejoin.is_some();
                        if here && session.place.elsewhere() {
                            session.command(Command::Leave)?;
                            session.publish()?;
                        }
                    }
                    command = commands.recv() => match command {
                        Some(command) => {
                            if matches!(command, Command::Join(..)) {
                                session.place.choose();
                            }
                            session.command(command)?
                        }
                        None => break Ok(()),
                    },
                    _ = async { tokio::time::sleep_until(wake.unwrap_or_else(Instant::now)).await }, if wake.is_some() => {
                        session.overdue()?
                    }
                }
            }
        }
        .await;
        // How to come back if this session is reopened.
        self.kept = Some(
            (session.own_mute.take())
                .unwrap_or((session.view.voice.muted, session.view.voice.deafened)),
        );
        if let Err(error) = &result {
            session.moderation.log_end(&mut session.view, error);
        }
        if let Some(saver) = &mut session.saver {
            saver.follow(&session.view.board.log);
        }
        let carried = crate::moderation::Carried::from_view(
            &session.view,
            &session.server,
            result.as_ref().err(),
        );
        self.log = Some(crate::moderation::Carried {
            saver: session.saver.take(),
            ..carried
        });
        let asked_password = session.asked_password.take();
        self.rejoin_password = match (&session.view.voice.channel, &session.asked) {
            (Some(_), _) => session.password.take().map(|(_, p)| p),
            (None, Some(_)) => asked_password,
            (None, None) => session.password.take().map(|(_, p)| p),
        };
        self.rejoin = (session.view.voice.channel.take())
            .or(session.asked.take().map(|(_, channel)| channel))
            .or(session.rejoin.take().map(|r| r.channel));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Member;

    fn view(service: crate::community::Service, me_in: Option<&str>) -> View {
        let mut community = Box::<crate::community::Community>::default();
        community.service = service;
        View {
            channels: std::sync::Arc::new(vec![Row::Voice {
                id: "lobby".into(),
                name: "Lobby".into(),
                details: Default::default(),
                can_connect: true,
                can_speak: true,
            }]),
            members: std::sync::Arc::new(vec![Member {
                id: 7,
                username: "Sam".into(),
                devices: 1,
                channel_id: me_in.map(str::to_owned),
                ..Default::default()
            }]),
            voice: Default::default(),
            text: Default::default(),
            board: Default::default(),
            community,
        }
    }

    #[test]
    fn the_answer_to_a_request_has_the_servers_code() {
        use crate::asked::Why;
        let answer = |reply: Value| {
            let (to, mut answered) = tokio::sync::oneshot::channel();
            let kick = crate::moderation::Action::Kick(String::new());
            Waiting::Moderation(kick, to).answer(&reply);
            let moderated = answered.try_recv().unwrap();
            let (to, mut answered) = tokio::sync::oneshot::channel();
            Waiting::Community(to).answer(&reply);
            let asked = answered.try_recv().unwrap().map(drop);
            assert_eq!(
                moderated.as_ref().map_err(|d| &d.why),
                asked.as_ref().map_err(|d| &d.why)
            );
            moderated.map_err(|d| d.why)
        };
        assert_eq!(answer(json!({"re":1,"ok":true})), Ok(()));
        for (code, kept, retry_after) in [
            ("forbidden", "forbidden", None),
            ("slow_down", "slow_down", Some(1500)),
            ("Not a <code>", "", None),
        ] {
            let mut reply = json!({"re":1,"ok":false,"error":code,"message":"No."});
            if let Some(ms) = retry_after {
                reply["retryAfter"] = json!(ms);
            }
            let code = kept.to_owned();
            assert_eq!(answer(reply), Err(Why::Refused { code, retry_after }));
        }
    }

    #[test]
    fn going_back_to_voice_never_takes_it_from_another_device() {
        use crate::community::Service::{Running, Stopped};
        // Out of voice everywhere, by the list sent after connecting: back in.
        assert_eq!(back(&view(Running, None), 7, "lobby", false), Back::Wait);
        assert_eq!(back(&view(Running, None), 7, "lobby", true), Back::Join);
        // Listed in voice by that list: another device. (An old connection
        // of this one is replaced before the list is sent.)
        let elsewhere = view(Running, Some("lobby"));
        assert_eq!(back(&elsewhere, 7, "lobby", false), Back::Wait);
        assert_eq!(back(&elsewhere, 7, "lobby", true), Back::Skip);
        assert_eq!(
            back(&view(Running, Some("other")), 7, "lobby", true),
            Back::Skip
        );
        // Someone else in voice doesn't matter.
        assert_eq!(back(&elsewhere, 8, "lobby", true), Back::Join);
        // Quietly not: the channel is gone, or voice is offline.
        assert_eq!(back(&view(Running, None), 7, "gone", true), Back::Skip);
        assert_eq!(back(&view(Stopped, None), 7, "lobby", true), Back::Skip);
    }

    #[test]
    fn the_other_device_in_voice_says_how_mute_is() {
        use crate::community::Service::Running;
        let mut view = view(Running, Some("lobby"));
        std::sync::Arc::make_mut(&mut view.members)[0].muted = true;
        assert_eq!(other_device(&view, 7), Some((true, false)));
        // Someone else's voice says nothing about this person's.
        assert_eq!(other_device(&view, 8), None);
        // In voice here: this device decides.
        view.voice.channel = Some("lobby".into());
        assert_eq!(other_device(&view, 7), None);
        // In voice nowhere.
        view.voice.channel = None;
        std::sync::Arc::make_mut(&mut view.members)[0].channel_id = None;
        assert_eq!(other_device(&view, 7), None);
    }

    #[test]
    fn moving_voice_never_opens_a_microphone_by_surprise() {
        let (open, muted) = ((false, false), (true, false));
        assert_eq!(arriving(true, muted, open), muted);
        assert_eq!(arriving(true, open, muted), open);
        // An older server may have listed the wrong device.
        assert_eq!(arriving(false, muted, open), muted);
        assert_eq!(arriving(false, open, muted), muted);
        assert_eq!(arriving(false, open, open), open);
    }

    #[test]
    fn passworded_joins_ask_again_when_refused() {
        assert_eq!(
            join_record("den", None),
            json!({"op":"channel.join","channelId":"den"})
        );
        assert_eq!(
            join_record("den", Some(" pw ")),
            json!({"op":"channel.join","channelId":"den","password":" pw "})
        );
        let refused = |code: &str| json!({"re":4,"ok":false,"error":code});
        let missing = password_ask(&refused("password_required"), "den", false).unwrap();
        assert_eq!((missing.channel.as_str(), missing.error), ("den", None));
        let wrong = password_ask(&refused("wrong_password"), "den", true).unwrap();
        assert_eq!(wrong.error.as_deref(), Some("That password isn't right."));
        // Each refusal is told once: numbered upwards.
        assert!(wrong.seq > missing.seq);
        // Too many attempts, or not checked: the server's words, in the prompt.
        let mut slow = refused("busy");
        slow["retryAfter"] = json!(60);
        slow["message"] = json!("Too many attempts. Try again in a minute.");
        let ask = password_ask(&slow, "den", true).unwrap();
        assert_eq!(
            ask.error.as_deref(),
            Some("Too many attempts. Try again in a minute.")
        );
        assert!(
            password_ask(&refused("unavailable"), "den", true)
                .unwrap()
                .error
                .is_some()
        );
        // Busy for a channel without a password is voice being busy: a notice.
        assert_eq!(password_ask(&slow, "lobby", false), None);
        for other in ["full", "forbidden"] {
            assert_eq!(password_ask(&refused(other), "den", true), None);
        }
    }

    fn in_channel(id: u64, channel: Option<&str>, caps: &[&str]) -> Member {
        Member {
            id,
            username: format!("user{id}"),
            devices: 1,
            channel_id: channel.map(Into::into),
            caps: caps.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_connection_opens_with_one_client_info_where_the_server_has_it() {
        let client = crate::client_info::Client::new("1.12.0", "Debian GNU/Linux 13");
        let ops = |features: &[&str], client| {
            let server = crate::community::ServerInfo {
                features: features.iter().map(|f| f.to_string()).collect(),
                ..Default::default()
            };
            opening(&server, true, client)
                .map(|r| r["op"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert!(ops(&["members.list"], client.as_ref()).is_empty());
        assert_eq!(ops(&["voice.red"], client.as_ref()), ["client.caps"]);
        assert_eq!(ops(&["client.info"], client.as_ref()), ["client.info"]);
        assert_eq!(
            ops(&["client.info", "voice.red"], client.as_ref()),
            ["client.caps", "client.info"]
        );
        // A probe that never said what it is.
        assert_eq!(ops(&["client.info", "voice.red"], None), ["client.caps"]);
    }

    #[test]
    fn caps_are_declared_only_to_a_server_that_lists_their_features() {
        let mut server = crate::community::ServerInfo::default();
        assert_eq!(caps_record(&server, true), None);
        server.features = vec!["members.list".into(), "share.viewers".into()];
        assert_eq!(caps_record(&server, true), None);
        server.features.push("voice.red".into());
        assert_eq!(
            caps_record(&server, true),
            Some(json!({"op":"client.caps","caps":["voice.red"]}))
        );
        server.features.push("share.feedback".into());
        assert_eq!(
            caps_record(&server, true),
            Some(json!({"op":"client.caps","caps":["voice.red","share.keyframe"]}))
        );
        server.features = vec!["voice.record".into()];
        assert_eq!(
            caps_record(&server, true),
            Some(json!({"op":"client.caps","caps":["record.notice"]}))
        );
        server.features = vec!["share.feedback".into()];
        assert_eq!(
            caps_record(&server, true),
            Some(json!({"op":"client.caps","caps":["share.keyframe"]}))
        );
    }

    #[test]
    fn a_person_who_takes_no_whispers_declares_none() {
        let server = crate::community::ServerInfo {
            features: vec!["voice.whisper".into(), "voice.red".into()],
            ..Default::default()
        };
        let caps = |whispers| caps_record(&server, whispers).unwrap()["caps"].clone();
        assert_eq!(caps(true), json!(["voice.red", "whisper"]));
        assert_eq!(caps(false), json!(["voice.red"]));
    }

    #[test]
    fn webhooks_are_declared_to_a_server_that_has_them() {
        let server = crate::community::ServerInfo {
            features: vec!["webhook".into()],
            ..Default::default()
        };
        assert_eq!(
            caps_record(&server, false),
            Some(json!({"op":"client.caps","caps":["webhook"]}))
        );
    }

    #[test]
    fn twitch_is_declared_whatever_the_whispers_setting() {
        // Left out of a later record, this person would stop watching.
        let mut server = crate::community::ServerInfo {
            features: vec!["voice.whisper".into(), "watch.twitch".into()],
            ..Default::default()
        };
        let caps = |server: &_, whispers| caps_record(server, whispers).unwrap()["caps"].clone();
        assert_eq!(caps(&server, true), json!(["whisper", "watch.twitch"]));
        assert_eq!(caps(&server, false), json!(["watch.twitch"]));
        server.features = vec!["voice.red".into(), "watch".into()];
        assert_eq!(caps(&server, true), json!(["voice.red"]));
    }

    #[test]
    fn share_keyframes_wait_for_requests_only_when_everyone_else_asks() {
        let asks = ["share.keyframe"];
        let mut members = vec![
            in_channel(1, Some("a"), &[]),
            in_channel(2, Some("a"), &asks),
            in_channel(3, Some("a"), &["voice.red", "share.keyframe"]),
            in_channel(4, Some("b"), &["voice.red"]),
            in_channel(5, None, &[]),
        ];
        assert!(keyframe_peers(&members, 1, "a"));
        // Someone on an older app (voice.red alone) joins: back to 2 s.
        members.push(in_channel(6, Some("a"), &["voice.red"]));
        assert!(!keyframe_peers(&members, 1, "a"));
        assert!(red_peers(&members, 1, "b"));
        // They left: requests again.
        members.pop();
        assert!(keyframe_peers(&members, 1, "a"));
        members.push(in_channel(7, Some("a"), &[]));
        assert!(!keyframe_peers(&members, 1, "a"));
    }

    #[test]
    fn red_is_sent_only_when_everyone_else_in_the_channel_declared_it() {
        let red = ["voice.red"];
        // Me (1) without caps does not count: I read what I declared.
        let mut members = vec![
            in_channel(1, Some("a"), &[]),
            in_channel(2, Some("a"), &red),
            in_channel(3, Some("a"), &["other", "voice.red"]),
            // Elsewhere, or in no channel: never in the way.
            in_channel(4, Some("b"), &[]),
            in_channel(5, None, &[]),
        ];
        assert!(red_peers(&members, 1, "a"));
        // Alone: nobody to refuse it.
        assert!(red_peers(&members, 1, "c"));
        // One member who cannot read it, or a near miss, stops it.
        members.push(in_channel(6, Some("a"), &[]));
        assert!(!red_peers(&members, 1, "a"));
        members.pop();
        members.push(in_channel(6, Some("a"), &["voice.RED", "voice.red2"]));
        assert!(!red_peers(&members, 1, "a"));
    }

    #[test]
    fn others_give_way_to_the_priority_speakers_of_their_own_channel() {
        let list = [
            json!({"id":9,"channelId":"a","priority":true}),
            json!({"id":2,"channelId":"a","priority":true,"recording":true}),
            json!({"id":3,"channelId":"b","priority":true}),
            json!({"id":4,"channelId":"a","recording":false}),
            // Odd values are no.
            json!({"id":5,"channelId":"a","priority":"yes","recording":1}),
            json!({"id":1,"channelId":"a","priority":true}),
        ]
        .map(|m| {
            let mut whole = json!({"username":"u","devices":1,"muted":false,"deafened":false,
                "serverMuted":false,"away":false,"admin":false});
            let whole_map = whole.as_object_mut().unwrap();
            whole_map.extend(m.as_object().unwrap().clone());
            whole
        });
        let list = members(&json!(list)).unwrap();
        // Not mine (1), and in order, so a new list differs only when it does.
        assert_eq!(priority_speakers(&list, 1, "a"), [2, 9]);
        assert_eq!(priority_speakers(&list, 1, "b"), [3]);
        assert!(priority_speakers(&list, 1, "c").is_empty());
        let recording: Vec<u64> = (list.iter().filter(|m| m.recording).map(|m| m.id)).collect();
        assert_eq!(recording, [2]);
    }

    #[test]
    fn member_caps_are_read_leniently() {
        let list = members(&json!([
            {"id":2,"username":"ana","devices":1,"muted":false,"deafened":false,"serverMuted":false,
             "away":false,"admin":false,"caps":["voice.red", 7, "", "has space", "x".repeat(33)]},
            {"id":3,"username":"ben","devices":1,"muted":false,"deafened":false,"serverMuted":false,
             "away":false,"admin":false,"caps":"voice.red"},
            {"id":4,"username":"cal","devices":1,"muted":false,"deafened":false,"serverMuted":false,
             "away":false,"admin":false}
        ]))
        .unwrap();
        assert_eq!(list[0].caps, ["voice.red"]);
        assert!(list[1].caps.is_empty() && list[2].caps.is_empty());
    }

    #[test]
    fn listener_loss_is_the_worst_among_the_others_in_the_channel() {
        use crate::community::Quality;
        let members = vec![
            in_channel(1, Some("a"), &[]),
            in_channel(2, Some("a"), &[]),
            in_channel(3, Some("a"), &[]),
            in_channel(4, Some("b"), &[]),
            in_channel(5, Some("a"), &[]),
        ];
        let q = |loss: Option<f32>| Quality {
            ping: Some(40),
            loss,
        };
        let quality = std::collections::HashMap::from([
            // Mine and another channel's do not count.
            (1, q(Some(40.))),
            (4, q(Some(30.))),
            (2, q(Some(3.5))),
            (3, q(Some(12.))),
            (5, q(None)),
        ]);
        assert_eq!(listener_loss(&quality, &members, 1, "a"), 12.);
        assert_eq!(listener_loss(&quality, &members, 1, "c"), 0.);
        assert_eq!(listener_loss(&Default::default(), &members, 1, "a"), 0.);
    }

    #[test]
    fn a_quality_event_reaches_the_community_view_listener_loss_reads() {
        // The event as the server sends it, through the parser core uses.
        let mut view = crate::community::Community::default();
        let mut tracker = crate::community::Tracker::default();
        let mut relist = false;
        tracker.event(
            &mut view,
            &json!({"event":"quality","members":[{"id":2,"ping":40,"loss":7.5},{"id":3,"ping":90,"loss":null}]}),
            &mut relist,
        );
        let members = vec![
            in_channel(1, Some("a"), &[]),
            in_channel(2, Some("a"), &[]),
            in_channel(3, Some("a"), &[]),
        ];
        assert_eq!(listener_loss(&view.quality, &members, 1, "a"), 7.5);
    }
}
