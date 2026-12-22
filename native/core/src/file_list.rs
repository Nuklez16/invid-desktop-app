//! The Files dialog's list, kept by core: it asks for the list when the
//! dialog opens, asks again when the server says a channel's files
//! changed (at most once a second), and puts each file's real name on it.
use crate::sidebar::{ChannelFile, ChannelFiles};
use std::{collections::HashMap, time::Duration};
use tokio::time::Instant;

/// The least time between two `files.list` requests for a channel.
pub const GAP: Duration = Duration::from_secs(1);

/// What the server stores for an encrypted upload instead of its name.
pub const SEALED_NAME: &str = "Encrypted file";

/// What the Files dialog shows: the list of one channel, or why there is none.
#[derive(Clone, Debug, PartialEq)]
pub struct FilesView {
    /// The channel the list belongs to.
    pub channel: String,
    /// Files with their display names; None until the first list arrives.
    pub files: Option<ChannelFiles>,
    pub error: Option<&'static str>,
}

/// A file's name as people see it: the opened record's name for an
/// encrypted file, "Encrypted file" when the record cannot be opened, and
/// the server's name for a legacy plain file.
pub fn display_name(file: &ChannelFile, names: &HashMap<String, String>) -> String {
    if file.meta.is_null() {
        return file.name.clone();
    }
    names
        .get(&file.id)
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .map_or_else(|| SEALED_NAME.to_owned(), str::to_owned)
}

/// Puts display names on a list.
pub fn named(mut list: ChannelFiles, names: &HashMap<String, String>) -> ChannelFiles {
    for file in &mut list.files {
        file.display = display_name(file, names);
    }
    list
}

/// A file name that is safe to offer a save dialog: no path separators or
/// control characters, never empty.
pub fn save_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim();
    if clean.is_empty() {
        "file".into()
    } else {
        clean.chars().take(200).collect()
    }
}

/// The channel whose Files dialog is open and the state of its requests.
#[derive(Debug)]
pub struct Watch {
    pub channel: String,
    /// The `files.list` request waiting for its answer.
    pub inflight: Option<u64>,
    last: Option<Instant>,
    /// When a request held back for the gap should go.
    due: Option<Instant>,
    /// Another change came while a request was out.
    dirty: bool,
    /// Counts requests, so an answer to an old one is dropped.
    pub seq: u64,
}

impl Watch {
    pub fn new(channel: String) -> Self {
        Self {
            channel,
            inflight: None,
            last: None,
            due: None,
            dirty: false,
            seq: 0,
        }
    }

    /// The server said this channel's files changed: whether to ask now.
    /// Otherwise the ask is kept for `due`.
    pub fn changed(&mut self, now: Instant) -> bool {
        if self.inflight.is_some() {
            self.dirty = true;
            return false;
        }
        match self.last {
            Some(last) if now < last + GAP => {
                self.due = Some(last + GAP);
                false
            }
            _ => true,
        }
    }

    /// The request went out.
    pub fn sent(&mut self, id: u64, now: Instant) {
        self.inflight = Some(id);
        self.last = Some(now);
        self.due = None;
        self.dirty = false;
        self.seq += 1;
    }

    /// The answer came; a change that came meanwhile is asked for once the
    /// gap is over.
    pub fn answered(&mut self, now: Instant) {
        self.inflight = None;
        if std::mem::take(&mut self.dirty) {
            self.due = Some(self.last.map_or(now, |l| (l + GAP).max(now)));
        }
    }

    /// When a held-back request should go.
    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// Whether a held-back request is ready to go.
    pub fn ready(&self, now: Instant) -> bool {
        self.inflight.is_none() && self.due.is_some_and(|due| due <= now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(id: &str, name: &str, meta: serde_json::Value) -> ChannelFile {
        serde_json::from_value(json!({
            "id": id, "channelId": "c", "name": name, "size": 10,
            "uploader": {"id": 1, "username": "a"}, "meta": meta,
        }))
        .unwrap()
    }

    #[test]
    fn names_are_opened_sealed_or_plain() {
        let names = HashMap::from([("1".to_owned(), "plan.pdf".to_owned())]);
        let sealed = json!({"epoch": 1});
        assert_eq!(
            display_name(&file("1", "file", sealed.clone()), &names),
            "plan.pdf"
        );
        assert_eq!(
            display_name(&file("2", "file", sealed.clone()), &names),
            "Encrypted file"
        );
        assert_eq!(
            display_name(
                &file("3", "file", sealed),
                &HashMap::from([("3".into(), " ".into())])
            ),
            "Encrypted file"
        );
        assert_eq!(
            display_name(&file("4", "old.txt", serde_json::Value::Null), &names),
            "old.txt"
        );
    }

    #[test]
    fn save_names_have_no_paths_or_controls() {
        assert_eq!(save_name("a/b\\c.txt"), "a_b_c.txt");
        assert_eq!(save_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(save_name("x\ny.png"), "x_y.png");
        assert_eq!(save_name("  "), "file");
        assert_eq!(save_name(".hidden"), "hidden");
        assert_eq!(save_name("photo.png"), "photo.png");
    }

    #[test]
    fn changes_are_asked_for_once_a_second() {
        let t0 = Instant::now();
        let mut w = Watch::new("c".into());
        assert!(w.changed(t0), "the first goes at once");
        w.sent(1, t0);
        // While one is out, changes only mark it.
        assert!(!w.changed(t0 + Duration::from_millis(100)));
        assert!(!w.changed(t0 + Duration::from_millis(200)));
        w.answered(t0 + Duration::from_millis(300));
        assert_eq!(w.deadline(), Some(t0 + GAP));
        assert!(!w.ready(t0 + Duration::from_millis(900)));
        assert!(w.ready(t0 + GAP));
        w.sent(2, t0 + GAP);
        w.answered(t0 + GAP);
        assert_eq!(w.deadline(), None, "nothing more was missed");
        // Many changes inside the gap make one request.
        assert!(!w.changed(t0 + GAP + Duration::from_millis(10)));
        assert!(!w.changed(t0 + GAP + Duration::from_millis(20)));
        assert_eq!(w.deadline(), Some(t0 + GAP + GAP));
        // After the gap a change goes straight out.
        assert!(w.changed(t0 + GAP * 3));
    }
}
