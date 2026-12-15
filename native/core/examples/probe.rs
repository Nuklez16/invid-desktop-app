//! Local compatibility test driver. Read synthetic bookmark JSON from stdin.
//! Avoid printing certificate material or identifiers on either path.
use invid_core::{Servers, discovery::Failure};
use std::io::{self, Read};
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut input = Vec::new();
    io::stdin().take(262145).read_to_end(&mut input).unwrap();
    let servers = Servers::read(&input, None).expect("invalid fixture");
    match servers.discover(0).await {
        Ok(status) => println!(
            "{} {} {}",
            status.online, status.max_users, status.password_required
        ),
        Err(Failure::Untrusted(_)) => println!("Untrusted"),
        Err(Failure::Changed(_)) => println!("Identity(ChangedCertificate)"),
        Err(error) => println!("{error:?}"),
    }
}
