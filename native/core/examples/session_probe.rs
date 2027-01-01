//! Integration fixture for the sibling server repository. All credentials
//! come from a disposable issuer over stdin. Never print a ticket or pass.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{Servers, migration::NativeProfile, session::Error};
use invid_engine::{handoff, identity};
use serde::Deserialize;
use serde_json::json;
use std::io::{self, Read};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Fixture {
    port: u16,
    pin: String,
    server: String,
    pass: String,
    password: Option<String>,
    account: u64,
    protected: Option<Vec<String>>,
    sidebar: Option<serde_json::Value>,
    #[serde(default)]
    observe: bool,
    #[serde(default)]
    secondary: bool,
}

fn assert_sidebar_value(
    actual: &serde_json::Value,
    expected: &serde_json::Value,
    key: &str,
    source: &str,
) {
    let normalize = |value: &serde_json::Value| {
        let mut value = value.clone();
        if key == "channels" {
            // Older servers and the legacy fixture omit the default voice
            // mode, and say nothing of passwords where there are none.
            for channel in value.as_array_mut().unwrap() {
                let channel = channel.as_object_mut().unwrap();
                channel.entry("audioMode").or_insert(json!("voice"));
                channel.entry("hasPassword").or_insert(json!(false));
            }
        }
        value
    };
    assert_eq!(normalize(actual), normalize(expected), "{source} {key}");
}

async fn run(mut fixture: Fixture) -> Result<(), Error> {
    let pass = Zeroizing::new(std::mem::take(&mut fixture.pass));
    let password = fixture.password.take().map(Zeroizing::new);
    let saved=serde_json::to_vec(&serde_json::json!([{
        "host":"127.0.0.1","name":"Test","port":fixture.port,"serverId":fixture.server,"pin":fixture.pin
    }])).unwrap();
    if let Some(more) = fixture.protected {
        let root = tempfile::tempdir().unwrap();
        let handoff_path = root.path().join(handoff::FILE);
        let id = B64.encode([if fixture.secondary { 8 } else { 7 }; 16]);
        let keys =
            identity::handle(json!({"op":"create","device":id})).map_err(|_| Error::Credential)?;
        let mut input = b"invid-e2ee-device-v1\n".to_vec();
        serde_json::to_writer(
            &mut input,
            &(
                1,
                7,
                &id,
                &keys["x25519"],
                &keys["mlkem"],
                &keys["ed25519"],
                1000,
            ),
        )
        .unwrap();
        let sig=identity::handle(json!({"op":"sign","device":id,"credential":keys["credential"],"data":B64.encode(input)})).map_err(|_|Error::Credential)?;
        let device = json!({"credential":keys["credential"],"bundle":{"v":1,"userId":7,"deviceId":id,"x25519":keys["x25519"],
            "mlkem":keys["mlkem"],"ed25519":keys["ed25519"],"createdAt":1000,"sig":sig}});
        let mut bytes=Zeroizing::new(serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{"invid.voice.servers":String::from_utf8(saved).unwrap()},
            "records":[{"store":"devices","slot":format!("127.0.0.1:{}\0{}",fixture.port,7),"data":B64.encode(device.to_string())}],"packs":[]})).unwrap());
        let sealed = handoff::seal(&mut bytes).map_err(|_| Error::Credential)?;
        std::fs::write(&handoff_path, sealed.as_slice()).unwrap();
        let last = more.len();
        for (index, token) in std::iter::once(pass)
            .chain(more.into_iter().map(Zeroizing::new))
            .enumerate()
        {
            let profile = NativeProfile::open(root.path()).map_err(|_| Error::Credential)?;
            if handoff_path.exists() {
                std::fs::remove_file(&handoff_path).unwrap();
            }
            let peer = profile
                .connect_imported(
                    0,
                    fixture.account,
                    password.as_ref().map(|p| p.as_str()),
                    |audience| {
                        std::future::ready(if audience == fixture.server {
                            Ok(token)
                        } else {
                            Err(Error::Identity)
                        })
                    },
                )
                .await
                // The server ends the connection of a device it won't take,
                // without a word. Its test calls that by the name it had
                // before it was told as a lost connection.
                .map_err(|error| match error {
                    Error::Transport => Error::Registration,
                    other => other,
                })?;
            if let Some(expected) = &fixture.sidebar {
                let rows = peer.sidebar()?;
                assert_eq!(
                    rows.len(),
                    expected["channels"].as_array().unwrap().len()
                        + expected["categories"].as_array().unwrap().len()
                );
                for (event, field, key) in [
                    ("channels", "channels", "channels"),
                    ("categories", "categories", "categories"),
                    ("permissions", "permissions", "channelPermissions"),
                ] {
                    let mut present = false;
                    // The staged greeting has an empty channel list for 1.0 clients.
                    // Require the full post-proof event in that case.
                    if let Some(value) = peer.hello.get(key)
                        && !(key == "channels" && value.as_array().is_some_and(Vec::is_empty))
                    {
                        assert_sidebar_value(value, &expected[key], key, "hello");
                        present = true;
                    }
                    for record in &peer.initial_events {
                        if record["event"] == event {
                            assert_sidebar_value(&record[field], &expected[key], key, "event");
                            present = true;
                        }
                    }
                    assert!(present, "missing {key}");
                }
            }
            use invid_core::session::Update;
            use std::time::Duration;
            let conn = peer.transport.connection.clone();
            let mut feed = peer.follow_channels();
            let Some(Update::Ready(mut state)) = feed.next().await else {
                return Err(Error::Invalid);
            };
            while state.members.is_empty() {
                let Some(Update::Ready(next)) =
                    tokio::time::timeout(Duration::from_secs(4), feed.next())
                        .await
                        .map_err(|_| Error::Timeout)?
                else {
                    return Err(Error::Invalid);
                };
                state = next;
            }
            assert_eq!(state.members.len(), 1);
            assert_eq!(state.members[0].id, 7);
            assert_eq!(
                state.members[0].devices,
                if fixture.secondary { 2 } else { 1 }
            );
            if fixture.observe && index == last {
                println!("Watching");
                // Other changes (connection quality) may come between.
                for count in [2, 1] {
                    loop {
                        let Some(Update::Ready(view)) =
                            tokio::time::timeout(Duration::from_secs(10), feed.next())
                                .await
                                .map_err(|_| Error::Timeout)?
                        else {
                            return Err(Error::Invalid);
                        };
                        assert_eq!(view.members.len(), 1);
                        assert_eq!(view.members[0].id, 7);
                        if view.members[0].devices == count {
                            break;
                        }
                    }
                }
                println!("Detached");
                let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let end = tokio::time::timeout_at(deadline, feed.next())
                        .await
                        .map_err(|_| Error::Timeout)?;
                    match end {
                        Some(Update::Ended(Error::Transport)) => break,
                        Some(Update::Ended(error)) => panic!("ended with {error:?}"),
                        Some(Update::Ready(view)) if view.members.len() == 1 => {}
                        Some(Update::Ready(view)) => panic!("still open: {:?}", view.voice),
                        _ => panic!("no end"),
                    }
                }
            }
            feed.disconnect().await?;
            tokio::time::timeout(Duration::from_secs(3), conn.closed())
                .await
                .map_err(|_| Error::Timeout)?;
        }
        return Ok(());
    }
    let servers = Servers::read(&saved, None).map_err(|_| Error::Invalid)?;
    let verified = servers.verify(0).await.map_err(Error::Discovery)?;
    let pending = verified
        .login(
            fixture.account,
            [7; 16],
            &pass,
            password.as_ref().map(|p| p.as_str()),
            None,
        )
        .await?;
    let connected = pending.open().await?;
    connected.transport.shutdown().await;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut data = Zeroizing::new(Vec::new());
    io::stdin().take(65537).read_to_end(&mut data).unwrap();
    match run(serde_json::from_slice(&data).expect("invalid fixture")).await {
        Ok(()) => println!("Hello"),
        Err(Error::Discovery(_)) => println!("Discovery"),
        Err(error) => println!("{error:?}"),
    }
}
