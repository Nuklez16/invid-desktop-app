//! The conversations opened lately, as they were left: going back to one
//! shows it at once, with its photos, while the website is asked for what
//! changed. Held in memory only, and gone at sign-out with the messenger.
use gpui::RenderImage;
use invid_core::inbox::{Message, Photo, Thread};
use std::{collections::HashMap, sync::Arc};

/// The most conversations kept.
const THREADS: usize = 8;
/// The newest messages kept of one conversation; the rest load again as
/// earlier messages.
const MESSAGES: usize = 200;
/// The most photo bytes kept across conversations, as downloaded.
const PHOTO_BYTES: usize = 64 * 1024 * 1024;

/// A conversation as it was last shown.
pub struct Kept {
    pub thread: Thread,
    /// The website's messages, oldest first: none still sending.
    pub messages: Vec<Message>,
    /// The website has messages before the first of `messages`.
    pub has_more: bool,
    /// The photos fetched and decoded, by the thread's key for each.
    pub photos: HashMap<String, (Arc<RenderImage>, Photo)>,
}

impl Kept {
    fn photo_bytes(&self) -> usize {
        self.photos.values().map(|(_, p)| p.as_bytes().len()).sum()
    }
}

/// Kept conversations, the one left longest ago first.
#[derive(Default)]
pub struct KeptThreads(Vec<(String, Kept)>);

impl KeptThreads {
    /// Keep a conversation as it is left. `photo_keys` names the photos of
    /// a message: those of messages no longer kept are dropped.
    pub fn put(
        &mut self,
        id: String,
        mut kept: Kept,
        photo_keys: impl Fn(&Message) -> Vec<String>,
    ) {
        self.remove(&id);
        if kept.messages.len() > MESSAGES {
            kept.messages.drain(..kept.messages.len() - MESSAGES);
            kept.has_more = true;
            let used: std::collections::HashSet<String> =
                kept.messages.iter().flat_map(&photo_keys).collect();
            kept.photos.retain(|key, _| used.contains(key));
        }
        self.0.push((id, kept));
        if self.0.len() > THREADS {
            self.0.remove(0);
        }
        // The one just left stays whatever its size.
        while self.0.len() > 1
            && self.0.iter().map(|(_, k)| k.photo_bytes()).sum::<usize>() > PHOTO_BYTES
        {
            self.0.remove(0);
        }
    }

    /// The conversation as it was left, for the view that shows it again.
    pub fn take(&mut self, id: &str) -> Option<Kept> {
        let at = self.0.iter().position(|(kept, _)| kept == id)?;
        Some(self.0.remove(at).1)
    }

    pub fn remove(&mut self, id: &str) {
        self.0.retain(|(kept, _)| kept != id);
    }

    #[cfg(test)]
    pub fn ids(&self) -> Vec<&str> {
        self.0.iter().map(|(id, _)| id.as_str()).collect()
    }
}
