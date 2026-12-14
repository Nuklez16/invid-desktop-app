//! Integration fixture for the sibling server repository. All credentials
//! come from a disposable issuer over stdin. Never print a ticket or pass.
use invid_core::{Servers, session::Error};
use serde::Deserialize;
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
}

async fn run(mut fixture: Fixture) -> Result<(), Error> {
    let pass = Zeroizing::new(std::mem::take(&mut fixture.pass));
    let password = fixture.password.take().map(Zeroizing::new);
    let saved=serde_json::to_vec(&serde_json::json!([{
        "host":"127.0.0.1","name":"Test","port":fixture.port,"serverId":fixture.server,"pin":fixture.pin
    }])).unwrap();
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
