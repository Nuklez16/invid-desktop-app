//! Single owner of a connection's voice state. Never forward local commands
//! (including device credentials) to the server.
use crate::{
    audio::{FrameSize, Mode, Settings},
    groups::Result,
    room::Room,
    voice::{Microphone, Mixer, Permission},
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
    #[cfg(windows)]
    Surface(u64, Option<invid_devices::video::Surface>),
    Local(String),
    Server(Value),
    Failed(bool, u64),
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
    input_id: String,
    output_id: String,
}
struct Audio {
    shares: crate::share::Shares,
    mic: Microphone,
    mixer: Mixer,
    bitrate: u32,
    allowed: bool,
    local: bool,
    #[cfg(windows)]
    input: Option<invid_devices::Stream>,
    #[cfg(windows)]
    output: Option<invid_devices::Stream>,
}

#[derive(Default)]
struct State {
    generation: String,
    channel: String,
    room: Option<Room>,
    audio: Option<Audio>,
    config: Option<Config>,
    serial: u64,
    retries: [u8; 2],
    retry_at: [Option<Instant>; 2],
    processing_us: u128,
    uplink: (u64, u64),
    downlink: (u64, u64),
}

impl State {
    fn secured(&self) -> bool {
        self.audio.is_some()
            && self
                .config
                .as_ref()
                .is_some_and(|config| config.channel_id == self.channel)
    }
    fn clear(&mut self) {
        self.room = None;
        self.audio = None;
        self.generation.clear();
        self.retries = [0; 2];
        self.retry_at = [None; 2];
        self.serial = self.serial.wrapping_add(1);
    }
    /// Drops this generation's group and media after a group-stage error.
    /// The generation is kept, so its later records are ignored, and the
    /// connection stays open for the server's retry with a fresh roster.
    fn abandon(&mut self) {
        self.room = None;
        self.audio = None;
        self.retries = [0; 2];
        self.retry_at = [None; 2];
        self.serial = self.serial.wrapping_add(1);
    }
    /// Applies a record. Errors are never fatal to the connection: a voice
    /// group error abandons this generation's group and reports it, and any
    /// other bad record is ignored.
    fn apply(&mut self, frame: Value, local: bool, tx: &mpsc::Sender<String>, emit: &impl Fn(Value)) {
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
            "transport.stats" if !local => {
                if let (Some(sent), Some(lost)) = (frame["sent"].as_u64(), frame["lost"].as_u64()) {
                    self.downlink = (sent.saturating_sub(lost), lost);
                }
            }
            "local.leave" if local => {
                self.clear();
                self.config = None;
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
                        self.serial = self.serial.wrapping_add(1);
                        #[cfg(windows)]
                        if let Some(audio) = self.audio.as_mut() {
                            audio.mic.authorise(Permission::default())?;
                            audio.input = None;
                            audio.output = None;
                        }
                    }
                }
                self.config = Some(config);
            }
            "voice.roster" if !local => {
                self.clear();
                self.generation = serde_json::from_value(frame["generation"].take())?;
                self.channel = serde_json::from_value(frame["channelId"].take())?;
            }
            "local.roster"
                if local
                    && frame["generation"] == self.generation
                    && frame["channelId"] == self.channel
                    && self.room.is_none() =>
            {
                let secret = crate::identity::signing_seed(&frame)?;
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
                    return Ok(());
                }
                if frame["epoch"] != 1 {
                    if let Some(expired) = frame["expired"].as_str()
                        && expired != self.generation
                    {
                        return Ok(());
                    }
                    self.clear();
                    return Ok(());
                }
                let Some(room) = self.room.as_mut() else {
                    return Ok(());
                };
                if frame["sender"] != room.local {
                    return Err("wrong sender".into());
                }
                let bitrate = serde_json::from_value(frame["bitrate"].take())?;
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
                    self.audio = Some(Audio {
                        shares: crate::share::Shares::new(group, device, local, &members)?,
                        mic: Microphone::new(group, device, local, size, bitrate)?,
                        mixer: Mixer::new(group, device, &peers, size)?,
                        bitrate,
                        allowed: false,
                        local: false,
                        #[cfg(windows)]
                        input: None,
                        #[cfg(windows)]
                        output: None,
                    });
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
        let (Some(audio), Some(config), Some(room)) = (&mut self.audio, &self.config, &self.room)
        else {
            return Ok(());
        };
        let joined = config.channel_id == self.channel;
        let permission = Permission {
            joined,
            can_speak: audio.allowed && config.may_talk,
            server_muted: !audio.allowed,
            muted: config.muted,
            deafened: config.deafened,
            push_mute: config.push_muted,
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
            audio.bitrate,
        )?;
        for (&sender, &user) in &room.peers {
            let volume = if config.muted_users.contains(&user) {
                0.
            } else {
                config
                    .user_volume
                    .get(&user.to_string())
                    .copied()
                    .unwrap_or(1.)
            };
            audio.mixer.volume(sender, false, volume);
            audio.mixer.volume(
                sender,
                true,
                if config.quiet_all || config.quiet_shares.contains(&user) {
                    0.
                } else {
                    volume
                },
            );
        }
        let _capture = match audio.mic.authorise(permission) {
            Ok(capture) => capture,
            Err(_) => {
                audio.mic.authorise(Permission::default())?;
                queue.try_send(Input::Failed(true, self.serial))?;
                false
            }
        };
        #[cfg(windows)]
        {
            let serial = self.serial;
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
                    match invid_devices::Stream::start(id.clone(), input, move |_| {
                        let _ = notify.try_send(Input::Failed(input, serial));
                    }) {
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
        if !self.secured() {
            return Ok(());
        }
        let (Some(audio), Some(room), Some(config)) = (&mut self.audio, &self.room, &self.config)
        else {
            return Ok(());
        };
        #[cfg(windows)]
        if let Some(input) = &audio.input {
            for _ in 0..8 {
                let Some((era, block)) = input.read() else {
                    break;
                };
                if audio
                    .mic
                    .capture(block, connection, || input.current(era))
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
        let speaking = audio.mic.activity().speaking;
        if audio.local != speaking {
            audio.local = speaking;
            emit(
                json!({"event":"native.speech","local":true,"speaking":speaking,"channelId":self.channel}),
            );
        }
        let _pcm=audio.mixer.render(Instant::now(),config.output_volume,|sender,speaking|{
            emit(json!({"event":"native.speech","user":room.peers[&sender],"speaking":speaking,"channelId":self.channel}));
        });
        if audio
            .mic
            .render(std::array::from_fn(|i| {
                (_pcm[2 * i] + _pcm[2 * i + 1]) * 0.5
            }))
            .is_err()
        {
            #[cfg(windows)]
            if let Some(input) = &audio.input {
                input.authorise(false);
            }
            audio.mic.authorise(Permission::default())?;
            emit(json!({"event":"native.failure","channelId":self.channel,"input":true}));
        }
        #[cfg(windows)]
        if let Some(output) = &audio.output {
            output.write(_pcm)
        }
        Ok(())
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
            let work = async move {
                let mut state = State::default();
                let mut timer = tokio::time::interval(Duration::from_millis(5));
                let mut stats = tokio::time::interval(Duration::from_secs(1));
                stats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        // Drain revocations before capture, and service audio before video.
                        biased;
                        _ = &mut cancelled => return Ok(()),
                        command = rx.recv() => {
                            state.command(command.ok_or("session ended")?, &queue, &control, &emit)?;
                        }
                        _ = stats.tick(), if state.secured() => {
                            state.stats(&connection, &emit);
                            state.processing_us=0;
                            if state.retry_at.iter().flatten().any(|t|Instant::now()>=*t){
                                let _ = state.configure(&queue);
                            }
                        },
                        _ = timer.tick(), if state.secured() => {
                            let start=Instant::now();
                            state.tick(&connection,&emit)?;
                            state.processing_us=state.processing_us.max(start.elapsed().as_micros());
                        },
                        Some(frame) = capture.recv() => {
                            if frame.channel == state.channel && state.secured()
                                && let Some(audio) = state.audio.as_mut() {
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
            #[cfg(windows)]
            Input::Surface(user, rect) => {
                if let Some(audio) = self.audio.as_mut() {
                    audio.shares.display(user, rect)
                }
                return Ok(());
            }
            Input::Local(record) => match serde_json::from_str(&record) {
                Ok(frame) => self.apply(frame, true, control, emit),
                Err(_) => return Ok(()),
            },
            Input::Server(record) => {
                let stats = record["event"] == "transport.stats";
                self.apply(record, false, control, emit);
                if stats {
                    return Ok(());
                }
            }
            Input::Failed(input, serial) => {
                if self.serial != serial {
                    return Ok(());
                }
                if let Some(audio) = &mut self.audio {
                    let attempts = &mut self.retries[input as usize];
                    *attempts = attempts.saturating_add(1);
                    if input {
                        if *attempts > 3
                            && let Some(config) = &mut self.config
                        {
                            config.muted = true;
                        }
                        audio.mic.authorise(Permission::default())?;
                        #[cfg(windows)]
                        {
                            audio.input = None;
                        }
                    } else {
                        #[cfg(windows)]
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
        let Some(audio) = self.audio.as_mut() else {
            return;
        };
        let totals = connection.stats();
        let current = (totals.path.sent_packets, totals.path.lost_packets);
        let sent = current.0.saturating_sub(self.uplink.0);
        let lost = current.1.saturating_sub(self.uplink.1);
        self.uplink = current;
        audio.shares.adapt(
            sent,
            lost,
            connection.datagram_send_buffer_space() < 512 * 1024,
        );
        if sent >= 20 {
            audio
                .mic
                .loss((lost.saturating_mul(100) / sent).min(30) as i32);
        }
        #[cfg(windows)]
        for (i, stream) in [audio.output.as_ref(), audio.input.as_ref()]
            .into_iter()
            .enumerate()
        {
            if stream.is_some_and(|s| s.stable()) {
                self.retries[i] = 0;
            }
        }
        let mut counters = json!({
            "bytesSent":totals.udp_tx.bytes,"bytesReceived":totals.udp_rx.bytes,
            "packetsSent":current.0,"lostSent":current.1,
            "packetsReceived":self.downlink.0,"lostReceived":self.downlink.1,
            "voiceBitrate":if audio.mic.activity().open {audio.bitrate}else{0}
        });
        if cfg!(debug_assertions) {
            let (target, concealed) = audio.mixer.diagnostics();
            counters["diagnostics"] = json!({"maxAudioTickUs":self.processing_us,"jitterTargetMs":target,
                "concealmentRequests":concealed,"rttMs":totals.path.rtt.as_millis()});
        }
        emit(json!({"event":"native.stats","channelId":self.channel,"counters":counters}));
    }

    fn receive(&mut self, packet: &[u8], emit: &impl Fn(Value)) {
        if !self.secured() {
            return;
        }
        let Some(audio) = &mut self.audio else { return };
        // A missing fragment or authentication failure drops only this frame.
        if packet.first() == Some(&3) {
            let _ = audio.shares.receive(packet, Instant::now(), &|mut event| {
                event["channelId"] = json!(self.channel);
                emit(event)
            });
        } else {
            let _ = audio.mixer.receive(packet, Instant::now());
        }
    }
}
