//! The log-in card (`Login.tsx`, `.login` in shell.css): username and
//! password, Show password, Remember me, two-factor codes, errors, and the
//! links to the website.
use super::model::{Account, Attempt, open_site};
use crate::theme::sp;
use crate::{
    theme,
    ui::{
        Alert, Busy, Button, Checkbox, FieldChrome, FieldEvent, Icon, IconButton, Link, Spaced,
        TextField, alert::AlertKind,
    },
};
use gpui::{
    AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, Render,
    SharedString, Task, Window, div, img, prelude::*, relative,
};
use invid_core::account::Challenge;
use zeroize::Zeroizing;

pub struct Login {
    account: Option<Entity<Account>>,
    username: Entity<TextField>,
    password: Entity<TextField>,
    code: Entity<TextField>,
    error: Option<SharedString>,
    busy: Option<&'static str>,
    reveal: bool,
    remember: bool,
    challenge: Option<Challenge>,
    /// "email" or the authenticator, for the two-factor line.
    method: Option<String>,
    pending: Option<Task<()>>,
}

impl Login {
    pub fn new(
        account: Option<Entity<Account>>,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let username = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .placeholder("Enter your username or email")
                .label("Username or email")
                .trailing_space()
        });
        let password = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .placeholder("••••••••••")
                .label("Password")
                .secret()
                .trailing_space()
        });
        let code = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Verification code")
        });
        for field in [&username, &password, &code] {
            cx.subscribe_in(field, window, |this, _, event: &FieldEvent, window, cx| {
                if *event == FieldEvent::Submit {
                    this.submit(window, cx);
                }
            })
            .detach();
        }
        window.focus(&username.focus_handle(cx), cx);
        Self {
            account,
            username,
            password,
            code,
            error: notice.map(Into::into),
            busy: None,
            reveal: false,
            remember: true,
            challenge: None,
            method: None,
            pending: None,
        }
    }

    /// Preview states: an error under the title, or the two-factor step.
    pub fn show_error(&mut self, error: &str) {
        self.error = Some(error.to_owned().into());
    }

    pub fn show_two_factor(&mut self, method: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.method = Some(method.to_owned());
        window.focus(&self.code.focus_handle(cx), cx);
    }

    pub fn username_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.username.focus_handle(cx)
    }

    fn two_factor(&self) -> bool {
        self.challenge.is_some() || self.method.is_some()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.error = None;
        let Some(account) = self.account.clone() else {
            return;
        };
        let remember = self.remember;
        let task = if let Some(challenge) = self.challenge.take() {
            let code = self.code.read(cx).value().trim().to_owned();
            if code.is_empty() {
                self.challenge = Some(challenge);
                self.error = Some("Enter your verification code.".into());
                cx.notify();
                return;
            }
            self.busy = Some("Verifying");
            account.update(cx, |a, cx| {
                a.verify(challenge, Zeroizing::new(code), remember, cx)
            })
        } else {
            let name = self.username.read(cx).value().trim().to_owned();
            let secret = Zeroizing::new(self.password.read(cx).value().to_owned());
            if name.is_empty() || secret.is_empty() {
                self.error = Some(if name.is_empty() {
                    "Enter your username or email.".into()
                } else {
                    "Enter your password.".into()
                });
                cx.notify();
                return;
            }
            self.busy = Some("Logging in");
            account.update(cx, |a, cx| a.sign_in(name, secret, remember, cx))
        };
        cx.notify();
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let attempt = task.await;
            let _ = this.update_in(cx, |login, window, cx| {
                login.busy = None;
                match attempt {
                    Attempt::SignedIn => {}
                    Attempt::TwoFactor(challenge) => {
                        login.method = Some(challenge.method.clone());
                        login.challenge = Some(challenge);
                        login.code.update(cx, |f, cx| f.clear(cx));
                        window.focus(&login.code.focus_handle(cx), cx);
                    }
                    Attempt::Failed(error) => login.error = Some(error.into()),
                }
                cx.notify();
            });
        }));
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.challenge = None;
        self.method = None;
        self.error = None;
        window.focus(&self.username.focus_handle(cx), cx);
        cx.notify();
    }
}

fn field(label: &'static str, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(sp(6.))
        .child(
            div()
                .text_color(theme::TEXT_2)
                .text_size(theme::TEXT_CONTROL)
                .font_weight(FontWeight::MEDIUM)
                .line_height(relative(1.5))
                .child(label),
        )
        .child(control)
}

impl Render for Login {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let two_factor = self.two_factor();
        let title = if two_factor {
            "Verify it's you"
        } else {
            "Log in"
        };
        let line = match self.method.as_deref() {
            None => "Welcome back, glhf.",
            Some("email") => "Enter the code we emailed you.",
            Some(_) => "Enter the code from your authenticator app.",
        };
        let head = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(sp(10.))
            .pt(sp(32.))
            .px(sp(36.))
            .pb(sp(8.))
            .text_center()
            .child(
                img(crate::ui::images::logo(52.))
                    .h(sp(52.))
                    .w(sp(52. * 900. / 903.)),
            )
            .child(
                Spaced::new(title)
                    .uppercase()
                    .font(theme::display_font())
                    .size(theme::TEXT_LOGIN_TITLE)
                    .line_height(sp(28. * 1.1))
                    .tracking(theme::DISPLAY_TRACKING),
            )
            .child(
                div()
                    .mt(sp(-2.))
                    .text_color(theme::TEXT_3)
                    .line_height(relative(1.55))
                    .child(line),
            );
        let reveal = self.reveal;
        let form = if two_factor {
            div().child(field("Verification code", self.code.clone()))
        } else {
            div()
                .flex()
                .flex_col()
                .gap(sp(16.))
                .child(field(
                    "Username or email",
                    div().relative().child(self.username.clone()).child(
                        div()
                            .absolute()
                            .top(sp(12.))
                            .right(sp(12.))
                            .child(Icon::new("person").color(theme::TEXT_3)),
                    ),
                ))
                .child(field(
                    "Password",
                    div().relative().child(self.password.clone()).child(
                        div().absolute().top(sp(4.)).right(sp(4.)).child(
                            IconButton::new(
                                "reveal-password",
                                if reveal {
                                    "visibility_off"
                                } else {
                                    "visibility"
                                },
                                if reveal {
                                    "Hide password"
                                } else {
                                    "Show password"
                                },
                            )
                            .medium()
                            .color(theme::TEXT_3)
                            .no_tooltip()
                            .active(false)
                            .on_click(cx.listener(
                                |login, _, _, cx| {
                                    login.reveal = !login.reveal;
                                    let reveal = login.reveal;
                                    login
                                        .password
                                        .update(cx, |f, cx| f.set_revealed(reveal, cx));
                                    cx.notify();
                                },
                            )),
                        ),
                    ),
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(sp(12.))
                        .child(
                            Checkbox::new("remember", self.remember, "Remember me").on_change({
                                let me = cx.weak_entity();
                                move |on, _, cx| {
                                    let _ = me.update(cx, |login, cx| {
                                        login.remember = on;
                                        cx.notify();
                                    });
                                }
                            }),
                        )
                        .child(
                            Link::new("forgot", "Forgot password?")
                                .on_click(|_, _, cx| open_site("/forgotpassword", cx)),
                        ),
                )
        };
        let submit = Button::new("login-submit", if two_factor { "Verify" } else { "Log in" })
            .primary()
            .large()
            .block()
            .trailing(Icon::new("arrow_forward").color(theme::WHITE))
            .on_click(cx.listener(|login, _, window, cx| login.submit(window, cx)));
        let alt = if two_factor {
            div()
                .flex()
                .justify_center()
                .child(
                    Link::new("back-to-login", "Back to log in")
                        .on_click(cx.listener(|login, _, window, cx| login.back(window, cx))),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(sp(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(12.))
                        .child(div().flex_1().h(sp(1.)).bg(theme::BORDER))
                        .child(
                            Spaced::new("or")
                                .uppercase()
                                .weight(FontWeight::SEMIBOLD)
                                .size(theme::TEXT_OVERLINE)
                                .line_height(theme::TEXT_OVERLINE * theme::OVERLINE_LINE_HEIGHT)
                                .tracking(theme::OVERLINE_TRACKING)
                                .color(theme::DISABLED),
                        )
                        .child(div().flex_1().h(sp(1.)).bg(theme::BORDER)),
                )
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .items_center()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_3)
                        .child("New to Invid.au?\u{a0}")
                        .child(
                            Link::new("register", "Create an account")
                                .on_click(|_, _, cx| open_site("/register", cx)),
                        ),
                )
                .into_any_element()
        };
        let help = div()
            .flex()
            .justify_center()
            .items_center()
            .mt(sp(4.))
            .text_size(theme::TEXT_META)
            .text_color(theme::DISABLED)
            .child("Need help?\u{a0}")
            .child(
                Link::new("support", "Contact support")
                    .quiet()
                    .on_click(|_, _, cx| open_site("/contact", cx)),
            );
        let body = div()
            .flex()
            .flex_col()
            .gap(sp(16.))
            .pt(sp(16.))
            .px(sp(36.))
            .pb(sp(28.))
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .id("login-error")
                        .role(gpui::Role::Alert)
                        .aria_label(error.clone())
                        .child(Alert::new("error", error).kind(AlertKind::Danger)),
                )
            })
            .child(form)
            .child(submit)
            .child(alt)
            .child(help);
        let card = div()
            .id("login-card")
            .role(gpui::Role::Form)
            .aria_label(title)
            .relative()
            .flex_none()
            .w(sp(440.))
            .max_w_full()
            .m_auto()
            .overflow_hidden()
            .border_1()
            .border_t(sp(0.))
            .border_color(theme::CONTROL_BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SURFACE)
            .shadow(theme::shadow_dialog())
            .child(div().h(sp(3.)))
            .child(head)
            .child(body)
            .child(crate::ui::edge::top_edge(theme::ACCENT))
            .when_some(self.busy, |d, label| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::BUSY_COVER)
                        .child(Busy::new(label)),
                )
            });
        div()
            .id("login")
            .flex()
            .flex_1()
            .size_full()
            .min_h_0()
            .p(sp(32.))
            .overflow_y_scroll()
            .child(card)
    }
}
