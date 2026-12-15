//! Offline spelling for message drafts. Only explicitly added words are saved.
use crate::focus::KeyboardButton as _;
use invid_shell::screens::messages::spelling::dictionary;

use super::{ServerList, prompt::Prompt};
use gpui::{
    Context, Div, ElementId, HighlightStyle, IntoElement, MouseButton, SharedString, Stateful,
    StyledText, UnderlineStyle, div, prelude::*, px, rgb,
};
use serde::{Deserialize, Serialize};
use spellbook::Dictionary;
use std::{
    cell::{Cell, OnceCell, RefCell},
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

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Preferences {
    enabled: bool,
    personal: BTreeSet<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: true,
            personal: BTreeSet::new(),
        }
    }
}

impl Preferences {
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
        let mut preferences = serde_json::from_slice::<Self>(&bytes).ok()?;
        preferences.personal = preferences
            .personal
            .into_iter()
            .map(|word| dictionary::personal_key(&word))
            .filter(|word| dictionary::valid_personal_word(word))
            .take(MAX_PERSONAL_WORDS)
            .collect();
        Some(preferences)
    }

    fn save(&self, folder: &Path) -> io::Result<()> {
        // The temporary file is private to this user on Unix. Persist replaces
        // the old file only after the new preferences have been written.
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(file.as_file_mut(), self)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(folder.join(FILE))?;
        Ok(())
    }
}

struct Scan {
    revision: Rc<()>,
    wrong: Vec<Range<usize>>,
}

struct Target {
    revision: Rc<()>,
    word: Range<usize>,
}

impl Target {
    fn current(&self, draft: &Prompt) -> bool {
        Rc::ptr_eq(&self.revision, &draft.revision) && draft.allows_spelling() && !draft.composing()
    }
}

struct Correction {
    target: Rc<Target>,
    suggestions: Option<Vec<String>>,
}

pub(super) struct Spelling {
    folder: PathBuf,
    preferences: Preferences,
    ignored: BTreeSet<String>,
    loading: Cell<bool>,
    dictionary: OnceCell<Option<Arc<Dictionary>>>,
    scan: RefCell<Option<Scan>>,
    correction: Option<Correction>,
    licence: bool,
    notice: Option<&'static str>,
}

impl Spelling {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            preferences: Preferences::load(&folder).unwrap_or_default(),
            folder,
            ignored: BTreeSet::new(),
            loading: Cell::new(false),
            dictionary: OnceCell::new(),
            scan: RefCell::new(None),
            correction: None,
            licence: false,
            notice: None,
        }
    }

    fn save(&mut self) {
        self.notice = self
            .preferences
            .save(&self.folder)
            .err()
            .map(|_| "Couldn’t save spelling preferences");
    }

    fn wrong(&self, draft: &Prompt, cx: &mut Context<ServerList>) -> Vec<Range<usize>> {
        if draft.value.is_empty() || draft.composing() || !self.preferences.enabled {
            return Vec::new();
        }
        let Some(dictionary) = self.dictionary.get() else {
            if !self.loading.replace(true) {
                let parse = cx
                    .background_executor()
                    .spawn(async { dictionary::parse().map(Arc::new) });
                cx.spawn(async move |this, cx| {
                    let dictionary = parse.await;
                    let _ = this.update(cx, |view, cx| {
                        let _ = view.spelling.dictionary.set(dictionary);
                        cx.notify();
                    });
                })
                .detach();
            }
            return Vec::new();
        };
        let Some(dictionary) = dictionary else {
            return Vec::new();
        };
        let mut scan = self.scan.borrow_mut();
        if !scan
            .as_ref()
            .is_some_and(|scan| Rc::ptr_eq(&scan.revision, &draft.revision))
        {
            let text = draft.value.as_str();
            let wrong = dictionary::words(text)
                .filter(|range| {
                    let word = &text[range.clone()];
                    let key = dictionary::personal_key(word);
                    !self.ignored.contains(&key)
                        && !self.preferences.personal.contains(&key)
                        && !dictionary.check(word)
                })
                .collect();
            *scan = Some(Scan {
                revision: draft.revision.clone(),
                wrong,
            });
        }
        let caret = draft.spelling_caret();
        scan.as_ref()
            .unwrap()
            .wrong
            .iter()
            .filter(|range| Some(range.end) != caret)
            .cloned()
            .collect()
    }

    pub fn field(
        &self,
        draft: &Prompt,
        allowed: bool,
        cx: &mut Context<ServerList>,
    ) -> impl IntoElement + use<> {
        let text = format!("{}│", draft.display());
        let wrong = if allowed && draft.allows_spelling() {
            self.wrong(draft, cx)
        } else {
            Vec::new()
        };
        let underline = HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(rgb(0xf07878).into()),
                wavy: true,
            }),
            ..Default::default()
        };
        let styled = StyledText::new(text)
            .with_highlights(wrong.iter().cloned().map(|range| (range, underline)));
        let layout = styled.layout().clone();
        let revision = draft.revision.clone();
        div()
            .id("draft-spelling")
            .child(styled)
            .when(!wrong.is_empty(), |field| {
                field.aria_label("Spelling suggestions").on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                        let Ok(index) = layout.index_for_position(event.position) else {
                            return;
                        };
                        let Some(word) = wrong.iter().find(|range| range.contains(&index)) else {
                            return;
                        };
                        view.open_spelling(
                            Rc::new(Target {
                                revision: revision.clone(),
                                word: word.clone(),
                            }),
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
            })
    }

    pub fn controls(
        &self,
        draft: &Prompt,
        allowed: bool,
        cx: &mut Context<ServerList>,
    ) -> impl IntoElement + use<> {
        let row = div().text_sm();
        if !allowed || !draft.allows_spelling() {
            return row;
        }
        let enabled = self.preferences.enabled;
        let correction = self
            .correction
            .as_ref()
            .filter(|state| enabled && state.target.current(draft));
        row.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    button(
                        "spelling-toggle",
                        if enabled {
                            "Spelling on"
                        } else {
                            "Spelling off"
                        },
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        let spelling = &mut view.spelling;
                        spelling.preferences.enabled = !spelling.preferences.enabled;
                        spelling.correction = None;
                        spelling.save();
                        cx.notify();
                    })),
                )
                .child(
                    button("spelling-licence", "Dictionary licence").on_click(cx.listener(
                        |view, _, _, cx| {
                            view.spelling.licence = !view.spelling.licence;
                            cx.notify();
                        },
                    )),
                )
                .when(self.dictionary.get().is_some_and(Option::is_none), |row| {
                    row.child("Dictionary unavailable")
                })
                .when_some(self.notice, |row, notice| row.child(notice)),
        )
        .when_some(correction, |row, state| {
            row.child(self.corrections(draft, state, cx))
        })
        .when(self.licence, |row| {
            row.child(
                div()
                    .id("spelling-licence-text")
                    .max_h(px(144.))
                    .overflow_y_scroll()
                    .child(dictionary::LICENCE),
            )
        })
    }

    fn corrections(&self, draft: &Prompt, state: &Correction, cx: &mut Context<ServerList>) -> Div {
        let target = &state.target;
        let word = &draft.value[target.word.clone()];
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(format!("“{word}”"))
            .map(|row| match state.suggestions.as_deref() {
                None => row.child("Finding suggestions…"),
                Some([]) => row.child("No suggestions"),
                Some(suggestions) => {
                    row.children(suggestions.iter().enumerate().map(|(index, suggestion)| {
                        let replacement = suggestion.clone();
                        let target = target.clone();
                        button(("spelling-replacement", index), suggestion.clone()).on_click(
                            cx.listener(move |view, _, window, cx| {
                                if let Some(draft) =
                                    view.editor_mut().filter(|draft| target.current(draft))
                                {
                                    draft.replace_spelling(target.word.clone(), &replacement);
                                    window.notify_text_input_changed(&view.focus);
                                }
                                view.spelling.correction = None;
                                cx.notify();
                            }),
                        )
                    }))
                }
            })
            .child({
                let target = target.clone();
                button("spelling-ignore", "Ignore").on_click(cx.listener(move |view, _, _, cx| {
                    view.record_spelling(&target, false, cx);
                }))
            })
            .child({
                let target = target.clone();
                button("spelling-add", "Add to dictionary").on_click(cx.listener(
                    move |view, _, _, cx| {
                        view.record_spelling(&target, true, cx);
                    },
                ))
            })
            .child(
                button("spelling-close", "Close").on_click(cx.listener(|view, _, _, cx| {
                    view.spelling.correction = None;
                    cx.notify();
                })),
            )
    }
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .cursor_pointer()
        .text_color(rgb(0x9bbafa))
        .hover(|style| style.underline())
        .keyboard_button()
        .aria_label(label.clone())
        .child(label)
}

impl ServerList {
    fn open_spelling(&mut self, target: Rc<Target>, cx: &mut Context<Self>) {
        let Some(draft) = self.editor().filter(|draft| target.current(draft)) else {
            return;
        };
        let Some(Some(dictionary)) = self.spelling.dictionary.get() else {
            return;
        };
        let word = draft.value[target.word.clone()].to_owned();
        let dictionary = Arc::clone(dictionary);
        let suggestions = cx
            .background_executor()
            .spawn(async move { dictionary::suggestions(&dictionary, &word) });
        self.spelling.correction = Some(Correction {
            target: target.clone(),
            suggestions: None,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let suggestions = suggestions.await;
            let _ = this.update(cx, |view, cx| {
                if let Some(state) = view
                    .spelling
                    .correction
                    .as_mut()
                    .filter(|state| Rc::ptr_eq(&state.target, &target))
                {
                    state.suggestions = Some(suggestions);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn record_spelling(&mut self, target: &Target, keep: bool, cx: &mut Context<Self>) {
        let Some(draft) = self.editor().filter(|draft| target.current(draft)) else {
            return;
        };
        let key = dictionary::personal_key(&draft.value[target.word.clone()]);
        let spelling = &mut self.spelling;
        if !dictionary::valid_personal_word(&key) {
            return;
        }
        if keep {
            if spelling.preferences.personal.len() == MAX_PERSONAL_WORDS {
                spelling.notice = Some("Personal dictionary is full");
                cx.notify();
                return;
            }
            spelling.preferences.personal.insert(key);
            spelling.save();
        } else {
            spelling.ignored.insert(key);
        }
        spelling.scan.get_mut().take();
        spelling.correction = None;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_and_personal_dictionary_persist_across_reopens() {
        let folder = tempfile::tempdir().unwrap();
        let mut preferences = Preferences {
            enabled: false,
            personal: BTreeSet::from(["Wurundjeri".into()]),
        };
        preferences.save(folder.path()).unwrap();
        let saved = Preferences::load(folder.path()).unwrap();
        assert!(!saved.enabled);
        assert_eq!(saved.personal, BTreeSet::from(["wurundjeri".into()]));

        preferences.enabled = true;
        preferences.save(folder.path()).unwrap();
        assert!(Preferences::load(folder.path()).unwrap().enabled);
    }

    #[test]
    fn a_correction_replaces_only_its_word_in_a_multiline_draft() {
        let mut draft = Prompt::new(crate::prompt::Step::Inbox);
        draft.edit(None, "🦘\nteh draft", false, None);
        let target = Target {
            revision: draft.revision.clone(),
            word: 5..8,
        };
        assert!(target.current(&draft));
        draft.replace_spelling(target.word.clone(), "the");
        assert_eq!(draft.value.as_str(), "🦘\nthe draft");
        assert!(!target.current(&draft));
    }
}
