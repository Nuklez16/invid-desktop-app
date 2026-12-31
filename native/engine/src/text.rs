//! Live MLS groups are disposable. The separately sealed archive does not
//! require replaying a previous epoch or saving an MLS sender ratchet.
use crate::{
    groups::{Result, Scope},
    identity::Protection,
    room::Room,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde_json::{Value, json};
use std::collections::HashMap;
use zeroize::Zeroizing;

pub struct Groups {
    rooms: HashMap<String, Room>,
    /// What this device's credential is sealed with.
    protection: Protection,
}
impl Groups {
    pub fn new(protection: Protection) -> Self {
        Self {
            rooms: HashMap::new(),
            protection,
        }
    }
    pub fn handle(&mut self, mut cmd: Value) -> Result<Value> {
        let channel: String = serde_json::from_value(cmd["channelId"].take())?;
        let op: String = serde_json::from_value(cmd["op"].take())?;
        if op == "expire" {
            if self
                .rooms
                .get(&channel)
                .is_some_and(|room| cmd["generation"] == room.generation)
            {
                self.rooms.remove(&channel);
            }
            return Ok(Value::Null);
        }
        let generation: String = serde_json::from_value(cmd["generation"].take())?;
        if op == "roster" {
            self.rooms.remove(&channel);
            if self.rooms.len() >= 32 {
                return Err("too many text groups".into());
            }
            let roster = serde_json::from_value(cmd["roster"].take())?;
            let secret = crate::identity::signing_seed(&self.protection, &cmd)?;
            let mut room = Room::new(
                Scope::Text,
                cmd["server"].as_str().ok_or("missing server")?,
                &channel,
                generation,
                roster,
                cmd["device"].as_str().ok_or("missing device")?,
                secret,
            )?;
            let package = room.package()?;
            let confirmation = if room.peers.is_empty() {
                Some(room.solo()?)
            } else {
                None
            };
            self.rooms.insert(channel, room);
            return Ok(json!({"package":package,"confirmation":confirmation}));
        }
        let room = self
            .rooms
            .get_mut(&channel)
            .filter(|r| r.generation == generation)
            .ok_or("expired text group")?;
        match op.as_str() {
            "packages" => {
                let packages: Vec<String> = serde_json::from_value(cmd["packages"].take())?;
                match room.welcome(&packages) {
                    Ok((welcome, confirmation)) => {
                        Ok(json!({"welcome":welcome,"confirmation":confirmation}))
                    }
                    // Packages are checked one by one: name the device whose
                    // package failed, for `text.reject`, so the server leaves
                    // that reader out of the retry instead of the whole
                    // channel's text failing on one bad device.
                    Err(error) => match error.downcast_ref::<crate::room::Rejected>() {
                        Some(rejected) => Ok(json!({"rejected":rejected.0})),
                        None => Err(error),
                    },
                }
            }
            "welcome" => Ok(
                json!({"confirmation":room.accept(cmd["welcome"].as_str().ok_or("missing welcome")?)?}),
            ),
            "seal" => {
                let (group, device) = room.keys()?;
                let body = Zeroizing::new(serde_json::from_value::<String>(cmd["body"].take())?);
                if body.len() > 32768 {
                    return Err("text too large".into());
                }
                let payload = Zeroizing::new(serde_json::to_vec(&(&cmd["epoch"], body.as_str()))?);
                Ok(json!({"mls":B64.encode(group.send(device,&payload)?)}))
            }
            "open" => {
                let packet = B64.decode(cmd["mls"].as_str().ok_or("missing message")?)?;
                let (sender, plaintext) = room.open(&packet)?;
                let plaintext = Zeroizing::new(plaintext);
                let (epoch, body): (u64, &str) = serde_json::from_slice(&plaintext)?;
                if cmd["device"] != sender || cmd["epoch"] != epoch {
                    return Err("wrong sender or archive epoch".into());
                }
                Ok(json!({"body":body}))
            }
            _ => Err("unknown text command".into()),
        }
    }
}
