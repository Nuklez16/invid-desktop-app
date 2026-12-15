//! Spelling for the message box (`SpellLayer` and `openFieldMenu` in 1.0.0):
//! the en_AU dictionary, loaded off the UI thread the first time it is
//! needed, words added to the personal dictionary (saved), and words ignored
//! until the app closes. Only explicitly added words are saved.
pub mod dictionary;

use serde::{Deserialize, Serialize};
use spellbook::Dictionary;
use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs::File,
    io::{self, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

const FILE: &str = "native-spelling-v1.json";
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_PERSONAL_WORDS: usize = 4_096;

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Saved {
    /// Kept for the file's older readers; Settings' Check spelling decides.
    enabled: Option<bool>,
    personal: BTreeSet<String>,
}

impl Saved {
    fn load(folder: &Path) -> Option<Self> {
        let mut bytes = Vec::new();
        File::open(folder.join(FILE))
            .ok()?
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return None;
        }
        let mut saved = serde_json::from_slice::<Self>(&bytes).ok()?;
        saved.personal = saved
            .personal
            .into_iter()
            .map(|word| dictionary::personal_key(&word))
            .filter(|word| dictionary::valid_personal_word(word))
            .take(MAX_PERSONAL_WORDS)
            .collect();
        Some(saved)
    }

    fn save(&self, folder: &Path) -> io::Result<()> {
        // The temporary file is private to this user on Unix; the old file is
        // replaced only once the new one is written.
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(file.as_file_mut(), self)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(folder.join(FILE))?;
        Ok(())
    }
}

enum Loaded {
    No,
    Loading,
    Ready(Option<Arc<Dictionary>>),
}

struct Inner {
    folder: Option<PathBuf>,
    saved: Saved,
    ignored: BTreeSet<String>,
    dictionary: Loaded,
}

/// Shared by every message box; cheap to clone.
#[derive(Clone)]
pub struct Speller(Rc<RefCell<Inner>>);

impl Speller {
    /// `folder` is the profile's; None keeps nothing (the preview).
    pub fn new(folder: Option<PathBuf>) -> Self {
        let saved = folder.as_deref().and_then(Saved::load).unwrap_or_default();
        Self(Rc::new(RefCell::new(Inner {
            folder,
            saved,
            ignored: BTreeSet::new(),
            dictionary: Loaded::No,
        })))
    }

    /// The dictionary if it has loaded; otherwise starts loading it and
    /// calls `ready` on the UI thread when it has.
    fn dictionary(
        &self,
        ready: impl FnOnce(&mut gpui::App) + 'static,
        cx: &mut gpui::App,
    ) -> Option<Arc<Dictionary>> {
        let mut inner = self.0.borrow_mut();
        match &inner.dictionary {
            Loaded::Ready(d) => d.clone(),
            Loaded::Loading => None,
            Loaded::No => {
                inner.dictionary = Loaded::Loading;
                let parse = cx
                    .background_executor()
                    .spawn(async { dictionary::parse().map(Arc::new) });
                let me = self.clone();
                cx.spawn(async move |cx| {
                    let parsed = parse.await;
                    me.0.borrow_mut().dictionary = Loaded::Ready(parsed);
                    cx.update(ready);
                })
                .detach();
                None
            }
        }
    }

    /// The misspelt words of `text` as byte ranges, leaving out the word the
    /// caret is at the end of (it may still be being typed).
    pub fn wrong(
        &self,
        text: &str,
        caret: Option<usize>,
        ready: impl FnOnce(&mut gpui::App) + 'static,
        cx: &mut gpui::App,
    ) -> Vec<Range<usize>> {
        if text.is_empty() {
            return Vec::new();
        }
        let Some(dictionary) = self.dictionary(ready, cx) else {
            return Vec::new();
        };
        let inner = self.0.borrow();
        dictionary::words(text)
            .filter(|range| Some(range.end) != caret)
            .filter(|range| {
                let word = &text[range.clone()];
                let key = dictionary::personal_key(word);
                !inner.ignored.contains(&key)
                    && !inner.saved.personal.contains(&key)
                    && !dictionary.check(word)
            })
            .collect()
    }

    /// Up to five suggestions for a word (1.0.0 showed five).
    pub fn suggestions(&self, word: &str) -> Vec<String> {
        let inner = self.0.borrow();
        match &inner.dictionary {
            Loaded::Ready(Some(d)) => {
                let mut out = dictionary::suggestions(d, word);
                out.truncate(5);
                out
            }
            _ => Vec::new(),
        }
    }

    /// Add to the personal dictionary; false when it could not be saved.
    pub fn add(&self, word: &str) -> bool {
        let key = dictionary::personal_key(word);
        if !dictionary::valid_personal_word(&key) {
            return false;
        }
        let mut inner = self.0.borrow_mut();
        if inner.saved.personal.len() >= MAX_PERSONAL_WORDS {
            return false;
        }
        inner.saved.personal.insert(key);
        match inner.folder.clone() {
            Some(folder) => inner.saved.save(&folder).is_ok(),
            None => true,
        }
    }

    pub fn ignore(&self, word: &str) {
        self.0
            .borrow_mut()
            .ignored
            .insert(dictionary::personal_key(word));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_words_are_saved_and_read_back() {
        let folder = tempfile::tempdir().unwrap();
        let speller = Speller::new(Some(folder.path().to_owned()));
        assert!(speller.add("Invidian"));
        assert!(!speller.add("x"));
        let again = Saved::load(folder.path()).unwrap();
        assert!(again.personal.contains("invidian"));
    }
}
