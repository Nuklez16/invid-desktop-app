//! The Hotkeys tab's whisper lists for the server voice is on: making,
//! naming and removing them, a key for each, and who may whisper to this
//! person.
use super::*;
use crate::ui::{Alert, Checkbox, Dialog, alert::AlertKind};
use invid_core::{
    session::View,
    sidebar::Row,
    voice_settings::{WhisperList, WhisperTarget},
    whisper::{Unreached, reach},
};

/// How many people the editor lists before a name has to be typed.
const LISTED: usize = 100;
/// As many people as show without a field to find them.
const FEW: usize = 8;
/// Names in one line under a list, before "and 3 more".
const NAMED: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    People,
    Role,
    Channel,
}

const KINDS: [(Kind, &str); 3] = [
    (Kind::People, "People"),
    (Kind::Role, "A role"),
    (Kind::Channel, "A channel"),
];

/// A list being made (`id` None) or changed. Each kind keeps its choice
/// while another is looked at; the one shown is what is saved.
pub(super) struct Editor {
    server: String,
    id: Option<String>,
    name: Entity<TextField>,
    find: Entity<TextField>,
    kind: Kind,
    people: Vec<u64>,
    role: Option<String>,
    channel: Option<String>,
    _changed: [Subscription; 2],
}

impl Editor {
    /// Whom the list is for as chosen now, or None while nobody is.
    fn target(&self) -> Option<WhisperTarget> {
        match self.kind {
            Kind::People => {
                (!self.people.is_empty()).then(|| WhisperTarget::people(self.people.clone()))
            }
            Kind::Role => self.role.clone().map(WhisperTarget::Role),
            Kind::Channel => self.channel.clone().map(WhisperTarget::Channel),
        }
    }
}

/// "ana, ben and 3 more".
fn named(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        all if all.len() > NAMED => {
            format!("{} and {} more", all[..NAMED].join(", "), all.len() - NAMED)
        }
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn names(view: &View, users: impl IntoIterator<Item = u64>) -> Vec<String> {
    (users.into_iter())
        .map(|id| crate::screens::voice::stage::name_of(view, id))
        .collect()
}

fn role_name(view: &View, id: &str) -> Option<String> {
    let role = view.community.roles.iter().find(|r| r.id == id)?;
    Some(role.name.clone())
}

/// Whom a list is for, in words.
fn described(view: &View, target: &WhisperTarget) -> String {
    match target {
        WhisperTarget::People(users) => named(&names(view, users.iter().copied())),
        WhisperTarget::Role(id) if id == "everyone" => "Everyone in voice".into(),
        WhisperTarget::Role(id) => match role_name(view, id) {
            Some(name) => format!("Everyone with the role {name}"),
            None => "A role that is gone".into(),
        },
        WhisperTarget::Channel(id) => match model::find_channel(&view.channels, id) {
            Some(channel) => format!("Everyone in {}", channel.name),
            None => "A channel you can't see, or that is gone".into(),
        },
    }
}

/// Who a whisper would reach now, then those it wouldn't by why.
fn reached(view: &View, target: &WhisperTarget) -> Vec<String> {
    let me = view.board.standing.me;
    let afk = view.channels.iter().find_map(|row| match row {
        Row::Voice { id, details, .. } if details.afk.is_some() => Some(id.as_str()),
        _ => None,
    });
    let (reached, skipped) = reach(target, &view.members, me, afk);
    let mut lines = vec![if reached.is_empty() {
        "Reaches nobody now.".to_owned()
    } else {
        format!("Reaches now: {}.", named(&names(view, reached)))
    }];
    for (why, words) in [
        (Unreached::NotInVoice, "Not in voice"),
        (Unreached::Away, "In the AFK channel"),
        (
            Unreached::Unsupported,
            "Take no whispers, or have an older Invid",
        ),
    ] {
        let who = skipped.iter().filter(|(_, w)| *w == why).map(|(id, _)| *id);
        let who = names(view, who);
        if !who.is_empty() {
            lines.push(format!("{words}: {}.", named(&who)));
        }
    }
    lines
}

/// Everyone who can be put on a list, by id, name and whether they are
/// connected: those connected first, then by name. People already on it
/// stay, though the server no longer knows them.
fn people(view: &View, chosen: &[u64]) -> Vec<(u64, String, bool)> {
    let me = view.board.standing.me;
    let known = view.community.known.as_deref();
    let [online, away, offline] = model::group_users(known, &view.members, &[]);
    let mut all: Vec<(u64, String, bool)> = (online.into_iter().chain(away))
        .map(|e| (e, true))
        .chain(offline.into_iter().map(|e| (e, false)))
        // Bots are never in voice.
        .filter(|(e, _)| e.kind == invid_core::text::AuthorKind::Person)
        .map(|(e, on)| (e.id, e.name, on))
        .collect();
    for id in chosen {
        if all.iter().all(|(known, ..)| known != id) {
            all.push((*id, crate::screens::voice::stage::name_of(view, *id), false));
        }
    }
    all.retain(|(id, ..)| *id != me);
    all.sort_by_key(|(id, name, on)| (!on, name.to_lowercase(), *id));
    all
}

impl VoicePrefs {
    /// The connected server, whose lists the tab shows.
    pub(super) fn whisper_server(&self, cx: &App) -> Option<String> {
        let view = self.session.read(cx).voice_view()?;
        Some(view.community.server.id.clone())
    }

    /// The tab's Whisper lists: each with its key, whom it is for and who it
    /// reaches now.
    pub(super) fn whisper_lists(
        &self,
        settings: &VoiceSettings,
        all_keys: &[&str],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.session.read(cx);
        let view = session.voice_view().cloned();
        let mut rows: Vec<AnyElement> = Vec::new();
        match view {
            None => rows.push(small(
                "Connect to a server to make lists of people there to whisper to.",
            )),
            Some(view) if !view.voice.whisper.offered => rows.push(
                Alert::new(
                    "vs-whisper-none",
                    format!(
                        "{} doesn't have whispers. They need a newer voice server.",
                        self.session.read(cx).voice_name()
                    ),
                )
                .kind(AlertKind::Info)
                .into_any_element(),
            ),
            Some(view) => self.server_lists(&view, settings, all_keys, &mut rows, cx),
        }
        rows.push(field(
            "Allow whispers from",
            Segmented::new(
                "vs-whisper-from",
                ["Everyone", "Nobody"],
                usize::from(!settings.allow_whispers),
            )
            .on_change(style::owned(cx.listener(|this, i: &usize, _, cx| {
                let allow = *i == 0;
                this.change_voice(|s| s.allow_whispers = allow, cx);
            }))),
        ));
        group("Whisper lists", rows)
    }

    fn server_lists(
        &self,
        view: &View,
        settings: &VoiceSettings,
        all_keys: &[&str],
        out: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let server = view.community.server.id.clone();
        let lists = settings.whisper_lists(&server);
        let name = self.session.read(cx).voice_name();
        out.push(small(format!(
            "For {name}. While you hold a list's key, only its people hear you, whatever channel they are in, and your channel doesn't."
        )));
        if view.voice.channel.is_some() && !view.voice.whisper.can {
            out.push(small(
                "You can't whisper from the channel you are in: it takes the Whisper permission there.",
            ));
        }
        for (index, list) in lists.iter().enumerate() {
            let keys = settings.whisper_keys(&list.id).unwrap_or_default();
            let clash = !keys.is_empty() && all_keys.iter().filter(|k| **k == keys).count() > 1;
            let (mut notes, lock) = self.key_notes(keys, clash, all_keys, settings, cx);
            let mut about = reached(view, &list.target);
            about.append(&mut notes);
            if keys.is_empty() {
                about.push("Set a key to use this list.".into());
            }
            let button = self.keys_button(
                ("vs-whisper-keys", index),
                &format!("Whisper to {}", list.name),
                keys,
                Capturing::Whisper(list.id.clone()),
                cx,
            );
            let (edit, remove, on) = (list.clone(), list.id.clone(), server.clone());
            let to = server.clone();
            out.push(
                div()
                    .debug_selector(move || format!("vs-whisper-{index}"))
                    .flex()
                    .flex_col()
                    .gap(theme::sp(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(theme::sp(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::TEXT)
                                            .child(list.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(theme::TEXT_CONTROL)
                                            .text_color(theme::TEXT_2)
                                            .child(described(view, &list.target)),
                                    ),
                            )
                            .child(button)
                            .when(!keys.is_empty(), |d| {
                                let id = list.id.clone();
                                d.child(
                                    IconButton::new(
                                        ("vs-whisper-unbind", index),
                                        "close",
                                        format!("Clear the key for {}", list.name),
                                    )
                                    .medium()
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.capturing = None;
                                            this.change_voice(|s| s.bind_whisper(&id, ""), cx);
                                        },
                                    )),
                                )
                            })
                            .child(
                                IconButton::new(
                                    ("vs-whisper-edit", index),
                                    "edit",
                                    format!("Edit {}", list.name),
                                )
                                .medium()
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.edit_whispers(to.clone(), Some(edit.clone()), cx)
                                    },
                                )),
                            )
                            .child(
                                IconButton::new(
                                    ("vs-whisper-remove", index),
                                    "delete",
                                    format!("Delete {}", list.name),
                                )
                                .medium()
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.capturing = None;
                                        this.ask =
                                            Some(Ask::RemoveWhispers(on.clone(), remove.clone()));
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .children(lock)
                    .children(about.into_iter().map(small))
                    .into_any_element(),
            );
        }
        let full = lists.len() >= WhisperList::MOST;
        out.push(
            div()
                .flex()
                .items_center()
                .gap(theme::sp(12.))
                .child(
                    Button::new("vs-whisper-add", "Add whisper list")
                        .small()
                        .icon("add")
                        .icon_size(theme::sp(18.))
                        .disabled(full)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit_whispers(server.clone(), None, cx)
                        })),
                )
                .when(full, |d| {
                    d.child(small(format!(
                        "A server has room for {} lists.",
                        WhisperList::MOST
                    )))
                })
                .into_any_element(),
        );
    }

    /// Opens the editor on a list, or on a new one.
    pub fn edit_whispers(
        &mut self,
        server: String,
        list: Option<WhisperList>,
        cx: &mut Context<Self>,
    ) {
        self.capturing = None;
        let name = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Name")
                .placeholder("Raid leads")
        });
        let find = cx.new(|cx| {
            TextField::new(cx)
                .label("Find people")
                .placeholder("Find people")
        });
        if let Some(list) = &list {
            name.update(cx, |f, cx| f.set_value(&list.name, cx));
        }
        let changed = [&name, &find]
            .map(|f| cx.subscribe(f, |_: &mut Self, _, _: &FieldEvent, cx| cx.notify()));
        let mut editor = Editor {
            server,
            id: list.as_ref().map(|l| l.id.clone()),
            name,
            find,
            kind: Kind::People,
            people: Vec::new(),
            role: None,
            channel: None,
            _changed: changed,
        };
        match list.map(|l| l.target) {
            None => {}
            Some(WhisperTarget::People(users)) => editor.people = users,
            Some(WhisperTarget::Role(id)) => (editor.kind, editor.role) = (Kind::Role, Some(id)),
            Some(WhisperTarget::Channel(id)) => {
                (editor.kind, editor.channel) = (Kind::Channel, Some(id))
            }
        }
        self.whispers = Some(editor);
        cx.notify();
    }

    /// Keeps the list as it stands in the editor.
    fn save_whispers(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.whispers else { return };
        let name = WhisperList::name(editor.name.read(cx).value());
        let (Some(name), Some(target)) = (name, editor.target()) else {
            return;
        };
        let (server, id) = (editor.server.clone(), editor.id.clone());
        self.whispers = None;
        self.change_voice(
            |s| {
                let mut lists = s.whisper_lists(&server).to_vec();
                match lists.iter_mut().find(|l| Some(&l.id) == id.as_ref()) {
                    Some(list) => (list.name, list.target) = (name, target),
                    None => lists.extend(WhisperList::new(&name, target)),
                }
                s.set_whisper_lists(&server, lists);
            },
            cx,
        );
    }

    pub(super) fn remove_whispers(&self, server: &str, id: &str, cx: &App) -> Option<Confirm> {
        let settings = self.store(cx)?.voice();
        let list = settings.whisper_lists(server).iter().find(|l| l.id == id)?;
        Some(Confirm {
            title: "Delete whisper list".into(),
            body: format!("Delete “{}” and its key?", list.name).into(),
            label: "Delete".into(),
        })
    }

    fn change_editor(&mut self, f: impl FnOnce(&mut Editor), cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.whispers {
            f(editor);
            cx.notify();
        }
    }

    /// The dialog a list is made or changed in.
    pub(super) fn whisper_editor(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let server = self.whisper_server(cx);
        let editor = self.whispers.as_ref()?;
        // Its people, roles and channels are that server's.
        if server.as_ref() != Some(&editor.server) {
            self.whispers = None;
            return None;
        }
        let view = self.session.read(cx).voice_view()?.clone();
        let named = WhisperList::name(editor.name.read(cx).value()).is_some();
        let target = editor.target();
        let choice = match editor.kind {
            Kind::People => self.people_choice(editor, &view, cx),
            Kind::Role => {
                let mut roles: Vec<(String, String)> = (view.community.roles.iter())
                    .filter(|r| r.id != "everyone")
                    .map(|r| (r.id.clone(), r.name.clone()))
                    .collect();
                roles.push(("everyone".into(), "Everyone in voice".into()));
                one_of(
                    "vs-whisper-role",
                    "Role",
                    roles,
                    editor.role.as_ref(),
                    |e, id| e.role = Some(id),
                    cx,
                )
            }
            Kind::Channel => {
                let channels = (view.channels.iter().filter_map(model::channel))
                    .filter(|c| c.voice && c.details.afk.is_none())
                    .map(|c| (c.id.to_owned(), c.name.to_owned()))
                    .collect();
                one_of(
                    "vs-whisper-channel",
                    "Channel",
                    channels,
                    editor.channel.as_ref(),
                    |e, id| e.channel = Some(id),
                    cx,
                )
            }
        };
        let about = match &target {
            Some(target) => {
                let mut lines = reached(&view, target);
                if editor.kind != Kind::People {
                    lines.push(format!(
                        "A whisper reaches {} people at most.",
                        WhisperList::MOST_PEOPLE
                    ));
                }
                lines
            }
            None => vec!["Choose whom the list is for.".into()],
        };
        let kind = KINDS.iter().position(|(k, _)| *k == editor.kind);
        let this = cx.entity().downgrade();
        let title = match editor.id {
            Some(_) => "Edit whisper list",
            None => "New whisper list",
        };
        Some(
            Dialog::new("vs-whisper-editor", title, move |_, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.whispers = None;
                    cx.notify();
                });
            })
            .autofocus(&gpui::Focusable::focus_handle(editor.name.read(cx), cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(16.))
                    .child(field("Name", editor.name.clone()))
                    .child(field(
                        "Whisper to",
                        Segmented::new(
                            "vs-whisper-kind",
                            KINDS.map(|(_, label)| label),
                            kind.unwrap_or(0),
                        )
                        .on_change(style::owned(cx.listener(
                            |this, i: &usize, _, cx| {
                                let kind = KINDS[*i].0;
                                this.change_editor(|e| e.kind = kind, cx);
                            },
                        ))),
                    ))
                    .child(choice)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .children(about.into_iter().map(small)),
                    ),
            )
            .footer(
                Button::new("vs-whisper-cancel", "Cancel").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.whispers = None;
                        cx.notify();
                    },
                )),
            )
            .footer(
                Button::new("vs-whisper-save", "Save")
                    .primary()
                    .disabled(!named || target.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.save_whispers(cx))),
            )
            .into_any_element(),
        )
    }

    /// Boxes to tick for each person, those connected first.
    fn people_choice(&self, editor: &Editor, view: &View, cx: &Context<Self>) -> AnyElement {
        let all = people(view, &editor.people);
        let many = all.len() > FEW;
        let wanted = editor.find.read(cx).value().trim().to_lowercase();
        let found: Vec<_> = (all.into_iter())
            .filter(|(_, name, _)| !many || name.to_lowercase().contains(&wanted))
            .collect();
        let more = found.len() > LISTED;
        let full = editor.people.len() >= WhisperList::MOST_PEOPLE;
        let list = div()
            .id("vs-whisper-people")
            .flex()
            .flex_col()
            .gap(theme::sp(8.))
            .p(theme::sp(12.))
            .max_h(theme::sp(240.))
            .overflow_y_scroll()
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::SUNKEN)
            .when(found.is_empty(), |d| {
                d.child(small(if wanted.is_empty() {
                    "Nobody else has joined this server yet."
                } else {
                    "Nobody by that name."
                }))
            })
            .children(found.into_iter().take(LISTED).map(|(id, name, on)| {
                let ticked = editor.people.contains(&id);
                let label = if on {
                    name
                } else {
                    format!("{name} (offline)")
                };
                Checkbox::new(("vs-whisper-person", id as usize), ticked, label)
                    .disabled(full && !ticked)
                    .on_change(style::owned(cx.listener(move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.change_editor(
                            |e| {
                                e.people.retain(|p| *p != id);
                                if on {
                                    e.people.push(id);
                                }
                            },
                            cx,
                        );
                    })))
            }));
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(8.))
            .when(many, |d| d.child(editor.find.clone()))
            .child(list)
            .when(more, |d| {
                d.child(small(format!(
                    "The first {LISTED} are shown. Type a name to find someone else."
                )))
            })
            .when(full, |d| {
                d.child(small(format!(
                    "A list has room for {} people.",
                    WhisperList::MOST_PEOPLE
                )))
            })
            .into_any_element()
    }
}

/// A dropdown of a server's roles or channels, by id and name, starting
/// with a line that chooses none.
fn one_of(
    id: &'static str,
    label: &'static str,
    options: Vec<(String, String)>,
    chosen: Option<&String>,
    choose: impl Fn(&mut Editor, String) + 'static,
    cx: &Context<VoicePrefs>,
) -> AnyElement {
    let at = chosen.and_then(|c| options.iter().position(|(id, _)| id == c));
    let first = match (chosen, at) {
        // Chosen once, and no longer there.
        (Some(_), None) => "Gone from this server",
        _ => "Choose…",
    };
    let names: Vec<String> = std::iter::once(first.to_owned())
        .chain(options.iter().map(|(_, name)| name.clone()))
        .collect();
    select_field(
        label,
        Select::new(id, names, at.map_or(0, |i| i + 1))
            .large()
            .label(label)
            .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                if let Some((id, _)) = i.checked_sub(1).and_then(|i| options.get(i)) {
                    let id = id.clone();
                    this.change_editor(|e| choose(e, id), cx);
                }
            }))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::voice::{fixtures, scenes, session::VoiceSession};
    use gpui::TestAppContext;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Kept(RefCell<VoiceSettings>);

    impl Store for Kept {
        fn audio(&self) -> AudioPrefs {
            AudioPrefs::default()
        }
        fn save_audio(&self, _: &AudioPrefs) {}
        fn sounds(&self) -> sounds::Preferences {
            sounds::Preferences::default()
        }
        fn save_sounds(&self, _: &sounds::Preferences) {}
        fn sound_packs(&self) -> Vec<(String, String)> {
            Vec::new()
        }
        fn import_pack(&self, _: &Path) -> Result<sounds::Imported, String> {
            Err(String::new())
        }
        fn remove_pack(&self, _: &str) -> Result<(), &'static str> {
            Err("")
        }
        fn voice(&self) -> VoiceSettings {
            self.0.borrow().clone()
        }
        fn change_voice(&self, change: &mut dyn FnMut(&mut VoiceSettings)) {
            change(&mut self.0.borrow_mut());
        }
        fn away(&self) -> away::Preferences {
            away::Preferences {
                minutes: 0,
                mute: false,
            }
        }
        fn save_away(&self, _: away::Preferences) {}
        fn notify(&self, _: &str) -> ServerNotify {
            ServerNotify::default()
        }
    }

    fn prefs(cx: &mut TestAppContext) -> (Entity<VoicePrefs>, Entity<VoiceSession>, Rc<Kept>) {
        let kept = Rc::new(Kept::default());
        let session = cx.update(|cx| fixtures::session("whisper-lists", cx));
        let store = kept.clone();
        let of = session.clone();
        let prefs = cx.update(|cx| cx.new(|cx| VoicePrefs::new(of, cx).with_store(store)));
        (prefs, session, kept)
    }

    #[test]
    fn it_says_who_a_list_reaches_and_why_not() {
        let view = scenes::whisper_view("whisper-lists");
        let everyone = WhisperTarget::Role("everyone".into());
        assert_eq!(
            reached(&view, &WhisperTarget::people([1, 3, 4, 6])),
            [
                "Reaches now: ana and cara.",
                "Not in voice: dana.",
                "Take no whispers, or have an older Invid: eli.",
            ]
        );
        assert_eq!(
            reached(&view, &WhisperTarget::people([4]))[0],
            "Reaches nobody now."
        );
        assert_eq!(described(&view, &everyone), "Everyone in voice");
        assert_eq!(
            described(&view, &WhisperTarget::Role("raider".into())),
            "Everyone with the role Raider"
        );
        assert_eq!(
            described(&view, &WhisperTarget::Channel("gaming".into())),
            "Everyone in Gaming"
        );
        assert_eq!(
            described(&view, &WhisperTarget::Role("gone".into())),
            "A role that is gone"
        );
        let many: Vec<String> = (1..=9).map(|n| format!("p{n}")).collect();
        assert_eq!(named(&many), "p1, p2, p3, p4, p5, p6 and 3 more");
        // Not this person; someone the server forgot stays on the list.
        let all: Vec<u64> = people(&view, &[77]).iter().map(|p| p.0).collect();
        assert_eq!(all, [1, 3, 4, 6, 77]);
    }

    #[gpui::test]
    fn a_list_is_made_bound_renamed_and_removed(cx: &mut TestAppContext) {
        let (prefs, _, kept) = prefs(cx);
        prefs.update(cx, |p, cx| {
            p.edit_whispers("fns".into(), None, cx);
            // Nothing is kept without a name and someone to whisper to.
            p.save_whispers(cx);
            assert!(p.whispers.is_some());
            let name = p.whispers.as_ref().expect("the editor").name.clone();
            name.update(cx, |f, cx| f.set_value("Leads", cx));
            p.save_whispers(cx);
            assert!(p.whispers.is_some() && kept.voice().whisper_lists("fns").is_empty());
            p.change_editor(|e| e.people = vec![1, 3], cx);
            p.save_whispers(cx);
            assert!(p.whispers.is_none());
        });
        let list = kept.voice().whisper_lists("fns")[0].clone();
        assert_eq!(list.name, "Leads");
        assert_eq!(list.target, WhisperTarget::people([1, 3]));
        prefs.update(cx, |p, cx| {
            // Its key, recorded as a hotkey's is.
            p.capturing = Some(Capturing::Whisper(list.id.clone()));
            p.capture_keys("F6".into(), cx);
            assert_eq!(p.capturing, None);
            assert_eq!(kept.voice().whisper_keys(&list.id), Some("F6"));
            // Changing whom it is for keeps its id, and so its key.
            p.edit_whispers("fns".into(), Some(list.clone()), cx);
            let name = p.whispers.as_ref().expect("the editor").name.clone();
            name.update(cx, |f, cx| f.set_value("Raiders", cx));
            p.change_editor(
                |e| (e.kind, e.role) = (Kind::Role, Some("raider".into())),
                cx,
            );
            p.save_whispers(cx);
        });
        let changed = kept.voice().whisper_lists("fns").to_vec();
        assert_eq!(changed.len(), 1);
        assert_eq!(
            (&changed[0].id, changed[0].name.as_str()),
            (&list.id, "Raiders")
        );
        assert_eq!(changed[0].target, WhisperTarget::Role("raider".into()));
        assert_eq!(kept.voice().whisper_keys(&list.id), Some("F6"));
    }

    #[gpui::test]
    fn the_editor_closes_when_the_server_goes(cx: &mut TestAppContext) {
        let (prefs, session, _) = prefs(cx);
        prefs.update(cx, |p, cx| p.edit_whispers("fns".into(), None, cx));
        assert!(prefs.update(cx, |p, cx| p.whisper_editor(cx).is_some()));
        session.update(cx, |s, cx| s.end_all(cx));
        prefs.update(cx, |p, cx| {
            assert!(p.whisper_editor(cx).is_none() && p.whispers.is_none());
        });
    }
}
