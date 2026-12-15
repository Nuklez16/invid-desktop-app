//! Away status belongs to one connection, including its reconnect attempts.
use crate::{migration::NativeProfile, voice::Voice};
use std::{
    io::{self, Read, Write},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Here,
    Manual,
    Automatic,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub minutes: u16,
    pub mute: bool,
}
impl Preferences {
    fn parse(v: &serde_json::Value) -> Self {
        Self {
            minutes: v["autoAwayMinutes"].as_u64().unwrap_or(10).min(1440) as u16,
            mute: v["awayMutes"] == true,
        }
    }
    pub fn change(self, current: Status, idle: Duration) -> Option<Status> {
        let expired =
            self.minutes != 0 && idle >= Duration::from_secs(u64::from(self.minutes) * 60);
        match current {
            Status::Here if expired => Some(Status::Automatic),
            Status::Automatic if !expired => Some(Status::Here),
            _ => None,
        }
    }
}

const FILE: &str = "native-away-v1.json";
impl NativeProfile {
    pub fn away_preferences(&self) -> Preferences {
        let path = self.folder().join(FILE);
        let local = std::fs::File::open(path)
            .ok()
            .and_then(|f| serde_json::from_reader(f.take(1024)).ok());
        let value = local
            .or_else(|| {
                self.imported
                    .as_ref()?
                    .preferences
                    .get("invid.voice.prefs")
                    .and_then(|s| serde_json::from_str(s).ok())
            })
            .unwrap_or_default();
        Preferences::parse(&value)
    }
    pub fn save_away_preferences(&self, p: Preferences) -> io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(self.folder())?;
        serde_json::to_writer(
            &mut tmp,
            &serde_json::json!({"autoAwayMinutes":p.minutes,"awayMutes":p.mute}),
        )?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.folder().join(FILE))?;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Away {
    status: Status,
    before: Option<(bool, bool)>,
}
impl Away {
    pub fn restore(&self, v: &mut Voice) {
        v.away = self.status;
        if self.before.is_some() {
            v.muted = true;
            v.deafened = true;
        }
    }
    pub fn locked(&self) -> bool {
        self.before.is_some()
    }
    pub fn set(&mut self, v: &mut Voice, status: Status, mute: bool) {
        if status == Status::Here {
            if let Some(before) = self.before.take() {
                (v.muted, v.deafened) = before;
            }
        } else if self.status == Status::Here && mute {
            self.before = Some((v.muted, v.deafened));
        }
        self.status = status;
        self.restore(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_idle_never_undoes_manual_away() {
        let mut p = Preferences::parse(&serde_json::json!({"autoAwayMinutes":5,"awayMutes":true}));
        assert!(p.mute);
        assert_eq!(p.change(Status::Here, Duration::from_secs(299)), None);
        assert_eq!(
            p.change(Status::Here, Duration::from_secs(300)),
            Some(Status::Automatic)
        );
        assert_eq!(p.change(Status::Manual, Duration::ZERO), None);
        assert_eq!(
            p.change(Status::Automatic, Duration::ZERO),
            Some(Status::Here)
        );
        p.minutes = 0;
        assert_eq!(p.change(Status::Here, Duration::MAX), None);
    }
    #[test]
    fn temporary_mute_survives_reconnect_without_losing_personal_mute() {
        for prior in [(true, true), (true, false), (false, false)] {
            let mut state = Away::default();
            let mut v = Voice {
                muted: prior.0,
                deafened: prior.1,
                ..Voice::default()
            };
            state.set(&mut v, Status::Manual, true);
            assert!(v.muted && v.deafened && state.locked());
            let mut reconnected = Voice::default();
            state.restore(&mut reconnected);
            assert!(reconnected.muted && reconnected.deafened);
            state.set(&mut reconnected, Status::Here, false);
            assert_eq!((reconnected.muted, reconnected.deafened), prior);
        }
    }
}
