//! Encodes a share's frames and sends them, with its sound, into the voice
//! session: the same on Windows and Linux, whatever captured them.
use super::feed;
use super::session::Native;

pub async fn publish(tx: tokio::sync::mpsc::Sender<invid_engine::share::Capture>, options: Native, fps: u32, mut receivers: feed::Receivers) {
    use invid_engine::{share::Capture as Frame, video::Encoder};
    use std::{
        sync::{Arc, atomic::AtomicBool},
        time::{Duration, Instant},
    };
    let life = Arc::new(AtomicBool::new(true));
    // The engine's quality ladder and keyframe requests reach the encoder here.
    let control = Arc::new(invid_engine::encoding::Control::default());
    let video_control = control.clone();
    let active = Arc::downgrade(&life);
    let video = tx.clone();
    let channel = options.channel_id.clone();
    let (failed, mut failure) = tokio::sync::mpsc::channel(1);
    let Ok(encoder) = Encoder::start(fps, options.bitrate, control.clone(), move |result| {
        let Ok(frame) = result else {
            let _ = failed.try_send(());
            return false;
        };
        let _ = video.try_send(Frame {
            channel: channel.clone(),
            active: active.clone(),
            control: video_control.clone(),
            time: frame.timestamp,
            keyframe: frame.keyframe,
            video: true,
            data: frame.bytes,
        });
        !video.is_closed() && active.strong_count() > 0
    }) else {
        return;
    };
    let start = Instant::now();
    let mut repeat = tokio::time::interval(Duration::from_secs(1));
    let mut audio = true;
    let mut sound_clock: Option<u32> = None;
    loop {
        tokio::select! {
            _=tx.closed()=>break,
            _=failure.recv()=>break,
            _=receivers.ended.changed()=>break,
            changed=receivers.video.changed()=>{if changed.is_err(){break}}
            _=repeat.tick()=>{}
            data=receivers.audio.recv(),if audio=>{
                if let Some(bytes)=data.filter(|data|data.len()==6+960*4 && data[0]==feed::AUDIO){
                    // Stamp contiguous PCM by sample count. Callback arrival
                    // jitter must not look like gaps in the audio stream.
                    let now=(start.elapsed().as_micros()*48/1000) as u32;
                    let time=sound_clock.filter(|t|now.wrapping_sub(*t).cast_signed().unsigned_abs()<4800).unwrap_or(now);
                    sound_clock=Some(time.wrapping_add(480));
                    let _=tx.try_send(Frame{channel:options.channel_id.clone(),active:Arc::downgrade(&life),
                        control:control.clone(),time,keyframe:false,video:false,data:bytes[6..].to_vec()});
                }else{audio=false}
                continue
            }
        }
        if let Some(frame) = receivers.video.borrow_and_update().clone() {
            encoder.push(frame, (start.elapsed().as_micros() * 90 / 1000) as u32);
        }
    }
}
