//! The pane a watched screen share, Watch together or the personal player
//! shows in, above the chat: a title row (icon, title, a line under it, buttons), the video,
//! and a row of controls. `Stage`, `Together` and `Personal` keep their own
//! state and media and describe themselves to it, so all are laid out alike.
//!
//! The pane knows nothing of shares or players: it takes a description and
//! returns the element, which its owner may decorate (full screen's keys)
//! or wrap (drawn over the window). With more than one thing open, the
//! others are small tiles ([`SmallTile`]) in the large one's pane.
use super::model::{self, CantPlay, ChatPart, Remedy, Room};
use crate::{
    theme,
    ui::{Button, Icon, IconButton, Scrollbar, Slider, context_menu, focus, tooltip},
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, ElementId, FocusHandle, FontWeight, IntoElement,
    Pixels, RenderOnce, ScrollHandle, SharedString, Stateful, Window, canvas, div, prelude::*,
    relative,
};
use std::{cell::Cell, rc::Rc};

/// The space at the pane's sides, in 100% pixels.
pub const PADDING: f32 = 16.;

/// What the pane shows in its video's place.
pub enum Video {
    /// The video, or why it can't show, in the video box: the pane's full
    /// width, `Room::video` high (all the pane is given in full screen, or
    /// with the chat hidden), with rounded corners. The element fills the
    /// box.
    Frame(AnyElement),
    /// A 96px box instead: it plays in its own window ([`own_window`]).
    /// As high as the video box while a column is beside it or in its
    /// place, so the column has room.
    Note(AnyElement),
}

/// The width of the column beside the video.
const SIDE_WIDTH: f32 = 300.;

/// Where the pane's side column goes. The column is a flex column: what
/// is in it grows (`flex_grow_1`) to fill it and may shrink (`min_h_0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// 300px wide beside the video box, 8px from it and as high.
    Beside,
    /// In the video box's place, at its size. The video isn't laid out.
    Instead,
    /// Under the video's box, at its width and at most `Room::under` high.
    Under,
}

type Measured = Rc<dyn Fn(f32, &mut Window, &mut App)>;
type Hover = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// A pane, described: build it with [`Pane::build`].
pub struct Pane {
    id: ElementId,
    label: SharedString,
    icon: SharedString,
    title: SharedString,
    subtitle: SharedString,
    subtitle_tooltip: Option<SharedString>,
    actions: Vec<AnyElement>,
    video: Video,
    side: Option<(Side, AnyElement)>,
    on_width: Option<Measured>,
    controls: Vec<AnyElement>,
    room: Room,
    tight: bool,
    full: bool,
    rows_hidden: bool,
    on_rows_hover: Option<Hover>,
}

impl Pane {
    /// `label` names the pane for screen readers; `icon` is the title's
    /// Material Symbol, drawn 20px in the accent.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        icon: impl Into<SharedString>,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        video: Video,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: icon.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            subtitle_tooltip: None,
            actions: Vec::new(),
            video,
            side: None,
            on_width: None,
            controls: Vec::new(),
            room: Room::default(),
            tight: false,
            full: false,
            rows_hidden: false,
            on_rows_hover: None,
        }
    }

    /// A tooltip on the line under the title (who is watching).
    pub fn subtitle_tooltip(mut self, tip: Option<impl Into<SharedString>>) -> Self {
        self.subtitle_tooltip = tip.map(Into::into);
        self
    }

    /// A button at the title row's right, after those added before.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// A column of more: beside the video, in its place, or under it.
    pub fn side(mut self, side: Option<(Side, AnyElement)>) -> Self {
        self.side = side;
        self
    }

    /// Told the width inside the pane's padding, in 100% pixels, each time
    /// it is laid out (while drawing: defer what draws again).
    pub fn on_width(mut self, told: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_width = Some(Rc::new(told));
        self
    }

    /// A control in the controls row, after those added before. 28px
    /// controls, 8px apart; a control that should take the room left is
    /// given `flex_1` by its owner.
    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.controls.push(control.into_any_element());
        self
    }

    pub fn controls(mut self, controls: impl IntoIterator<Item = AnyElement>) -> Self {
        self.controls.extend(controls);
        self
    }

    /// How it and the chat share the column. Not needed in full screen.
    pub fn room(mut self, room: Room) -> Self {
        self.room = room;
        self
    }

    /// Without room for 8px between the controls: 4px.
    pub fn tight(mut self, tight: bool) -> Self {
        self.tight = tight;
        self
    }

    /// Filling the window: the video takes the height the rows leave.
    pub fn full(mut self, full: bool) -> Self {
        self.full = full;
        self
    }

    /// The title and controls rows keep their room but don't show (full
    /// screen while the pointer rests).
    pub fn rows_hidden(mut self, hidden: bool) -> Self {
        self.rows_hidden = hidden;
        self
    }

    /// Told when the pointer comes onto or leaves either row.
    pub fn on_rows_hover(mut self, hover: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_rows_hover = Some(Rc::new(hover));
        self
    }

    /// The pane's element: 16px side and 12px top and bottom padding, 10px
    /// between the rows, on `SUNKEN` with a bottom border.
    pub fn build(self) -> Stateful<Div> {
        let chat = self.room.chat;
        // The pane is given its height, and the video takes what is left.
        let fills = self.full || chat == ChatPart::Hidden;
        // The chat has the video's place.
        let rows_alone = !self.full && chat == ChatPart::Instead;
        let hidden = self.rows_hidden;
        let hover = self.on_rows_hover;
        let row = |d: Stateful<Div>| {
            let hover = hover.clone();
            d.when(hidden, |d| d.invisible())
                .when_some(hover, |d, hover| {
                    d.on_hover(move |on: &bool, window, cx| hover(*on, window, cx))
                })
        };
        let subtitle = div()
            .id("pane-subtitle")
            .text_size(theme::TEXT_META)
            .line_height(relative(1.5))
            .text_color(theme::TEXT_3)
            .truncate()
            .child(self.subtitle)
            .when_some(self.subtitle_tooltip, |d, tip| d.tooltip(tooltip(tip)));
        let title_row = row(div().id("pane-title"))
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(8.))
            .child(
                Icon::new(self.icon)
                    .size(theme::sp(20.))
                    .color(theme::ACCENT),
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
                            .line_height(relative(1.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT)
                            .truncate()
                            .child(self.title),
                    )
                    .child(subtitle),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::sp(8.))
                    .children(self.actions),
            );
        let (mut beside, mut instead, mut under) = (None, None, None);
        if let Some((place, side)) = self.side {
            *match place {
                Side::Beside => &mut beside,
                Side::Instead => &mut instead,
                Side::Under => &mut under,
            } = Some(side);
        }
        let column_shown = beside.is_some() || instead.is_some();
        let column = || div().flex().flex_col().min_h_0().overflow_hidden();
        let (note, video) = match self.video {
            Video::Frame(video) => (false, video),
            Video::Note(note) => (true, note),
        };
        let body = match instead {
            Some(side) => column().flex_1().min_w_0().child(side),
            None => div()
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .rounded(theme::RADIUS_PANEL)
                .overflow_hidden()
                .bg(theme::VIDEO_BACKDROP)
                .child(video),
        };
        let video = div()
            .relative()
            .flex()
            .flex_none()
            .w_full()
            .gap(theme::sp(8.))
            .map(|d| {
                if fills {
                    d.flex_1().min_h_0()
                } else if note && !column_shown {
                    d.h(theme::sp(model::NOTE_HEIGHT))
                } else {
                    d.h(theme::sp(self.room.video))
                }
            })
            .child(body)
            .children(beside.map(|side| column().flex_none().w(theme::sp(SIDE_WIDTH)).child(side)))
            .when_some(self.on_width, |d, told| {
                d.child(
                    canvas(
                        move |bounds, window, cx| {
                            let width = bounds.size.width / theme::scaled(1., window);
                            told(width, window, cx);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            });
        let under = under.map(|side| {
            column()
                .flex_none()
                .w_full()
                .max_h(theme::sp(self.room.under))
                .child(side)
        });
        let controls = row(div().id("pane-controls"))
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(if self.tight { 4. } else { 8. }))
            .min_h(theme::CONTROL_SM)
            .role(gpui::Role::Toolbar)
            .aria_label(SharedString::from(format!("{} controls", self.label)))
            .children(self.controls);
        div()
            .id(self.id)
            .role(gpui::Role::Region)
            .aria_label(self.label)
            .flex()
            .flex_col()
            .map(|d| {
                if chat == ChatPart::Hidden {
                    d.flex_1().min_h_0()
                } else {
                    d.flex_none()
                }
            })
            .gap(theme::sp(model::PANE_GAP))
            .px(theme::sp(PADDING))
            .py(theme::sp(12.))
            .bg(theme::SUNKEN)
            .when(!fills, |d| d.border_b_1().border_color(theme::BORDER))
            .child(title_row)
            .when(!rows_alone, |d| d.child(video).children(under))
            .child(controls)
    }
}

/// What a [`Video::Note`] box says: "Playing in its own window." or why
/// not, under `icon` and over `buttons` (one brings it back).
pub fn own_window(
    icon: &'static str,
    text: impl Into<SharedString>,
    buttons: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(theme::sp(4.))
        .px(theme::sp(12.))
        .text_size(theme::TEXT_META)
        .line_height(relative(1.5))
        .text_color(theme::TEXT_3)
        .child(Icon::new(icon).size(theme::sp(20.)).color(theme::TEXT_3))
        .child(div().max_w_full().truncate().child(text.into()))
        .child(
            div()
                .flex()
                .gap(theme::sp(8.))
                .pt(theme::sp(4.))
                .children(buttons),
        )
        .into_any_element()
}

/// Why there is no video, in its box: an icon over the words, over a
/// button where one helps. Smaller in a small tile, whose box is low.
pub fn notice(state: &CantPlay, small: bool, button: Option<AnyElement>) -> AnyElement {
    let words = SharedString::from(state.words.clone());
    // Words from the system may be longer than the box holds.
    let long = state.words.chars().count() > 150;
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(theme::sp(if small { 8. } else { 12. }))
        .p(theme::sp(12.))
        .child(
            Icon::new(state.icon)
                .size(theme::sp(28.))
                .color(theme::TEXT_3),
        )
        .child(
            div()
                .id("pane-notice")
                .debug_selector(|| "pane-notice".into())
                .role(gpui::Role::Status)
                .aria_label(words.clone())
                .max_w(theme::sp(280.))
                .text_center()
                .text_size(if small {
                    theme::TEXT_META
                } else {
                    theme::TEXT_CONTROL
                })
                .line_height(relative(1.5))
                .text_color(theme::TEXT_2)
                .line_clamp(4)
                .when(long, |d| d.tooltip(tooltip(words.clone())))
                .child(words),
        )
        .children(button)
        .into_any_element()
}

/// The button a [`CantPlay`] asks for, small, with its icon.
pub fn remedy_button(
    id: impl Into<SharedString>,
    remedy: Remedy,
    title: impl Into<SharedString>,
    press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let id = id.into();
    let selector = id.to_string();
    let (icon, label) = match remedy {
        Remedy::Skip => ("skip_next", "Skip"),
        Remedy::AddLink => ("add", "Add a link"),
        Remedy::TryAgain => ("refresh", "Try again"),
    };
    div()
        .flex_none()
        .debug_selector(move || selector)
        .child(
            Button::new(id, label)
                .small()
                .icon(icon)
                .icon_size(theme::sp(16.))
                .title(title)
                .on_click(press),
        )
        .into_any_element()
}

/// How a share arrives, at the controls row's left: "30 fps · 0% loss ·
/// 80 ms delay", or in amber with a warning before "Poor connection · ".
pub fn figures(id: impl Into<ElementId>, figures: &str, poor: bool) -> AnyElement {
    let colour = if poor { theme::WARN } else { theme::TEXT_3 };
    let text = if poor {
        format!("Poor connection · {figures}")
    } else {
        figures.to_owned()
    };
    div()
        .id(id)
        .flex()
        .min_w_0()
        .items_center()
        .gap(theme::sp(6.))
        .pl(theme::sp(4.))
        .text_size(theme::TEXT_META)
        .text_color(colour)
        .role(gpui::Role::Status)
        .aria_label(SharedString::from(format!("Arriving at {text}")))
        .when(poor, |d| {
            d.child(Icon::new("warning").size(theme::sp(16.)).color(theme::WARN))
        })
        .child(div().min_w_0().truncate().child(text))
        .into_any_element()
}

/// Small grey words in the controls row: the time, or "Live".
pub fn words(words: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(words.into())
}

/// A 28px control that opens and closes the pane's side column: an icon
/// and how many are in it, lit while open. `label` says what pressing it
/// does ("Show the queue") and is its tooltip; `name` says it to screen
/// readers, with the count in words.
#[allow(clippy::too_many_arguments)]
pub fn count_button(
    id: &'static str,
    icon: &'static str,
    count: usize,
    label: impl Into<SharedString>,
    name: impl Into<SharedString>,
    open: bool,
    handle: &FocusHandle,
    press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &Window,
) -> AnyElement {
    let colour = if open { theme::TEXT } else { theme::TEXT_2 };
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .group(id)
        .track_focus(handle)
        .role(gpui::Role::Button)
        .aria_label(name.into())
        .aria_expanded(open)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sp(4.))
        .h(theme::CONTROL_SM)
        .px(theme::sp(8.))
        .rounded(theme::RADIUS_CONTROL)
        .cursor_pointer()
        .text_size(theme::TEXT_CONTROL)
        .line_height(relative(1.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(colour)
        .map(|d| {
            if open {
                d.bg(theme::OVERLAY)
            } else {
                d.hover(|s| s.bg(theme::RAISED).text_color(theme::TEXT))
            }
        })
        .child(
            Icon::new(icon)
                .size(theme::sp(18.))
                .color(colour)
                .hover_color(id, theme::TEXT),
        )
        .child(count.to_string())
        .tooltip(tooltip(label.into()))
        .when(focus::visible(handle, window), |d| {
            d.child(focus::ring(theme::RADIUS_CONTROL))
        })
        .on_click(press)
        .into_any_element()
}

/// The least height the queue keeps under small tiles; the column scrolls
/// when that doesn't fit.
const QUEUE_MIN_HEIGHT: f32 = 120.;

/// What the large pane shows of the other things open.
#[derive(Default)]
pub struct Others {
    /// Their small tiles, while the side column shows them.
    pub tiles: Vec<AnyElement>,
    /// The button that opens the column, where it doesn't fit beside the
    /// video. For the controls row.
    pub button: Option<AnyElement>,
    /// In a small window, the button that hides and shows the chat. For
    /// the controls row, before full screen.
    pub chat: Option<AnyElement>,
    /// The chat has the video's place, so no column can show.
    pub covered: bool,
    /// The column goes in the video's place, not beside it.
    pub instead: bool,
    pub scroll: ScrollHandle,
}

impl Others {
    /// The pane's side column: the small tiles with `queue`, if it is open,
    /// under them, all of it scrolling; without tiles, `queue` where it
    /// goes alone. `queue_scroll` is the queue's own list.
    pub fn side(
        self,
        queue: Option<(Side, AnyElement)>,
        queue_scroll: &ScrollHandle,
    ) -> Option<(Side, AnyElement)> {
        if self.tiles.is_empty() {
            return queue;
        }
        let list = queue_scroll.clone();
        let queue = queue.map(|(_, queue)| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(theme::sp(QUEUE_MIN_HEIGHT))
                // The wheel moves the queue's list, and the column only
                // once the list is at its end.
                .on_scroll(move |e, window, cx| {
                    let delta = e.delta.pixel_delta(window.line_height()).y;
                    let (at, end) = (-list.offset().y, list.max_offset().y);
                    if (delta < Pixels::ZERO && at < end)
                        || (delta > Pixels::ZERO && at > Pixels::ZERO)
                    {
                        cx.stop_propagation();
                    }
                })
                .child(queue)
        });
        let column = div()
            .relative()
            .flex()
            .flex_col()
            .flex_grow_1()
            .min_h_0()
            .child(
                div()
                    .id("pane-column")
                    .debug_selector(|| "pane-column".into())
                    .role(gpui::Role::Group)
                    .aria_label("Also open")
                    .flex()
                    .flex_col()
                    .flex_grow_1()
                    .min_h_0()
                    .gap(theme::sp(8.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(self.tiles)
                    .children(queue),
            )
            .child(Scrollbar::new("pane-column-scrollbar", &self.scroll));
        let place = if self.instead {
            Side::Instead
        } else {
            Side::Beside
        };
        Some((place, column.into_any_element()))
    }
}

pub type Press = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What a small tile's swap button does, and the focus it keeps while the
/// two change places.
pub struct Swap {
    pub press: Press,
    pub focus: FocusHandle,
}

/// Something open that isn't the large one: its video over a 36px bar with
/// its name and buttons. The bar is under the video, never over it: on
/// Windows nothing can be drawn over the player's web view.
pub struct SmallTile {
    /// Tells its elements from another tile's.
    pub key: String,
    pub icon: &'static str,
    pub name: SharedString,
    /// A tooltip on the name.
    pub tip: Option<SharedString>,
    /// The video and its height, in 100% pixels. Without one the tile is
    /// its bar alone.
    pub video: Option<(f32, AnyElement)>,
    /// A button before the others.
    pub extra: Option<AnyElement>,
    pub muted: bool,
    pub swap: Swap,
    /// None where the app can't mute it: no button.
    pub on_mute: Option<Press>,
    /// What leaving it is called ("Stop watching ben's screen").
    pub leave: String,
    pub on_leave: Press,
}

impl SmallTile {
    pub fn build(self) -> AnyElement {
        let (key, name) = (self.key, self.name);
        let button = |what: &str, icon: &'static str, label: String| {
            let id = SharedString::from(format!("tile-{what}-{key}"));
            (
                div().debug_selector({
                    let id = id.clone();
                    move || id.to_string()
                }),
                IconButton::new(id, icon, label).icon_size(theme::sp(18.)),
            )
        };
        let (swap_at, swap) = button("swap", "swap_horiz", format!("Make {name} the large one"));
        let (mute_at, mute) = if self.muted {
            button("mute", "volume_off", format!("Unmute {name}"))
        } else {
            button("mute", "volume_up", format!("Mute {name}"))
        };
        let (leave_at, leave) = button("leave", "close", self.leave);
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .h(theme::sp(36.))
            .pl(theme::sp(10.))
            .pr(theme::sp(4.))
            .gap(theme::sp(2.))
            .child(
                Icon::new(self.icon)
                    .size(theme::sp(16.))
                    .color(theme::ACCENT_TEXT),
            )
            .child(
                div()
                    .id("tile-name")
                    .flex_1()
                    .min_w_0()
                    .pl(theme::sp(4.))
                    .truncate()
                    .text_size(theme::TEXT_META)
                    .line_height(relative(1.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::TEXT)
                    .child(name.clone())
                    .when_some(self.tip, |d, tip| d.tooltip(tooltip(tip))),
            )
            .children(self.extra)
            .child(swap_at.child(swap.track_focus(&self.swap.focus).on_click(self.swap.press)))
            .children(
                self.on_mute
                    .map(|press| mute_at.child(mute.pressed(self.muted).on_click(press))),
            )
            .child(leave_at.child(leave.on_click(self.on_leave)));
        let selector = format!("tile-{key}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(gpui::Role::Group)
            .aria_label(name)
            .flex()
            .flex_col()
            .flex_none()
            .w(theme::sp(SIDE_WIDTH))
            .overflow_hidden()
            .rounded(theme::RADIUS_PANEL)
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .bg(theme::SURFACE)
            .children(self.video.map(|(height, video)| {
                div()
                    .flex()
                    .flex_none()
                    .w_full()
                    .h(theme::sp(height))
                    .bg(theme::VIDEO_BACKDROP)
                    .child(video)
            }))
            .child(bar)
            .into_any_element()
    }
}

/// The ⋯ button of a title row. Pressing it again closes its menu
/// (`context_menu::toggle`, as CLAUDE.md asks). `open` opens the menu,
/// told whether the keyboard pressed it; `at` keeps the button's bounds,
/// for `context_menu::open_under`.
pub fn more_button(
    id: &'static str,
    label: impl Into<SharedString>,
    at: Rc<Cell<Option<Bounds<Pixels>>>>,
    open: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let expanded = context_menu::opened(id, cx);
    let laid = at.clone();
    div()
        .relative()
        .flex_none()
        .debug_selector(move || id.to_owned())
        .child(
            IconButton::new(id, "more_horiz", label)
                .expanded(expanded)
                .on_click(move |e, window, cx| {
                    if !context_menu::toggle(id, e, window, cx) {
                        return;
                    }
                    let keyboard = matches!(e, ClickEvent::Keyboard(_));
                    if let ClickEvent::Keyboard(k) = e {
                        at.set(Some(k.bounds));
                    }
                    open(keyboard, window, cx);
                    context_menu::opened_by(id, cx);
                }),
        )
        .child(
            canvas(move |bounds, _, _| laid.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
        .into_any_element()
}

type Toggle = Rc<dyn Fn(&mut Window, &mut App)>;
type Change = Rc<dyn Fn(f32, &mut Window, &mut App)>;

/// The sound of what the pane shows, for you only: an icon that mutes and
/// unmutes, and an 80px slider beside it, in the row, while the icon or
/// the slider is pointed at or focused. Never a popover: on Windows the
/// player's web view would hide while one is open.
#[derive(IntoElement)]
pub struct Volume {
    id: SharedString,
    muted: bool,
    level: f32,
    max: f32,
    step: f32,
    mute: SharedString,
    unmute: SharedString,
    label: SharedString,
    shown: bool,
    slider: bool,
    on_toggle: Option<Toggle>,
    on_change: Option<Change>,
}

impl Volume {
    /// `level` from 0 to `max` (shown as 0 while muted).
    pub fn new(id: impl Into<SharedString>, muted: bool, level: f32, max: f32) -> Self {
        Self {
            id: id.into(),
            muted,
            level,
            max,
            step: 1.,
            mute: "Mute".into(),
            unmute: "Unmute".into(),
            label: "Volume".into(),
            shown: false,
            slider: true,
            on_toggle: None,
            on_change: None,
        }
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// The icon's names while sounding and while muted, and the slider's.
    pub fn labels(
        mut self,
        mute: impl Into<SharedString>,
        unmute: impl Into<SharedString>,
        slider: impl Into<SharedString>,
    ) -> Self {
        self.mute = mute.into();
        self.unmute = unmute.into();
        self.label = slider.into();
        self
    }

    /// The slider shows whatever the pointer does (previews).
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// Without room for the slider in the row, the icon is alone.
    pub fn slider(mut self, fits: bool) -> Self {
        self.slider = fits;
        self
    }

    pub fn on_toggle(mut self, toggle: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(toggle));
        self
    }

    pub fn on_change(mut self, change: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(change));
        self
    }
}

impl RenderOnce for Volume {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hovered = window.use_keyed_state(
            SharedString::from(format!("{}-hovered", self.id)),
            cx,
            |_, _| false,
        );
        // Holds the focus of the icon and the slider, so either keeps the
        // slider out. Not a tab stop itself.
        let within = window
            .use_keyed_state(
                SharedString::from(format!("{}-within", self.id)),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let open =
            self.slider && (self.shown || *hovered.read(cx) || within.contains_focused(window, cx));
        let toggle = self.on_toggle.clone();
        let change = self.on_change.clone();
        let level = if self.muted { 0. } else { self.level };
        div()
            .id(self.id.clone())
            .track_focus(&within)
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(8.))
            .on_hover(move |on: &bool, _, cx| {
                hovered.update(cx, |h, cx| {
                    if *h != *on {
                        *h = *on;
                        cx.notify();
                    }
                })
            })
            .child(
                IconButton::new(
                    SharedString::from(format!("{}-mute", self.id)),
                    if self.muted {
                        "volume_off"
                    } else {
                        "volume_up"
                    },
                    if self.muted {
                        self.unmute.clone()
                    } else {
                        self.mute.clone()
                    },
                )
                .pressed(self.muted)
                .on_click(move |_, window, cx| {
                    if let Some(toggle) = &toggle {
                        toggle(window, cx);
                    }
                }),
            )
            .when(open, |d| {
                d.child(
                    div().flex_none().w(theme::sp(80.)).child(
                        Slider::new(
                            SharedString::from(format!("{}-level", self.id)),
                            level,
                            0.,
                            self.max,
                        )
                        .step(self.step)
                        .label(self.label.clone())
                        .on_change(move |value, window, cx| {
                            if let Some(change) = &change {
                                change(value, window, cx);
                            }
                        }),
                    ),
                )
            })
    }
}
