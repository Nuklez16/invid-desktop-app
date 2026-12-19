//! The account at the foot of the sidebar and its menu (`.sidebar__account`
//! and `.account-menu` in messages.css): the profile, Settings, Sign out
//! and Quit Invid Desktop.
use super::{
    conversations::SidebarEvent,
    model::{Messenger, open_site, profile_path},
};
use crate::theme::sp;
use crate::{
    theme,
    ui::{Avatar, Icon, Popover, Presence, focus, menu_rule, popover::Placement, popover_surface},
};
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement, KeyDownEvent, Render,
    SharedString, Window, div, prelude::*, relative,
};
use invid_core::inbox::my_avatar;

pub struct AccountFooter {
    messenger: Entity<Messenger>,
    open: bool,
    button: Option<FocusHandle>,
    items: [Option<FocusHandle>; 4],
}

impl EventEmitter<SidebarEvent> for AccountFooter {}

impl AccountFooter {
    pub fn new(messenger: Entity<Messenger>, cx: &mut Context<Self>) -> Self {
        cx.observe(&messenger, |_, _, cx| cx.notify()).detach();
        Self {
            messenger,
            open: false,
            button: None,
            items: Default::default(),
        }
    }

    /// Opens the menu (for the preview of 12-account-menu.png).
    pub fn show_menu(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        if let Some(button) = &self.button {
            window.focus(button, cx);
        }
        cx.notify();
    }

    fn handle(&mut self, i: usize, cx: &mut Context<Self>) -> FocusHandle {
        self.items[i]
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    #[allow(clippy::too_many_arguments)]
    fn item(
        &mut self,
        i: usize,
        icon: &'static str,
        fill: bool,
        label: &'static str,
        event: SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let handle = self.handle(i, cx);
        let ring = focus::visible(&handle, window);
        div()
            .id(("account-item", i))
            .track_focus(&handle)
            .role(gpui::Role::MenuItem)
            .aria_label(label)
            .relative()
            .flex()
            .items_center()
            .gap(sp(12.))
            .w_full()
            .min_h(theme::CONTROL)
            .px(sp(10.))
            .rounded(theme::RADIUS_CONTROL)
            .text_color(theme::TEXT)
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover(|s| s.bg(theme::RAISED))
            .when(ring, |d| d.bg(theme::RAISED))
            .child(
                Icon::new(icon)
                    .size(sp(18.))
                    .fill(fill)
                    .color(theme::TEXT_3),
            )
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close(window, cx);
                cx.emit(event.clone());
            }))
    }

    fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let m = self.messenger.read(cx);
        let (name, id) = (m.me.username.clone(), m.me.id);
        let avatar = my_avatar(m.rows.as_deref().unwrap_or_default(), id);
        let pictures = m.pictures.clone();
        let picture = super::model::picture(&pictures, avatar.as_deref(), cx);
        let profile = self.handle(0, cx);
        let ring = focus::visible(&profile, window);
        let mut big = Avatar::new(name.clone()).size(sp(40.)).round(true);
        if let Some(p) = picture {
            big = big.picture(p);
        }
        let settings = self.item(
            1,
            "settings",
            true,
            "Settings",
            SidebarEvent::Settings,
            window,
            cx,
        );
        let sign_out = self.item(
            2,
            "logout",
            true,
            "Sign out",
            SidebarEvent::SignOut,
            window,
            cx,
        );
        let quit = self.item(
            3,
            "close",
            false,
            "Quit Invid Desktop",
            SidebarEvent::Quit,
            window,
            cx,
        );
        popover_surface()
            .id("account-menu")
            .role(gpui::Role::Menu)
            .aria_label("Account menu")
            .w(sp(260.))
            .overflow_hidden()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let step: isize = match e.keystroke.key.as_str() {
                    "down" => 1,
                    "up" => -1,
                    _ => return,
                };
                cx.stop_propagation();
                let at = this
                    .items
                    .iter()
                    .position(|h| h.as_ref().is_some_and(|h| h.is_focused(window)));
                let next = match at {
                    Some(i) => (i as isize + step).rem_euclid(4) as usize,
                    None if step > 0 => 0,
                    None => 3,
                };
                let handle = this.handle(next, cx);
                window.focus(&handle, cx);
            }))
            .child(
                div()
                    .id("account-profile")
                    .track_focus(&profile)
                    .role(gpui::Role::MenuItem)
                    .aria_label(SharedString::from(format!("{name}, View profile")))
                    .flex()
                    .items_center()
                    .gap(sp(12.))
                    .w_full()
                    .py(sp(14.))
                    .px(sp(16.))
                    .border_b_1()
                    .border_color(theme::BORDER)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::RAISED))
                    .when(ring, |d| d.bg(theme::RAISED))
                    .child(big)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .line_height(relative(1.3))
                            .child(
                                div()
                                    .text_size(sp(16.))
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .child("View profile"),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close(window, cx);
                        open_site(&profile_path(id), cx);
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(2.))
                    .p(sp(6.))
                    .child(settings)
                    .child(menu_rule())
                    .child(sign_out)
                    .child(quit),
            )
    }
}

impl Render for AccountFooter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.messenger.read(cx);
        let name = m.me.username.clone();
        let avatar = my_avatar(m.rows.as_deref().unwrap_or_default(), m.me.id);
        let pictures = m.pictures.clone();
        let picture = super::model::picture(&pictures, avatar.as_deref(), cx);
        let open = self.open;
        let button = self
            .button
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let ring = focus::visible(&button, window);
        let mut small = Avatar::new(name.clone())
            .size(sp(32.))
            .round(true)
            .presence(Some(Presence::Online))
            .surface(if open { theme::RAISED } else { theme::CANVAS })
            .hover_surface("account-trigger", theme::RAISED);
        if let Some(p) = picture {
            small = small.picture(p);
        }
        let trigger = div()
            .id("account")
            .group("account-trigger")
            .track_focus(&button)
            .role(gpui::Role::Button)
            .aria_label("Account menu")
            .aria_expanded(open)
            .relative()
            .flex()
            .flex_1()
            .items_center()
            .gap(sp(10.))
            .min_w_0()
            .h(sp(44.))
            .px(sp(6.))
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .when(open, |d| d.bg(theme::RAISED))
            .hover(|s| s.bg(theme::RAISED))
            .child(small)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .line_height(relative(1.35))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child("Online"),
                    ),
            )
            .child(
                Icon::new(if open { "expand_more" } else { "expand_less" })
                    .size(sp(18.))
                    .color(theme::TEXT_3),
            )
            .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open = !this.open;
                if this.open && window.last_input_was_keyboard() {
                    let first = this.handle(1, cx);
                    window.on_next_frame(move |window, cx| window.focus(&first, cx));
                }
                cx.notify();
            }));
        let menu = open.then(|| self.menu(window, cx));
        let me = cx.weak_entity();
        let popover = Popover::new("account-popover", open, trigger, move |window, cx| {
            let _ = me.update(cx, |this, cx| this.close(window, cx));
        })
        .placement(Placement::AboveStart)
        .gap(sp(8. + 6.))
        .block();
        let popover = match menu {
            Some(menu) => popover.content(menu),
            None => popover,
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(sp(56.))
            .px(sp(8.))
            .border_t_1()
            .border_color(theme::BORDER)
            .bg(theme::CANVAS)
            .child(div().flex_1().min_w_0().child(popover))
    }
}
