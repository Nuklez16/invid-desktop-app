//! The tray icon's menu as 1.0.0 drew it (`TrayMenu.tsx`, tray.css): its own
//! small window wearing the app's colours on Windows. Linux shows the same
//! items in the desktop's own menu (see the app's tray module).
use crate::theme::sp;
use crate::{
    theme,
    ui::{Icon, Spaced, focus, menu_rule},
};
use gpui::{
    App, AppContext, Bounds, Context, FocusHandle, FontWeight, IntoElement, KeyDownEvent, Pixels,
    Point, Render, SharedString, Window, WindowBounds, WindowKind, WindowOptions, div, img,
    prelude::*, size,
};
use std::rc::Rc;

/// What the menu shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayItems {
    pub muted: bool,
    /// None where starting at sign-in is not offered or cannot be read.
    pub autostart: Option<bool>,
    pub updates: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayChoice {
    Open,
    Mute,
    Autostart,
    Updates,
    Quit,
    /// Escape, or the menu lost focus.
    Hide,
}

pub const WIDTH: f32 = 248.;

/// The window's height for these items (249.5 with all of them).
pub fn height(items: &TrayItems) -> f32 {
    let missing = usize::from(items.autostart.is_none()) + usize::from(!items.updates);
    (250. - 34. * missing as f32).ceil()
}

type Choose = Rc<dyn Fn(TrayChoice, &mut Window, &mut App)>;

pub struct TrayMenu {
    items: TrayItems,
    rows: Vec<FocusHandle>,
    choose: Choose,
    _activation: Option<gpui::Subscription>,
}

impl TrayMenu {
    pub fn new(
        items: TrayItems,
        choose: impl Fn(TrayChoice, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            items,
            rows: (0..5).map(|_| cx.focus_handle()).collect(),
            choose: Rc::new(choose),
            _activation: None,
        }
    }

    /// In its own window: hide when another window takes the focus, as the
    /// 1.0.0 menu window did.
    fn hide_when_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._activation = Some(cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                let choose = this.choose.clone();
                choose(TrayChoice::Hide, window, cx);
            }
        }));
    }

    fn choices(&self) -> Vec<TrayChoice> {
        let mut all = vec![TrayChoice::Open, TrayChoice::Mute];
        if self.items.autostart.is_some() {
            all.push(TrayChoice::Autostart);
        }
        if self.items.updates {
            all.push(TrayChoice::Updates);
        }
        all.push(TrayChoice::Quit);
        all
    }

    fn row(&self, n: usize, choice: TrayChoice, window: &Window) -> gpui::AnyElement {
        let (icon, label, checked) = match choice {
            TrayChoice::Open => ("open_in_new", "Open Invid Desktop", None),
            TrayChoice::Mute => (
                if self.items.muted {
                    "notifications_off"
                } else {
                    "notifications"
                },
                "Mute notifications",
                Some(self.items.muted),
            ),
            TrayChoice::Autostart => ("rocket_launch", "Open when I sign in", self.items.autostart),
            TrayChoice::Updates => ("update", "Check for updates…", None),
            TrayChoice::Quit | TrayChoice::Hide => ("close", "Quit Invid Desktop", None),
        };
        let danger = choice == TrayChoice::Quit;
        let handle = self.rows[n].clone();
        let lit = focus::visible(&handle, window) || handle.is_focused(window);
        let fg = if danger {
            theme::DANGER_TEXT
        } else if lit {
            theme::TEXT
        } else {
            theme::TEXT_2
        };
        let choose = self.choose.clone();
        div()
            .id(("tray-item", n))
            .track_focus(&handle)
            .role(if checked.is_some() {
                gpui::Role::MenuItemCheckBox
            } else {
                gpui::Role::MenuItem
            })
            .aria_label(label)
            .when_some(checked, |d, on| {
                d.aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
            })
            .flex()
            .items_center()
            .gap(sp(10.))
            .min_h(sp(32.))
            .px(sp(10.))
            .rounded(theme::RADIUS_CONTROL)
            .text_size(theme::TEXT_CONTROL)
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .cursor_pointer()
            .when(lit, |d| {
                d.bg(if danger {
                    theme::ACCENT_TINT
                } else {
                    theme::RAISED
                })
            })
            .hover(move |s| {
                s.bg(if danger {
                    theme::ACCENT_TINT
                } else {
                    theme::RAISED
                })
                .text_color(if danger {
                    theme::DANGER_TEXT
                } else {
                    theme::TEXT
                })
            })
            .child(Icon::new(icon).size(sp(18.)).color(if danger {
                theme::DANGER_TEXT
            } else if lit {
                theme::TEXT
            } else {
                theme::TEXT_3
            }))
            .child(div().flex_1().min_w_0().child(label))
            .when_some(checked, |d, on| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(sp(18.))
                        .border_1()
                        .rounded(theme::RADIUS_CONTROL)
                        .border_color(if on {
                            theme::ACCENT
                        } else {
                            theme::CONTROL_HOVER
                        })
                        .bg(if on { theme::ACCENT } else { theme::SUNKEN })
                        .when(on, |d| {
                            d.child(Icon::new("check").size(sp(14.)).color(theme::WHITE))
                        }),
                )
            })
            .on_click(move |_, window, cx| choose(choice, window, cx))
            .into_any_element()
    }
}

impl Render for TrayMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = self.choices();
        let mut rows = Vec::new();
        for (n, choice) in choices.iter().copied().enumerate() {
            if matches!(
                choice,
                TrayChoice::Open | TrayChoice::Mute | TrayChoice::Quit
            ) {
                rows.push(menu_rule().into_any_element());
            }
            rows.push(self.row(n, choice, window));
        }
        let count = choices.len();
        let choose = self.choose.clone();
        div()
            .id("tray-menu")
            .role(gpui::Role::Menu)
            .aria_label("Invid Desktop")
            .flex()
            .flex_col()
            .gap(sp(2.))
            .w(sp(WIDTH))
            .size_full()
            .relative()
            .pt(sp(7.))
            .pb(sp(6.))
            .px(sp(6.))
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(theme::CONTROL_BORDER)
            .bg(theme::SURFACE)
            .text_color(theme::TEXT)
            .font(theme::ui_font(FontWeight::NORMAL))
            .text_size(theme::TEXT_BODY)
            .line_height(gpui::relative(theme::LINE_HEIGHT))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                let step: isize = match e.keystroke.key.as_str() {
                    "down" => 1,
                    "up" => -1,
                    "escape" => {
                        cx.stop_propagation();
                        choose(TrayChoice::Hide, window, cx);
                        return;
                    }
                    _ => return,
                };
                cx.stop_propagation();
                let at = this.rows[..count].iter().position(|h| h.is_focused(window));
                let next = match at {
                    Some(i) => (i as isize + step).rem_euclid(count as isize) as usize,
                    None if step > 0 => 0,
                    None => count - 1,
                };
                window.focus(&this.rows[next], cx);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(8.))
                    .pt(sp(6.))
                    .px(sp(10.))
                    .pb(sp(4.))
                    .child(img(crate::ui::images::logo(20.)).size(sp(20.)))
                    .child(
                        div().flex_1().child(
                            Spaced::new("Invid Desktop")
                                .uppercase()
                                .font(theme::display_font())
                                .size(sp(15.))
                                .tracking(0.03),
                        ),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(SharedString::from(concat!("v", env!("CARGO_PKG_VERSION")))),
                    ),
            )
            .children(rows)
            // The top edge is drawn by hand, not with `border_t`: the hidden
            // title bar gives the client area the window's whole top frame
            // (gpui's WM_NCCALCSIZE keeps `rgrc[0].top`), and on Windows the
            // first row is not reliably shown as a layout border. The 1px
            // line is a child at the first row, and the top padding is one
            // more than the bottom's so the content sits where it did.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(sp(1.))
                    .bg(theme::CONTROL_BORDER),
            )
    }
}

/// Opens the menu in its own window with its bottom right corner at `at`
/// (the pointer, in the screen's logical pixels), kept on the display.
pub fn open(
    at: Point<Pixels>,
    items: TrayItems,
    choose: impl Fn(TrayChoice, &mut Window, &mut App) + 'static,
    cx: &mut App,
) -> gpui::Task<Option<gpui::AnyWindowHandle>> {
    let menu = size(gpui::px(WIDTH), gpui::px(height(&items)));
    let display = cx
        .displays()
        .into_iter()
        .find(|d| d.bounds().contains(&at))
        .or_else(|| cx.primary_display());
    let mut origin = gpui::point(at.x - menu.width, at.y - menu.height);
    if let Some(d) = display {
        let b = d.bounds();
        origin.x = origin
            .x
            .clamp(b.origin.x, b.origin.x + b.size.width - menu.width);
        origin.y = origin
            .y
            .clamp(b.origin.y, b.origin.y + b.size.height - menu.height);
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, menu))),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_decorations: Some(gpui::WindowDecorations::Client),
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| {
            let mut menu = TrayMenu::new(items, choose, cx);
            menu.hide_when_left(window, cx);
            menu
        });
        let first = view.read(cx).rows[0].clone();
        window.focus(&first, cx);
        view
    });
    cx.spawn(async move |_| opening.await.ok().map(Into::into))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_fits_the_items_shown() {
        let all = TrayItems {
            muted: false,
            autostart: Some(false),
            updates: true,
        };
        assert_eq!(height(&all), 250.);
        let bare = TrayItems {
            autostart: None,
            updates: false,
            ..all
        };
        assert_eq!(height(&bare), 182.);
    }
}
