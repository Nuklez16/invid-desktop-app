//! Local settings loopback. There is no room, key or network sender here.
use crate::audio::{Duplex, Gate, Mode, Settings, Suppression};
use crate::groups::Result;
use invid_devices::Stream;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::Duration,
};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    input_id: String,
    output_id: String,
    output_volume: f32,
    echo_cancellation: bool,
    auto_gain_control: bool,
    noise_suppression: bool,
    sensitivity: i16,
    #[serde(default)]
    auto_sensitivity: bool,
    voice_release_ms: u16,
    ptt_release_ms: u16,
    transmit: String,
    held: bool,
    allowed: bool,
}

pub fn run(
    mut options: Options,
    rx: Receiver<Options>,
    meter: impl Fn(bool, bool, f32) -> bool,
) -> Result<()> {
    let failed = Arc::new(AtomicBool::new(false));
    let open = |id: &String, input| {
        let flag = failed.clone();
        Stream::start(id.clone(), input, move |_| {
            flag.store(true, Ordering::Release)
        })
    };
    let input = open(&options.input_id, true)?;
    let output = open(&options.output_id, false)?;
    let mut gate = Gate::default();
    let mut suppression = None;
    let mut duplex = None;
    let mut first: Option<[f32; 240]> = None;
    let mut capturing = false;
    let mut changed = true;
    let mut report = 0;
    while !failed.load(Ordering::Acquire) {
        if changed {
            let mode = match options.transmit.as_str() {
                "ptt" => Mode::PushToTalk,
                "voice" => Mode::Activation,
                "continuous" => Mode::Continuous,
                _ => return Err("Invalid monitor mode".into()),
            };
            gate.configure(Settings {
                mode,
                db: options.sensitivity,
                automatic: options.auto_sensitivity,
                release_ms: options.voice_release_ms,
                push_release_ms: options.ptt_release_ms,
            });
            gate.authorise(options.allowed, options.held);
            changed = false;
        }
        if gate.eligible() != capturing {
            capturing = gate.eligible();
            input.authorise(capturing);
            output.authorise(capturing);
            first = None;
            suppression = (capturing && options.noise_suppression).then(Suppression::default);
            duplex = if capturing && (options.echo_cancellation || options.auto_gain_control) {
                Some(Duplex::new(
                    options.echo_cancellation,
                    options.auto_gain_control,
                )?)
            } else {
                None
            };
            if !capturing && !meter(false, false, 0.) {
                return Ok(());
            }
        }
        if let Some((era, block)) = input.read() {
            if let Some(previous) = first.take() {
                let mut samples = [0.; 480];
                samples[..240].copy_from_slice(&previous);
                samples[240..].copy_from_slice(&block);
                if let Some(filter) = &mut duplex {
                    filter.capture(&mut samples)?
                }
                if let Some(filter) = &mut suppression {
                    filter.process(&mut samples)
                }
                gate.process(&mut samples);
                if !input.current(era) {
                    break;
                }
                for chunk in samples.chunks_exact(240) {
                    let audio: [f32; 240] = chunk.try_into()?;
                    let audio = audio.map(|sample| (sample * options.output_volume).clamp(-1., 1.));
                    if let Some(filter) = &mut duplex {
                        filter.render(audio)?
                    }
                    output.write(std::array::from_fn(|i| audio[i / 2]));
                }
                report += 1;
                if report == 4 {
                    report = 0;
                    if !meter(gate.activity.speaking, gate.activity.open, gate.rms()) {
                        return Ok(());
                    }
                }
            } else {
                first = Some(block)
            }
        }
        match rx.recv_timeout(Duration::from_millis(2)) {
            Ok(next) => {
                options = next;
                changed = true;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    Err("Device disconnected".into())
}
