//! The right-click menu from contextMenu.tsx (`.context-menu`): opened at the
//! pointer, or by the context-menu key or Shift+F10 on a focused row with
//! its first item active. Arrow keys, Home and End move through it; Enter or
//! Space runs the active item; Escape or Tab closes it; a press outside it
//! closes it. Focus goes back to what had it. One menu is open at a time,
//! drawn by the root view above every other layer.
use crate::theme::sp;
use crate::theme::{self, Z};
use crate::ui::icon::Icon;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Global,
    IntoElement, KeyDownEvent, MouseDownEvent, Pixels, Point, Render, Rgba, SharedString, Window,
    WindowId, anchored, deferred, div, prelude::*,
};
use std::rc::Rc;

type Run = crate::ui::Handler;
type Build = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub struct Action {
    pub label: SharedString,
    pub icon: Option<SharedString>,
    pub hint: Option<SharedString>,
    pub danger: bool,
    pub disabled: bool,
    pub run: Run,
}

pub enum Item {
    Action(Action),
    Separator,
    /// A row the caller draws, such as the quick reactions above a message's items.
    Custom(Build),
}

impl Item {
    pub fn action(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Item::Action(Action {
            label: label.into(),
            icon: None,
            hint: None,
            danger: false,
            disabled: false,
            run: Rc::new(run),
        })
    }

    pub fn custom(build: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Item::Custom(Rc::new(build))
    }

    /// The quick reactions across the top of a message's menu
    /// (`.context-menu__reactions`). Picking one closes the menu.
    pub fn reactions(
        emojis: Vec<SharedString>,
        pick: impl Fn(SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        let pick = Rc::new(pick);
        Item::custom(move |_, _| {
            div()
                .id("context-menu-reactions")
                .flex()
                .gap(sp(2.))
                .pt(sp(2.))
                .px(sp(2.))
                .pb(sp(4.))
                .mb(sp(2.))
                .border_b_1()
                .border_color(theme::BORDER)
                .role(gpui::Role::Group)
                .aria_label("Quick reactions")
                .children(emojis.iter().cloned().enumerate().map(|(i, emoji)| {
                    let pick = pick.clone();
                    let chosen = emoji.clone();
                    let selector = format!("reaction-{emoji}");
                    div()
                        .id(("reaction", i))
                        .debug_selector(move || selector.clone())
                        .role(gpui::Role::Button)
                        .aria_label(emoji.clone())
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .h(sp(34.))
                        .rounded(theme::RADIUS_CONTROL)
                        .bg(theme::RAISED)
                        .text_size(sp(18.))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::OVERLAY))
                        .on_click(move |_, window, cx| {
                            close(window, cx);
                            pick(chosen.clone(), window, cx);
                        })
                        .child(emoji)
                }))
                .into_any_element()
        })
    }

    fn with(mut self, change: impl FnOnce(&mut Action)) -> Self {
        if let Item::Action(action) = &mut self {
            change(action);
        }
        self
    }

    pub fn icon(self, name: impl Into<SharedString>) -> Self {
        let name = name.into();
        self.with(|a| a.icon = Some(name))
    }

    /// A shortcut shown at the row's end, such as "Ctrl+C".
    pub fn hint(self, hint: impl Into<SharedString>) -> Self {
        let hint = hint.into();
        self.with(|a| a.hint = Some(hint))
    }

    pub fn danger(self, danger: bool) -> Self {
        self.with(|a| a.danger = danger)
    }

    pub fn disabled(self, disabled: bool) -> Self {
        self.with(|a| a.disabled = disabled)
    }

    fn enabled(&self) -> bool {
        matches!(self, Item::Action(a) if !a.disabled)
    }
}

pub struct ContextMenu {
    items: Vec<Item>,
    focus: FocusHandle,
    active: Option<usize>,
    /// Discord's composer menu spacing: taller rows, larger icons.
    roomy: bool,
}

#[derive(Default)]
struct Host {
    open: Option<Open>,
    /// A press outside closed the menu a button had opened: that button's
    /// click, from the same press, must not open it again.
    closed_by: Option<(SharedString, Point<Pixels>)>,
}

/// Kept outside the menu's entity so the menu can close itself while it is
/// being updated.
#[derive(Clone)]
struct Open {
    window: WindowId,
    menu: Entity<ContextMenu>,
    focus: FocusHandle,
    return_to: Option<FocusHandle>,
    position: Point<Pixels>,
    /// The menu's corner that sits at `position`.
    corner: gpui::Anchor,
    message: Option<(gpui::EntityId, u64)>,
    /// The button that opened the menu, so it can close it too.
    opener: Option<SharedString>,
}

impl Global for Host {}

/// For a button that opens a menu, before opening it: whether to open.
/// When this button's menu is open, closes it instead, as Discord's
/// buttons do. After opening, call [`opened_by`]. Every button that opens
/// a menu or picker must toggle (see CLAUDE.md).
pub fn toggle(
    opener: impl Into<SharedString>,
    click: &gpui::ClickEvent,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let opener = opener.into();
    let host = cx.default_global::<Host>();
    // The press on the button already closed the menu, as a press
    // outside it, before this click arrived.
    let closed = host.closed_by.take();
    if let (gpui::ClickEvent::Mouse(click), Some((key, at))) = (click, closed)
        && key == opener
        && click.down.position == at
    {
        return false;
    }
    // From the keyboard the menu is still open.
    if host
        .open
        .as_ref()
        .is_some_and(|o| o.opener.as_ref() == Some(&opener))
        && is_open(window, cx)
    {
        close(window, cx);
        return false;
    }
    true
}

/// Marks the menu just opened as `opener`'s, for [`toggle`].
pub fn opened_by(opener: impl Into<SharedString>, cx: &mut App) {
    if let Some(o) = cx.default_global::<Host>().open.as_mut() {
        o.opener = Some(opener.into());
    }
}

/// Whether the open menu is `opener`'s (see [`opened_by`]). Its button
/// shows itself expanded meanwhile, which keeps its tooltip off the menu.
pub fn opened(opener: &str, cx: &App) -> bool {
    cx.try_global::<Host>()
        .and_then(|h| h.open.as_ref())
        .is_some_and(|o| o.opener.as_deref() == Some(opener))
}

/// How far a message's toolbar stands above the message's row, as in
/// Discord: about half of its 34px.
pub const TOOLBAR_RAISE: f32 = 16.;

/// A message's hover actions, over the top edge of its row. Draw it with
/// [`raised`], and give it an `on_hover` that tells
/// [`MessageHover::changed`] about [`Over::Toolbar`]: it covers the row
/// above, which must not take the pointer meanwhile. The wheel still
/// scrolls the messages under it.
pub fn message_toolbar() -> gpui::Stateful<gpui::Div> {
    div()
        .block_mouse_except_scroll()
        .id("message-actions")
        .role(gpui::Role::Toolbar)
        .aria_label("Message actions")
        .debug_selector(|| "message-actions".into())
        .absolute()
        .top_0()
        .right(sp(16.))
        .flex()
        .items_center()
        .gap(sp(2.))
        .p(sp(2.))
        .border_1()
        .border_color(theme::CONTROL_BORDER)
        .rounded(theme::RADIUS_CONTROL)
        .bg(theme::RAISED)
        .shadow(theme::shadow_pop())
}

/// `toolbar`, `raise` above the top of its row ([`TOOLBAR_RAISE`]), or as far
/// as the list it is in has room for: the top row's stays whole, inside the
/// row. When it can't stand as high as it wants it moves `aside` to the left
/// instead, out of the way of what it would cover. Both at 100% scale.
pub fn raised(toolbar: impl IntoElement, raise: f32, aside: f32) -> Raised {
    Raised {
        toolbar: toolbar.into_any_element(),
        raise: sp(raise),
        aside: sp(aside),
    }
}

/// See [`raised`].
pub struct Raised {
    toolbar: AnyElement,
    raise: gpui::Rems,
    aside: gpui::Rems,
}

impl gpui::Element for Raised {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        (self.toolbar.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let raise = self.raise.to_pixels(window.rem_size());
        // Never below the row's top: scrolled out, it goes with its row.
        let room = bounds.top() - window.content_mask().bounds.top();
        let up = raise.min(room).max(Pixels::ZERO);
        let left = if up < raise {
            self.aside.to_pixels(window.rem_size())
        } else {
            Pixels::ZERO
        };
        window.with_element_offset(gpui::point(-left, -up), |window| {
            self.toolbar.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.toolbar.paint(window, cx);
    }
}

pub fn open(position: Point<Pixels>, items: Vec<Item>, window: &mut Window, cx: &mut App) {
    show(position, items, false, None, window, cx);
}

pub fn open_card(
    position: Point<Pixels>,
    items: Vec<Item>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    show(position, items, false, None, window, cx)
}

/// Opens a menu from the keyboard, at a control's corner, with its first item active.
pub fn open_from_keyboard(
    position: Point<Pixels>,
    items: Vec<Item>,
    window: &mut Window,
    cx: &mut App,
) {
    show(position, items, true, None, window, cx);
}

pub fn open_message(
    position: Point<Pixels>,
    items: Vec<Item>,
    keyboard: bool,
    owner: gpui::EntityId,
    message: u64,
    window: &mut Window,
    cx: &mut App,
) {
    show(
        position,
        items,
        keyboard,
        Some((owner, message)),
        window,
        cx,
    );
}

pub fn message_selected(owner: gpui::EntityId, message: u64, cx: &App) -> bool {
    cx.try_global::<Host>()
        .and_then(|h| h.open.as_ref())
        .is_some_and(|open| open.message == Some((owner, message)))
}

/// What of a message the pointer is over. Its toolbar takes the pointer from
/// the row, so it is one or the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Row,
    Toolbar,
}

/// The message whose toolbar shows: the one the pointer is over, or was a
/// moment ago.
pub struct MessageHover<K> {
    row: Option<K>,
    over: Option<Over>,
    release: Option<gpui::Task<()>>,
}

impl<K> Default for MessageHover<K> {
    fn default() -> Self {
        Self {
            row: None,
            over: None,
            release: None,
        }
    }
}

impl<K: PartialEq + 'static> MessageHover<K> {
    pub fn contains(&self, key: &K) -> bool {
        self.row.as_ref() == Some(key)
    }

    pub fn changed<T: 'static>(
        view: &mut T,
        access: fn(&mut T) -> &mut Self,
        row: K,
        part: Over,
        entered: bool,
        cx: &mut Context<T>,
    ) {
        let hover = access(view);
        if entered {
            hover.release = None;
            hover.over = Some(part);
            if !hover.contains(&row) {
                hover.row = Some(row);
                cx.notify();
            }
        } else if hover.contains(&row) && hover.over == Some(part) {
            // From the row to its toolbar, or back, the one entered may be
            // told before the one left, which then changes nothing.
            hover.over = None;
            hover.release = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(180))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    access(view).row = None;
                    cx.notify();
                });
            }));
        }
    }
}

pub fn observe_messages<T: 'static>(cx: &mut Context<T>) {
    cx.default_global::<Host>();
    cx.observe_global::<Host>(|_, cx| cx.notify()).detach();
}

fn show(
    position: Point<Pixels>,
    items: Vec<Item>,
    keyboard: bool,
    message: Option<(gpui::EntityId, u64)>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let return_to = window.focused(cx);
    let active = if keyboard {
        items.iter().position(Item::enabled)
    } else {
        None
    };
    let focus = cx.focus_handle();
    let menu = cx.new(|_| ContextMenu {
        items,
        focus: focus.clone(),
        active,
        roomy: false,
    });
    window.focus(&focus, cx);
    cx.default_global::<Host>().open = Some(Open {
        window: window.window_handle().window_id(),
        menu: menu.clone(),
        focus,
        return_to,
        position,
        corner: gpui::Anchor::TopLeft,
        message,
        opener: None,
    });
    window.refresh();
    menu
}

/// Opens a composer's menu as Discord does: its bottom left corner 8px
/// above `over` (the message box), lined up with the box's left edge, and
/// below it only when there is no room above. Its rows are roomier.
pub fn open_above(
    over: gpui::Bounds<Pixels>,
    items: Vec<Item>,
    keyboard: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let menu = show(
        gpui::point(
            over.left(),
            over.top() - sp(8.).to_pixels(window.rem_size()),
        ),
        items,
        keyboard,
        None,
        window,
        cx,
    );
    menu.update(cx, |m, _| m.roomy = true);
    if let Some(open) = cx.default_global::<Host>().open.as_mut() {
        open.corner = gpui::Anchor::BottomLeft;
    }
}

/// Opens a button's menu under it, its top right corner 4px below the
/// button's bottom right, as a "More" (⋯) button's menu opens.
pub fn open_under(
    under: gpui::Bounds<Pixels>,
    items: Vec<Item>,
    keyboard: bool,
    window: &mut Window,
    cx: &mut App,
) {
    show(
        gpui::point(
            under.right(),
            under.bottom() + sp(4.).to_pixels(window.rem_size()),
        ),
        items,
        keyboard,
        None,
        window,
        cx,
    );
    if let Some(open) = cx.default_global::<Host>().open.as_mut() {
        open.corner = gpui::Anchor::TopRight;
    }
}

impl ContextMenu {
    pub fn replace_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.items = items;
        self.active = None;
        cx.notify();
    }
}

/// Closes the open menu, giving focus back.
pub fn close(window: &mut Window, cx: &mut App) {
    let Some(open) = cx.default_global::<Host>().open.take() else {
        return;
    };
    let had_focus = open.focus.contains_focused(window, cx) || window.focused(cx).is_none();
    if let (true, Some(target)) = (had_focus, open.return_to) {
        window.focus(&target, cx);
    }
    window.refresh();
}

pub fn is_open(window: &Window, cx: &App) -> bool {
    cx.try_global::<Host>()
        .and_then(|h| h.open.as_ref())
        .is_some_and(|open| open.window == window.window_handle().window_id())
}

/// The open menu, for the root view to draw over everything else.
pub fn render_host(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let Open {
        window: id,
        menu,
        position,
        corner,
        ..
    } = cx.try_global::<Host>()?.open.clone()?;
    if id != window.window_handle().window_id() {
        return None;
    }
    Some(
        deferred(
            // 1.0.0 opened toward the bottom right of the pointer and flipped
            // to the other side at the window's edges (contextMenu.tsx);
            // GPUI's default fit mode does the same.
            anchored().anchor(corner).position(position).child(menu),
        )
        .priority(Z::Menu.priority())
        .into_any_element(),
    )
}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The enabled item after (or before) `active`, wrapping round.
fn next_enabled(items: &[Item], active: Option<usize>, forward: bool) -> Option<usize> {
    let enabled: Vec<usize> = (0..items.len()).filter(|i| items[*i].enabled()).collect();
    let last = *enabled.last()?;
    Some(
        match active.and_then(|a| enabled.iter().position(|i| *i == a)) {
            Some(at) if forward => enabled[(at + 1) % enabled.len()],
            Some(at) => enabled[(at + enabled.len() - 1) % enabled.len()],
            None if forward => enabled[0],
            None => last,
        },
    )
}

impl ContextMenu {
    fn run(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Item::Action(action)) = self.items.get(index) else {
            return;
        };
        if action.disabled {
            return;
        }
        let run = action.run.clone();
        close(window, cx);
        run(window, cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "down" => self.active = next_enabled(&self.items, self.active, true),
            "up" => self.active = next_enabled(&self.items, self.active, false),
            "home" => self.active = next_enabled(&self.items, None, true),
            "end" => self.active = next_enabled(&self.items, None, false),
            "enter" | "space" => {
                if let Some(index) = self.active {
                    self.run(index, window, cx);
                }
            }
            "escape" | "tab" => close(window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for ContextMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let roomy = self.roomy;
        let rows = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| match item {
                Item::Separator => div()
                    .h(sp(1.))
                    .my(sp(4.))
                    .bg(theme::BORDER)
                    .into_any_element(),
                // Its own id, so rows built alike (the picker's rows of
                // emoji) keep their buttons apart: a click is tracked by id.
                Item::Custom(build) => div()
                    .id(("context-menu-row", index))
                    .child(CustomRow(build.clone()))
                    .into_any_element(),
                Item::Action(action) => {
                    let active = self.active == Some(index);
                    let (text, icon): (Rgba, Rgba) = if action.disabled {
                        (theme::DISABLED, theme::DISABLED)
                    } else if action.danger {
                        (theme::DANGER_TEXT, theme::DANGER_TEXT)
                    } else if active {
                        (theme::TEXT, theme::TEXT)
                    } else {
                        (theme::TEXT_2, theme::TEXT_3)
                    };
                    let highlight = if action.danger {
                        theme::ACCENT_TINT
                    } else {
                        theme::RAISED
                    };
                    let lit = if action.danger {
                        theme::DANGER_TEXT
                    } else {
                        theme::TEXT
                    };
                    div()
                        .id(index)
                        .group("context-row")
                        .role(gpui::Role::MenuItem)
                        .aria_label(action.label.clone())
                        .flex()
                        .items_center()
                        .gap(sp(if roomy { 12. } else { 10. }))
                        .w_full()
                        .min_h(if roomy {
                            sp(36.)
                        } else {
                            theme::CONTROL_SM + sp(4.)
                        })
                        .px(sp(if roomy { 8. } else { 10. }))
                        .rounded(theme::RADIUS_CONTROL)
                        .text_size(theme::TEXT_CONTROL)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text)
                        .when(active && !action.disabled, |d| d.bg(highlight))
                        .when(!action.disabled, |d| {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(highlight).text_color(lit))
                        })
                        .on_hover(cx.listener(move |menu, hovered: &bool, _, cx| {
                            if *hovered && menu.items[index].enabled() {
                                menu.active = Some(index);
                                cx.notify();
                            }
                        }))
                        .on_click(
                            cx.listener(move |menu, _, window, cx| menu.run(index, window, cx)),
                        )
                        .when_some(action.icon.clone(), |d, name| {
                            d.child(
                                Icon::new(name)
                                    .size(sp(if roomy { 20. } else { 18. }))
                                    .color(icon)
                                    .when(!action.disabled, |i| i.hover_color("context-row", lit)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(action.label.clone()),
                        )
                        .when_some(action.hint.clone(), |d, hint| {
                            d.child(
                                div()
                                    .text_size(theme::TEXT_OVERLINE)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if action.disabled {
                                        theme::DISABLED
                                    } else {
                                        theme::TEXT_3
                                    })
                                    .child(hint),
                            )
                        })
                        .into_any_element()
                }
            });
        div()
            .id("context-menu")
            .track_focus(&self.focus)
            .role(gpui::Role::Menu)
            .occlude()
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down_out(cx.listener(|_, e: &MouseDownEvent, window, cx| {
                let host = cx.default_global::<Host>();
                host.closed_by = (host.open.as_ref())
                    .and_then(|o| o.opener.clone())
                    .map(|key| (key, e.position));
                close(window, cx)
            }))
            .min_w(sp(if roomy { 220. } else { 208. }))
            .max_w(sp(280.))
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SURFACE)
            .shadow(theme::shadow_pop())
            .flex()
            .flex_col()
            .gap(sp(2.))
            .p(sp(if roomy { 8. } else { 6. }))
            .font(theme::ui_font(FontWeight::NORMAL))
            .line_height(gpui::relative(theme::LINE_HEIGHT))
            .children(rows)
    }
}

#[derive(IntoElement)]
struct CustomRow(Build);

impl gpui::RenderOnce for CustomRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.0)(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_skip_separators_and_disabled_items_and_wrap() {
        let items = vec![
            Item::action("Cut", |_, _| {}).disabled(true),
            Item::action("Copy", |_, _| {}),
            Item::Separator,
            Item::action("Paste", |_, _| {}),
        ];
        assert_eq!(next_enabled(&items, None, true), Some(1));
        assert_eq!(next_enabled(&items, None, false), Some(3));
        assert_eq!(next_enabled(&items, Some(1), true), Some(3));
        assert_eq!(next_enabled(&items, Some(3), true), Some(1));
        assert_eq!(next_enabled(&items, Some(1), false), Some(3));
        assert_eq!(next_enabled(&items[..1], None, true), None);
    }

    struct Root;

    impl Render for Root {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(render_host(window, cx))
        }
    }

    /// A click at `at`, as GPUI sends it after the press and release.
    fn click(at: Point<Pixels>) -> gpui::ClickEvent {
        let (button, modifiers) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        gpui::ClickEvent::Mouse(gpui::MouseClickEvent {
            down: MouseDownEvent {
                button,
                position: at,
                modifiers,
                click_count: 1,
                first_mouse: false,
            },
            up: gpui::MouseUpEvent {
                button,
                position: at,
                modifiers,
                click_count: 1,
            },
        })
    }

    #[gpui::test]
    fn a_menu_button_closes_its_own_menu(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::init);
        let (_, cx) = cx.add_window_view(|_, _| Root);
        let button = gpui::point(gpui::px(20.), gpui::px(400.));
        let press = |cx: &mut gpui::VisualTestContext, key: &'static str, at| {
            cx.update(|window, cx| {
                if toggle(key, &click(at), window, cx) {
                    open(
                        gpui::point(gpui::px(200.), gpui::px(40.)),
                        vec![Item::action("Upload a file", |_, _| {})],
                        window,
                        cx,
                    );
                    opened_by(key, cx);
                }
            });
            cx.run_until_parked();
        };
        let shown = |cx: &mut gpui::VisualTestContext| cx.update(|window, cx| is_open(window, cx));
        let mine = |cx: &mut gpui::VisualTestContext, key| cx.update(|_, cx| opened(key, cx));
        press(cx, "plus", button);
        assert!(shown(cx));
        // Its button knows, to keep its tooltip off the menu.
        assert!(mine(cx, "plus") && !mine(cx, "emoji"));
        // The press on the button closes the menu as a press outside it;
        // the click that follows must not open it again.
        cx.simulate_mouse_down(button, gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(!shown(cx));
        assert!(!mine(cx, "plus"));
        press(cx, "plus", button);
        assert!(!shown(cx));
        // The next click opens it.
        press(cx, "plus", button);
        assert!(shown(cx));
        // Another button's press closes it and opens its own menu.
        let other = gpui::point(gpui::px(400.), gpui::px(400.));
        cx.simulate_mouse_down(other, gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();
        press(cx, "emoji", other);
        assert!(shown(cx));
        // From the keyboard, with no press first, it closes the open menu.
        cx.update(|window, cx| {
            let keyboard = gpui::ClickEvent::Keyboard(gpui::KeyboardClickEvent {
                button: gpui::KeyboardButton::Enter,
                bounds: gpui::Bounds::default(),
            });
            assert!(!toggle("emoji", &keyboard, window, cx));
        });
        cx.run_until_parked();
        assert!(!shown(cx));
    }
}
