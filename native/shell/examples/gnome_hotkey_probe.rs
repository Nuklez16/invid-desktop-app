//! Exercise the app's actual shortcut portal adapter in a disposable GNOME guest.
#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() {
    use invid_shell::screens::voice::portal::{self, Bound};
    use std::time::Duration;

    assert_eq!(std::env::var("INVID_GNOME_QA").as_deref(), Ok("1"));
    let (keep_alive, stopped) = futures_channel::oneshot::channel();
    let (mut pressed, mut released) = (false, false);
    println!("Requesting GNOME global shortcut consent");
    tokio::time::timeout(
        Duration::from_secs(90),
        portal::run(
            vec![("Control+Shift+F12".into(), "Invid QA shortcut".into())],
            stopped,
            |bound| match bound {
                Bound::Keys(keys) => {
                    assert_eq!(keys.len(), 1);
                    println!("Shortcut bound: {}", keys[0].1);
                }
                Bound::Unavailable => panic!("GNOME did not grant the shortcut"),
            },
            |name, down| {
                assert_eq!(name, "Control+Shift+F12");
                if down {
                    pressed = true;
                } else {
                    assert!(pressed, "release without press");
                    released = true;
                }
                !released
            },
        ),
    )
    .await
    .expect("shortcut consent or key event timed out");
    drop(keep_alive);
    assert!(pressed && released);
    println!("GNOME delivered background shortcut press and release");
}

#[cfg(not(target_os = "linux"))]
fn main() {}
