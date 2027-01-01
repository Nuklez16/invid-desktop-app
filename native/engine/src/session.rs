//! Single owner of a connection's voice state. Never forward local commands
//! (including device credentials) to the server.
use crate::{
    audio::{ChannelAudio, FrameSize, Mode, Settings},
    groups::Result,
    room::Room,
    voice::{Aim, Microphone, Mixer, Permission},
    whisper::Whispers,
};
use quinn::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

pub enum Input {
    /// A local RMS sample slot, owned by the open settings panel.
    Meter(std::sync::Weak<std::sync::atomic::AtomicU32>),
    /// Record the channel the tap is for, or stop: dropping it ends the file.
    Record(Option<crate::recording::Tap>),
    /// This device's whispers and those it hears. Kept until voice is left.
    Whisper(crate::whisper::Order),
    #[cfg(devices)]
    Surface(u64, Option<invid_devices::video::Surface>),
    /// An endpoint appeared or disappeared. Permit another open if the
    /// previous default had exhausted the retry budget.
    DevicesChanged,
    Local(String),
    Server(Value),
    Failed(bool, u64),
    /// Test builds only: a 5 ms microphone block, in place of a capture device.
    #[cfg(feature = "testing")]
    TestCapture(crate::voice::Block),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    channel_id: String,
    muted: bool,
    deafened: bool,
    may_talk: bool,
    held: bool,
    push_muted: bool,
    transmit: String,
    sensitivity: i16,
    #[serde(default)]
    auto_sensitivity: bool,
    voice_release_ms: u16,
    ptt_release_ms: u16,
    noise_suppression: bool,
    echo_cancellation: bool,
    auto_gain_control: bool,
    output_volume: f32,
    user_volume: HashMap<String, f32>,
    muted_users: Vec<u64>,
    quiet_shares: Vec<u64>,
    quiet_all: bool,
    /// Each sharer's screen sound, apart from their voice. Older apps send none.
    #[serde(default)]
    share_volume: HashMap<String, f32>,
    /// The server relays share keyframe requests and reports (`share.feedback`).
    #[serde(default)]
    share_feedback: bool,
    /// Everyone else in the channel declared `share.keyframe` (they ask
    /// for keyframes): the encoder may drop its 2 s rebuild.
    #[serde(default)]
    share_keyframe_peers: bool,
    input_id: String,
    output_id: String,
    /// Developer statistics: timing figures in native.stats in release builds too.
    #[serde(default)]
    debug: bool,
    /// The voice profile: the playout delay voice starts from.
    #[serde(default)]
    profile: crate::profile::Profile,
    /// This device declared `voice.red` (the server lists it): read RED.
    #[serde(default)]
    red_caps: bool,
    /// Everyone else in the channel declared it too: RED may be sent.
    #[serde(default)]
    red_peers: bool,
    /// The priority speakers in the channel, others being turned down while
    /// one is heard. None when the person doesn't want that.
    #[serde(default)]
    priority: Vec<u64>,
}
struct Audio {
    shares: crate::share::Shares,
    mic: Microphone,
    mixer: Mixer,
    bitrate: u32,
    allowed: bool,
    local: bool,
    #[cfg(devices)]
    input: Option<invid_devices::Stream>,
    #[cfg(devices)]
    output: Option<invid_devices::Stream>,
}

/// Make-before-break: the last secured generation, kept while the next one
/// is negotiated so voice continues without a gap. It sends and plays until
/// the next generation's grant arrives, then only plays for `GRACE`, for
/// frames peers sealed before they switched too.
struct Previous {
    generation: String,
    room: Room,
    audio: Audio,
    until: Instant,
}
/// The server holds the previous generation for at most 20 s.
const HOLD: Duration = Duration::from_secs(20);
/// After switching, peers that have not switched yet still seal with the
/// previous keys for a moment.
const GRACE: Duration = Duration::from_secs(1);

fn channel_audio(
    current: &mut Option<ChannelAudio>,
    advertised: Option<&Value>,
) -> Result<ChannelAudio> {
    let mode = match advertised {
        None => ChannelAudio::Voice,
        Some(value) => serde_json::from_value(value.clone())?,
    };
    Ok(*current.get_or_insert(mode))
}

#[derive(Default)]
struct State {
    meter: std::sync::Weak<std::sync::atomic::AtomicU32>,
    generation: String,
    channel: String,
    /// Frozen across roster changes until leaving or moving channels.
    channel_audio: Option<ChannelAudio>,
    room: Option<Room>,
    audio: Option<Audio>,
    previous: Option<Previous>,
    config: Option<Config>,
    serial: [u64; 2],
    retries: [u8; 2],
    retry_at: [Option<Instant>; 2],
    processing_us: u128,
    uplink: (u64, u64),
    /// Path MTU probes sent so far, left out of the loss measured.
    probes: u64,
    downlink: (u64, u64),
    /// Smoothed upload loss in percent, for the encoder's in-band FEC.
    loss: f64,
    /// Lower bitrate and redundancy for voice on a bad uplink. Kept across
    /// generations, as the link is the same.
    protection: crate::protection::Protection,
    /// The worst loss among the others in the channel (`local.listeners`).
    listeners: crate::protection::Listeners,
    /// Ticks this second that ran more than one block (the timer was late),
    /// and the most blocks one tick ran.
    late_ticks: u32,
    most_blocks: u32,
    /// Windows: whether 1 ms timers and MMCSS priority were granted.
    timer_1ms: Option<bool>,
    audio_priority: Option<bool>,
    /// The recording being made, kept through new generations.
    recording: Option<crate::recording::Tap>,
    whispers: Whispers,
    /// Test builds only: whether the last mixed block was audible, to report onsets.
    #[cfg(feature = "testing")]
    test_loud: bool,
}

impl State {
    fn secured(&self) -> bool {
        (self.audio.is_some() || self.previous.is_some())
            && self
                .config
                .as_ref()
                .is_some_and(|config| config.channel_id == self.channel)
    }
    /// The media that captures and sends: the current generation once
    /// granted, else the previous one while the next is negotiated.
    fn sending(&mut self) -> Option<(&mut Audio, &Room)> {
        match (&mut self.audio, &self.room, &mut self.previous) {
            (Some(audio), Some(room), _) => Some((audio, room)),
            (_, _, Some(previous)) => Some((&mut previous.audio, &previous.room)),
            _ => None,
        }
    }
    /// Drops the previous generation once its time is up. Its group, media
    /// keys and leases go with it (zeroized on drop).
    fn expire_previous(&mut self, now: Instant) {
        if self.previous.as_ref().is_some_and(|p| p.until <= now) {
            self.previous = None;
        }
    }
    fn clear(&mut self) {
        self.room = None;
        self.audio = None;
        self.previous = None;
        self.generation.clear();
        self.retries = [0; 2];
        self.retry_at = [None; 2];
        self.serial = self.serial.map(|serial| serial.wrapping_add(1));
    }
    /// Drops this generation's group and media after a group-stage error.
    /// The generation is kept, so its later records are ignored, and the
    /// connection stays open for the server's retry with a fresh roster.
    fn abandon(&mut self) {
        self.room = None;
        self.audio = None;
        self.previous = None;
        self.retries = [0; 2];
        self.retry_at = [None; 2];
        self.serial = self.serial.map(|serial| serial.wrapping_add(1));
    }
    /// Applies a record. Errors are never fatal to the connection: a voice
    /// group error abandons this generation's group and reports it, and any
    /// other bad record is ignored.
    fn apply(
        &mut self,
        frame: Value,
        local: bool,
        tx: &mpsc::Sender<String>,
        emit: &impl Fn(Value),
    ) {
        let op = frame[if local { "op" } else { "event" }]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let group = op.starts_with("voice.") || op == "local.roster";
        if let Err(error) = self.control(frame, local, tx) {
            if !group {
                return;
            }
            if let Some(rejected) = error.downcast_ref::<crate::room::Rejected>() {
                let _ = self.request(tx, json!({"op":"voice.reject","device":rejected.0}));
            }
            self.abandon();
            emit(json!({"event":"native.failure","channelId":self.channel,"group":true}));
        }
    }
    fn request(&self, tx: &mpsc::Sender<String>, mut data: Value) -> Result<()> {
        data["generation"] = json!(self.generation);
        data["channelId"] = json!(self.channel);
        data["id"] = json!("native");
        tx.try_send(data.to_string())?;
        Ok(())
    }
    fn control(&mut self, mut frame: Value, local: bool, tx: &mpsc::Sender<String>) -> Result<()> {
        let op = frame[if local { "op" } else { "event" }]
            .as_str()
            .unwrap_or("")
            .to_owned();
        match op.as_str() {
            // Core's worst loss among the others in the channel, from the
            // server's `quality` broadcast.
            "local.listeners" if local => {
                let loss = frame["loss"].as_f64().unwrap_or(0.);
                self.listeners.report(loss, Instant::now());
            }
            "transport.stats" if !local => {
                if let (Some(sent), Some(lost)) = (frame["sent"].as_u64(), frame["lost"].as_u64()) {
                    self.downlink = (sent.saturating_sub(lost), lost);
                }
            }
            // A viewer of this device's share lost part of it, and how it arrives.
            "share.keyframe" if !local => {
                if let Some((audio, _)) = self.sending() {
                    audio.shares.keyframe_requested();
                }
            }
            "share.reports" if !local => {
                if let Some((audio, _)) = self.sending() {
                    audio.shares.reports(&frame);
                }
            }
            "local.leave" if local => {
                self.channel_audio = None;
                self.clear();
                self.config = None;
                self.whispers = Whispers::default();
            }
            "local.config" if local => {
                let config: Config = serde_json::from_value(frame)?;
                if let Some(old) = &self.config {
                    if old.muted && !config.muted {
                        self.retries[1] = 0;
                        self.retry_at[1] = None;
                    }
                    if old.input_id != config.input_id || old.output_id != config.output_id {
                        self.retries = [0; 2];
                        self.retry_at = [None; 2];
                        self.serial = self.serial.map(|serial| serial.wrapping_add(1));
                        #[cfg(devices)]
                        if let Some((audio, _)) = self.sending() {
                            audio.mic.authorise(Permission::default())?;
                            audio.input = None;
                            audio.output = None;
                        }
                    }
                }
                self.config = Some(config);
            }
            "voice.roster" if !local => {
                let generation: String = serde_json::from_value(frame["generation"].take())?;
                let channel: String = serde_json::from_value(frame["channelId"].take())?;
                if channel == self.channel && !self.channel.is_empty() {
                    // Same channel, new roster: keep the secured generation
                    // talking while this one is negotiated. If it was not
                    // secured yet, an earlier held generation stays.
                    if let (Some(room), Some(audio)) = (self.room.take(), self.audio.take()) {
                        self.previous = Some(Previous {
                            generation: std::mem::take(&mut self.generation),
                            room,
                            audio,
                            until: Instant::now() + HOLD,
                        });
                    }
                    self.room = None;
                    self.audio = None;
                } else {
                    self.channel_audio = None;
                    self.clear();
                }
                self.generation = generation;
                self.channel = channel;
            }
            "local.roster"
                if local
                    && frame["generation"] == self.generation
                    && frame["channelId"] == self.channel
                    && self.room.is_none() =>
            {
                // Only the app has voice, and it seals with the system's own.
                let system = crate::identity::Protection::System;
                let secret = crate::identity::signing_seed(&system, &frame)?;
                let roster = serde_json::from_value(frame["roster"].take())?;
                let mut room = Room::new(
                    crate::groups::Scope::Voice,
                    frame["server"].as_str().ok_or("missing server")?,
                    &self.channel,
                    self.generation.clone(),
                    roster,
                    frame["device"].as_str().ok_or("missing device")?,
                    secret,
                )?;
                self.request(tx, json!({"op":"voice.package","package":room.package()?}))?;
                if room.peers.is_empty() {
                    self.request(
                        tx,
                        json!({"op":"voice.confirm","confirmation":room.solo()?}),
                    )?;
                }
                self.room = Some(room);
            }
            "voice.packages" | "voice.welcome"
                if !local && frame["generation"] == self.generation =>
            {
                let Some(room) = self.room.as_mut() else {
                    return Ok(());
                };
                let confirmation = if op == "voice.packages" {
                    let packages: Vec<String> = serde_json::from_value(frame["packages"].take())?;
                    let (welcome, confirmation) = room.welcome(&packages)?;
                    self.request(tx, json!({"op":"voice.welcome","welcome":welcome}))?;
                    confirmation
                } else {
                    room.accept(frame["welcome"].as_str().ok_or("missing welcome")?)?
                };
                self.request(
                    tx,
                    json!({"op":"voice.confirm","confirmation":confirmation}),
                )?;
            }
            "voice.grant" if !local => {
                if frame["epoch"] == 1 && frame["room"] != self.generation {
                    // Permissions for the held generation still apply to it.
                    if let Some(previous) = self.previous.as_mut()
                        && frame["room"] == previous.generation
                    {
                        previous.audio.shares.allowed = frame["screenshare"] == true;
                        previous.audio.allowed = frame["microphone"] == true;
                    }
                    return Ok(());
                }
                if frame["epoch"] != 1 {
                    match frame["expired"].as_str() {
                        // The held generation ended (its 20 s are up, or we
                        // left): stop it, keep negotiating the next one.
                        Some(expired)
                            if self
                                .previous
                                .as_ref()
                                .is_some_and(|p| p.generation == expired) =>
                        {
                            self.previous = None;
                        }
                        Some(expired) if expired != self.generation => {}
                        _ => self.clear(),
                    }
                    return Ok(());
                }
                let Some(room) = self.room.as_mut() else {
                    return Ok(());
                };
                if frame["sender"] != room.local {
                    return Err("wrong sender".into());
                }
                let bitrate = serde_json::from_value(frame["bitrate"].take())?;
                let mode = channel_audio(&mut self.channel_audio, frame.get("audioMode"))?;
                if self.audio.is_none() {
                    let members = room.peers.clone();
                    let peers = room.peers.keys().copied().collect::<Vec<_>>();
                    let local = room.local;
                    let (group, device) = room.keys()?;
                    let size = match frame["frameMs"].as_u64() {
                        Some(5) => FrameSize::Five,
                        Some(10) => FrameSize::Ten,
                        _ => return Err("unsupported Opus duration".into()),
                    };
                    let mut mixer = Mixer::new(group, device, &peers, size)?;
                    mixer.mono_voice(mode == ChannelAudio::Voice);
                    #[allow(unused_mut)]
                    let mut audio = Audio {
                        shares: crate::share::Shares::new(group, device, local, &members)?,
                        mic: Microphone::new(group, device, local, size, bitrate)?,
                        mixer,
                        bitrate,
                        allowed: false,
                        local: false,
                        #[cfg(devices)]
                        input: None,
                        #[cfg(devices)]
                        output: None,
                    };
                    // Switch: from here on only this generation captures and
                    // sends. The previous one stops sending now and only
                    // plays frames peers sealed before they switched.
                    if let Some(previous) = self.previous.as_mut() {
                        previous.audio.mic.authorise(Permission::default())?;
                        previous.until = previous.until.min(Instant::now() + GRACE);
                        audio.local = previous.audio.local;
                        audio.mixer.follow(&previous.audio.mixer);
                        // The open devices carry over: no reopen, no gap.
                        #[cfg(devices)]
                        {
                            audio.input = previous.audio.input.take();
                            audio.output = previous.audio.output.take();
                        }
                    }
                    self.audio = Some(audio);
                }
                let audio = self.audio.as_mut().unwrap();
                audio.shares.allowed = frame["screenshare"] == true;
                audio.allowed = frame["microphone"] == true;
                audio.bitrate = bitrate;
            }
            _ => return Ok(()),
        }
        Ok(())
    }
    fn configure(&mut self, #[allow(unused_variables)] queue: &mpsc::Sender<Input>) -> Result<()> {
        // After a switch the previous generation only plays: it takes
        // volumes, never permission to capture.
        if self.audio.is_some()
            && let (Some(previous), Some(config)) = (&mut self.previous, &self.config)
        {
            volumes(&mut previous.audio.mixer, &previous.room, config);
            previous
                .audio
                .mixer
                .jitter_target(config.profile.jitter_target());
            previous.audio.mixer.red(config.red_caps);
        }
        let config = self.config.as_ref();
        let (audio, room) = match (&mut self.audio, &self.room, &mut self.previous) {
            (Some(audio), Some(room), _) => (audio, room),
            (_, _, Some(previous)) => (&mut previous.audio, &previous.room),
            _ => return Ok(()),
        };
        let Some(config) = config else {
            return Ok(());
        };
        let joined = config.channel_id == self.channel;
        self.whispers.configure(
            config.red_caps,
            config.profile.jitter_target(),
            |user| levels(config, user).0,
        );
        let aim = self.whispers.aim(Instant::now());
        let nobody = matches!(aim, Aim::Nobody);
        self.protection
            .set_grant(audio.bitrate, audio.mic.frame_ms() as u32);
        self.protection
            .allow_red(config.red_caps && config.red_peers);
        audio.mixer.red(config.red_caps);
        let permission = Permission {
            joined,
            can_speak: audio.allowed && config.may_talk,
            server_muted: !audio.allowed,
            muted: config.muted,
            deafened: config.deafened,
            push_mute: config.push_muted || nobody,
            push_talk: config.held,
        };
        let mode = match config.transmit.as_str() {
            "voice" => Mode::Activation,
            "continuous" => Mode::Continuous,
            "ptt" => Mode::PushToTalk,
            _ => return Err("unknown transmission mode".into()),
        };
        audio.mic.configure(
            Settings {
                mode,
                db: config.sensitivity,
                automatic: config.auto_sensitivity,
                release_ms: config.voice_release_ms,
                push_release_ms: config.ptt_release_ms,
            },
            config.noise_suppression,
            config.echo_cancellation,
            config.auto_gain_control,
            self.protection.bitrate(),
            self.channel_audio == Some(ChannelAudio::Music),
        )?;
        audio
            .mic
            .protect(self.protection.bitrate(), self.protection.red_budget())?;
        volumes(&mut audio.mixer, room, config);
        audio.mixer.jitter_target(config.profile.jitter_target());
        audio.mic.aim(aim)?;
        let _capture = match audio.mic.authorise(permission) {
            Ok(capture) => capture,
            Err(_) => {
                audio.mic.authorise(Permission::default())?;
                queue.try_send(Input::Failed(true, self.serial[1]))?;
                false
            }
        };
        // Test builds play the microphone themselves and open no devices,
        // unless INVID_TEST_DEVICES asks for the system's (a sound server's
        // virtual devices, say).
        #[cfg(devices)]
        if !cfg!(feature = "testing") || std::env::var_os("INVID_TEST_DEVICES").is_some() {
            for (input, slot, id, enable) in [
                (true, &mut audio.input, &config.input_id, _capture),
                (
                    false,
                    &mut audio.output,
                    &config.output_id,
                    joined && !config.deafened,
                ),
            ] {
                let index = input as usize;
                if enable
                    && slot.is_none()
                    && self.retries[index] <= 3
                    && self.retry_at[index].is_none_or(|t| Instant::now() >= t)
                {
                    self.retry_at[index] = None;
                    let notify = queue.clone();
                    let serial = self.serial[index];
                    match invid_devices::Stream::start_with_stereo(
                        id.clone(),
                        input,
                        input && self.channel_audio == Some(ChannelAudio::Music),
                        move |_| {
                            let _ = notify.try_send(Input::Failed(input, serial));
                        },
                    ) {
                        Ok(stream) => *slot = Some(stream),
                        Err(_) => queue.try_send(Input::Failed(input, serial))?,
                    }
                }
                if let Some(stream) = slot {
                    stream.authorise(enable)
                }
            }
        }
        Ok(())
    }
    fn tick(
        &mut self,
        #[allow(unused_variables)] connection: &Connection,
        emit: &impl Fn(Value),
    ) -> Result<()> {
        self.expire_previous(Instant::now());
        if !self.secured() {
            return Ok(());
        }
        // Frames peers sealed before they switched play from the previous
        // generation's mixer. It only reports speech ending: the current
        // mixer reports who is speaking.
        let late = match (&self.audio, &mut self.previous) {
            (Some(_), Some(previous)) => {
                let peers = &previous.room.peers;
                let gain = self.config.as_ref().map_or(1., |c| c.output_volume);
                Some(previous.audio.mixer.render(Instant::now(), gain, |sender, speaking| {
                    if !speaking {
                        emit(json!({"event":"native.speech","user":peers[&sender],"speaking":false,"channelId":self.channel}));
                    }
                }))
            }
            _ => None,
        };
        let late_mixed =
            (late.as_ref().and(self.previous.as_ref())).map(|p| *p.audio.mixer.mixed());
        let config = self.config.as_ref();
        let (audio, room) = match (&mut self.audio, &self.room, &mut self.previous) {
            (Some(audio), Some(room), _) => (audio, &*room),
            (_, _, Some(previous)) => (&mut previous.audio, &previous.room),
            _ => return Ok(()),
        };
        let Some(config) = config else {
            return Ok(());
        };
        #[cfg(devices)]
        if let Some(input) = &audio.input {
            for _ in 0..8 {
                let Some((era, block)) = input.read_stereo() else {
                    break;
                };
                if audio
                    .mic
                    .capture_stereo(block, connection, || input.current(era))
                    .is_err()
                {
                    input.authorise(false);
                    audio.mic.authorise(Permission::default())?;
                    emit(json!({"event":"native.failure","channelId":self.channel,"input":true}));
                    break;
                }
                if !audio.mic.capturing() {
                    input.authorise(false);
                    break;
                }
            }
        }
        audio.shares.expire(&audio.mixer, &|mut event| {
            event["channelId"] = json!(self.channel);
            emit(event)
        });
        if let Some(slot) = self.meter.upgrade() {
            slot.store(
                audio.mic.input_level().to_bits(),
                std::sync::atomic::Ordering::Relaxed,
            );
        }
        // To the channel: a whisper is not speech there.
        let speaking = audio.mic.activity().speaking && !audio.mic.whispering();
        if audio.local != speaking {
            audio.local = speaking;
            emit(
                json!({"event":"native.speech","local":true,"speaking":speaking,"channelId":self.channel}),
            );
        }
        let mut _pcm=audio.mixer.render(Instant::now(),config.output_volume,|sender,speaking|{
            emit(json!({"event":"native.speech","user":room.peers[&sender],"speaking":speaking,"channelId":self.channel}));
        });
        if let Some(late) = late {
            for (out, sample) in _pcm.iter_mut().zip(late) {
                *out = (*out + sample).clamp(-1., 1.);
            }
        }
        let (whispered, whispered_mixed) = self.whispers.render(
            Instant::now(),
            config.output_volume,
            self.channel_audio,
            |user, active| {
                emit(json!({"event":"native.whisper","user":user,"active":active,"channelId":self.channel}))
            },
        );
        for (out, sample) in _pcm.iter_mut().zip(whispered) {
            *out = (*out + sample).clamp(-1., 1.);
        }
        // The recording: what is played, deafened being silence, and the
        // microphone as it is sent.
        let recording = (self.recording.as_mut()).filter(|tap| tap.channel() == self.channel);
        let heard = audio.mic.heard(recording.is_some());
        if let Some(tap) = recording {
            let mut played = [0.; 480];
            if !config.deafened {
                played = *audio.mixer.mixed();
                let others = late_mixed.iter().chain([&whispered_mixed]);
                for block in others {
                    for (out, sample) in played.iter_mut().zip(block) {
                        *out += sample;
                    }
                }
            }
            tap.microphone(heard);
            tap.played(&played, Instant::now());
        }
        // Test builds only: when sound starts coming out of the mixer, for
        // microphone-to-playout latency (devices excluded).
        #[cfg(feature = "testing")]
        {
            let loud = _pcm.iter().any(|s| s.abs() > 0.05);
            if loud && !self.test_loud {
                let at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_micros() as u64);
                emit(json!({"event":"native.test.onset","at":at}));
            }
            self.test_loud = loud;
        }
        if audio.mic.render_stereo(_pcm).is_err() {
            #[cfg(devices)]
            if let Some(input) = &audio.input {
                input.authorise(false);
            }
            audio.mic.authorise(Permission::default())?;
            emit(json!({"event":"native.failure","channelId":self.channel,"input":true}));
        }
        #[cfg(devices)]
        if let Some(output) = &audio.output {
            output.write(_pcm)
        }
        Ok(())
    }
}

fn volumes(mixer: &mut Mixer, room: &Room, config: &Config) {
    for (&sender, &user) in &room.peers {
        let (voice, share) = levels(config, user);
        mixer.volume(sender, false, voice);
        mixer.volume(sender, true, share);
        mixer.priority(sender, gives_way_to(config, user));
    }
}

/// Whether others are turned down while `user` speaks: a priority speaker
/// this person hasn't silenced.
fn gives_way_to(config: &Config, user: u64) -> bool {
    config.priority.contains(&user) && levels(config, user).0 > 0.
}

/// `user`'s voice and screen share sound. Muting someone silences both;
/// their stream has its own volume, and its own mute.
fn levels(config: &Config, user: u64) -> (f32, f32) {
    if config.muted_users.contains(&user) {
        return (0., 0.);
    }
    let key = user.to_string();
    let voice = config.user_volume.get(&key).copied().unwrap_or(1.);
    let share = if config.quiet_all || config.quiet_shares.contains(&user) {
        0.
    } else {
        config.share_volume.get(&key).copied().unwrap_or(1.)
    };
    (voice, share)
}

/// Upload loss for FEC, from each second's measurement: up at once when loss
/// rises, so protection arrives with the trouble, and down over about five
/// seconds, so one clean second doesn't drop it mid-burst. Percent, 0 to 30.
pub(crate) fn smoothed_loss(previous: f64, measured: f64) -> f64 {
    let measured = measured.clamp(0., 30.);
    if measured >= previous {
        measured
    } else {
        previous * 0.8 + measured * 0.2
    }
}

#[cfg(test)]
mod channel_audio_tests {
    use super::*;

    fn config(extra: serde_json::Value) -> Config {
        let mut base = json!({
            "channelId":"c","muted":false,"deafened":false,"mayTalk":true,"held":false,
            "pushMuted":false,"transmit":"voice","sensitivity":-45,"autoSensitivity":false,
            "voiceReleaseMs":500,
            "pttReleaseMs":200,"noiseSuppression":true,"echoCancellation":true,
            "autoGainControl":true,"outputVolume":1.0,"userVolume":{"7":0.5},"mutedUsers":[],
            "quietShares":[],"quietAll":false,"inputId":"","outputId":""});
        for (k, v) in extra.as_object().unwrap() {
            base[k] = v.clone();
        }
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn a_shares_sound_has_its_own_volume_apart_from_the_voice() {
        // Older apps send no shareVolume: the stream plays at full volume.
        assert_eq!(levels(&config(json!({})), 7), (0.5, 1.));
        let c = config(json!({"shareVolume":{"7":1.5}}));
        assert_eq!(levels(&c, 7), (0.5, 1.5));
        assert_eq!(levels(&c, 8), (1., 1.));
        // Its mute, and mute for every stream, silence only the stream.
        let c = config(json!({"shareVolume":{"7":1.5},"quietShares":[7]}));
        assert_eq!(levels(&c, 7), (0.5, 0.));
        let c = config(json!({"quietAll":true}));
        assert_eq!(levels(&c, 8), (1., 0.));
        // Muting the person silences both.
        let c = config(json!({"shareVolume":{"7":1.5},"mutedUsers":[7]}));
        assert_eq!(levels(&c, 7), (0., 0.));
    }

    #[test]
    fn others_give_way_only_to_a_priority_speaker_who_is_heard() {
        let c = config(json!({}));
        assert!(!gives_way_to(&c, 7));
        let c = config(json!({"priority":[7]}));
        assert!(gives_way_to(&c, 7) && !gives_way_to(&c, 8));
        // Silenced here: nobody makes room for a voice that isn't played.
        let c = config(json!({"priority":[7],"mutedUsers":[7]}));
        assert!(!gives_way_to(&c, 7));
        let c = config(json!({"priority":[7],"userVolume":{"7":0.0}}));
        assert!(!gives_way_to(&c, 7));
    }

    #[test]
    fn older_grants_default_to_voice_and_modes_are_frozen_until_leave() {
        let mut current = None;
        assert_eq!(
            channel_audio(&mut current, None).unwrap(),
            ChannelAudio::Voice
        );
        assert_eq!(
            channel_audio(&mut current, Some(&json!("music"))).unwrap(),
            ChannelAudio::Voice
        );
        current = None;
        assert_eq!(
            channel_audio(&mut current, Some(&json!("music"))).unwrap(),
            ChannelAudio::Music
        );
        assert!(channel_audio(&mut current, Some(&json!("unknown"))).is_err());
    }
}

#[cfg(test)]
mod loss_tests {
    use super::smoothed_loss;

    #[test]
    fn loss_rises_at_once_and_falls_slowly() {
        assert_eq!(smoothed_loss(5., 20.), 20.);
        let mut loss = 20.;
        for _ in 0..3 {
            loss = smoothed_loss(loss, 0.);
        }
        assert!((10.0..11.0).contains(&loss), "{loss}");
        for _ in 0..20 {
            loss = smoothed_loss(loss, 0.);
        }
        assert!(loss < 0.3, "{loss}");
        assert_eq!(smoothed_loss(0., 80.), 30.);
    }
}

/// One audio block's time.
const BLOCK: Duration = Duration::from_millis(5);
/// The most blocks one late tick catches up; further behind, it starts over.
const CATCH_UP: u32 = 8;

/// Keeps audio at real time whatever the timer does. A tick may come late:
/// Windows wakes threads on a 15.6 ms clock unless asked for better, so a
/// 5 ms timer fires about every third block. Each tick runs every block
/// that is due, so playback gets 200 blocks a second, not a third of them.
struct Pacer {
    next: Option<Instant>,
}
impl Pacer {
    fn new() -> Self {
        Self { next: None }
    }
    /// How many blocks are due at `now`: none for an early tick, several for
    /// a late one. A long stall (media paused, the machine slept, the thread
    /// starved) starts over with one block rather than rushing out a backlog
    /// no one will hear in time.
    fn due(&mut self, now: Instant) -> u32 {
        let next = self.next.get_or_insert(now);
        if now.saturating_duration_since(*next) >= BLOCK * CATCH_UP {
            *next = now + BLOCK;
            return 1;
        }
        let mut count = 0;
        while *next <= now {
            *next += BLOCK;
            count += 1;
        }
        count
    }
}

#[cfg(test)]
mod pacer_tests {
    use super::*;

    #[test]
    fn a_timer_on_the_windows_clock_still_gets_every_block() {
        let start = Instant::now();
        let mut pacer = Pacer::new();
        // Ticks every 15.625 ms through one second: every 5 ms block up to
        // the last tick runs (201, from 0 ms to 1000 ms), not one a tick (65).
        let blocks: u32 = (0..=64)
            .map(|i| pacer.due(start + Duration::from_micros(15_625 * i)))
            .sum();
        assert_eq!(blocks, 201);
    }

    #[test]
    fn an_on_time_timer_gets_one_block_a_tick_and_an_early_one_none() {
        let start = Instant::now();
        let mut pacer = Pacer::new();
        assert_eq!(pacer.due(start), 1);
        assert_eq!(pacer.due(start + Duration::from_millis(5)), 1);
        assert_eq!(pacer.due(start + Duration::from_micros(9_900)), 0);
        assert_eq!(pacer.due(start + Duration::from_millis(15)), 2);
    }

    #[test]
    fn a_long_stall_starts_over_instead_of_rushing_a_backlog() {
        let start = Instant::now();
        let mut pacer = Pacer::new();
        pacer.due(start);
        assert_eq!(pacer.due(start + Duration::from_secs(2)), 1);
        assert_eq!(
            pacer.due(start + Duration::from_secs(2) + Duration::from_millis(5)),
            1
        );
    }
}

/// AEC3's graph owns thread-local packet buffers. Keep it and all codecs
/// on a dedicated worker, away from device callbacks and the QUIC driver.
pub async fn run(
    connection: Connection,
    mut rx: mpsc::Receiver<Input>,
    mut capture: mpsc::Receiver<crate::share::Capture>,
    queue: mpsc::Sender<Input>,
    control: mpsc::Sender<String>,
    emit: impl Fn(Value) + Send + 'static,
) -> Result<()> {
    let (done, completed) = tokio::sync::oneshot::channel();
    let (cancel, mut cancelled) = tokio::sync::oneshot::channel::<()>();
    let runtime = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name("invid-voice".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            // Ask Windows to wake this process on time while it handles voice.
            #[cfg(devices)]
            let _resolution = invid_devices::TimerResolution::new();
            #[cfg(devices)]
            let _priority = invid_devices::AudioPriority::new(false);
            #[cfg(devices)]
            let granted = (_resolution.active(), _priority.active());
            let work = async move {
                let mut state = State::default();
                #[cfg(devices)]
                {
                    state.timer_1ms = Some(granted.0);
                    state.audio_priority = Some(granted.1);
                }
                let mut pacer = Pacer::new();
                // Test builds only: another tick period (INVID_TEST_TICK_US) and
                // one block a tick (INVID_TEST_ONE_BLOCK), to compare timer behaviour.
                #[cfg(feature = "testing")]
                let (period, one_block) = (
                    std::env::var("INVID_TEST_TICK_US").ok().and_then(|v| v.parse().ok()).map_or(BLOCK, Duration::from_micros),
                    std::env::var_os("INVID_TEST_ONE_BLOCK").is_some(),
                );
                #[cfg(not(feature = "testing"))]
                let (period, one_block) = (BLOCK, false);
                let mut timer = tokio::time::interval(period);
                let mut stats = tokio::time::interval(Duration::from_secs(1));
                stats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        // Drain revocations before capture, and service audio before video.
                        biased;
                        _ = &mut cancelled => return Ok(()),
                        command = rx.recv() => {
                            match command.ok_or("session ended")? {
                                #[cfg(feature = "testing")]
                                Input::TestCapture(block) => {
                                    if state.secured() && let Some((audio, _)) = state.sending() {
                                        audio.mic.capture(block, &connection, || true)?;
                                    }
                                }
                                command => state.command(command, &queue, &control, &emit)?,
                            }
                        }
                        _ = stats.tick(), if state.secured() => {
                            state.stats(&connection, &emit);
                            state.flush(&control);
                            state.processing_us=0;
                            state.late_ticks=0;
                            state.most_blocks=0;
                            if state.retry_at.iter().flatten().any(|t|Instant::now()>=*t){
                                let _ = state.configure(&queue);
                            }
                        },
                        _ = timer.tick(), if state.secured() => {
                            let start=Instant::now();
                            let due = if one_block { 1 } else { pacer.due(start) };
                            if due > 1 {
                                state.late_ticks += 1;
                            }
                            state.most_blocks = state.most_blocks.max(due);
                            for _ in 0..due {
                                state.tick(&connection,&emit)?;
                            }
                            if state.whispers.due(Instant::now()) {
                                let _ = state.configure(&queue);
                            }
                            state.flush(&control);
                            state.processing_us=state.processing_us.max(start.elapsed().as_micros());
                        },
                        Some(frame) = capture.recv() => {
                            if frame.channel == state.channel && state.secured()
                                && let Some((audio, _)) = state.sending() {
                                audio.shares.send(frame, &connection)?;
                            }
                        }
                        data = connection.read_datagram() => state.receive(&data?, &emit),
                    }
                }
            };
            let _ = done.send(runtime.block_on(work));
        })?;
    let result = completed.await?;
    drop(cancel);
    result
}

impl State {
    fn command(
        &mut self,
        command: Input,
        queue: &mpsc::Sender<Input>,
        control: &mpsc::Sender<String>,
        emit: &impl Fn(Value),
    ) -> Result<()> {
        let active = self.secured();
        match command {
            #[cfg(devices)]
            Input::Surface(user, rect) => {
                if let Some((audio, _)) = self.sending() {
                    audio.shares.display(user, rect)
                }
                return Ok(());
            }
            Input::DevicesChanged => {
                self.retries = [0; 2];
                self.retry_at = [None; 2];
            }
            Input::Meter(slot) => {
                self.meter = slot;
                return Ok(());
            }
            Input::Record(tap) => {
                self.recording = tap;
                return Ok(());
            }
            Input::Whisper(order) => {
                let release = self.config.as_ref().map_or(0, |c| c.ptt_release_ms);
                let release = Duration::from_millis(release.min(1000).into());
                // One that can't be used is as one never given.
                let _ = self.whispers.order(order, release, Instant::now());
            }
            Input::Local(record) => match serde_json::from_str(&record) {
                Ok(frame) => self.apply(frame, true, control, emit),
                Err(_) => return Ok(()),
            },
            Input::Server(record) => {
                let stats = matches!(
                    record["event"].as_str(),
                    Some("transport.stats" | "share.keyframe" | "share.reports")
                );
                self.apply(record, false, control, emit);
                if stats {
                    return Ok(());
                }
            }
            #[cfg(feature = "testing")]
            Input::TestCapture(_) => return Ok(()),
            Input::Failed(input, serial) => {
                if self.serial[input as usize] != serial {
                    return Ok(());
                }
                let target = match (&mut self.audio, &mut self.previous) {
                    (Some(audio), _) => Some(audio),
                    (None, Some(previous)) => Some(&mut previous.audio),
                    _ => None,
                };
                if let Some(audio) = target {
                    let attempts = &mut self.retries[input as usize];
                    *attempts = attempts.saturating_add(1);
                    if input {
                        if *attempts > 3
                            && let Some(config) = &mut self.config
                        {
                            config.muted = true;
                        }
                        audio.mic.authorise(Permission::default())?;
                        #[cfg(devices)]
                        {
                            audio.input = None;
                        }
                    } else {
                        #[cfg(devices)]
                        {
                            audio.output = None;
                        }
                    }
                    if *attempts <= 3 {
                        self.retry_at[input as usize] =
                            Some(Instant::now() + Duration::from_millis(500 << (*attempts - 1)));
                    }
                    if *attempts > 3 {
                        emit(
                            json!({"event":"native.failure","channelId":self.channel,"input":input}),
                        );
                    }
                }
                return Ok(());
            }
        }
        // A device or settings error leaves the microphone closed; it must
        // not end the connection.
        let _ = self.configure(queue);
        if self.secured() != active {
            emit(json!({"event":"native.secured","channelId":self.channel,"active":!active}));
        }
        Ok(())
    }

    fn stats(&mut self, connection: &Connection, emit: &impl Fn(Value)) {
        let audio = match (&mut self.audio, &mut self.previous) {
            (Some(audio), _) => audio,
            (None, Some(previous)) => &mut previous.audio,
            _ => return,
        };
        let totals = connection.stats();
        let current = (totals.path.sent_packets, totals.path.lost_packets);
        let sent = current.0.saturating_sub(self.uplink.0);
        let lost = current.1.saturating_sub(self.uplink.1);
        self.uplink = current;
        let backlog = crate::share::queued(connection.datagram_send_buffer_space())
            > crate::share::VIDEO_QUEUE / 2;
        audio.shares.adapt(sent, lost, backlog);
        // Voice loss is the path's packet loss. QUIC detects loss per packet
        // and quinn does not record what a lost packet carried, so it can't
        // be split by kind; on one path every packet meets the same loss.
        // Path MTU probes are left out: they count as sent, never as lost.
        let probes = totals.path.sent_plpmtud_probes;
        let sent = sent.saturating_sub(probes.saturating_sub(self.probes));
        self.probes = probes;
        let measured = (sent >= 20).then(|| lost as f64 * 100. / sent as f64);
        // Test builds only: an uplink loss to act on (INVID_TEST_UPLINK_LOSS,
        // percent). A relay that drops datagrams on purpose (its loss rig)
        // drops them after QUIC delivered them, so the sender never sees it.
        #[cfg(feature = "testing")]
        let measured = std::env::var("INVID_TEST_UPLINK_LOSS")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .or(measured);
        let listeners = self.listeners.loss(Instant::now());
        if let Some(measured) = measured {
            self.loss = smoothed_loss(self.loss, measured);
            // FEC and RED cover what listeners lose too; only own loss
            // and backlog lower the bitrate (Protection::second).
            let fec = crate::protection::fec_loss(self.loss, listeners);
            audio.mic.loss(fec.round() as i32);
            audio.shares.loss(fec.round() as i32);
            self.protection.second(self.loss, listeners, backlog);
            let _ = audio
                .mic
                .protect(self.protection.bitrate(), self.protection.red_budget());
        }
        #[cfg(devices)]
        for (i, stream) in [audio.output.as_ref(), audio.input.as_ref()]
            .into_iter()
            .enumerate()
        {
            if stream.is_some_and(|s| s.stable()) {
                self.retries[i] = 0;
            }
        }
        let bitrate = audio.bitrate;
        let mut counters = json!({
            "bytesSent":totals.udp_tx.bytes,"bytesReceived":totals.udp_rx.bytes,
            "packetsSent":current.0,"lostSent":current.1,
            "packetsReceived":self.downlink.0,"lostReceived":self.downlink.1,
            "audioMode":self.channel_audio,
            "voiceBitrate":if audio.mic.activity().open {audio.mic.bitrate()}else{0},
            // The media connection's smoothed round trip, for Watch
            // together's clock and the voice bar's connection notice.
            "rttMs":totals.path.rtt.as_millis() as u64
        });
        // Developer statistics (or any debug build): local only, never sent on.
        if cfg!(debug_assertions) || self.config.as_ref().is_some_and(|c| c.debug) {
            let mixed = audio.mixer.diagnostics();
            let (target, held) = (mixed.target_ms, mixed.held_ms);
            counters["diagnostics"] = json!({"maxAudioTickUs":self.processing_us,"jitterTargetMs":target,
                "concealmentRequests":mixed.concealed,"latePackets":mixed.late,"rttMs":totals.path.rtt.as_millis(),
                "lateTicks":self.late_ticks,"mostBlocksPerTick":self.most_blocks,
                "fecLossPercent":(self.loss * 10.).round() / 10.,"frameMs":audio.mic.frame_ms(),
                "audioMode":self.channel_audio,
                "timer1ms":self.timer_1ms,"audioPriority":self.audio_priority,
                "playoutQueueMs":held,"bitrate":bitrate,"stereo":audio.mic.stereo(),
                // Opus pauses in silence at this packet length only, and
                // carries in-band FEC only there: 5 ms packets are CELT.
                "dtx":audio.mic.frame_ms() == 10,"inbandFec":audio.mic.frame_ms() == 10,
                // Protection on a bad uplink: what is encoded now, the step
                // down from the grant (0 to 2), whether datagrams carry the
                // previous frame, and lost frames heard again from FEC or RED.
                "encodeBitrate":audio.mic.bitrate(),"bitrateStep":self.protection.step(),
                "red":audio.mic.red(),"fecRecoveries":mixed.fec_recovered,
                "redRecoveries":mixed.red_recovered,
                "listenerLossPercent":(listeners * 10.).round() / 10.});
            #[cfg(devices)]
            for (name, stream) in [
                ("output", audio.output.as_ref()),
                ("input", audio.input.as_ref()),
            ] {
                if let Some(f) = stream.map(|s| s.figures()) {
                    for (part, ms) in [
                        ("Buffer", f.buffer),
                        ("Period", f.period),
                        ("Queue", f.queued),
                    ] {
                        counters["diagnostics"][format!("{name}{part}Ms")] = json!(ms);
                    }
                }
            }
        }
        // The share's quality ladder, and how watched shares arrive.
        counters["share"] = audio.shares.second(
            totals.path.rtt,
            crate::share::queued(connection.datagram_send_buffer_space()),
        );
        emit(json!({"event":"native.stats","channelId":self.channel,"counters":counters}));
    }

    /// Sends what the shares have for the server: keyframe requests for
    /// stalled viewers, and once a second receiver reports. Only on a
    /// server with `share.feedback`.
    fn flush(&mut self, control: &mpsc::Sender<String>) {
        let feedback = self.config.as_ref().is_some_and(|c| c.share_feedback);
        let viewers_ask = (self.config.as_ref()).is_some_and(|c| c.share_keyframe_peers);
        let requests = match self.sending() {
            Some((audio, _)) => {
                audio.shares.feedback = feedback;
                audio.shares.viewers_ask = viewers_ask;
                audio.shares.poll(Instant::now());
                audio.shares.take_requests()
            }
            None => return,
        };
        for request in requests {
            let _ = self.request(control, request);
        }
    }

    fn receive(&mut self, packet: &[u8], emit: &impl Fn(Value)) {
        if !self.secured() {
            return;
        }
        let now = Instant::now();
        if packet.first() == Some(&crate::media::WHISPER) {
            return self.whispers.receive(packet, now);
        }
        let channel = &self.channel;
        let notify = |mut event: Value| {
            event["channelId"] = json!(channel);
            emit(event)
        };
        // Both generations use epoch 1 and the same sender IDs, so a frame
        // goes to whichever generation's keys authenticate it: the current
        // one first, then the previous. Authentication failures do not
        // touch replay state, and each generation has its own playout, so a
        // frame is never played twice.
        let take = |audio: &mut Audio| -> bool {
            // A missing fragment or authentication failure drops only this frame.
            if packet.first() == Some(&3) {
                audio.shares.receive(packet, now, &notify).is_ok()
            } else {
                audio.mixer.receive(packet, now).is_ok()
            }
        };
        let current = self.audio.as_mut().is_some_and(|audio| take(audio));
        #[allow(unused_variables)]
        let late = !current && self.previous.as_mut().is_some_and(|p| take(&mut p.audio));
        // Test builds only: each authenticated speech frame, for gap checks.
        #[cfg(feature = "testing")]
        if (current || late) && packet.first() == Some(&1) {
            let sender = u64::from_be_bytes(packet[8..16].try_into().unwrap_or_default());
            let room = if current {
                self.room.as_ref()
            } else {
                self.previous.as_ref().map(|p| &p.room)
            };
            if let Some(user) = room.and_then(|room| room.peers.get(&sender)) {
                let at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                emit(json!({"event":"native.test.frame","user":user,"previous":late,"at":at}));
            }
        }
    }
}

/// The worker's ends of a connection's queues. The WebView side keeps the
/// matching senders: `local` for local records, `control` and `text` for
/// requests on the two reliable streams, and capture frames for sharing.
pub struct Queues {
    pub local: mpsc::Sender<Input>,
    pub local_rx: mpsc::Receiver<Input>,
    pub capture_rx: mpsc::Receiver<crate::share::Capture>,
    pub control: mpsc::Sender<String>,
    pub control_rx: mpsc::Receiver<String>,
    pub text_rx: mpsc::Receiver<String>,
}

/// One protocol 2 connection: the QUIC transport, both reliable streams and
/// the voice worker. `events` gets every server record for the WebView and
/// the worker's own `native.*` events; an error from it ends the connection.
/// Ends when the connection fails, or once the server has finished both
/// streams (a kick or ban) and every record before the finish was delivered.
pub async fn connect(
    addr: std::net::SocketAddr,
    host: &str,
    verifier: std::sync::Arc<dyn rustls::client::danger::ServerCertVerifier>,
    ticket: zeroize::Zeroizing<String>,
    queues: Queues,
    events: impl Fn(String) -> Result<()> + Clone + Send + Sync + 'static,
) -> Result<()> {
    let mut link = crate::transport::Transport::open(addr, host, verifier, ticket).await?;
    attach(&mut link, queues, events).await
}

/// As `connect`, on a transport that is already open: one whose owner has
/// read the server's hello and registered its device on the control stream.
/// Records the server sent before this was called are the caller's to keep.
pub async fn attach(
    link: &mut crate::transport::Transport,
    queues: Queues,
    events: impl Fn(String) -> Result<()> + Clone + Send + Sync + 'static,
) -> Result<()> {
    let Queues {
        local,
        local_rx,
        capture_rx,
        control,
        control_rx,
        text_rx,
    } = queues;
    let forward = events.clone();
    let receive = |data: String| -> Result<()> {
        let value: Value = serde_json::from_str(&data)?;
        let event = value["event"].as_str().unwrap_or("");
        if event.starts_with("native.") {
            return Err("reserved event".into());
        }
        // A refused group request fails only that generation; the server
        // retries with a fresh roster.
        if value["re"] == "native" {
            return Ok(());
        }
        // Feedback on this device's share is the worker's alone.
        if matches!(event, "share.keyframe" | "share.reports") {
            if let Err(mpsc::error::TrySendError::Closed(_)) = local.try_send(Input::Server(value))
            {
                return Err("voice worker stopped".into());
            }
            return Ok(());
        }
        if matches!(
            event,
            "transport.stats" | "voice.roster" | "voice.grant" | "voice.welcome" | "voice.packages"
        ) {
            // A stalled worker misses this record; the server's stage
            // timeout then retries the group.
            if let Err(mpsc::error::TrySendError::Closed(_)) = local.try_send(Input::Server(value))
            {
                return Err("voice worker stopped".into());
            }
        }
        forward(data)
    };
    let activity = events.clone();
    let voice = run(
        link.connection.clone(),
        local_rx,
        capture_rx,
        local.clone(),
        control,
        move |value| {
            let _ = activity(value.to_string());
        },
    );
    // A stream the server finished ends on its own; the other may still be
    // delivering, such as the reason for a kick.
    let streams = async {
        tokio::try_join!(
            crate::transport::Transport::records(
                &mut link.send,
                &mut link.recv,
                control_rx,
                &receive
            ),
            crate::transport::Transport::records(
                &mut link.text_send,
                &mut link.text_recv,
                text_rx,
                &receive
            ),
        )
        .map(|_| ())
    };
    tokio::pin!(streams);
    tokio::select! {
        result = voice => {
            // The voice worker ends as soon as the connection closes, which
            // can be before the streams have handed over records already
            // received: "left", or a kick's reason. Let them finish (QUIC
            // still yields buffered data), and take their outcome if they do.
            match tokio::time::timeout(Duration::from_millis(500), &mut streams).await {
                Ok(streams) => streams,
                Err(_) => result,
            }
        }
        result = &mut streams => result,
    }
}
