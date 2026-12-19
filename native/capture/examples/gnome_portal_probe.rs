//! An opt-in probe for a disposable GNOME guest. The real portal must grant access.
#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() {
    use invid_capture::feed::{VIDEO_HEADER, feed, video_header};
    use std::time::Duration;

    assert_eq!(std::env::var("INVID_GNOME_QA").as_deref(), Ok("1"));
    let (tx, _rx) = feed();
    let mut frames = tx.video.subscribe();
    println!("Requesting GNOME screen-sharing consent");
    let media = invid_capture::start(None, None, (640, 360), 15, tx)
        .await
        .expect("portal request failed")
        .expect("portal cancelled");
    let (width, height) = media.size;
    // The guest's 1280x800 display is 16:10. Capture fits within the
    // requested bounds without stretching it into a 16:9 picture.
    assert_eq!((width, height), (576, 360));
    let first = tokio::time::timeout(Duration::from_secs(30), async {
        frames.changed().await.expect("capture stopped");
        frames.borrow_and_update().as_ref().unwrap().clone()
    })
    .await
    .expect("no first frame");
    assert_eq!(&first[..VIDEO_HEADER], &video_header(width, height));
    assert_eq!(
        first.len(),
        VIDEO_HEADER + (width * height * 3 / 2) as usize
    );
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            frames.changed().await.expect("capture stopped");
            let frame = frames.borrow_and_update();
            if frame.as_ref().is_some_and(|f| f != &first) {
                break;
            }
        }
    })
    .await
    .expect("capture never changed");
    media.stop();
    println!("GNOME portal delivered changing 576x360 I420 frames and stopped cleanly");
}

#[cfg(not(target_os = "linux"))]
fn main() {}
