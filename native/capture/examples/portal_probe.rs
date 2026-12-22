//! Run with scripts/smoke-linux-share.sh in a private headless Sway session,
//! or scripts/smoke-kde-wayland.sh in a private headless KWin session.
//! Require two different pictures from the compositor, through the real portal.
#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() {
    use invid_capture::feed::{VIDEO_HEADER, feed, video_header};
    use std::{
        env,
        process::{Child, Command},
        time::Duration,
    };

    assert_eq!(env::var("SMOKE_IN_SESSION").as_deref(), Ok("1"));
    let runtime = env::var("XDG_RUNTIME_DIR").unwrap();
    // Sway paints its own background; on KWin (no Plasma shell, so a black
    // desktop) a fullscreen terminal in the colour covers the screen.
    let sway = std::fs::read_dir(runtime)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("sway-ipc."))
        .map(|e| e.path());
    assert!(
        sway.is_some() || env::var("XDG_CURRENT_DESKTOP").as_deref() == Ok("KDE"),
        "private Sway or KWin session"
    );
    let mut cover: Option<Child> = None;
    let mut paint = |colour: &str| {
        if let Some(mut child) = cover.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        match &sway {
            Some(socket) => assert!(
                Command::new("swaymsg")
                    .arg("-s")
                    .arg(socket)
                    .args([
                        "output",
                        "HEADLESS-1",
                        "bg",
                        &format!("#{colour}"),
                        "solid_color"
                    ])
                    .status()
                    .unwrap()
                    .success()
            ),
            None => {
                cover = Some(
                    Command::new("foot")
                        .args([
                            "--fullscreen",
                            "-o",
                            &format!("colors.background={colour}"),
                            "-o",
                            "cursor.blink=no",
                            "sleep",
                            "60",
                        ])
                        .spawn()
                        .expect("foot, to cover the screen in a colour"),
                )
            }
        }
    };
    invid_capture::probe_portal().await;
    let (tx, _rx) = feed();
    let mut frames = tx.video.subscribe();
    let media = invid_capture::start(None, None, (640, 360), 15, tx)
        .await
        .unwrap()
        .expect("portal cancelled");
    let (w, h) = media.size;
    assert_eq!((w, h), (640, 360));
    let pixels = (w * h) as usize;
    for (colour, target) in [("ffffff", 235u8), ("000000", 16)] {
        paint(colour);
        let waited = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                frames.changed().await.expect("portal stream stopped");
                let frame = frames.borrow_and_update();
                let packet = frame.as_ref().unwrap();
                assert_eq!(&packet[..VIDEO_HEADER], &video_header(w, h));
                assert_eq!(packet.len(), VIDEO_HEADER + pixels * 3 / 2);
                let y = &packet[VIDEO_HEADER..VIDEO_HEADER + pixels];
                if y.iter().filter(|v| v.abs_diff(target) < 5).count() > pixels * 9 / 10 {
                    break;
                }
            }
        })
        .await;
        if waited.is_err() {
            for (label, value) in invid_capture::diagnostics::lines() {
                eprintln!("{label}: {value}");
            }
            panic!("did not receive the requested compositor colour #{colour}");
        }
    }
    drop(paint);
    if let Some(mut child) = cover.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    media.stop();
    for (label, value) in invid_capture::diagnostics::lines() {
        println!("{label}: {value}");
    }
    println!("Portal delivered white and black 640x360 I420 frames.");
}

#[cfg(not(target_os = "linux"))]
fn main() {}
