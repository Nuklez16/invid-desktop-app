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
        let id = B64.encode([7; 16]);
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
                .await?;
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
                    if let Some(value) = peer.hello.get(key) {
                        assert_eq!(value, &expected[key], "hello {key}");
                        present = true;
                    }
                    for record in &peer.initial_events {
                        if record["event"] == event {
                            assert_eq!(record[field], expected[key], "event {event}");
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
            assert!(matches!(feed.next().await, Some(Update::Ready(_))));
            if fixture.observe && index == last {
                println!("Watching");
                let end = tokio::time::timeout(Duration::from_secs(10), feed.next())
                    .await
                    .map_err(|_| Error::Timeout)?;
                assert!(matches!(end, Some(Update::Ended(Error::Transport))));
            }
            drop(feed);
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
        )
        .await?;
    let connected = pending.open().await?;
    connected
        .transport
        .connection
        .close(0u32.into(), b"test complete");
    connected.transport.connection.closed().await;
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
