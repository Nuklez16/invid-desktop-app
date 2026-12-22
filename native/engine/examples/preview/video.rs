//! Linux test source and presenter. Synthetic I420 crosses the real encoder,
//! SFrame, QUIC and decoder before the preview receives any image.
use base64::{Engine, engine::general_purpose::STANDARD};
use invid_engine::{
    groups::Result,
    share::Capture,
    video::{self, Presenter, Surface},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::AtomicBool,
    },
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle};

#[derive(Default)]
struct Tiles(Mutex<HashMap<u64, Surface>>);
impl Presenter for Tiles {
    fn place(&self, id: u64, rect: Surface) {
        self.0.lock().unwrap().insert(id, rect);
    }
    fn close(&self, id: u64) {
        self.0.lock().unwrap().remove(&id);
    }
    fn show(&self, id: u64, width: u32, height: u32, mut pixels: Vec<u8>) {
        if let Some(rect) = self.0.lock().unwrap().get(&id).copied() {
            for p in pixels.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            println!(
                "{}",
                json!({"tile":rect.parent,"width":width,"height":height,"pixels":STANDARD.encode(pixels)})
            );
        }
    }
}

pub fn surface(args: &Value) -> Result<Option<Surface>> {
    if args["rect"].is_null() {
        return Ok(None);
    }
    let [x, y, width, height]: [i32; 4] = serde_json::from_value(args["rect"].clone())?;
    Ok(Some(Surface {
        parent: args["user"].as_u64().ok_or("user")? as isize,
        x,
        y,
        width,
        height,
    }))
}

pub fn init() -> Result<()> {
    let codec = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/codec.so");
    if Sha256::digest(std::fs::read(&codec)?)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        != "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3"
    {
        return Err("OpenH264 checksum mismatch".into());
    }
    video::set_codec_library(codec);
    video::set_presenter(Arc::new(Tiles::default()));
    Ok(())
}

pub fn start(channel: String, tx: mpsc::Sender<Capture>) -> Result<JoinHandle<()>> {
    let life = Arc::new(AtomicBool::new(true));
    let active = Arc::downgrade(&life);
    let control = Arc::new(invid_engine::encoding::Control::default());
    let encoder = video::Encoder::start(10, 500000, control.clone(), move |frame| {
        let Ok(frame) = frame else { return false };
        let _ = tx.try_send(Capture {
            active: active.clone(),
            channel: channel.clone(),
            control: control.clone(),
            time: frame.timestamp,
            keyframe: frame.keyframe,
            video: true,
            data: frame.bytes,
        });
        !tx.is_closed()
    })?;
    Ok(tokio::spawn(async move {
        let _life = life;
        let mut timer = tokio::time::interval(Duration::from_millis(100));
        let mut tick = 0u32;
        loop {
            timer.tick().await;
            let mut bytes = vec![1];
            bytes.extend(320u32.to_le_bytes());
            bytes.extend(180u32.to_le_bytes());
            bytes.resize(9 + 320 * 180, 48 + (tick % 150) as u8);
            bytes.resize(9 + 320 * 180 * 3 / 2, 128);
            encoder.push(Arc::new(bytes), tick.wrapping_mul(9000));
            tick = tick.wrapping_add(1);
        }
    }))
}
