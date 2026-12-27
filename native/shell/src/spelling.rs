//! Spelling for the boxes prose is written in, in direct messages and on
//! voice servers (`SpellLayer` and `openFieldMenu` in 1.0.0): the en_AU
//! dictionary, loaded off the UI thread the first time it is needed, words
//! added to the personal dictionary (saved), and words ignored until the app
//! closes. Only explicitly added words are saved.
//!
//! [`attach`] gives a field all of it: the underlines and the right-click
//! items. Every field shares one dictionary, one personal dictionary, one
//! list of ignored words and one switch, Check spelling
//! (`MessagePrefs::spellcheck`). Never attach a field for names, passwords,
//! searches or addresses.
pub mod dictionary;

use crate::{
    screens::{messages::model::Current, settings},
    ui::{FieldEvent, Switch, TextField, Toast, context_menu::Item, toast},
};
use gpui::{AnyElement, App, Context, Entity, Global, IntoElement, Window};
use invid_core::migration::NativeProfile;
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

/// Shared by every box; cheap to clone.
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

    /// The dictionary if it has loaded; otherwise starts loading it, and
    /// every attached field is checked again when it has.
    fn dictionary(&self, cx: &mut App) -> Option<Arc<Dictionary>> {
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
                    cx.update(recheck);
                })
                .detach();
                None
            }
        }
    }

    /// The misspelt words of `text` as byte ranges, leaving out the word
    /// that ends at `typing` (it may still be being typed).
    pub fn wrong(&self, text: &str, typing: Option<usize>, cx: &mut App) -> Vec<Range<usize>> {
        if text.is_empty() {
            return Vec::new();
        }
        let Some(dictionary) = self.dictionary(cx) else {
            return Vec::new();
        };
        let inner = self.0.borrow();
        dictionary::words(text)
            .filter(|range| Some(range.end) != typing)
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

/// What every checked field shares.
struct Spelling {
    speller: Speller,
    on: bool,
    /// Where the switch is saved while nobody is signed in to Invid.au.
    profile: Option<Arc<NativeProfile>>,
}

impl Global for Spelling {}

/// Without a profile (the preview and tests): on, keeping nothing.
impl Default for Spelling {
    fn default() -> Self {
        Self {
            speller: Speller::new(None),
            on: true,
            profile: None,
        }
    }
}

/// Reads the switch and the personal dictionary from the profile, once.
pub fn install(profile: Arc<NativeProfile>, cx: &mut App) {
    cx.set_global(Spelling {
        speller: Speller::new(Some(profile.folder().to_path_buf())),
        on: profile.message_prefs().spellcheck,
        profile: Some(profile),
    });
}

/// Loads the dictionary before the first picture is drawn.
#[cfg(feature = "preview")]
pub fn load_now(cx: &mut App) {
    let speller = cx.default_global::<Spelling>().speller.clone();
    speller.0.borrow_mut().dictionary = Loaded::Ready(dictionary::parse().map(Arc::new));
}

/// Whether spelling is checked.
pub fn enabled(cx: &App) -> bool {
    cx.try_global::<Spelling>().is_none_or(|s| s.on)
}

/// Follows the saved switch: every field is checked again, or cleared.
pub fn set_enabled(on: bool, cx: &mut App) {
    if enabled(cx) != on {
        cx.default_global::<Spelling>().on = on;
    }
}

/// Every attached field is checked again.
fn recheck(cx: &mut App) {
    // Asking for it mutably tells those who observe it.
    cx.default_global::<Spelling>();
}

/// Turns the switch and saves it, with the inbox where one is open: it
/// holds the message settings then.
fn choose(on: bool, cx: &mut App) {
    if let Some(inbox) = cx.try_global::<Current>().and_then(|c| c.0.upgrade()) {
        inbox.update(cx, |m, cx| {
            let mut prefs = m.prefs;
            prefs.spellcheck = on;
            m.set_prefs(prefs, cx);
        });
        return;
    }
    if let Some(profile) = cx.default_global::<Spelling>().profile.clone() {
        let mut prefs = profile.message_prefs();
        prefs.spellcheck = on;
        if let Err(error) = profile.save_message_prefs(prefs) {
            let why = crate::debug::io_error(
                cx,
                "Unlock your keyring and try again.",
                "NativeProfile::save_message_prefs",
                &error,
            );
            toast::show(Toast::danger("Couldn't save the setting", why), cx);
            return;
        }
    }
    set_enabled(on, cx);
    cx.refresh_windows();
}

/// The settings group with the switch, and the one for formatting.
pub fn group(cx: &App) -> AnyElement {
    settings::group(
        "Typing",
        [
            Switch::new("pref-spellcheck", enabled(cx), "Check spelling")
                .hint("In direct messages and in voice channel chat.")
                .on_change(|on, _, cx| choose(on, cx))
                .into_any_element(),
            crate::formatting::switch(cx),
        ],
    )
}

/// Checks the spelling in `field` from now on: misspelt words underlined,
/// and suggestions, Add to dictionary and Ignore in its right-click menu.
pub fn attach(field: &Entity<TextField>, cx: &mut App) {
    cx.default_global::<Spelling>();
    field.update(cx, |field, cx| {
        field.set_menu_hook(|field, at, _, cx| menu(field, at, cx));
        cx.observe_global::<Spelling>(|field, cx| check(field, field.typing_at(), cx))
            .detach();
        // It may hold text already, such as a draft.
        check(field, field.typing_at(), cx);
    });
    cx.subscribe(field, |field, event, cx| {
        field.update(cx, |field, cx| match event {
            FieldEvent::Changed | FieldEvent::Moved => check(field, field.typing_at(), cx),
            // Nothing is being typed any more.
            FieldEvent::Blurred => check(field, None, cx),
            FieldEvent::Submit | FieldEvent::Focused => {}
        })
    })
    .detach();
}

fn wrong(field: &TextField, typing: Option<usize>, cx: &mut App) -> Vec<Range<usize>> {
    if !enabled(cx) || field.buffer().composing() {
        return Vec::new();
    }
    let Some(speller) = cx.try_global::<Spelling>().map(|s| s.speller.clone()) else {
        return Vec::new();
    };
    speller.wrong(field.value(), typing, cx)
}

fn check(field: &mut TextField, typing: Option<usize>, cx: &mut Context<TextField>) {
    let ranges = wrong(field, typing, cx);
    field.set_underlines(ranges, cx);
}

/// The right-click items for a misspelt word at byte `at`: also for one
/// just typed, which isn't underlined yet.
fn menu(field: &TextField, at: usize, cx: &mut Context<TextField>) -> Vec<Item> {
    let found = wrong(field, None, cx)
        .into_iter()
        .find(|r| r.start <= at && at <= r.end);
    let Some(range) = found else {
        return Vec::new();
    };
    let word = field.value()[range.clone()].to_owned();
    let speller = cx.global::<Spelling>().speller.clone();
    let mut items = Vec::new();
    let suggestions = speller.suggestions(&word);
    if suggestions.is_empty() {
        items.push(Item::action("No suggestions", |_, _| {}).disabled(true));
    }
    for suggestion in suggestions {
        let (me, range, word) = (cx.weak_entity(), range.clone(), word.clone());
        items.push(Item::action(suggestion.clone(), move |window, cx| {
            let _ = me.update(cx, |field, cx| {
                // The text may have changed while the menu was open.
                if field.value().get(range.clone()) == Some(&word) {
                    replace(field, range.clone(), &suggestion, window, cx);
                }
            });
        }));
    }
    items.push(Item::Separator);
    let (add, adder) = (word.clone(), speller.clone());
    items.push(
        Item::action("Add to dictionary", move |_, cx| {
            if !adder.add(&add) {
                toast::show(Toast::danger("Couldn't add the word", "Try again."), cx);
            }
            recheck(cx);
        })
        .icon("menu_book"),
    );
    items.push(
        Item::action("Ignore", move |_, cx| {
            speller.ignore(&word);
            recheck(cx);
        })
        .icon("visibility_off"),
    );
    items
}

/// Puts `text` in place of a byte range of the field's value.
pub fn replace(
    field: &mut TextField,
    range: Range<usize>,
    text: &str,
    window: &mut Window,
    cx: &mut Context<TextField>,
) {
    field.update_buffer(window, cx, |b| {
        let start = crate::prompt::utf16(&b.value, range.start);
        let end = crate::prompt::utf16(&b.value, range.end);
        b.selected = start..end;
        b.edit(None, text, false, None);
    });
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

    use gpui::{AppContext as _, Focusable as _, TestAppContext, VisualTestContext};

    struct Boxes([Entity<TextField>; 2]);

    impl gpui::Render for Boxes {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            use gpui::ParentElement as _;
            gpui::div().children(self.0.clone())
        }
    }

    /// Two boxes, the first with the keyboard, the dictionary loaded.
    fn boxes(cx: &mut TestAppContext) -> ([Entity<TextField>; 2], &mut VisualTestContext) {
        cx.update(crate::ui::init);
        let (view, cx) = cx.add_window_view(|_, cx| {
            Boxes([(); 2].map(|()| {
                let field = cx.new(|cx| TextField::new(cx).multiline(crate::theme::sp(100.)));
                attach(&field, cx);
                field
            }))
        });
        let fields = view.read_with(cx, |v, _| v.0.clone());
        cx.update(|window, cx| window.focus(&fields[0].focus_handle(cx), cx));
        cx.run_until_parked();
        (fields, cx)
    }

    fn marked(field: &Entity<TextField>, cx: &VisualTestContext) -> Vec<String> {
        field.read_with(cx, |f, _| {
            (f.underlines().iter())
                .map(|r| f.value()[r.clone()].to_owned())
                .collect()
        })
    }

    fn labels(field: &Entity<TextField>, at: usize, cx: &mut VisualTestContext) -> Vec<String> {
        let items = field.update(cx, |f, cx| menu(f, at, cx));
        items.iter().filter_map(named).map(|(l, _)| l).collect()
    }

    #[gpui::test]
    fn a_word_is_marked_once_it_is_no_longer_being_typed(cx: &mut TestAppContext) {
        let ([field, other], cx) = boxes(cx);
        // The first word is typed while the dictionary loads.
        cx.simulate_input("helo");
        cx.run_until_parked();
        assert!(marked(&field, cx).is_empty());
        // Its right-click menu offers corrections all the same.
        assert!(labels(&field, 2, cx).contains(&"hello".to_owned()));
        cx.simulate_input(" the wrld");
        assert_eq!(marked(&field, cx), ["helo"]);
        // The caret moving away ends the word, as leaving the box does.
        cx.simulate_keystrokes("left");
        assert_eq!(marked(&field, cx), ["helo", "wrld"]);
        cx.simulate_keystrokes("right s");
        assert_eq!(marked(&field, cx), ["helo"]);
        cx.update(|window, cx| window.focus(&other.focus_handle(cx), cx));
        cx.run_until_parked();
        assert_eq!(marked(&field, cx), ["helo", "wrlds"]);
    }

    #[gpui::test]
    fn text_put_in_the_box_is_checked_whole(cx: &mut TestAppContext) {
        let ([field, _], cx) = boxes(cx);
        // A message opened to be edited, or a draft.
        field.update(cx, |f, cx| f.set_value("see you tomorow", cx));
        cx.run_until_parked();
        assert_eq!(marked(&field, cx), ["tomorow"]);
        // One there before the box was watched.
        let drafted = cx.new(|cx| {
            let mut f = TextField::new(cx);
            f.set_value("a drfat", cx);
            f
        });
        cx.update(|_, cx| attach(&drafted, cx));
        assert_eq!(marked(&drafted, cx), ["drfat"]);
    }

    #[gpui::test]
    fn the_switch_and_the_lists_hold_for_every_box(cx: &mut TestAppContext) {
        let ([field, other], cx) = boxes(cx);
        for f in [&field, &other] {
            f.update(cx, |f, cx| f.set_value("teh wrld invidian", cx));
        }
        cx.run_until_parked();
        assert_eq!(marked(&other, cx), ["teh", "wrld", "invidian"]);
        cx.update(|_, cx| choose(false, cx));
        cx.run_until_parked();
        assert!(marked(&field, cx).is_empty() && marked(&other, cx).is_empty());
        assert!(labels(&field, 1, cx).is_empty());
        cx.update(|_, cx| choose(true, cx));
        cx.run_until_parked();
        assert_eq!(marked(&field, cx), ["teh", "wrld", "invidian"]);
        // Ignored or added in one, it is fine in the other.
        for (at, item) in [(5, "Ignore"), (10, "Add to dictionary")] {
            run(&field, at, item, cx);
        }
        assert_eq!(marked(&field, cx), ["teh"]);
        assert_eq!(marked(&other, cx), ["teh"]);
        run(&field, 1, "the", cx);
        field.read_with(cx, |f, _| assert_eq!(f.value(), "the wrld invidian"));
        assert!(marked(&field, cx).is_empty());
        assert_eq!(marked(&other, cx), ["teh"]);
    }

    type Run = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

    fn named(item: &Item) -> Option<(String, Run)> {
        match item {
            Item::Action(a) => Some((a.label.to_string(), a.run.clone())),
            _ => None,
        }
    }

    /// Chooses an item of the menu for the word at `at`.
    fn run(field: &Entity<TextField>, at: usize, item: &str, cx: &mut VisualTestContext) {
        let items = field.update(cx, |f, cx| menu(f, at, cx));
        let (_, choose) = (items.iter().filter_map(named))
            .find(|(l, _)| l == item)
            .unwrap();
        cx.update(|window, cx| choose(window, cx));
        cx.run_until_parked();
    }
}
