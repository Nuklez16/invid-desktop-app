//! What this app tells a voice server it is: its version and the operating
//! system, for everyone there to see in Client info.
use crate::community::ServerInfo;
use serde_json::{Value, json};
use std::sync::OnceLock;

/// The server feature for the request, and the request itself.
const FEATURE: &str = "client.info";
/// The longest version and operating system a server takes, in characters.
pub(crate) const VERSION_MAX: usize = 32;
pub(crate) const OS_MAX: usize = 64;

/// The app's version and operating system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Client {
    version: String,
    os: String,
}

static CLIENT: OnceLock<Client> = OnceLock::new();

/// Say what this app is, once at startup. Servers are told nothing until
/// then, nor when either is empty.
pub fn introduce(version: &str, os: &str) {
    if let Some(client) = Client::new(version, os) {
        let _ = CLIENT.set(client);
    }
}

/// What [`introduce`] said.
pub(crate) fn client() -> Option<&'static Client> {
    CLIENT.get()
}

impl Client {
    pub(crate) fn new(version: &str, os: &str) -> Option<Self> {
        Some(Self {
            version: field(&json!(version), VERSION_MAX)?,
            os: field(&json!(os), OS_MAX)?,
        })
    }

    /// The version, then the operating system.
    pub(crate) fn described(&self) -> (&str, &str) {
        (&self.version, &self.os)
    }

    /// The request for a server that takes it.
    pub(crate) fn record(&self, server: &ServerInfo) -> Option<Value> {
        (server.has(FEATURE)).then(|| json!({"op":FEATURE,"version":self.version,"os":self.os}))
    }
}

/// A version or operating system fit to show, or None when there is none.
pub(crate) fn field(value: &Value, max: usize) -> Option<String> {
    let text = crate::community::display(value, max).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_server_that_lists_the_feature_is_told() {
        let client = Client::new("1.12.0", "Ubuntu 24.04").unwrap();
        let mut server = ServerInfo::default();
        assert_eq!(client.record(&server), None);
        server.features = vec!["client.caps".into()];
        assert_eq!(client.record(&server), None);
        server.features.push("client.info".into());
        assert_eq!(
            client.record(&server),
            Some(json!({"op":"client.info","version":"1.12.0","os":"Ubuntu 24.04"}))
        );
    }

    #[test]
    fn both_are_cut_to_what_servers_take() {
        let client = Client::new(&"1".repeat(40), &"é".repeat(70)).unwrap();
        assert_eq!(client.version.chars().count(), 32);
        assert_eq!(client.os, "é".repeat(64));
        assert_eq!(Client::new("", "Linux"), None);
        assert_eq!(Client::new("1.0", " \n"), None);
    }
}
