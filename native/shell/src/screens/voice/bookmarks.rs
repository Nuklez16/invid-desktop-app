//! The bookmark manager (the "Manage bookmarks" design): bookmarks in
//! folders on the left, the selected one's settings on the right. It takes
//! the place of Voice's sidebar and main pane; the voice bar stays under the
//! tree. Folders, order and default channels stay on this computer; the
//! name and address sync with the account.
use super::{
    model,
    screen::{ConfirmRun, VoiceScreen},
    session::VoiceSession,
    style,
};
use crate::theme::{self, sp};
use crate::ui::{
    Button, Confirm, Icon, Keyboard as _, Select, Spaced, Switch, context_menu,
    text_field::{FieldChrome, FieldEvent, FieldKey, TextField},
};
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*,
};
use invid_core::bookmark_layout::{Channel, Folder, Layout, NameError, Spot};
use std::{cell::Cell, rc::Rc};

/// The most bookmarks kept, as the account keeps.
pub const MAX: usize = 20;
pub const FULL: &str = "You can keep up to 20 bookmarks";

/// A folder row: its id, its name, and whether it is open.
type FolderHead = (String, String, bool);

/// Where a dragged bookmark or folder would land.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Before or after a bookmark, in its folder.
    Before(String),
    After(String),
    /// Last in a folder, or last of the loose ones.
    Into(Option<String>),
    /// A folder dragged before another, or to the end.
    FolderBefore(Option<String>),
}

#[derive(Clone)]
struct BookmarkDrag(String);
#[derive(Clone)]
struct FolderDrag(String);

/// What a drag carries on screen: its name in a pill.
struct Held(SharedString);
impl Render for Held {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(sp(10.))
            .py(sp(4.))
            .border_1()
            .border_color(theme::ACCENT_LINE)
            .rounded(theme::RADIUS_PILL)
            .bg(theme::RAISED)
            .shadow(theme::shadow_pop())
            .text_size(theme::TEXT_CONTROL)
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.0.clone())
    }
}

pub struct Manager {
    pub open: bool,
    /// The selected bookmark, by address.
    pub selected: Option<String>,
    /// A bookmark added with + that has no address yet: it is saved once
    /// its address is valid.
    pub draft: bool,
    pub search: Entity<TextField>,
    pub name: Entity<TextField>,
    pub address: Entity<TextField>,
    /// A password to save for the selected bookmark; empty unless being
    /// typed. A saved one is never shown.
    pub password: Entity<TextField>,
    /// The bookmark whose password is being typed: "Save password" was
    /// turned on, or Replace was pressed.
    typing_password: Option<String>,
    pub folder_name: Entity<TextField>,
    /// The folder whose name is being edited.
    pub renaming: Option<String>,
    rename_cancelled: Rc<Cell<bool>>,
    /// What the fields were last filled from: a bookmark's address, or
    /// None for the draft.
    loaded: Option<Option<String>>,
    pub name_error: Option<String>,
    pub address_error: Option<String>,
    pub target: Option<Target>,
    pub tree_focus: FocusHandle,
    tree_scroll: ScrollHandle,
    editor_scroll: ScrollHandle,
    saving: bool,
}

impl Manager {
    pub fn new(window: &mut Window, cx: &mut Context<VoiceScreen>) -> (Self, Vec<Subscription>) {
        let search = cx.new(|cx| {
            TextField::new(cx)
                .placeholder("Search by name or address")
                .label("Search bookmarks")
                .leading_icon("search")
        });
        let name = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Name")
                .placeholder("Shown in your bookmarks")
        });
        let address = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Address")
                .placeholder("voice.example.com or 203.0.113.10")
        });
        let password = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Server password")
                .placeholder("Server password")
                .secret()
        });
        let cancelled = Rc::new(Cell::new(false));
        let escape = cancelled.clone();
        let folder_name = cx.new(|cx| {
            TextField::new(cx)
                .label("Folder name")
                .placeholder("Up to 64 characters")
                .on_key(move |key, window, cx| {
                    if key == FieldKey::Escape {
                        escape.set(true);
                        window.blur(cx);
                        return true;
                    }
                    false
                })
        });
        let mut subscriptions = vec![cx.observe(&search, |_, _, cx| cx.notify())];
        for field in [&name, &address] {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this: &mut VoiceScreen, _, e: &FieldEvent, window, cx| {
                    if matches!(e, FieldEvent::Blurred | FieldEvent::Submit) {
                        this.commit_fields(window, cx);
                    }
                },
            ));
        }
        subscriptions.push(cx.subscribe(
            &password,
            |this: &mut VoiceScreen, _, e: &FieldEvent, cx| match e {
                FieldEvent::Submit => this.save_password(cx),
                FieldEvent::Changed => cx.notify(),
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &folder_name,
            window,
            |this: &mut VoiceScreen, _, e: &FieldEvent, window, cx| match e {
                FieldEvent::Submit => window.blur(cx),
                FieldEvent::Blurred => this.commit_rename(cx),
                _ => {}
            },
        ));
        let manager = Self {
            open: false,
            selected: None,
            draft: false,
            search,
            name,
            address,
            password,
            typing_password: None,
            folder_name,
            renaming: None,
            rename_cancelled: cancelled,
            loaded: None,
            name_error: None,
            address_error: None,
            target: None,
            tree_focus: cx.focus_handle(),
            tree_scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
            saving: false,
        };
        (manager, subscriptions)
    }
}

/// As `on`, for a menu item.
fn act(
    cx: &Context<VoiceScreen>,
    f: impl Fn(&mut VoiceScreen, &mut Window, &mut Context<VoiceScreen>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = cx.entity().downgrade();
    move |window, cx| {
        let _ = this.update(cx, |this, cx| f(this, window, cx));
    }
}

/// Runs `f` on the screen from a handler that only has the app.
fn on<E: ?Sized>(
    cx: &Context<VoiceScreen>,
    f: impl Fn(&mut VoiceScreen, &mut Window, &mut Context<VoiceScreen>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let this = cx.entity().downgrade();
    move |_, window, cx| {
        let _ = this.update(cx, |this, cx| f(this, window, cx));
    }
}

fn folder_words(error: NameError) -> &'static str {
    match error {
        NameError::Blank => "A folder needs a name.",
        NameError::TooLong => "Folder names can be up to 64 characters.",
        NameError::Taken => "Another folder has that name.",
    }
}

/// A section card: a red bar and a display heading, then its body.
fn card(title: &'static str, body: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .p(sp(24.))
        .bg(theme::SURFACE)
        .border_1()
        .border_color(theme::BORDER)
        .rounded(theme::RADIUS_PANEL)
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(8.))
                .mb(sp(16.))
                .child(div().w(sp(4.)).h(sp(16.)).rounded(sp(1.)).bg(theme::ACCENT))
                .child(crate::ui::display_title(title)),
        )
        .child(body)
}

/// A labelled column in a card's two-column grid.
fn labelled(label: &'static str, field: impl IntoElement, error: Option<String>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(sp(6.))
        .child(
            div()
                .text_size(theme::TEXT_CONTROL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::TEXT_2)
                .child(label),
        )
        .child(field)
        .when_some(error, |d, error| {
            d.child(
                div()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::DANGER_TEXT)
                    .child(error),
            )
        })
}

fn badge(text: &'static str, colour: gpui::Rgba, tint: gpui::Rgba, line: gpui::Rgba) -> gpui::Div {
    div()
        .px(sp(6.))
        .py(sp(1.))
        .rounded(theme::RADIUS_CONTROL)
        .border_1()
        .border_color(line)
        .bg(tint)
        .child(
            Spaced::new(text)
                .uppercase()
                .weight(FontWeight::SEMIBOLD)
                .size(theme::TEXT_OVERLINE)
                .tracking(theme::OVERLINE_TRACKING)
                .color(colour),
        )
}

impl VoiceScreen {
    // ---- Opening and closing ---------------------------------------------------

    pub fn open_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let selected = session.bookmarks.layout.selected.clone().or_else(|| {
            session
                .viewed()
                .and_then(|i| session.saved.get(i))
                .map(|s| s.address.clone())
        });
        let m = &mut self.manager;
        m.open = true;
        m.selected = selected;
        m.draft = false;
        m.loaded = None;
        m.target = None;
        self.drop_typed_password(cx);
        self.browse.open = false;
        self.settle_page(cx);
        window.focus(&self.manager.tree_focus, cx);
        cx.notify();
    }

    pub fn close_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.leave_bookmarks(cx) {
            window.focus(&self.focus_handle(cx), cx);
        }
    }

    /// Closes the manager, leaving the keyboard where it is. Whether it was
    /// open.
    pub(super) fn leave_bookmarks(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.manager.open {
            return false;
        }
        self.manager.open = false;
        self.manager.draft = false;
        self.manager.renaming = None;
        self.drop_typed_password(cx);
        let selected = self.manager.selected.clone();
        self.session.update(cx, |s, cx| {
            if s.bookmarks.layout.selected != selected && selected.is_some() {
                let mut layout = s.bookmarks.layout.clone();
                layout.selected = selected;
                s.save_layout(layout, cx);
            }
        });
        self.settle_page(cx);
        cx.notify();
        true
    }

    /// Opens the manager with a bookmark selected.
    pub(super) fn edit_bookmark(
        &mut self,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.come_forward(cx);
        self.open_bookmarks(window, cx);
        self.select(address.to_owned(), window, cx);
    }

    /// The selected bookmark's place in the list, if it is still saved.
    fn selected_index(&self, cx: &App) -> Option<usize> {
        let session = self.session.read(cx);
        let address = self.manager.selected.as_ref()?;
        session.saved.iter().position(|s| &s.address == address)
    }

    fn select(&mut self, address: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.manager.selected.as_ref() != Some(&address) || self.manager.draft {
            self.manager.selected = Some(address);
            self.manager.draft = false;
            self.drop_typed_password(cx);
        }
        window.focus(&self.manager.tree_focus, cx);
        cx.notify();
    }

    fn connect_bookmark(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_bookmarks(window, cx);
        self.session.update(cx, |s, cx| {
            s.view_server(address, cx);
            // One that needs something says so on its page.
            let needs = s.server_signal(address).state == super::session::ServerState::Needs;
            if s.connection(address).is_none() && !needs {
                s.connect(address, None, None, cx);
            }
        });
    }

    fn disconnect_bookmark(&mut self, address: &str, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| s.disconnect(address, cx));
    }

    // ---- Changes ---------------------------------------------------------------

    /// What was typed for a bookmark's password is gone unless saved.
    fn drop_typed_password(&mut self, cx: &mut Context<Self>) {
        self.manager.typing_password = None;
        self.manager.password.update(cx, |f, cx| f.clear(cx));
    }

    /// "Save password" turned on, or Replace: asks for the password.
    fn type_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_typed_password(cx);
        self.manager.typing_password = self.manager.selected.clone();
        let handle = self.manager.password.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// "Save password" turned off, or Remove.
    fn forget_password(&mut self, cx: &mut Context<Self>) {
        self.drop_typed_password(cx);
        if let Some(address) = self.manager.selected.clone() {
            self.session.update(cx, |s, cx| {
                if s.bookmarks.password(&address).is_some() {
                    s.forget_password(&address, cx);
                }
            });
        }
        cx.notify();
    }

    /// Saves the password typed.
    fn save_password(&mut self, cx: &mut Context<Self>) {
        let typed = zeroize::Zeroizing::new(self.manager.password.read(cx).value().to_owned());
        let Some(address) = self.manager.typing_password.clone() else {
            return;
        };
        if typed.is_empty() {
            return;
        }
        self.drop_typed_password(cx);
        self.session
            .update(cx, |s, cx| s.save_password(&address, typed, cx));
        cx.notify();
    }

    /// "Save password": the switch, and under it the field for one, or that
    /// one is saved.
    fn password_setting(&self, address: &str, cx: &Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let signed_in = session.bookmarks.signed_in;
        let saved = session.bookmarks.password(address).cloned();
        let typing = self.manager.typing_password.as_deref() == Some(address);
        let this = cx.entity().downgrade();
        let switch = Switch::new("bm-password", saved.is_some() || typing, "Save password")
            .hint(
                "Connects without asking for this server's password. It is kept on this computer only, encrypted, and never synced.",
            )
            .disabled(address.is_empty() || !signed_in)
            .on_change(move |on, window, cx| {
                let _ = this.update(cx, |this, cx| match on {
                    true => this.type_password(window, cx),
                    false => this.forget_password(cx),
                });
            });
        let row = || {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(8.))
                .mt(sp(12.))
        };
        let under = match (typing, saved) {
            (true, saved) => Some(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w(sp(200.))
                            .max_w(sp(400.))
                            .child(self.manager.password.clone()),
                    )
                    .child(
                        Button::new("bm-password-save", "Save")
                            .primary()
                            .disabled(self.manager.password.read(cx).value().is_empty())
                            .on_click(on(cx, |this, _, cx| this.save_password(cx))),
                    )
                    .when(saved.is_some(), |d| {
                        d.child(
                            Button::new("bm-password-cancel", "Cancel")
                                .ghost()
                                .on_click(on(cx, |this, _, cx| {
                                    this.drop_typed_password(cx);
                                    cx.notify();
                                })),
                        )
                    }),
            ),
            (false, Some(saved)) => {
                let (icon, colour, words) = if saved.refused {
                    (
                        "warning",
                        theme::WARN,
                        "The server didn't accept the saved password. Replace it with the new one.",
                    )
                } else {
                    ("lock", theme::TEXT_3, "A password is saved.")
                };
                Some(
                    row()
                        .child(Icon::new(icon).size(sp(18.)).color(colour))
                        .child(
                            div()
                                .flex_1()
                                .min_w(sp(160.))
                                .text_size(theme::TEXT_CONTROL)
                                .text_color(theme::TEXT_2)
                                .child(words),
                        )
                        .child(
                            Button::new("bm-password-replace", "Replace")
                                .small()
                                .on_click(on(cx, |this, window, cx| {
                                    this.type_password(window, cx)
                                })),
                        )
                        .child(
                            Button::new("bm-password-remove", "Remove")
                                .small()
                                .danger(true)
                                .on_click(on(cx, |this, _, cx| this.forget_password(cx))),
                        ),
                )
            }
            (false, None) => None,
        };
        div().child(switch).children(under).into_any_element()
    }

    fn add_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).saved.len() >= MAX {
            return;
        }
        let m = &mut self.manager;
        m.draft = true;
        m.selected = None;
        m.loaded = None;
        self.drop_typed_password(cx);
        cx.notify();
        // Filled on the next render; Name takes the focus now.
        self.manager.name.update(cx, |f, cx| f.set_value("", cx));
        self.manager.address.update(cx, |f, cx| f.set_value("", cx));
        self.manager.loaded = Some(None);
        let handle = self.manager.name.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// Saves the Name and Address fields when one of them is left. A
    /// refused value keeps the saved one and says why under its field.
    pub(super) fn commit_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.manager.open || self.manager.saving {
            return;
        }
        // Moving between the two fields saves once, when both are left.
        let (name_f, addr_f) = (self.manager.name.clone(), self.manager.address.clone());
        if name_f.read(cx).is_focused(window) || addr_f.read(cx).is_focused(window) {
            return;
        }
        let name = name_f.read(cx).value().trim().to_owned();
        let address = addr_f.read(cx).value().trim().to_owned();
        if self.manager.draft {
            if address.is_empty() {
                return;
            }
            // A pasted invite link asks to join its server instead.
            let link = self.session.update(cx, |s, cx| s.paste_link(&address, cx));
            if let Some(taken) = link {
                self.manager.address_error = taken.err();
                if self.manager.address_error.is_none() {
                    self.manager.draft = false;
                    self.manager.loaded = None;
                }
                cx.notify();
                return;
            }
            self.manager.saving = true;
            let job = self
                .session
                .update(cx, |s, cx| s.add_bookmark(name, address, cx));
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    let m = &mut this.manager;
                    m.saving = false;
                    match result {
                        Ok(address) => {
                            m.draft = false;
                            m.address_error = None;
                            m.loaded = Some(Some(address.clone()));
                            m.selected = Some(address);
                        }
                        Err(words) => m.address_error = Some(words),
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let Some(index) = self.selected_index(cx) else {
            return;
        };
        let session = self.session.read(cx);
        let saved = session.saved[index].clone();
        let in_voice = (session.in_voice()).is_some_and(|l| l.address == saved.address);
        let same_address = invid_core::parse_address(&address)
            .is_some_and(|(h, p)| format!("{h}:{p}") == saved.address);
        if name == saved.name && same_address {
            self.manager.name_error = None;
            self.manager.address_error = None;
            cx.notify();
            return;
        }
        // Its Connection closes and another opens to the new address: not
        // under someone's voice.
        if in_voice && !same_address {
            self.manager.address_error = Some("Leave voice to change its address.".into());
            addr_f.update(cx, |f, cx| f.set_value(&saved.address, cx));
            cx.notify();
            return;
        }
        self.manager.saving = true;
        let job = self.session.update(cx, |s, cx| {
            s.edit_bookmark(saved.address.clone(), name, address, cx)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let m = &mut this.manager;
                m.saving = false;
                match result {
                    Ok(address) => {
                        m.name_error = None;
                        m.address_error = None;
                        m.selected = Some(address);
                        // Shown as saved (a blank name shows the address).
                        m.loaded = None;
                    }
                    Err(words) => {
                        m.address_error = Some(words);
                        let a = m.address.clone();
                        a.update(cx, |f, cx| f.set_value(&saved.address, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn change_layout(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Layout, &[String])) {
        self.session.update(cx, |s, cx| {
            let addresses = s.addresses();
            let mut layout = s.bookmarks.layout.clone();
            f(&mut layout, &addresses);
            s.save_layout(layout, cx);
        });
        cx.notify();
    }

    pub(super) fn add_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut id = None;
        self.change_layout(cx, |layout, _| {
            let name = layout.new_folder_name();
            id = layout.add_folder(&name).ok();
        });
        if let Some(id) = id {
            self.start_rename(id, window, cx);
        }
    }

    fn start_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .session
            .read(cx)
            .bookmarks
            .layout
            .folders
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.name.clone())
            .unwrap_or_default();
        self.manager.rename_cancelled.set(false);
        self.manager.renaming = Some(id);
        let field = self.manager.folder_name.clone();
        field.update(cx, |f, cx| f.set_value(&name, cx));
        window.focus(&field.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.manager.renaming.take() else {
            return;
        };
        if self.manager.rename_cancelled.replace(false) {
            cx.notify();
            return;
        }
        let name = self.manager.folder_name.read(cx).value().to_owned();
        let mut refused = None;
        self.change_layout(cx, |layout, _| {
            refused = layout.rename_folder(&id, &name).err();
        });
        if let Some(error) = refused {
            crate::ui::toast::show(
                crate::ui::Toast::danger("Couldn't rename the folder", folder_words(error)),
                cx,
            );
        }
    }

    fn ask_delete_folder(&mut self, id: String, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let tree = session.tree();
        let Some((folder, items)) = tree.folders.iter().find(|(f, _)| f.id == id) else {
            return;
        };
        if items.is_empty() {
            self.change_layout(cx, |layout, _| layout.delete_folder(&id));
            return;
        }
        let n = items.len();
        let body = format!(
            "Delete {}? Its {n} bookmark{} move{} out of the folder.",
            folder.name,
            if n == 1 { "" } else { "s" },
            if n == 1 { "s" } else { "" },
        );
        self.open_confirm(
            Confirm {
                title: "Delete folder".into(),
                body: body.into(),
                label: "Delete".into(),
            },
            ConfirmRun::DeleteFolder(id),
            cx,
        );
    }

    pub(super) fn delete_folder(&mut self, id: String, cx: &mut Context<Self>) {
        self.change_layout(cx, |layout, _| layout.delete_folder(&id));
    }

    fn ask_forget(&mut self, address: &str, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(saved) = session.saved.iter().find(|s| s.address == address).cloned() else {
            return;
        };
        self.open_confirm(
            Confirm {
                title: "Forget this server's identity".into(),
                body: format!(
                    "Forget the certificate and identity saved for {}? The next time you connect, you'll be asked about it as a new server.",
                    saved.label()
                )
                .into(),
                label: "Forget".into(),
            },
            ConfirmRun::ForgetIdentity(saved.address),
            cx,
        );
    }

    pub(super) fn move_to(&mut self, address: String, spot: Spot, cx: &mut Context<Self>) {
        self.change_layout(cx, |layout, addresses| {
            layout.move_bookmark(&address, spot, addresses)
        });
    }

    fn drop_on(&mut self, moving: String, cx: &mut Context<Self>) {
        let Some(target) = self.manager.target.take() else {
            return;
        };
        let session = self.session.read(cx);
        let tree = session.tree();
        let addresses = session.addresses();
        let spot = match target {
            Target::Before(a) => Spot::Before(a),
            Target::After(a) => {
                // Before the next one in its folder, else its folder's end.
                let Some(i) = addresses.iter().position(|x| *x == a) else {
                    return;
                };
                let (folder, list) = tree
                    .folders
                    .iter()
                    .find(|(_, items)| items.contains(&i))
                    .map(|(f, items)| (Some(f.id.clone()), items.clone()))
                    .unwrap_or((None, tree.loose.clone()));
                let at = list.iter().position(|x| *x == i).unwrap_or(0);
                match list.get(at + 1) {
                    Some(next) if addresses[*next] != moving => {
                        Spot::Before(addresses[*next].clone())
                    }
                    Some(_) => match list.get(at + 2) {
                        Some(next) => Spot::Before(addresses[*next].clone()),
                        None => Spot::End(folder),
                    },
                    None => Spot::End(folder),
                }
            }
            Target::Into(folder) => Spot::End(folder),
            Target::FolderBefore(_) => return,
        };
        self.move_to(moving, spot, cx);
    }

    fn nudge(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(address) = self.manager.selected.clone() else {
            return;
        };
        self.change_layout(cx, |layout, addresses| {
            layout.nudge(&address, up, addresses);
        });
    }

    fn folder_menu(
        &mut self,
        id: String,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use context_menu::Item;
        let rename = id.clone();
        let items = vec![
            Item::action(
                "Rename",
                act(cx, move |this, window, cx| {
                    this.start_rename(rename.clone(), window, cx)
                }),
            )
            .icon("edit"),
            Item::action(
                "Delete folder",
                act(cx, move |this, _, cx| {
                    this.ask_delete_folder(id.clone(), cx)
                }),
            )
            .icon("delete")
            .danger(true),
        ];
        context_menu::open(at, items, window, cx);
    }

    // ---- Drawing ---------------------------------------------------------------

    /// The manager in place of the sidebar and main pane.
    pub(super) fn bookmarks_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settle_selection(window, cx);
        let tree = self.bookmark_tree(window, cx);
        let editor = self.bookmark_editor(window, cx);
        div()
            .id("bookmarks")
            .flex()
            .size_full()
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape"
                    && this.confirm.is_none()
                    && !window
                        .context_stack()
                        .iter()
                        .any(|c| c.contains(crate::ui::text_field::CONTEXT))
                {
                    this.close_bookmarks(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(sp(320.))
                    .h_full()
                    .border_r_1()
                    .border_color(theme::BORDER)
                    .bg(theme::SUNKEN)
                    .child(tree)
                    .child(self.bar.clone())
                    .children(self.account.clone()),
            )
            .child(editor)
            .into_any_element()
    }

    /// Keeps the selection on a saved bookmark and the fields filled from it.
    fn settle_selection(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        if !self.manager.draft {
            let order = session.tree().order();
            let still = self
                .manager
                .selected
                .as_ref()
                .is_some_and(|a| session.saved.iter().any(|s| &s.address == a));
            if !still {
                self.manager.selected = order.first().map(|i| session.saved[*i].address.clone());
            }
        }
        let saved = self
            .manager
            .selected
            .as_ref()
            .and_then(|a| session.saved.iter().find(|s| &s.address == a))
            .cloned();
        let loaded = if self.manager.draft {
            None
        } else {
            self.manager.selected.clone()
        };
        if self.manager.loaded.as_ref() == Some(&loaded) {
            return;
        }
        let (name, address) = match (&saved, self.manager.draft) {
            (Some(s), false) => (s.name.clone(), s.address.clone()),
            _ => (String::new(), String::new()),
        };
        self.manager.name.update(cx, |f, cx| f.set_value(&name, cx));
        self.manager
            .address
            .update(cx, |f, cx| f.set_value(&address, cx));
        self.manager.name_error = None;
        self.manager.address_error = None;
        self.manager.loaded = Some(loaded);
    }

    fn bookmark_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let count = session.saved.len();
        let full = count >= MAX;
        let query = self.manager.search.read(cx).value().trim().to_lowercase();
        let tree = session.tree();
        let matches = |i: &usize| {
            let s = &session.saved[*i];
            query.is_empty()
                || s.label().to_lowercase().contains(&query)
                || s.address.to_lowercase().contains(&query)
        };
        let signed_in = session.bookmarks.signed_in;
        // Folders (open or not, with how many show), then the loose ones.
        let mut plan: Vec<(Option<FolderHead>, Vec<usize>)> = Vec::new();
        for (folder, items) in &tree.folders {
            let shown: Vec<usize> = items.iter().copied().filter(matches).collect();
            if !query.is_empty() && shown.is_empty() {
                continue;
            }
            let open = !query.is_empty() || !folder.collapsed;
            plan.push((Some((folder.id.clone(), folder.name.clone(), open)), shown));
        }
        plan.push((None, tree.loose.iter().copied().filter(matches).collect()));
        let mut rows: Vec<AnyElement> = Vec::new();
        for (folder, shown) in plan {
            match folder {
                Some((id, name, open)) => {
                    rows.push(self.folder_row(&id, &name, open, shown.len(), window, cx));
                    if open {
                        for i in shown {
                            rows.push(self.bookmark_row(i, true, cx));
                        }
                    }
                }
                None => {
                    for i in shown {
                        rows.push(self.bookmark_row(i, false, cx));
                    }
                }
            }
        }
        if self.manager.draft {
            rows.push(self.draft_row());
        }
        let empty_search = !query.is_empty() && rows.is_empty();
        // Dropping below the last row: out of any folder, at the end.
        let loose_end = self.manager.target == Some(Target::Into(None));
        let end_zone = div()
            .id("bm-end")
            .flex_1()
            .min_h(sp(32.))
            .when(loose_end, |d| d.border_t_2().border_color(theme::ACCENT))
            .on_drag_move::<BookmarkDrag>(cx.listener(
                |this, e: &gpui::DragMoveEvent<BookmarkDrag>, _, cx| {
                    if e.bounds.contains(&e.event.position)
                        && this.manager.target != Some(Target::Into(None))
                    {
                        this.manager.target = Some(Target::Into(None));
                        cx.notify();
                    }
                },
            ))
            .on_drop::<BookmarkDrag>(cx.listener(|this, d: &BookmarkDrag, _, cx| {
                this.drop_on(d.0.clone(), cx);
                cx.notify();
            }))
            .on_drag_move::<FolderDrag>(cx.listener(
                |this, e: &gpui::DragMoveEvent<FolderDrag>, _, cx| {
                    if e.bounds.contains(&e.event.position) {
                        this.manager.target = Some(Target::FolderBefore(None));
                        cx.notify();
                    }
                },
            ))
            .on_drop::<FolderDrag>(cx.listener(|this, d: &FolderDrag, _, cx| {
                let id = d.0.clone();
                this.manager.target = None;
                this.change_layout(cx, |layout, _| layout.move_folder(&id, None));
            }));
        let header = div()
            .flex()
            .flex_col()
            .gap(sp(12.))
            .px(sp(16.))
            .pt(sp(16.))
            .pb(sp(12.))
            .border_b_1()
            .border_color(theme::BORDER)
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                crate::ui::display_title("Bookmarks")
                                    .weight(FontWeight::EXTRA_BOLD),
                            )
                            .child(
                                div()
                                    .mt(sp(2.))
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .child(if signed_in || count == 0 {
                                        format!("{count} of {MAX} saved")
                                    } else {
                                        format!(
                                            "{count} of {MAX} saved · Sign in to sync bookmarks"
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(sp(4.))
                            .child(
                                Button::new("bm-add", "")
                                    .icon("add")
                                    .icon_size(sp(16.))
                                    .small()
                                    .square()
                                    .disabled(full)
                                    .title(if full { FULL } else { "Add a server" })
                                    .on_click(on(cx, |this, window, cx| {
                                        this.add_draft(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("bm-add-folder", "")
                                    .icon("create_new_folder")
                                    .icon_size(sp(16.))
                                    .small()
                                    .square()
                                    .title("Add a folder")
                                    .on_click(on(cx, |this, window, cx| {
                                        this.add_folder(window, cx)
                                    })),
                            ),
                    ),
            )
            .child(self.manager.search.clone());
        let list = div()
            .id("bm-tree")
            .role(gpui::Role::Tree)
            .aria_label(SharedString::from("Bookmarks"))
            .track_focus(&self.manager.tree_focus)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                let k = &e.keystroke;
                if k.modifiers.alt && (k.key == "up" || k.key == "down") {
                    this.nudge(k.key == "up", cx);
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.manager.tree_scroll)
            .p(sp(8.))
            .gap(sp(2.))
            .children(rows)
            .when(empty_search, |d| {
                d.child(
                    div()
                        .m(sp(8.))
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_3)
                        .child(format!(
                            "No bookmarks match “{}”.",
                            self.manager.search.read(cx).value().trim()
                        )),
                )
            })
            .child(end_zone);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(list)
            .into_any_element()
    }

    fn folder_row(
        &mut self,
        id: &str,
        name: &str,
        open: bool,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let renaming = self.manager.renaming.as_deref() == Some(id);
        let target_into = self.manager.target == Some(Target::Into(Some(id.to_owned())));
        let target_before = self.manager.target == Some(Target::FolderBefore(Some(id.to_owned())));
        let (toggle, menu, drag, into, before, drop_b, drop_f) = (
            id.to_owned(),
            id.to_owned(),
            id.to_owned(),
            id.to_owned(),
            id.to_owned(),
            id.to_owned(),
            id.to_owned(),
        );
        let _ = window;
        div()
            .id(SharedString::from(format!("bm-folder-{id}")))
            .keyboard()
            .role(gpui::Role::TreeItem)
            .aria_label(SharedString::from(name.to_owned()))
            .flex()
            .items_center()
            .gap(sp(6.))
            .h(sp(32.))
            .px(sp(8.))
            .mt(sp(4.))
            .rounded(theme::RADIUS_CONTROL)
            .text_color(theme::TEXT_3)
            .cursor_pointer()
            .hover(|s| s.bg(theme::RAISED))
            .when(target_into, |d| {
                d.bg(theme::ACCENT_TINT)
                    .border_1()
                    .border_dashed()
                    .border_color(theme::ACCENT_LINE)
            })
            .when(target_before, |d| {
                d.border_t_2().border_color(theme::ACCENT)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let id = toggle.clone();
                this.change_layout(cx, |layout, _| {
                    let collapsed = layout.folders.iter().any(|f| f.id == id && !f.collapsed);
                    layout.set_collapsed(&id, collapsed);
                });
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    this.folder_menu(menu.clone(), e.position, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_drag(FolderDrag(drag), {
                let name = SharedString::from(name.to_owned());
                move |_, _, _, cx| cx.new(|_| Held(name.clone()))
            })
            .on_drag_move::<BookmarkDrag>(cx.listener(
                move |this, e: &gpui::DragMoveEvent<BookmarkDrag>, _, cx| {
                    let target = Some(Target::Into(Some(into.clone())));
                    if e.bounds.contains(&e.event.position) && this.manager.target != target {
                        this.manager.target = target;
                        cx.notify();
                    }
                },
            ))
            .on_drop::<BookmarkDrag>(cx.listener(move |this, d: &BookmarkDrag, _, cx| {
                let _ = &drop_b;
                this.drop_on(d.0.clone(), cx);
                cx.notify();
            }))
            .on_drag_move::<FolderDrag>(cx.listener(
                move |this, e: &gpui::DragMoveEvent<FolderDrag>, _, cx| {
                    let target = Some(Target::FolderBefore(Some(before.clone())));
                    if e.bounds.contains(&e.event.position) && this.manager.target != target {
                        this.manager.target = target;
                        cx.notify();
                    }
                },
            ))
            .on_drop::<FolderDrag>(cx.listener(move |this, d: &FolderDrag, _, cx| {
                let (moving, before) = (d.0.clone(), drop_f.clone());
                this.manager.target = None;
                this.change_layout(cx, |layout, _| layout.move_folder(&moving, Some(&before)));
            }))
            .child(
                Icon::new(if open { "expand_more" } else { "chevron_right" })
                    .size(sp(16.))
                    .color(theme::TEXT_3),
            )
            .child(
                Icon::new(if open { "folder_open" } else { "folder" })
                    .size(sp(16.))
                    .color(theme::TEXT_3),
            )
            .child(if renaming {
                div()
                    .id("bm-rename")
                    .flex_1()
                    .min_w_0()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(self.manager.folder_name.clone())
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(crate::ui::overline(name.to_owned()))
                    .into_any_element()
            })
            .child(
                div()
                    .text_size(theme::TEXT_OVERLINE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    fn draft_row(&self) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(sp(10.))
            .px(sp(8.))
            .py(sp(6.))
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::OVERLAY)
            .child(style::tile("?", 28., 12., theme::RADIUS_CONTROL))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Untitled bookmark"),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child("Add an address to save it"),
                    ),
            )
            .into_any_element()
    }

    fn bookmark_row(&mut self, i: usize, in_folder: bool, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let saved = session.saved[i].clone();
        let label = saved.label().to_owned();
        let live = (session.connection(&saved.address)).is_some_and(|l| l.phase.is_none());
        let selected =
            !self.manager.draft && self.manager.selected.as_ref() == Some(&saved.address);
        let signed_in = session.bookmarks.signed_in;
        let conflict = signed_in && session.bookmarks.conflict(&saved.address).is_some();
        let cloud = !conflict && session.bookmarks.synced(&saved.address);
        let before = self.manager.target == Some(Target::Before(saved.address.clone()));
        let after = self.manager.target == Some(Target::After(saved.address.clone()));
        let (open, pick, menu, drag_a, over) = (
            saved.address.clone(),
            saved.address.clone(),
            saved.address.clone(),
            saved.address.clone(),
            saved.address.clone(),
        );
        let mark = |icon: &'static str, colour: gpui::Rgba, tip: &'static str, id: &'static str| {
            div()
                .id(SharedString::from(format!("bm-{id}-{i}")))
                .flex_none()
                .tooltip(crate::ui::tooltip(tip))
                .child(Icon::new(icon).size(sp(16.)).color(colour))
        };
        div()
            .id(("bm-row", i))
            .keyboard()
            .role(gpui::Role::TreeItem)
            .aria_label(SharedString::from(label.clone()))
            .aria_selected(selected)
            .relative()
            .flex()
            .items_center()
            .gap(sp(10.))
            .py(sp(6.))
            .pr(sp(8.))
            .pl(sp(if in_folder { 30. } else { 8. }))
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .when(selected, |d| d.bg(theme::OVERLAY))
            .when(!selected, |d| d.hover(|s| s.bg(theme::RAISED)))
            .when(before, |d| d.border_t_2().border_color(theme::ACCENT))
            .when(after, |d| d.border_b_2().border_color(theme::ACCENT))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if e.click_count() >= 2 {
                    this.connect_bookmark(&open, window, cx);
                } else {
                    this.select(pick.clone(), window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    this.select(menu.clone(), window, cx);
                    let items = super::menus::server_items(this, &cx.entity(), &menu, cx);
                    context_menu::open_wide(e.position, items, false, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_drag(BookmarkDrag(drag_a), {
                let label = SharedString::from(label.clone());
                move |_, _, _, cx| cx.new(|_| Held(label.clone()))
            })
            .on_drag_move::<BookmarkDrag>(cx.listener(
                move |this, e: &gpui::DragMoveEvent<BookmarkDrag>, _, cx| {
                    if !e.bounds.contains(&e.event.position) {
                        return;
                    }
                    let middle = e.bounds.origin.y + e.bounds.size.height / 2.;
                    let target = if e.event.position.y < middle {
                        Target::Before(over.clone())
                    } else {
                        Target::After(over.clone())
                    };
                    if this.manager.target.as_ref() != Some(&target) {
                        this.manager.target = Some(target);
                        cx.notify();
                    }
                },
            ))
            .on_drop::<BookmarkDrag>(cx.listener(|this, d: &BookmarkDrag, _, cx| {
                this.drop_on(d.0.clone(), cx);
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(style::tile(
                        model::server_initials(&label),
                        28.,
                        12.,
                        theme::RADIUS_CONTROL,
                    ))
                    .when(live, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(sp(-3.))
                                .bottom(sp(-3.))
                                .size(sp(10.))
                                .rounded(theme::RADIUS_PILL)
                                .bg(theme::ONLINE)
                                .border_2()
                                .border_color(theme::SUNKEN),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .truncate()
                            .child(saved.address.clone()),
                    ),
            )
            .when(conflict, |d| {
                d.child(mark(
                    "warning",
                    theme::WARN,
                    "Changed on two devices",
                    "conflict",
                ))
            })
            .when(cloud, |d| {
                d.child(mark(
                    "cloud_done",
                    theme::TEXT_3,
                    "Synced with your account",
                    "cloud",
                ))
            })
            .into_any_element()
    }

    fn bookmark_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let back = div()
            .id("bm-back")
            .keyboard()
            .role(gpui::Role::Link)
            .flex()
            .flex_none()
            .self_start()
            .items_center()
            .gap(sp(6.))
            .h(sp(28.))
            .pl(sp(4.))
            .pr(sp(8.))
            .ml(sp(-4.))
            .rounded(theme::RADIUS_CONTROL)
            .text_size(theme::TEXT_CONTROL)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::TEXT_2)
            .cursor_pointer()
            .hover(|s| s.bg(theme::RAISED))
            .on_click(cx.listener(|this, _, window, cx| this.close_bookmarks(window, cx)))
            .child(Icon::new("arrow_back").size(sp(16.)).color(theme::TEXT_2))
            .child("Back to voice");
        let session = self.session.read(cx);
        let index = self.selected_index(cx);
        let body: Vec<AnyElement> = match (index, self.manager.draft) {
            (_, true) => self.editor_body(None, window, cx),
            (Some(i), false) => self.editor_body(Some(i), window, cx),
            (None, false) => {
                let full = session.saved.len() >= MAX;
                vec![
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(sp(12.))
                        .child(crate::ui::EmptyState::new(
                            "bookmarks",
                            "No bookmarks yet",
                            "Save the servers you use, then sort them into folders.",
                        ))
                        .child(
                            Button::new("bm-empty-add", "Add a server")
                                .primary()
                                .icon("add")
                                .disabled(full)
                                .on_click(on(cx, |this, window, cx| this.add_draft(window, cx))),
                        )
                        .into_any_element(),
                ]
            }
        };
        div()
            .id("bm-editor")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.manager.editor_scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(24.))
                    .w_full()
                    .max_w(sp(880.))
                    .mx_auto()
                    .px(sp(32.))
                    .pt(sp(24.))
                    .pb(sp(32.))
                    .child(back)
                    .children(body)
                    .child(
                        div()
                            .text_center()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child("Changes save as you go. Drag bookmarks in the list to reorder them or move them between folders."),
                    ),
            )
            .into_any_element()
    }

    fn editor_body(
        &mut self,
        index: Option<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let session = self.session.read(cx);
        let saved = index.and_then(|i| session.saved.get(i)).cloned();
        let address = saved
            .as_ref()
            .map(|s| s.address.clone())
            .unwrap_or_default();
        let label = saved
            .as_ref()
            .map(|s| s.label().to_owned())
            .unwrap_or_else(|| "Untitled bookmark".into());
        let live = session.connection(&address).is_some();
        let connected = (session.connection(&address)).is_some_and(|l| l.phase.is_none());
        let stays = session.stays(&address);
        let info = session.bookmarks.info(&address).cloned();
        let synced = saved.is_some() && session.bookmarks.synced(&address);
        let conflict = if session.bookmarks.signed_in {
            session.bookmarks.conflict(&address).cloned()
        } else {
            None
        };
        let layout = &session.bookmarks.layout;
        let tree = session.tree();
        let folder_at = index.and_then(|i| {
            tree.folders
                .iter()
                .position(|(_, items)| items.contains(&i))
        });
        let folder_ids: Vec<String> = tree.folders.iter().map(|(f, _)| f.id.clone()).collect();
        let folder_names: Vec<String> = std::iter::once("No folder".to_owned())
            .chain(tree.folders.iter().map(|(f, _)| f.name.clone()))
            .collect();
        let mut channels: Vec<Channel> = layout.seen.get(&address).cloned().unwrap_or_default();
        let chosen = layout.channels.get(&address).cloned();
        if let Some(c) = &chosen
            && !channels.iter().any(|x| x.id == c.id)
        {
            channels.push(c.clone());
        }
        let channel_at = chosen
            .as_ref()
            .and_then(|c| channels.iter().position(|x| x.id == c.id))
            .map_or(0, |i| i + 1);
        let channel_names: Vec<String> = std::iter::once("The server's default".to_owned())
            .chain(channels.iter().map(|c| c.name.clone()))
            .collect();
        let account = session.bookmarks.account.clone();
        let mut out = Vec::new();

        // The header: tile, name, address, badges, Connect.
        let tile = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(sp(56.))
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::OVERLAY)
            .child(
                Spaced::new(model::server_initials(&label))
                    .font(theme::display_font())
                    .weight(FontWeight::EXTRA_BOLD)
                    .size(sp(22.))
                    .tracking(0.04),
            );
        let mut badges = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(sp(8.))
            .mt(sp(6.))
            .child(
                div()
                    .font(theme::mono_font())
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(if address.is_empty() {
                        "No address yet".to_owned()
                    } else {
                        address.clone()
                    }),
            );
        if connected {
            badges = badges.child(badge(
                "Connected",
                theme::ONLINE,
                theme::ONLINE_TINT,
                gpui::rgba(0x4ade8073),
            ));
        }
        if synced && conflict.is_none() {
            badges = badges.child(badge(
                "Synced",
                theme::TEXT_2,
                theme::OVERLAY,
                theme::CONTROL_BORDER,
            ));
        }
        let cta = index.map(|_| {
            let address = address.clone();
            if live {
                Button::new("bm-disconnect", "Disconnect")
                    .primary()
                    .icon("call_end")
                    .on_click(on(cx, move |this, _, cx| {
                        this.disconnect_bookmark(&address, cx)
                    }))
            } else {
                Button::new("bm-connect", "Connect")
                    .primary()
                    .icon("link")
                    .on_click(on(cx, move |this, window, cx| {
                        this.connect_bookmark(&address, window, cx)
                    }))
            }
        });
        out.push(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(16.))
                .child(tile)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(sp(240.))
                        .child(
                            div()
                                .font(theme::display_font())
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_size(sp(28.))
                                .line_height(sp(31.))
                                .truncate()
                                .child(label.to_uppercase()),
                        )
                        .child(badges),
                )
                .children(cta)
                .into_any_element(),
        );

        // A sync conflict: both versions, and the choice.
        if let Some(c) = conflict {
            let side = |title: &'static str, side: &Option<invid_core::bookmarks_sync::Side>| {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .p(sp(10.))
                    .rounded(theme::RADIUS_CONTROL)
                    .bg(theme::SURFACE)
                    .border_1()
                    .border_color(theme::BORDER)
                    .child(crate::ui::overline(title))
                    .child(match side {
                        Some(s) => div()
                            .flex()
                            .flex_col()
                            .mt(sp(4.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(s.name.clone()),
                            )
                            .child(
                                div()
                                    .font(theme::mono_font())
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .child(format!("{}:{}", s.host, s.port)),
                            ),
                        None => div().mt(sp(4.)).text_color(theme::TEXT_3).child("Removed"),
                    })
            };
            let removed = c.here.is_none() || c.there.is_none();
            let (keep_label, take_label, words) = if removed {
                (
                    if c.here.is_none() {
                        "Remove it"
                    } else {
                        "Keep it"
                    },
                    if c.here.is_none() {
                        "Keep it"
                    } else {
                        "Remove it"
                    },
                    if c.here.is_none() {
                        "You removed this bookmark here, and another device changed it since. Choose whether to keep it. Nothing is changed until you do."
                    } else {
                        "Another device removed this bookmark, and it changed here since. Choose whether to keep it. Nothing is changed until you do."
                    },
                )
            } else {
                (
                    "Keep this computer's",
                    "Use the other device's",
                    "This computer and another device both changed this bookmark since the last sync. Choose which version to keep. Nothing is overwritten until you do.",
                )
            };
            let (keep_id, take_id) = (c.server_id.clone(), c.server_id.clone());
            out.push(
                div()
                    .flex()
                    .gap(sp(12.))
                    .p(sp(16.))
                    .rounded(theme::RADIUS_PANEL)
                    .bg(theme::WARN_TINT)
                    .border_1()
                    .border_color(gpui::rgba(0xfbbf2473))
                    .id("bm-conflict")
                    .role(gpui::Role::Alert)
                    .child(Icon::new("warning").size(sp(20.)).color(theme::WARN))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Changed on two devices"),
                            )
                            .child(
                                div()
                                    .mt(sp(2.))
                                    .text_size(theme::TEXT_CONTROL)
                                    .text_color(theme::TEXT_2)
                                    .child(words),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(sp(8.))
                                    .mt(sp(12.))
                                    .child(side("This computer", &c.here))
                                    .child(side("Other device", &c.there)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(sp(8.))
                                    .mt(sp(12.))
                                    .child(
                                        Button::new("bm-keep-here", keep_label).small().on_click(
                                            on(cx, move |this, _, cx| {
                                                let id = keep_id.clone();
                                                this.session
                                                    .update(cx, |s, cx| s.choose(id, true, cx))
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new("bm-take-there", take_label).small().on_click(
                                            on(cx, move |this, _, cx| {
                                                let id = take_id.clone();
                                                this.session
                                                    .update(cx, |s, cx| s.choose(id, false, cx))
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        // Connection.
        let folder_select = Select::new("bm-folder", folder_names, folder_at.map_or(0, |f| f + 1))
            .large()
            .disabled(saved.is_none())
            .on_change(on_index(cx, move |this, picked, cx| {
                let Some(address) = this.manager.selected.clone() else {
                    return;
                };
                let spot = Spot::End(
                    picked
                        .checked_sub(1)
                        .and_then(|f| folder_ids.get(f).cloned()),
                );
                this.move_to(address, spot, cx);
            }));
        let signs_in = div()
            .flex()
            .items_center()
            .gap(sp(8.))
            .h(theme::CONTROL_LG)
            .px(sp(12.))
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::CANVAS)
            .border_1()
            .border_color(theme::BORDER)
            .text_color(theme::TEXT_2)
            .child(
                Icon::new("verified_user")
                    .size(sp(18.))
                    .color(theme::TEXT_3),
            )
            .child(match account {
                Some(name) => format!("Your Invid account ({name})"),
                None => "Your Invid account".to_owned(),
            });
        out.push(
            card(
                "Connection",
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(16.))
                    .child(
                        div()
                            .flex()
                            .gap(sp(16.))
                            .child(labelled("Name", self.manager.name.clone(), self.manager.name_error.clone()))
                            .child(labelled(
                                "Address",
                                self.manager.address.clone(),
                                self.manager.address_error.clone(),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(sp(16.))
                            .child(labelled("Folder", folder_select, None))
                            .child(labelled("Signs in as", signs_in, None)),
                    )
                    .child(
                        div()
                            .mt(sp(-4.))
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child("The server sees your name and picture, never your Invid password or session. Only the name and address sync to your other devices."),
                    ),
            )
            .into_any_element(),
        );

        // When you connect.
        let picker_ids: Vec<Channel> = channels.clone();
        let channel_select = Select::new("bm-channel", channel_names, channel_at)
            .large()
            .disabled(saved.is_none())
            .on_change(on_index(cx, move |this, picked, cx| {
                let Some(address) = this.manager.selected.clone() else {
                    return;
                };
                let channel = picked
                    .checked_sub(1)
                    .and_then(|i| picker_ids.get(i).cloned());
                this.change_layout(cx, |layout, _| match channel {
                    Some(c) => {
                        layout.channels.insert(address.clone(), c);
                    }
                    None => {
                        layout.channels.remove(&address);
                    }
                });
            }));
        let stays_switch = {
            let this = cx.entity().downgrade();
            Switch::new("bm-stays", stays, "Stay connected")
                .hint(
                    "Shows who is in voice, new messages and mentions while you look at another server. If the server has a password, save it too, or you're asked for it after a restart.",
                )
                .disabled(saved.is_none())
                .on_change(move |on, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(address) = this.manager.selected.clone() {
                            this.session
                                .update(cx, |s, cx| s.set_stays(&address, on, cx));
                        }
                    });
                })
        };
        let password = self.password_setting(&address, cx);
        out.push(
            card(
                "When you connect",
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div().flex().gap(sp(16.)).child(labelled("Default channel", channel_select, None)).child(
                            div().flex_1().min_w_0().pt(sp(26.)).text_size(theme::TEXT_META).text_color(theme::TEXT_3).child(
                                if channels.is_empty() {
                                    "Connect once to choose from this server's channels."
                                } else {
                                    "Joined when you connect, unless you're going back where Invid Desktop closed."
                                },
                            ),
                        ),
                    )
                    .child(
                        div()
                            .mt(sp(20.))
                            .pt(sp(16.))
                            .border_t_1()
                            .border_color(theme::BORDER)
                            .child(stays_switch),
                    )
                    .child(
                        div()
                            .mt(sp(16.))
                            .pt(sp(16.))
                            .border_t_1()
                            .border_color(theme::BORDER)
                            .child(password),
                    ),
            )
            .into_any_element(),
        );

        // Trust.
        let pinned = info.as_ref().and_then(|i| i.pin.clone());
        let server_id = info.as_ref().and_then(|i| i.server_id.clone());
        let fresh = pinned.is_none();
        let row = |term: &'static str, value: AnyElement| {
            div()
                .flex()
                .gap(sp(16.))
                .child(
                    div()
                        .w(sp(160.))
                        .flex_none()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_3)
                        .child(term),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let mono = |text: String| {
            div()
                .font(theme::mono_font())
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_2)
                .child(text)
                .into_any_element()
        };
        let (forgets, removes) = (saved.clone(), saved.clone());
        out.push(
            card(
                "Trust",
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(12.))
                    .child(row(
                        "Certificate",
                        match &pinned {
                            Some(p) => mono(p.clone()),
                            None => mono("Not seen yet".into()),
                        },
                    ))
                    .child(row(
                        "Server ID",
                        mono(server_id.unwrap_or_else(|| "Assigned on first connect".into())),
                    ))
                    .child(row(
                        "Status",
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(6.))
                            .text_size(theme::TEXT_CONTROL)
                            .text_color(theme::TEXT_2)
                            .child(
                                Icon::new(if fresh { "gpp_maybe" } else { "verified_user" })
                                    .size(sp(16.))
                                    .color(if fresh { theme::WARN } else { theme::ONLINE }),
                            )
                            .child(if fresh {
                                "Asked about on first connect"
                            } else {
                                "Pinned on first connect"
                            })
                            .into_any_element(),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(sp(8.))
                            .mt(sp(8.))
                            .pt(sp(16.))
                            .border_t_1()
                            .border_color(theme::BORDER)
                            .child(
                                Button::new("bm-forget", "Forget this server's identity")
                                    .ghost()
                                    .icon("gpp_maybe")
                                    .disabled(fresh || forgets.is_none())
                                    .on_click(on(cx, move |this, _, cx| {
                                        if let Some(s) = &forgets {
                                            this.ask_forget(&s.address, cx);
                                        }
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("bm-remove", "Remove bookmark")
                                    .danger(true)
                                    .icon("bookmark_remove")
                                    .disabled(index.is_none())
                                    .on_click(on(cx, move |this, _, cx| {
                                        if let Some(s) = &removes {
                                            this.ask_remove(&s.address, cx);
                                        }
                                    })),
                            ),
                    ),
            )
            .into_any_element(),
        );
        out
    }
}

/// As `on`, for a select's picked index.
fn on_index(
    cx: &Context<VoiceScreen>,
    f: impl Fn(&mut VoiceScreen, usize, &mut Context<VoiceScreen>) + 'static,
) -> impl Fn(usize, &mut Window, &mut App) + 'static {
    let this = cx.entity().downgrade();
    move |picked, _, cx| {
        let _ = this.update(cx, |this, cx| f(this, picked, cx));
    }
}

/// The bookmarks as the server rail and All servers show them, in the
/// manager's order: each folder's under it, then the loose ones. Empty
/// folders are left out.
pub fn groups(session: &VoiceSession) -> Vec<(Option<Folder>, Vec<usize>)> {
    let tree = session.tree();
    let mut out: Vec<(Option<Folder>, Vec<usize>)> = tree
        .folders
        .into_iter()
        .filter(|(_, items)| !items.is_empty())
        .map(|(f, items)| (Some(f), items))
        .collect();
    if !tree.loose.is_empty() {
        out.push((None, tree.loose));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    /// The voice screen with the manager open on the design's bookmarks.
    fn open<'a>(
        cx: &'a mut TestAppContext,
        state: &str,
    ) -> (Entity<VoiceScreen>, &'a mut VisualTestContext) {
        cx.update(crate::ui::init);
        let state = state.to_owned();
        let (screen, cx) = cx.add_window_view(move |window, cx| {
            let session = super::super::fixtures::session(&state, cx);
            VoiceScreen::new(session, window, cx)
        });
        screen.update_in(cx, |s, window, cx| s.open_bookmarks(window, cx));
        frame(cx);
        (screen, cx)
    }

    fn frame(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    fn names(screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext) -> Vec<String> {
        screen.read_with(cx, |s, cx| {
            s.session
                .read(cx)
                .saved
                .iter()
                .map(|b| b.name.clone())
                .collect()
        })
    }

    /// Types into a field, then leaves it for the tree.
    fn type_and_leave(
        screen: &Entity<VoiceScreen>,
        field: fn(&Manager) -> Entity<TextField>,
        text: &str,
        cx: &mut VisualTestContext,
    ) {
        screen.update_in(cx, |s, window, cx| {
            let f = field(&s.manager);
            f.update(cx, |f, cx| f.set_value(text, cx));
            let tree = s.manager.tree_focus.clone();
            window.focus(&tree, cx);
            s.commit_fields(window, cx);
        });
        frame(cx);
    }

    #[gpui::test]
    fn a_password_is_saved_replaced_and_removed(cx: &mut TestAppContext) {
        let (screen, cx) = open(cx, "voice-bookmarks");
        const COMMS: &str = "voice.invid.au:9987";
        let kept = |screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext| {
            screen.read_with(cx, |s, cx| s.session.read(cx).kept_passwords.take())
        };
        let saved = |screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext| {
            screen.read_with(cx, |s, cx| {
                s.session.read(cx).bookmarks.password(COMMS).is_some()
            })
        };
        // Turned on it asks for one, and saves nothing yet.
        screen.update_in(cx, |s, window, cx| s.type_password(window, cx));
        frame(cx);
        cx.simulate_input("hush");
        assert!(!saved(&screen, cx) && kept(&screen, cx).is_empty());
        // Gone to another bookmark, it is dropped.
        screen.update_in(cx, |s, window, cx| {
            s.select("work.example:9987".into(), window, cx);
            assert_eq!(s.manager.typing_password, None);
            assert_eq!(s.manager.password.read(cx).value(), "");
            s.select(COMMS.into(), window, cx);
            s.type_password(window, cx);
        });
        frame(cx);
        // Enter with nothing typed saves nothing.
        cx.simulate_keystrokes("enter");
        assert!(!saved(&screen, cx));
        cx.simulate_input("hush");
        cx.simulate_keystrokes("enter");
        frame(cx);
        assert_eq!(kept(&screen, cx), [(COMMS.to_owned(), "hush".to_owned())]);
        assert!(saved(&screen, cx));
        // Replace starts empty: the saved one is never shown.
        screen.update_in(cx, |s, window, cx| {
            assert_eq!(s.manager.typing_password, None);
            s.type_password(window, cx);
            assert_eq!(s.manager.password.read(cx).value(), "");
        });
        cx.simulate_input("shush");
        cx.simulate_keystrokes("enter");
        assert_eq!(kept(&screen, cx), [(COMMS.to_owned(), "shush".to_owned())]);
        // Off, or Remove.
        screen.update(cx, |s, cx| s.forget_password(cx));
        assert!(!saved(&screen, cx));
    }

    #[gpui::test]
    fn escape_goes_back_to_voice(cx: &mut TestAppContext) {
        let (screen, cx) = open(cx, "voice-bookmarks");
        assert!(screen.read_with(cx, |s, _| s.manager.open));
        // The design's selection comes back.
        assert_eq!(
            screen.read_with(cx, |s, _| s.manager.selected.clone()),
            Some("voice.invid.au:9987".into())
        );
        cx.simulate_keystrokes("escape");
        frame(cx);
        assert!(!screen.read_with(cx, |s, _| s.manager.open));
    }

    #[gpui::test]
    fn fields_save_when_left_and_a_refusal_keeps_the_saved_value(cx: &mut TestAppContext) {
        let (screen, cx) = open(cx, "voice-bookmarks");
        screen.update_in(cx, |s, window, cx| {
            s.select("cup.voice.invid.au:9987".into(), window, cx)
        });
        frame(cx);
        type_and_leave(&screen, |m| m.name.clone(), "Launch Cup", cx);
        assert_eq!(names(&screen, cx)[1], "Launch Cup");
        // Another bookmark's address: refused, and the field shows the saved one.
        type_and_leave(&screen, |m| m.address.clone(), "voice.invid.au", cx);
        screen.read_with(cx, |s, cx| {
            assert_eq!(
                s.manager.address_error.as_deref(),
                Some("Another bookmark has this address.")
            );
            assert_eq!(
                s.manager.address.read(cx).value(),
                "cup.voice.invid.au:9987"
            );
            assert_eq!(
                s.session.read(cx).saved[1].address,
                "cup.voice.invid.au:9987"
            );
        });
        // A new address moves what is kept for it here too.
        type_and_leave(&screen, |m| m.address.clone(), "cup.example:9000", cx);
        screen.read_with(cx, |s, cx| {
            assert_eq!(s.manager.selected.as_deref(), Some("cup.example:9000"));
            assert_eq!(s.session.read(cx).tree().folders[0].1, [0, 1]);
        });
        // The one voice is on keeps its address until voice leaves.
        screen.update_in(cx, |s, window, cx| {
            s.select("voice.invid.au:9987".into(), window, cx)
        });
        frame(cx);
        type_and_leave(&screen, |m| m.address.clone(), "elsewhere.example", cx);
        screen.read_with(cx, |s, cx| {
            assert_eq!(
                s.manager.address_error.as_deref(),
                Some("Leave voice to change its address.")
            );
            assert_eq!(s.session.read(cx).saved[0].address, "voice.invid.au:9987");
        });
    }

    #[gpui::test]
    fn a_new_bookmark_is_saved_once_its_address_is(cx: &mut TestAppContext) {
        let (screen, cx) = open(cx, "voice-bookmarks-empty");
        screen.update_in(cx, |s, window, cx| s.add_draft(window, cx));
        frame(cx);
        type_and_leave(&screen, |m| m.name.clone(), "LAN party", cx);
        assert!(names(&screen, cx).is_empty());
        assert!(screen.read_with(cx, |s, _| s.manager.draft));
        type_and_leave(&screen, |m| m.address.clone(), "lan.example:9000", cx);
        assert_eq!(names(&screen, cx), ["LAN party"]);
        screen.read_with(cx, |s, _| {
            assert!(!s.manager.draft);
            assert_eq!(s.manager.selected.as_deref(), Some("lan.example:9000"));
        });
    }

    #[gpui::test]
    fn twenty_bookmarks_is_the_most(cx: &mut TestAppContext) {
        let (screen, cx) = open(cx, "voice-bookmarks");
        screen.update_in(cx, |s, window, cx| {
            s.session.update(cx, |session, _| {
                for n in session.saved.len()..MAX {
                    session.saved.push(super::super::session::saved(
                        "S",
                        &format!("s{n}.example:9987"),
                    ));
                }
            });
            s.add_draft(window, cx);
        });
        assert!(!screen.read_with(cx, |s, _| s.manager.draft));
    }

    #[gpui::test]
    fn alt_arrows_move_the_selected_bookmark_within_its_folder(cx: &mut TestAppContext) {
        let (screen, cx) = open(cx, "voice-bookmarks");
        screen.update_in(cx, |s, window, cx| {
            s.select("home.example:9987".into(), window, cx)
        });
        frame(cx);
        cx.simulate_keystrokes("alt-down");
        frame(cx);
        let friends = screen.read_with(cx, |s, cx| s.session.read(cx).tree().folders[2].1.clone());
        assert_eq!(friends, [5, 4]);
        // At the end of its folder it stays.
        cx.simulate_keystrokes("alt-down");
        frame(cx);
        let friends = screen.read_with(cx, |s, cx| s.session.read(cx).tree().folders[2].1.clone());
        assert_eq!(friends, [5, 4]);
    }

    #[gpui::test]
    fn a_folder_with_bookmarks_asks_before_it_goes(cx: &mut TestAppContext) {
        let (screen, cx) = open(cx, "voice-bookmarks");
        let first = screen.read_with(cx, |s, cx| {
            s.session.read(cx).tree().folders[0].0.id.clone()
        });
        screen.update(cx, |s, cx| s.ask_delete_folder(first.clone(), cx));
        let asked = screen.read_with(cx, |s, _| s.confirm.clone());
        let (confirm, run) = asked.unwrap();
        assert_eq!(
            confirm.body.as_ref(),
            "Delete Invid events? Its 2 bookmarks move out of the folder."
        );
        assert!(matches!(run, ConfirmRun::DeleteFolder(ref id) if *id == first));
        screen.update(cx, |s, cx| {
            s.confirm = None;
            s.delete_folder(first, cx);
        });
        let tree = screen.read_with(cx, |s, cx| s.session.read(cx).tree());
        assert_eq!(tree.folders.len(), 2);
        assert_eq!(tree.loose, [0, 1]);
        // An empty folder goes at once, with nothing asked.
        screen.update_in(cx, |s, window, cx| s.add_folder(window, cx));
        frame(cx);
        let (id, name) = screen.read_with(cx, |s, cx| {
            let f = &s.session.read(cx).tree().folders[2].0;
            (f.id.clone(), f.name.clone())
        });
        assert_eq!(name, "New folder");
        assert_eq!(
            screen.read_with(cx, |s, _| s.manager.renaming.clone()),
            Some(id.clone())
        );
        screen.update(cx, |s, cx| s.ask_delete_folder(id, cx));
        assert!(screen.read_with(cx, |s, _| s.confirm.is_none()));
        assert_eq!(
            screen.read_with(cx, |s, cx| s.session.read(cx).tree().folders.len()),
            2
        );
    }

    /// The screen with the window's menus, as the app's root shows them.
    struct Host(Entity<VoiceScreen>);

    impl gpui::Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(self.0.clone())
                .children(context_menu::render_host(window, cx))
        }
    }

    #[gpui::test]
    fn an_open_menu_acts_on_its_server_after_the_list_changes(cx: &mut TestAppContext) {
        const STUDY: &str = "203.0.113.10:4443";
        cx.update(crate::ui::init);
        let (host, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session("voice-two-servers", cx);
            Host(cx.new(|cx| VoiceScreen::new(session, window, cx)))
        });
        let screen = host.read_with(cx, |h, _| h.0.clone());
        screen.update_in(cx, |s, window, cx| {
            let items = super::super::menus::server_items(s, &cx.entity(), STUDY, cx);
            context_menu::open_wide(gpui::Point::default(), items, false, window, cx)
        });
        // A sync puts another in front while the menu is open.
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                let new = super::super::session::saved("New", "new.example:9987");
                s.saved.insert(0, new);
                cx.notify();
            })
        });
        frame(cx);
        // The last but one: Disconnect from this server.
        cx.simulate_keystrokes("up up enter");
        frame(cx);
        screen.read_with(cx, |s, cx| {
            let session = s.session.read(cx);
            assert!(session.connection(STUDY).is_none());
            assert_eq!(session.connections().count(), 1);
            assert!(session.in_voice().is_some());
        });
    }

    #[gpui::test]
    fn the_rail_follows_the_folders_with_loose_ones_last(cx: &mut TestAppContext) {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| super::super::fixtures::session("voice-bookmarks", cx));
        let shown = |cx: &mut TestAppContext| {
            session.read_with(cx, |s, _| {
                (groups(s).into_iter())
                    .map(|(f, items)| (f.map(|f| f.name), items))
                    .collect::<Vec<_>>()
            })
        };
        let folder = |name: &str| Some(name.to_owned());
        assert_eq!(
            shown(cx),
            [
                (folder("Invid events"), vec![0, 1]),
                (folder("Teams & scrims"), vec![2, 3]),
                (folder("Friends"), vec![4, 5]),
            ]
        );
        // One moved out of its folder comes last, and the emptied one goes.
        session.update(cx, |s, cx| {
            let all = s.addresses();
            let mut layout = s.bookmarks.layout.clone();
            for i in [0, 1] {
                layout.move_bookmark(&all[i], Spot::End(None), &all);
            }
            s.save_layout(layout, cx);
        });
        assert_eq!(
            shown(cx),
            [
                (folder("Teams & scrims"), vec![2, 3]),
                (folder("Friends"), vec![4, 5]),
                (None, vec![0, 1]),
            ]
        );
    }
}
