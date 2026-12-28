//! A server's face: its own icon, or its initials where it has none; and
//! the dialog that changes the icon.
use super::{
    model,
    screen::VoiceScreen,
    session::{Live, VoiceSession},
};
use crate::theme::{self, sp};
use crate::ui::{Busy, Button, Dialog, Icon, Spaced, Toast, images, toast};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, FontWeight, ImageSource,
    IntoElement, ObjectFit, Rems, RenderImage, RenderOnce, Rgba, SharedString, Window, div, img,
    prelude::*,
};
use invid_core::{
    server_icon::{FEATURE, MANAGE, MAX_BYTES, Picked},
    session::View,
    voice::Command,
};
use std::{path::PathBuf, sync::Arc};

/// A square standing for a server, filled by its icon or holding its
/// initials. What is drawn over it (marks, a border) is the caller's.
#[derive(IntoElement)]
pub struct ServerFace {
    name: String,
    icon: Option<Arc<RenderImage>>,
    side: f32,
    font: f32,
    weight: Option<FontWeight>,
    radius: Rems,
    surface: Rgba,
    selector: Option<String>,
}

impl ServerFace {
    /// `side` and `font`, the initials' size, are in pixels at 100%.
    pub fn new(name: impl Into<String>, side: f32, font: f32) -> Self {
        Self {
            name: name.into(),
            icon: None,
            side,
            font,
            weight: None,
            radius: theme::RADIUS_PANEL,
            surface: theme::MUTED_FILL,
            selector: None,
        }
    }

    /// `VoiceSession::icon_of` this server.
    pub fn icon(mut self, icon: Option<Arc<RenderImage>>) -> Self {
        self.icon = icon;
        self
    }

    pub fn radius(mut self, radius: Rems) -> Self {
        self.radius = radius;
        self
    }

    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = Some(weight);
        self
    }

    /// What is behind the initials, and an icon's transparent parts.
    pub fn surface(mut self, colour: Rgba) -> Self {
        self.surface = colour;
        self
    }

    /// For tests: the picture is found as `<selector>-icon`, the initials as
    /// `<selector>-initials`.
    pub fn selector(mut self, selector: impl Into<String>) -> Self {
        self.selector = Some(selector.into());
        self
    }
}

impl RenderOnce for ServerFace {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let what = if self.icon.is_some() {
            "icon"
        } else {
            "initials"
        };
        let face = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(sp(self.side))
            .rounded(self.radius)
            .bg(self.surface)
            .when_some(self.selector, |d, selector| {
                d.debug_selector(move || format!("{selector}-{what}"))
            });
        match self.icon {
            Some(icon) => {
                let side = theme::scaled(self.side, window);
                let source = images::avatar(Some(ImageSource::Render(icon)), side, window, cx);
                face.child(
                    img(source)
                        .size_full()
                        .rounded(self.radius)
                        .object_fit(ObjectFit::Cover),
                )
            }
            None => {
                let mut initials = Spaced::new(model::server_initials(&self.name))
                    .font(theme::display_font())
                    .size(sp(self.font))
                    .line_height(sp(self.font))
                    .tracking(0.04);
                if let Some(weight) = self.weight {
                    initials = initials.weight(weight);
                }
                face.child(initials)
            }
        }
    }
}

// ---- Changing it -----------------------------------------------------------------

/// Whether this person may change the icon of the server they are on.
pub fn may_change(view: &View) -> bool {
    let standing = &view.board.standing;
    view.community.server.has(FEATURE)
        && (model::is_admin(standing) || model::has(standing, MANAGE))
}

/// What Save does.
#[derive(Clone, Debug, Default, PartialEq)]
enum Change {
    #[default]
    None,
    Remove,
    /// The file's name, and what is in it.
    Picture(String, Picked, Option<Arc<RenderImage>>),
}

/// The dialog's state while it is open.
pub struct IconEditor {
    session: Entity<VoiceSession>,
    address: String,
    change: Change,
    /// A file is being read.
    reading: bool,
    saving: bool,
    error: Option<String>,
    choose: FocusHandle,
}

/// The change was made: the dialog closes.
pub struct Done;
impl EventEmitter<Done> for IconEditor {}

impl IconEditor {
    pub fn new(session: Entity<VoiceSession>, address: String, cx: &mut Context<Self>) -> Self {
        // The icon may be changed by another person meanwhile.
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        Self {
            session,
            address,
            change: Change::None,
            reading: false,
            saving: false,
            error: None,
            choose: cx.focus_handle(),
        }
    }

    /// Whether the server has an icon now, here or not.
    fn has_icon(&self, cx: &App) -> bool {
        let session = self.session.read(cx);
        match session.connection(&self.address).and_then(Live::now) {
            Some(view) => view.community.server.icon.is_some(),
            None => session.icon_of(&self.address).is_some(),
        }
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose picture".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update(cx, |this, cx| this.read(path, cx));
            }
        })
        .detach();
    }

    /// Reads and checks a file, off the UI thread.
    fn read(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.reading = true;
        self.error = None;
        cx.notify();
        let name = (path.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let job = cx
            .background_executor()
            .spawn(async move { Picked::open(&path) });
        cx.spawn(async move |this, cx| {
            let picked = job.await;
            let _ = this.update(cx, |this, cx| this.chosen(name, picked, cx));
        })
        .detach();
    }

    /// A file was read. One that can't be used leaves what was chosen.
    pub(super) fn chosen(
        &mut self,
        name: String,
        picked: Result<Picked, String>,
        cx: &mut Context<Self>,
    ) {
        self.reading = false;
        match picked {
            Ok(picked) => {
                let shown = super::pictures::image(&picked.picture);
                self.error = None;
                self.change = Change::Picture(name, picked, shown);
            }
            Err(why) => self.error = Some(why),
        }
        cx.notify();
    }

    /// Takes the chosen picture back, or the server's icon away once saved.
    fn remove(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.change = if self.has_icon(cx) {
            Change::Remove
        } else {
            Change::None
        };
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let picked = match &self.change {
            Change::None => return,
            Change::Remove => None,
            Change::Picture(_, picked, _) => Some(picked.clone()),
        };
        if self.saving || self.reading {
            return;
        }
        self.saving = true;
        self.error = None;
        cx.notify();
        let removed = picked.is_none();
        let (command, reply) = Command::server_icon(picked);
        let session = self.session.read(cx);
        session.send_to(&self.address, command);
        let name = session.name_of_server(&self.address);
        // It goes on, and says how it went, when the dialog is closed.
        cx.spawn(async move |this, cx| {
            let result = (reply.await).unwrap_or_else(|_| Err("The connection was lost.".into()));
            cx.update(|cx| {
                if result.is_ok() {
                    toast::show(done(&name, removed), cx);
                }
                match this.upgrade() {
                    Some(editor) => editor.update(cx, |e, cx| e.saved(result, cx)),
                    None => {
                        if let Err(why) = result {
                            toast::show(Toast::danger("Couldn't change the server icon", why), cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn saved(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.saving = false;
        match result {
            Ok(()) => cx.emit(Done),
            Err(why) => self.error = Some(why),
        }
        cx.notify();
    }
}

fn done(name: &str, removed: bool) -> Toast {
    if removed {
        Toast::done("Server icon removed", format!("{name} shows its initials."))
    } else {
        Toast::done(
            "Server icon changed",
            format!("Everyone on {name} sees it."),
        )
    }
}

/// What pictures are for it, under the buttons.
fn hint() -> String {
    format!(
        "Square picture, 512 × 512 pixels works best. PNG, JPEG or WebP, up to {} KB.",
        MAX_BYTES / 1024
    )
}

pub(super) fn render(
    screen: &VoiceScreen,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let Some(editor) = screen.server_icon.clone() else {
        return div().into_any_element();
    };
    let e = editor.read(cx);
    let session = e.session.read(cx);
    let name = session.name_of_server(&e.address);
    let has = e.has_icon(cx);
    let (icon, line): (_, SharedString) = match &e.change {
        Change::Picture(file, _, shown) => (shown.clone(), file.clone().into()),
        Change::Remove => (None, "The icon is removed when you save.".into()),
        Change::None if has => (session.icon_of(&e.address), "The icon now".into()),
        Change::None => (None, "No icon: the server's initials are shown.".into()),
    };
    let removable = match e.change {
        Change::None => has,
        Change::Remove => false,
        Change::Picture(..) => true,
    };
    let (busy, saving) = (e.saving || e.reading, e.saving);
    let ready = e.change != Change::None && !busy;
    let (choose, error) = (e.choose.clone(), e.error.clone());
    let act = |run: fn(&mut IconEditor, &mut Context<IconEditor>)| {
        let editor = editor.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| editor.update(cx, run)
    };
    let preview = div()
        .flex()
        .items_center()
        .gap(sp(12.))
        // As on the server rail.
        .child(
            div()
                .relative()
                .flex_none()
                .size(theme::CONTROL_LG)
                .child(
                    ServerFace::new(name.clone(), 44., 18.)
                        .icon(icon)
                        .surface(theme::CANVAS)
                        .selector("vicon-preview"),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(theme::RADIUS_PANEL)
                        .border_1()
                        .border_color(theme::CONTROL_BORDER),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(line),
                ),
        );
    let buttons = div()
        .flex()
        .flex_wrap()
        .gap(sp(8.))
        .child(
            Button::new("vicon-choose", "Choose picture…")
                .icon("image")
                .track_focus(&choose)
                .disabled(busy)
                .on_click(act(IconEditor::pick)),
        )
        .when(removable, |d| {
            d.child(
                Button::new("vicon-remove", "Remove")
                    .ghost()
                    .disabled(busy)
                    .on_click(act(IconEditor::remove)),
            )
        });
    Dialog::new("vicon", "Change server icon", dismiss)
        .autofocus(&choose)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(16.))
                .child(preview)
                .child(buttons)
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(hint()),
                )
                .when(saving, |d| d.child(Busy::new("Saving the icon…")))
                .when_some(error, |d, error| {
                    d.child(
                        div()
                            .id("vicon-error")
                            .role(gpui::Role::Alert)
                            .flex()
                            .items_center()
                            .gap(sp(6.))
                            .text_size(theme::TEXT_META)
                            .text_color(theme::DANGER_TEXT)
                            .child(Icon::new("error").size(sp(16.)).color(theme::DANGER_TEXT))
                            .child(div().flex_1().min_w_0().child(error)),
                    )
                }),
        )
        .footer(
            Button::new("vicon-cancel", "Cancel")
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| this.close_ask(cx))),
        )
        .footer(
            Button::new("vicon-save", "Save")
                .primary()
                .disabled(!ready)
                .on_click(act(IconEditor::save)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{self, COMMS, HOME};
    use super::super::screen::Ask;
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    fn open<'a>(
        state: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<VoiceScreen>, &'a mut VisualTestContext) {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| fixtures::session(state, cx));
        let (screen, cx) =
            cx.add_window_view(|window, cx| VoiceScreen::new(session.clone(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        screen.update_in(cx, |s, window, cx| s.open_ask(Ask::ServerIcon, window, cx));
        cx.run_until_parked();
        (screen, cx)
    }

    fn editor(screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext) -> Entity<IconEditor> {
        screen.read_with(cx, |s, _| s.server_icon.clone().expect("the dialog"))
    }

    fn sent(screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext) -> usize {
        screen.read_with(cx, |s, cx| {
            let session = s.session.read(cx);
            let sent = session.connection(COMMS).unwrap().sent.borrow().clone();
            sent.iter().filter(|k| **k == "server icon").count()
        })
    }

    fn choose(e: &Entity<IconEditor>, file: Vec<u8>, cx: &mut VisualTestContext) {
        e.update(cx, |e, cx| {
            e.chosen("badge.png".into(), Picked::new(file), cx)
        });
        cx.run_until_parked();
    }

    #[test]
    fn the_hint_says_what_works_best() {
        assert_eq!(
            hint(),
            "Square picture, 512 × 512 pixels works best. PNG, JPEG or WebP, up to 256 KB."
        );
    }

    #[gpui::test]
    fn a_chosen_picture_is_previewed_and_sent_only_by_save(cx: &mut TestAppContext) {
        let (screen, cx) = open("server-icon-empty", cx);
        let e = editor(&screen, cx);
        assert!(cx.debug_bounds("vicon-preview-initials").is_some());
        // Nothing to save yet.
        e.update(cx, |e, cx| e.save(cx));
        choose(&e, fixtures::server_icon_file(0, 300, 200), cx);
        assert!(cx.debug_bounds("vicon-preview-icon").is_some());
        assert_eq!(sent(&screen, cx), 0);
        // One that can't be used says why, and leaves the last.
        choose(&e, b"GIF89a".to_vec(), cx);
        e.read_with(cx, |e, _| {
            assert_eq!(
                e.error.as_deref(),
                Some("Choose a PNG, JPEG or WebP picture.")
            );
            assert!(matches!(e.change, Change::Picture(..)));
        });
        e.update(cx, |e, cx| {
            e.save(cx);
            assert!(e.saving && e.error.is_none());
            // Pressed twice.
            e.save(cx);
        });
        assert_eq!(sent(&screen, cx), 1);
        // There is no core here: the dialog stays, with the reason.
        cx.run_until_parked();
        e.read_with(cx, |e, _| {
            assert!(!e.saving);
            assert_eq!(e.error.as_deref(), Some("The connection was lost."));
        });
        // The server took it: the dialog closes.
        e.update(cx, |e, cx| e.saved(Ok(()), cx));
        cx.run_until_parked();
        screen.read_with(cx, |s, _| {
            assert!(s.ask.is_none() && s.server_icon.is_none())
        });
    }

    #[gpui::test]
    fn remove_takes_back_the_choice_or_the_servers_icon(cx: &mut TestAppContext) {
        let (screen, cx) = open("server-icon-empty", cx);
        let e = editor(&screen, cx);
        choose(&e, fixtures::server_icon_file(0, 64, 64), cx);
        e.update(cx, |e, cx| {
            e.remove(cx);
            assert_eq!(e.change, Change::None);
        });
        drop((screen, e));
        let mut other = cx.cx.clone();
        let (screen, cx) = open("server-icon", &mut other);
        let e = editor(&screen, cx);
        assert!(cx.debug_bounds("vicon-preview-icon").is_some());
        e.update(cx, |e, cx| {
            e.remove(cx);
            assert_eq!(e.change, Change::Remove);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("vicon-preview-initials").is_some());
        assert_eq!(sent(&screen, cx), 0);
        e.update(cx, |e, cx| e.save(cx));
        assert_eq!(sent(&screen, cx), 1);
    }

    #[gpui::test]
    fn the_dialog_goes_with_its_server(cx: &mut TestAppContext) {
        let (screen, cx) = open("server-icon", cx);
        cx.simulate_click(gpui::Point::default(), Modifiers::none());
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| s.view_server(HOME, cx))
        });
        cx.run_until_parked();
        screen.read_with(cx, |s, _| assert!(s.server_icon.is_none()));
    }
}
