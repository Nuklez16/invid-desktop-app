use super::*;
use crate::focus::KeyboardButton as _;

pub(super) struct Compose {
    pub recipients: Vec<String>,
    pub draft: Prompt,
    query: Prompt,
    pub picking: bool,
    results: Vec<Person>,
    searched: String,
    request: Option<Arc<()>>,
}

impl Compose {
    pub fn new(friend: Option<String>) -> Self {
        Self {
            picking: friend.is_none(),
            recipients: friend.into_iter().collect(),
            draft: Prompt::new(Step::Inbox),
            query: Prompt::new(Step::Username),
            results: vec![],
            searched: String::new(),
            request: None,
        }
    }
    pub fn editor(&self) -> &Prompt {
        if self.picking {
            &self.query
        } else {
            &self.draft
        }
    }
    pub fn editor_mut(&mut self) -> &mut Prompt {
        if self.picking {
            &mut self.query
        } else {
            &mut self.draft
        }
    }
    fn toggle(&mut self) {
        if !self.recipients.is_empty() {
            self.picking = !self.picking;
        }
    }
    fn add(&mut self, name: String) {
        if self.recipients.len() >= 20
            || self
                .recipients
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&name))
        {
            return;
        }
        self.recipients.push(name);
        self.query = Prompt::new(Step::Username);
        self.results.clear();
        self.request = None;
        self.searched.clear();
        self.picking = false;
    }
}

impl ServerList {
    fn search_recipients(&mut self, cx: &mut Context<Self>) {
        let (Some(c), Some(core)) = (&mut self.inbox.compose, &self.inbox.core) else {
            return;
        };
        let query = c.query.value.trim().to_owned();
        if query.is_empty() {
            return;
        }
        let token = Arc::new(());
        c.request = Some(token.clone());
        c.results.clear();
        c.searched = query.clone();
        let job = core.search_people(query);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |v, cx| {
                let Some(c) = v
                    .inbox
                    .compose
                    .as_mut()
                    .filter(|c| c.request.as_ref().is_some_and(|t| Arc::ptr_eq(t, &token)))
                else {
                    return;
                };
                c.request = None;
                match result {
                    Ok(people) => {
                        c.results = people
                            .into_iter()
                            .filter(|p| !p.is_me && Some(p.id) != v.inbox.me)
                            .collect()
                    }
                    Err(e) => {
                        c.searched.clear();
                        v.inbox_failed(e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn compose_key(&mut self, key: &str, fresh: bool, cx: &mut Context<Self>) -> bool {
        let Some(c) = &mut self.inbox.compose else {
            return false;
        };
        match key {
            "tab" if fresh => c.toggle(),
            "enter" if fresh && c.picking => self.search_recipients(cx),
            "enter" if fresh => self.send_inbox(cx),
            "escape" if c.picking && !c.recipients.is_empty() => c.toggle(),
            "escape" => self.inbox.compose = None,
            _ => return false,
        }
        true
    }

    pub(super) fn compose_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = self.inbox.compose.as_ref().unwrap();
        let active = self.inbox.sending.is_none();
        let query = c.query.value.trim();
        let searched = !query.is_empty() && c.searched == query;
        let people = if query.is_empty() {
            self.inbox.people.friends.as_slice()
        } else if searched {
            c.results.as_slice()
        } else {
            &[]
        };
        let candidates = people
            .iter()
            .filter(|p| {
                !c.recipients
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(&p.username))
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().flex_wrap().gap_2().child("To:").children(
                c.recipients.iter().enumerate().map(|(i, name)| {
                    div()
                        .id(("recipient", i))
                        .cursor_pointer()
                        .child(format!("{name} ×"))
                        .keyboard_button()
                        .aria_label(format!("Remove recipient {name}"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if v.inbox.sending.is_none()
                                && let Some(c) = &mut v.inbox.compose
                                && i < c.recipients.len()
                            {
                                c.recipients.remove(i);
                                c.picking = true;
                                cx.notify();
                            }
                        }))
                }),
            ))
            .when(active, |p| {
                p.child(
                    div()
                        .id("pick-recipient")
                        .cursor_pointer()
                        .child(if c.picking {
                            "Choose up to 20 people · Tab to write"
                        } else {
                            "Add people · Tab"
                        })
                        .keyboard_button()
                        .aria_label(if c.picking {
                            "Finish choosing recipients"
                        } else {
                            "Add people"
                        })
                        .on_click(cx.listener(|v, _, _, cx| {
                            if let Some(c) = &mut v.inbox.compose {
                                c.toggle();
                                cx.notify();
                            }
                        })),
                )
            })
            .when(c.picking, |p| {
                p.child("Search by username · Enter to search · Esc to go back")
                    .child(self.input_box(c.query.display(), cx))
                    .when(searched && c.request.is_some(), |p| p.child("Searching…"))
                    .when(
                        searched && c.request.is_none() && candidates.is_empty(),
                        |p| p.child("No other matches"),
                    )
                    .when(c.recipients.len() < 20, |p| {
                        p.child(
                            div()
                                .id("person-results")
                                .max_h(gpui::px(240.))
                                .overflow_y_scroll()
                                .children(candidates.into_iter().enumerate().map(|(i, person)| {
                                    let name = person.username.clone();
                                    div()
                                        .id(("person-result", i))
                                        .cursor_pointer()
                                        .p_1()
                                        .child(person_label(person))
                                        .keyboard_button()
                                        .aria_label(format!("Add {name} as a recipient"))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            if let Some(c) = &mut v.inbox.compose {
                                                c.add(name.clone());
                                                cx.notify();
                                            }
                                        }))
                                })),
                        )
                    })
            })
            .when(!c.picking, |p| {
                p.child("Shift+Enter new line · Enter sends · Esc cancels")
                    .child(self.input_box(c.draft.display(), cx))
                    .child(self.picker(cx))
            })
    }
}

const EMOJI: [&str; 16] = [
    "👍", "🔥", "💀", "😂", "🙌", "🎯", "🧠", "😤", "😅", "🥶", "👀", "🫡", "💪", "🏆", "⚡", "🎮",
];

fn insert_name(editor: &mut Prompt, name: &str) {
    if let Some((range, query)) = editor.mention()
        && name.to_lowercase().starts_with(&query)
    {
        editor.edit(Some(range), &format!("@{name} "), false, None);
    }
}

impl ServerList {
    pub(super) fn picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editor = self.inbox.editor();
        let query = editor.and_then(Prompt::mention).map(|(_, q)| q);
        let names = if let Some(c) = &self.inbox.compose {
            c.recipients.clone()
        } else {
            self.inbox
                .thread
                .as_ref()
                .and_then(|o| o.thread.as_ref())
                .map(|t| {
                    t.participants
                        .iter()
                        .filter(|p| !p.is_me && Some(p.id) != self.inbox.me)
                        .map(|p| p.username.clone())
                        .collect()
                })
                .unwrap_or_default()
        };
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .text_sm()
            .when(editor.is_some(), |d| {
                d.child(
                    div()
                        .id("insert-emoji")
                        .cursor_pointer()
                        .child(if self.inbox.emoji {
                            "Hide emoji"
                        } else {
                            "Emoji"
                        })
                        .keyboard_button()
                        .aria_label(if self.inbox.emoji {
                            "Hide emoji"
                        } else {
                            "Show emoji"
                        })
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.inbox.emoji = !v.inbox.emoji;
                            cx.notify();
                        })),
                )
            })
            .when(self.inbox.emoji && editor.is_some(), |d| {
                d.children(EMOJI.into_iter().enumerate().map(|(i, s)| {
                    div()
                        .id(("emoji", i))
                        .cursor_pointer()
                        .child(s)
                        .keyboard_button()
                        .aria_label(format!("Insert {s}"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if let Some(p) = v.inbox.editor_mut()
                                && !p.composing()
                            {
                                p.edit(None, s, false, None);
                                v.inbox.emoji = false;
                                cx.notify();
                            }
                        }))
                }))
            })
            .when_some(query, |d, q| {
                d.children(
                    names
                        .into_iter()
                        .filter(|name| name.to_lowercase().starts_with(&q))
                        .take(8)
                        .enumerate()
                        .map(|(i, name)| {
                            div()
                                .id(("inbox-mention", i))
                                .cursor_pointer()
                                .text_color(rgb(0x9bbafa))
                                .child(format!("@{name}"))
                                .keyboard_button()
                                .aria_label(format!("Mention {name}"))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if let Some(p) = v.inbox.editor_mut() {
                                        insert_name(p, &name);
                                        cx.notify();
                                    }
                                }))
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mention_replaces_only_the_current_prefix_after_unicode() {
        let mut p = Prompt::new(Step::Inbox);
        p.edit(None, "hello 🙂\n@Mi", false, None);
        insert_name(&mut p, "Sam");
        assert_eq!(p.display(), "hello 🙂\n@Mi");
        insert_name(&mut p, "Mira");
        assert_eq!(p.display(), "hello 🙂\n@Mira ");
        p.edit(None, "test@example", false, None);
        insert_name(&mut p, "example");
        assert!(p.display().ends_with("test@example"));
    }
    #[test]
    fn recipients_are_unique_and_bounded_and_preserve_the_message() {
        let mut c = Compose::new(None);
        c.toggle();
        assert!(c.picking);
        c.add("Mira".into());
        c.draft.edit(None, "hello", false, None);
        c.toggle();
        c.add("mira".into());
        assert_eq!(c.recipients.len(), 1);
        for i in 0..25 {
            c.add(format!("person{i}"));
        }
        assert_eq!(c.recipients.len(), 20);
        assert_eq!(c.draft.display(), "hello");
    }
}
