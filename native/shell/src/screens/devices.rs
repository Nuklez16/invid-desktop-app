//! Settings' Devices tab: the computers and phones signed in to the account,
//! naming them, and signing them out. Shown only while someone is signed in
//! to Invid.au. This person's keys on a voice server come under it
//! (`settings::SERVER_KEYS`).
use super::messages::model::{Account, AccountEvent, login_error};
use super::settings;
use crate::{
    debug, theme,
    ui::{Button, Confirm, ConfirmDialog, Dialog, FieldEvent, Icon, TextField, Toast, toast},
};
use gpui::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, IntoElement, Render, Window, div,
    prelude::*,
};
use invid_core::{
    account::Error,
    account_devices::{AccountDevice, DeviceRequest, Kind, device_name},
    discovery::Discovery,
    local_time,
};
use std::{pin::Pin, rc::Rc, sync::Arc};
use theme::sp;

type Answer = Pin<Box<dyn Future<Output = Result<Vec<AccountDevice>, Error>>>>;
/// Asks the website (the preview and tests answer for it).
pub type Ask = Rc<dyn Fn(DeviceRequest) -> Answer>;

/// The question or field over the list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Open {
    Rename(AccountDevice),
    SignOut(AccountDevice),
    SignOutOthers,
}

pub struct DevicesPage {
    ask: Ask,
    /// None until the first answer.
    list: Option<Vec<AccountDevice>>,
    /// The last read of the list failed.
    error: Option<Error>,
    loading: bool,
    /// A change is being made.
    busy: bool,
    open: Option<Open>,
    field: Entity<TextField>,
    /// `settings::showing` when the list was last asked for.
    shown: u64,
}

/// Shows the tab while `account` is signed in.
pub fn follow(account: &Entity<Account>, discovery: Arc<Discovery>, cx: &mut App) {
    cx.subscribe(account, move |_, event, cx| match event {
        AccountEvent::SignedIn => {
            let discovery = discovery.clone();
            register(
                Rc::new(move |request| Box::pin(discovery.account_devices(request))),
                cx,
            );
        }
        // The next person starts from their own list.
        AccountEvent::SignedOut => settings::unregister("devices", cx),
    })
    .detach();
}

pub fn register(ask: Ask, cx: &mut App) -> Entity<DevicesPage> {
    let page = cx.new(|cx| DevicesPage::new(ask, cx));
    let shown = page.clone();
    settings::register(
        "devices",
        Rc::new(move |_, cx| {
            let showing = settings::showing(cx);
            shown.update(cx, |page, cx| page.came_into_view(showing, cx));
            shown.clone().into_any_element()
        }),
        cx,
    );
    page
}

fn words(error: Error, cx: &App) -> String {
    let text = match error {
        // The website doesn't have this yet, or it was taken away.
        Error::Inaccessible => "Your devices aren't available right now. Try again later.".into(),
        error => login_error(error),
    };
    debug::error(cx, text, format_args!("Devices::{error:?}"))
}

fn icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Computer => "desktop_windows",
        Kind::Phone | Kind::Tablet => "smartphone",
        Kind::Unknown => "devices",
    }
}

/// What it runs, under its name: "OFFICE-PC · Windows 11 24H2 · Invid Desktop 1.16.0".
fn about(device: &AccountDevice) -> String {
    let own = (device.renamed && device.default_name != device.name)
        .then_some(device.default_name.as_str());
    [own, Some(&device.system), Some(&device.app)]
        .into_iter()
        .flatten()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn activity(device: &AccountDevice) -> String {
    let signed_in = local_time::date(device.signed_in);
    if device.current {
        return format!("Signed in {signed_in}");
    }
    let active = local_time::relative_time(device.last_active);
    let active = active.replacen("Just now", "just now", 1);
    format!("Last active {active} · Signed in {signed_in}")
}

fn small(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(text.into())
}

impl DevicesPage {
    pub fn new(ask: Ask, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(cx).label("Device name"));
        cx.subscribe(&field, |page, _, event, cx| match event {
            FieldEvent::Submit => page.save_name(cx),
            _ => cx.notify(),
        })
        .detach();
        Self {
            ask,
            list: None,
            error: None,
            loading: false,
            busy: false,
            open: None,
            field,
            shown: 0,
        }
    }

    /// The tab was opened: read the list again, showing the last one meanwhile.
    fn came_into_view(&mut self, showing: u64, cx: &mut Context<Self>) {
        if self.shown != showing {
            self.shown = showing;
            self.open = None;
            self.load(cx);
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.busy {
            return;
        }
        self.loading = true;
        let answer = (self.ask)(DeviceRequest::List);
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |page, cx| {
                page.loading = false;
                match result {
                    // A change made meanwhile has a newer list.
                    Ok(_) if page.busy => {}
                    Ok(list) => {
                        page.list = Some(list);
                        page.error = None;
                    }
                    Err(error) => page.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn change(
        &mut self,
        request: DeviceRequest,
        done: Toast,
        failed: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        let answer = (self.ask)(request);
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                page.open = None;
                match result {
                    Ok(list) => {
                        page.list = Some(list);
                        page.error = None;
                        toast::show(done, cx);
                    }
                    Err(error) => {
                        let why = match error {
                            Error::Inaccessible => "That device is no longer signed in.".into(),
                            error => words(error, cx),
                        };
                        toast::show(Toast::danger(failed, why), cx);
                        // It may have been done all the same, or by another device.
                        page.load(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn start_rename(&mut self, device: AccountDevice, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            field.set_placeholder(device.default_name.clone(), cx);
            field.set_value(if device.renamed { &device.name } else { "" }, cx);
        });
        window.focus(&self.field.focus_handle(cx), cx);
        self.open = Some(Open::Rename(device));
        cx.notify();
    }

    /// The name to save, if it is one and a different one.
    fn typed(&self, device: &AccountDevice, cx: &App) -> Option<String> {
        let name = device_name(self.field.read(cx).value()).ok()?;
        let now = if device.renamed { &device.name } else { "" };
        (name != now).then_some(name)
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some(Open::Rename(device)) = &self.open else {
            return;
        };
        let Some(name) = self.typed(device, cx) else {
            return;
        };
        let shown = if name.is_empty() {
            device.default_name.clone()
        } else {
            name.clone()
        };
        let request = DeviceRequest::Rename(device.id.clone(), name);
        self.change(
            request,
            Toast::done("Device renamed", format!("It's now called {shown}.")),
            "Couldn't rename the device",
            cx,
        );
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        // A change that has started is seen through.
        if !self.busy {
            self.open = None;
            cx.notify();
        }
    }

    fn row(
        &self,
        i: usize,
        device: &AccountDevice,
        last: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (rename, leave) = (device.clone(), device.clone());
        div()
            .id(("device", i))
            .flex()
            .items_center()
            .gap(sp(14.))
            .py(sp(12.))
            .when(!last, |d| d.border_b_1().border_color(theme::BORDER))
            .child(
                Icon::new(icon(device.kind))
                    .size(sp(24.))
                    .color(theme::TEXT_2),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(sp(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(device.name.clone()),
                            )
                            .when(device.current, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(sp(6.))
                                        .rounded(theme::RADIUS_CONTROL)
                                        .bg(theme::RAISED)
                                        .text_size(theme::TEXT_META)
                                        .text_color(theme::TEXT_2)
                                        .child("This device"),
                                )
                            }),
                    )
                    .child(small(about(device)))
                    .child(small(activity(device))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(sp(4.))
                    .child(
                        Button::new(("device-rename", i), "Rename")
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.start_rename(rename.clone(), window, cx)
                            })),
                    )
                    .when(!device.current, |d| {
                        d.child(
                            Button::new(("device-sign-out", i), "Sign out")
                                .small()
                                .ghost()
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.open = Some(Open::SignOut(leave.clone()));
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn rename_dialog(&self, device: &AccountDevice, cx: &mut Context<Self>) -> AnyElement {
        let refused = device_name(self.field.read(cx).value()).err();
        let ready = !self.busy && self.typed(device, cx).is_some();
        let (note, tone) = match refused {
            Some(why) => (why.to_owned(), theme::DANGER_TEXT),
            None => (
                format!(
                    "Only you can see this. Leave it empty to use {}.",
                    device.default_name
                ),
                theme::TEXT_3,
            ),
        };
        let this = cx.weak_entity();
        Dialog::new("device-rename-dialog", "Rename device", move |_, cx| {
            let _ = this.update(cx, |page, cx| page.close(cx));
        })
        .autofocus(&self.field.focus_handle(cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(6.))
                .child(
                    div()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_2)
                        .child("Device name"),
                )
                .child(self.field.clone())
                .child(
                    div()
                        .pt(sp(6.))
                        .text_size(theme::TEXT_META)
                        .text_color(tone)
                        .child(note),
                ),
        )
        .footer(
            Button::new("device-rename-cancel", "Cancel")
                .ghost()
                .on_click(cx.listener(|page, _, _, cx| page.close(cx))),
        )
        .footer(
            Button::new("device-rename-save", "Save")
                .primary()
                .disabled(!ready)
                .on_click(cx.listener(|page, _, _, cx| page.save_name(cx))),
        )
        .into_any_element()
    }

    fn sign_out_dialog(&self, open: Open, cx: &mut Context<Self>) -> AnyElement {
        let (title, body, label, request, done) = match open {
            Open::SignOut(device) => (
                format!("Sign out {}?", device.name),
                "It's signed out straight away and needs your password to sign in again.",
                "Sign out",
                DeviceRequest::SignOut(device.id),
                format!("{} is signed out.", device.name),
            ),
            _ => (
                "Sign out all other devices?".to_owned(),
                "Every other computer and phone using the Invid apps is signed out. This device and your web browsers stay signed in.",
                "Sign out all others",
                DeviceRequest::SignOutOthers,
                "All your other devices are signed out.".to_owned(),
            ),
        };
        let (close, run) = (cx.weak_entity(), cx.weak_entity());
        ConfirmDialog::new(
            "device-sign-out-dialog",
            Confirm {
                title: title.into(),
                body: body.into(),
                label: label.into(),
            },
            move |_, cx| {
                let _ = close.update(cx, |page, cx| page.close(cx));
            },
            move |_, cx| {
                let (request, done) = (request.clone(), done.clone());
                let _ = run.update(cx, |page, cx| {
                    page.change(
                        request,
                        Toast::done("Signed out", done),
                        "Couldn't sign out",
                        cx,
                    )
                });
            },
        )
        .busy(self.busy)
        .into_any_element()
    }
}

impl Render for DevicesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().w_full().gap(sp(16.)).child(
            small("Computers and phones signed in to the Invid apps with your account. Name them so you can tell them apart. Only you can see the names."),
        );
        if let Some(error) = self.error {
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(sp(16.))
                    .child(div().flex_1().min_w_0().child(words(error, cx)))
                    .child(
                        Button::new("devices-retry", "Try again")
                            .small()
                            .disabled(self.loading)
                            .on_click(cx.listener(|page, _, _, cx| page.load(cx))),
                    ),
            );
        }
        match &self.list {
            None if self.error.is_none() => page = page.child(small("Loading your devices…")),
            None => {}
            Some(list) => {
                let count = list.len();
                let rows: Vec<_> = (list.iter().enumerate())
                    .map(|(i, device)| self.row(i, device, i + 1 == count, cx))
                    .collect();
                page = page.child(div().flex().flex_col().children(rows)).child(
                    div().flex().child(
                        Button::new("devices-sign-out-others", "Sign out all other devices")
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.open = Some(Open::SignOutOthers);
                                cx.notify();
                            })),
                    ),
                );
            }
        }
        let dialog = self.open.clone().map(|open| match open {
            Open::Rename(device) => self.rename_dialog(&device, cx),
            open => self.sign_out_dialog(open, cx),
        });
        page.children(dialog)
    }
}

/// A phone and two computers, this one named, for the preview and tests.
#[cfg(any(test, feature = "preview"))]
pub fn sample() -> Vec<AccountDevice> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let device = |n: u8, name: &str, kind, app: &str, system: &str, active: i64| AccountDevice {
        id: format!("{n:08}-0000-4000-8000-000000000000"),
        name: name.into(),
        default_name: name.into(),
        renamed: false,
        kind,
        app: app.into(),
        system: system.into(),
        signed_in: now - i64::from(n) * 9 * 86400,
        last_active: now - active,
        current: false,
    };
    let mut pc = device(
        1,
        "OFFICE-PC",
        Kind::Computer,
        "Invid Desktop 1.16.0",
        "Windows 11 24H2",
        0,
    );
    pc.name = "Gaming PC".into();
    pc.renamed = true;
    pc.current = true;
    vec![
        pc,
        device(
            2,
            "Pixel 9",
            Kind::Phone,
            "Invid app 1.4.0",
            "Android 16",
            2 * 3600,
        ),
        device(
            3,
            "fedora-laptop",
            Kind::Computer,
            "Invid Desktop 1.16.0",
            "Fedora Linux 43",
            6 * 86400,
        ),
    ]
}

/// Answers every request from `list`, as the website would.
#[cfg(any(test, feature = "preview"))]
pub fn answering(list: Vec<AccountDevice>) -> Ask {
    let list = Rc::new(std::cell::RefCell::new(list));
    Rc::new(move |request| {
        let mut list = list.borrow_mut();
        match request {
            DeviceRequest::List => {}
            DeviceRequest::Rename(id, name) => {
                if let Some(d) = list.iter_mut().find(|d| d.id == id) {
                    d.renamed = !name.is_empty();
                    d.name = if d.renamed {
                        name
                    } else {
                        d.default_name.clone()
                    };
                }
            }
            DeviceRequest::SignOut(id) => list.retain(|d| d.id != id),
            DeviceRequest::SignOutOthers => list.retain(|d| d.current),
        }
        let answer = list.clone();
        Box::pin(async move { Ok(answer) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use invid_core::account_devices::NAME_MAX;

    fn page(
        ask: Ask,
        cx: &mut TestAppContext,
    ) -> (Entity<DevicesPage>, &mut gpui::VisualTestContext) {
        cx.update(crate::ui::init);
        let (page, cx) = cx.add_window_view(|_, cx| DevicesPage::new(ask, cx));
        page.update(cx, |p, cx| p.came_into_view(1, cx));
        cx.run_until_parked();
        (page, cx)
    }

    fn names(page: &Entity<DevicesPage>, cx: &gpui::VisualTestContext) -> Vec<String> {
        page.read_with(cx, |p, _| {
            p.list.iter().flatten().map(|d| d.name.clone()).collect()
        })
    }

    #[gpui::test]
    fn any_device_is_named_and_its_name_reset(cx: &mut TestAppContext) {
        let (page, cx) = page(answering(sample()), cx);
        assert_eq!(names(&page, cx), ["Gaming PC", "Pixel 9", "fedora-laptop"]);
        let rename = |typed: &str, at: usize, cx: &mut gpui::VisualTestContext| {
            page.update_in(cx, |p, window, cx| {
                let device = p.list.as_ref().unwrap()[at].clone();
                p.start_rename(device, window, cx);
                p.field.update(cx, |f, cx| f.set_value(typed, cx));
                p.save_name(cx);
            });
            cx.run_until_parked();
        };
        rename("  My   phone ", 1, cx);
        rename("", 0, cx);
        assert_eq!(names(&page, cx), ["OFFICE-PC", "My phone", "fedora-laptop"]);
        page.read_with(cx, |p, _| assert!(p.open.is_none()));
        // Too long, or as it was: nothing is sent and the dialog stays.
        for typed in ["a".repeat(NAME_MAX + 1), "My phone".into()] {
            rename(&typed, 1, cx);
            page.read_with(cx, |p, _| assert!(p.open.is_some() && !p.busy));
        }
    }

    #[gpui::test]
    fn one_device_or_all_others_are_signed_out(cx: &mut TestAppContext) {
        let (page, cx) = page(answering(sample()), cx);
        let run = |request, cx: &mut gpui::VisualTestContext| {
            page.update(cx, |p, cx| {
                p.change(request, Toast::done("Signed out", ""), "Couldn't", cx)
            });
            cx.run_until_parked();
        };
        let phone = page.read_with(cx, |p, _| p.list.as_ref().unwrap()[1].id.clone());
        run(DeviceRequest::SignOut(phone), cx);
        assert_eq!(names(&page, cx), ["Gaming PC", "fedora-laptop"]);
        run(DeviceRequest::SignOutOthers, cx);
        assert_eq!(names(&page, cx), ["Gaming PC"]);
    }

    #[gpui::test]
    fn a_failure_keeps_the_list_and_opening_the_tab_reads_it_again(cx: &mut TestAppContext) {
        let fails = Rc::new(std::cell::Cell::new(false));
        let (failing, good) = (fails.clone(), answering(sample()));
        let ask: Ask = Rc::new(move |request| {
            if failing.get() {
                return Box::pin(async { Err(Error::Network) });
            }
            good(request)
        });
        let (page, cx) = page(ask, cx);
        fails.set(true);
        page.update(cx, |p, cx| {
            p.change(
                DeviceRequest::SignOutOthers,
                Toast::done("", ""),
                "Couldn't",
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(names(&page, cx).len(), 3);
        page.read_with(cx, |p, _| {
            assert!(p.error.is_some() && !p.busy && !p.loading)
        });
        fails.set(false);
        // Drawn again without being opened: nothing is asked.
        page.update(cx, |p, cx| p.came_into_view(1, cx));
        cx.run_until_parked();
        page.read_with(cx, |p, _| assert!(p.error.is_some()));
        page.update(cx, |p, cx| p.came_into_view(2, cx));
        cx.run_until_parked();
        page.read_with(cx, |p, _| assert!(p.error.is_none()));
    }

    #[test]
    fn a_device_says_what_it_is() {
        let list = sample();
        assert_eq!(
            about(&list[0]),
            "OFFICE-PC · Windows 11 24H2 · Invid Desktop 1.16.0"
        );
        assert_eq!(about(&list[1]), "Android 16 · Invid app 1.4.0");
        assert!(activity(&list[0]).starts_with("Signed in "));
        assert!(activity(&list[1]).starts_with("Last active 2 hours ago · Signed in "));
    }
}
