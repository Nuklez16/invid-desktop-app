//! Engine.IO 4 and Socket.IO 5 packets as text WebSocket frames: what the
//! website's Socket.IO 4 server speaks (`transports: ['websocket']`). Only the
//! default namespace and text packets are used; binary packets are refused.

use serde_json::Value;

/// One frame from the server.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// Engine.IO open: the server's heartbeat, in milliseconds.
    Open {
        ping_interval: u64,
        ping_timeout: u64,
    },
    /// Engine.IO ping: answer with `PONG`.
    Ping,
    /// Engine.IO close.
    Close,
    /// Socket.IO connect accepted.
    Connected,
    /// Socket.IO connect refused, with the server's message.
    Refused(String),
    /// Socket.IO disconnect from the server.
    Disconnected,
    /// Socket.IO event: name and its first argument (`Null` when none).
    Event(String, Value),
    /// Socket.IO acknowledgement: id and its first argument.
    Ack(u64, Value),
    /// Anything else (noop, upgrade, binary): ignored.
    Other,
}

pub const PONG: &str = "3";

/// Connect to the default namespace with `auth`.
pub fn connect(auth: &Value) -> String {
    format!("40{auth}")
}

/// An event with one argument, asking for an acknowledgement when `ack`
/// is given.
pub fn event(name: &str, data: &Value, ack: Option<u64>) -> String {
    let body = Value::Array(vec![Value::String(name.to_owned()), data.clone()]);
    match ack {
        Some(id) => format!("42{id}{body}"),
        None => format!("42{body}"),
    }
}

pub fn parse(frame: &str) -> Incoming {
    let mut chars = frame.chars();
    match chars.next() {
        Some('0') => {
            let open: Value = serde_json::from_str(chars.as_str()).unwrap_or(Value::Null);
            match (open["pingInterval"].as_u64(), open["pingTimeout"].as_u64()) {
                (Some(ping_interval), Some(ping_timeout)) => Incoming::Open {
                    ping_interval,
                    ping_timeout,
                },
                _ => Incoming::Other,
            }
        }
        Some('1') => Incoming::Close,
        Some('2') => Incoming::Ping,
        Some('4') => packet(chars.as_str()),
        _ => Incoming::Other,
    }
}

/// A Socket.IO packet (the part after Engine.IO's `4`).
fn packet(text: &str) -> Incoming {
    let mut chars = text.chars();
    let kind = chars.next();
    let rest = chars.as_str();
    // Only the default namespace: another one starts with '/'.
    if rest.starts_with('/') {
        return Incoming::Other;
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let (id, body) = rest.split_at(digits);
    let id = id.parse::<u64>().ok();
    let body: Value = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_str(body) {
            Ok(value) => value,
            Err(_) => return Incoming::Other,
        }
    };
    match kind {
        Some('0') => Incoming::Connected,
        Some('1') => Incoming::Disconnected,
        Some('2') => match body {
            Value::Array(mut items) if items.first().is_some_and(Value::is_string) => {
                let data = if items.len() > 1 {
                    items.swap_remove(1)
                } else {
                    Value::Null
                };
                let name = items[0].as_str().unwrap_or_default().to_owned();
                Incoming::Event(name, data)
            }
            _ => Incoming::Other,
        },
        Some('3') => match (id, body) {
            (Some(id), Value::Array(mut items)) => {
                let data = if items.is_empty() {
                    Value::Null
                } else {
                    items.swap_remove(0)
                };
                Incoming::Ack(id, data)
            }
            _ => Incoming::Other,
        },
        Some('4') => Incoming::Refused(
            body["message"]
                .as_str()
                .unwrap_or("refused")
                .chars()
                .take(200)
                .collect(),
        ),
        _ => Incoming::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_handshake_heartbeat_and_connect_replies() {
        assert_eq!(
            parse(
                r#"0{"sid":"x","upgrades":[],"pingInterval":25000,"pingTimeout":20000,"maxPayload":1000000}"#
            ),
            Incoming::Open {
                ping_interval: 25000,
                ping_timeout: 20000
            }
        );
        assert_eq!(parse("2"), Incoming::Ping);
        assert_eq!(parse("1"), Incoming::Close);
        assert_eq!(parse(r#"40{"sid":"abc"}"#), Incoming::Connected);
        assert_eq!(
            parse(r#"44{"message":"Authentication required"}"#),
            Incoming::Refused("Authentication required".into())
        );
        assert_eq!(parse("41"), Incoming::Disconnected);
    }

    #[test]
    fn reads_events_and_acknowledgements_and_ignores_the_rest() {
        assert_eq!(
            parse(r#"42["dm:typing",{"conversationId":"c1","userId":7}]"#),
            Incoming::Event(
                "dm:typing".into(),
                json!({"conversationId":"c1","userId":7})
            )
        );
        assert_eq!(
            parse(r#"42["inbox:update"]"#),
            Incoming::Event("inbox:update".into(), Value::Null)
        );
        assert_eq!(
            parse(r#"4312[{"ok":true}]"#),
            Incoming::Ack(12, json!({"ok":true}))
        );
        // Another namespace, binary packets, broken JSON and noop.
        assert_eq!(parse(r#"42/admin,["x",1]"#), Incoming::Other);
        assert_eq!(
            parse(r#"451-["x",{"_placeholder":true,"num":0}]"#),
            Incoming::Other
        );
        assert_eq!(parse(r#"42["x","#), Incoming::Other);
        assert_eq!(parse("6"), Incoming::Other);
        assert_eq!(parse(""), Incoming::Other);
    }

    #[test]
    fn writes_connect_and_events() {
        assert_eq!(connect(&json!({"token":"t"})), r#"40{"token":"t"}"#);
        assert_eq!(
            event("dm:typing", &json!({"conversationId":"c1"}), None),
            r#"42["dm:typing",{"conversationId":"c1"}]"#
        );
        assert_eq!(
            event("dm:join", &json!({"conversationId":"c1"}), Some(3)),
            r#"423["dm:join",{"conversationId":"c1"}]"#
        );
    }
}
