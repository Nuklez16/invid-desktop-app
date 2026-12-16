//! The screen shares in the channel you are in, above its chat (`Stage` in
//! `ChannelHeader.tsx`): one tile per share watched, each with its own
//! sound mute and full screen. The core and the engine do all media work.
//! On Linux the engine's viewer decodes authenticated frames on its own
//! thread and hands each picture to the presenter here, which keeps only
//! the newest for the tile to draw. On Windows the engine draws into a child
//! of this window placed over each tile.
use super::session::VoiceSession;
use crate::{
    theme,
    ui::{Button, Icon, IconButton},
};
use gpui::{
    Context, Entity, FontWeight, IntoElement, ObjectFit, Render, RenderImage, SharedString,
    Subscription, Task, Window, div, img, prelude::*,
};
#[cfg(windows)]
use invid_core::share::Area;
use invid_core::voice::Command;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

/// A decoded picture: width, height and BGRA pixels.
type Frame = (u32, u32, Vec<u8>);

/// The newest picture of each share shown, from the engine's viewer threads.
#[derive(Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Pictures {
    /// Tile → whose share it shows (the core names the person as the
    /// tile's parent on Linux).
    tiles: Mutex<HashMap<u64, u64>>,
    newest: Mutex<HashMap<u64, Frame>>,
}

#[cfg(target_os = "linux")]
impl invid_core::share::Presenter for Pictures {
    fn place(&self, id: u64, rect: invid_core::share::Surface) {
        if let Ok(mut tiles) = self.tiles.lock() {
            tiles.insert(id, rect.parent as u64);
        }
    }
    fn show(&self, id: u64, width: u32, height: u32, bgra: Vec<u8>) {
        let user = self.tiles.lock().ok().and_then(|t| t.get(&id).copied());
        if let (Some(user), Ok(mut newest)) = (user, self.newest.lock()) {
            newest.insert(user, (width, height, bgra));
        }
    }
    fn close(&self, id: u64) {
        if let Ok(mut tiles) = self.tiles.lock() {
            tiles.remove(&id);
        }
    }
}

/// The newest picture shown of each person's share, for the share
/// popover's preview of your own.
fn latest_frames() -> &'static Mutex<HashMap<u64, Arc<RenderImage>>> {
    static ONE: OnceLock<Mutex<HashMap<u64, Arc<RenderImage>>>> = OnceLock::new();
    ONE.get_or_init(Default::default)
}

/// The newest picture of `user`'s share, if one was shown.
pub fn latest(user: u64) -> Option<Arc<RenderImage>> {
    latest_frames().lock().ok()?.get(&user).cloned()
}

/// The process's one presenter, installed the first time.
fn pictures() -> Arc<Pictures> {
    static ONE: OnceLock<Arc<Pictures>> = OnceLock::new();
    ONE.get_or_init(|| {
        let pictures = Arc::new(Pictures::default());
        #[cfg(target_os = "linux")]
        invid_core::share::set_presenter(pictures.clone());
        pictures
    })
    .clone()
}

pub struct Stage {
    session: Entity<VoiceSession>,
    pictures: Arc<Pictures>,
    shown: HashMap<u64, Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    full: Option<u64>,
    /// The tile under the pointer, which shows its Stop watching button.
    hovered: Option<u64>,
    poll: Option<Task<()>>,
    #[cfg(windows)]
    areas: HashMap<u64, std::rc::Rc<std::cell::Cell<Option<Area>>>>,
    #[cfg(windows)]
    placed: HashMap<u64, Area>,
    _observe: Subscription,
}

impl Stage {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |_: &mut Self, _, cx| cx.notify());
        Self {
            session,
            pictures: pictures(),
            shown: HashMap::new(),
            retired: Vec::new(),
            full: None,
            hovered: None,
            poll: None,
            #[cfg(windows)]
            areas: HashMap::new(),
            #[cfg(windows)]
            placed: HashMap::new(),
            _observe: observe,
        }
    }

    /// Takes the newest pictures while any share is shown.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.poll.is_some() {
            return;
        }
        let pictures = self.pictures.clone();
        self.poll = Some(cx.spawn(async move |this, cx| {
            let timer = cx.background_executor().clone();
            loop {
                timer.timer(Duration::from_millis(16)).await;
                let newest: Vec<(u64, Frame)> = pictures
                    .newest
                    .lock()
                    .map(|mut n| n.drain().collect())
                    .unwrap_or_default();
                if newest.is_empty() {
                    if this.update(cx, |_, _| ()).is_err() {
                        break;
                    }
                    continue;
                }
                let frames: Vec<(u64, Arc<RenderImage>)> = newest
                    .into_iter()
                    .filter_map(|(user, (w, h, bgra))| {
                        crate::video_frame(w, h, bgra).map(|f| (user, f))
                    })
                    .collect();
                let alive = this.update(cx, |stage, cx| {
                    for (user, frame) in frames {
                        stage.put(user, frame);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Shows `frame` as `user`'s newest picture (previews put theirs here).
    pub fn put(&mut self, user: u64, frame: Arc<RenderImage>) {
        if let Ok(mut latest) = latest_frames().lock() {
            latest.insert(user, frame.clone());
        }
        if let Some(old) = self.shown.insert(user, frame) {
            self.retired.push(old);
        }
    }

    fn watch(&self, user: u64, on: bool, first: bool, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        session.send(if first {
            Command::Watch {
                user: on.then_some(user),
                area: None,
            }
        } else {
            Command::Tile { user, area: None }
        });
        let _ = on;
    }
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.retired.drain(..) {
            let _ = window.drop_image(image);
        }
        let Some(view) = self.session.read(cx).connected_view().cloned() else {
            self.poll = None;
            return div().into_any_element();
        };
        let share = &view.voice.share;
        let in_channel = view.voice.channel.is_some();
        let mut watched: Vec<u64> = share.watching.into_iter().collect();
        watched.extend(
            share
                .tiles
                .iter()
                .copied()
                .filter(|u| Some(*u) != share.watching),
        );
        // Your own share is never offered here: 1.0.0's stage listed only
        // the shares arriving from others.
        let me = view.board.standing.me;
        watched.retain(|u| *u != me);
        let sharers: Vec<(u64, String)> = share
            .sharers
            .iter()
            .filter(|u| **u != me)
            .map(|u| {
                (
                    *u,
                    view.members
                        .iter()
                        .find(|m| m.id == *u)
                        .map_or_else(|| format!("#{u}"), |m| m.username.clone()),
                )
            })
            .collect();
        if !in_channel || (sharers.is_empty() && watched.is_empty()) {
            self.poll = None;
            for (_, image) in self.shown.drain() {
                self.retired.push(image);
            }
            return div().into_any_element();
        }
        if !watched.is_empty() {
            self.follow(cx);
        } else {
            self.poll = None;
        }
        let name_of = |u: u64| {
            sharers
                .iter()
                .find(|(id, _)| *id == u)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| format!("#{u}"))
        };
        // `.stage`: equal columns, at most 55% of the column; a tile's
        // video at most 46% of the window's height.
        // In 100% pixels, as the sizes below are written.
        let viewport =
            f32::from(window.viewport_size().height) / theme::scaled(1., window).as_f32();
        let column = (viewport - 64. - 72.).max(120.);
        let cap = (column * 0.55 - 24.).min(viewport * 0.46).max(80.) - 2.;
        let mut row = div()
            .flex()
            .flex_none()
            .gap(theme::sp(8.))
            .px(theme::sp(16.))
            .py(theme::sp(12.))
            .border_b_1()
            .border_color(theme::BORDER)
            .bg(theme::SUNKEN)
            .id("vrole-2-197")
            .role(gpui::Role::Region)
            .aria_label("Screen shares");
        let first = watched.first().copied();
        let full = self.full;
        let hovered = self.hovered;
        for user in watched.iter().copied() {
            if full.is_some_and(|f| f != user) {
                continue;
            }
            let name = name_of(user);
            let picture = self.shown.get(&user).cloned();
            let quiet = view.voice.audio.quiet.all || view.voice.audio.quiet.users.contains(&user);
            let is_first = first == Some(user);
            let tall = if full == Some(user) {
                column - 26.
            } else {
                cap
            };
            let caption_bg = gpui::rgba(0x0b0b0cd9);
            let tile =
                div()
                    .id(("vstage-tile", user as usize))
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(theme::sp(tall))
                    .rounded(theme::RADIUS_PANEL)
                    .border_1()
                    .border_color(theme::CONTROL_BORDER)
                    .overflow_hidden()
                    .bg(gpui::black())
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        this.hovered = if *on {
                            Some(user)
                        } else {
                            this.hovered.filter(|u| *u != user)
                        };
                        cx.notify();
                    }))
                    .child(
                        div().flex_1().flex().items_start().justify_center().map(
                            |d| match picture {
                                Some(p) => d
                                    .items_center()
                                    .child(img(p).size_full().object_fit(ObjectFit::Contain)),
                                None => d
                                    .p(theme::sp(12.))
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .child(format!("Waiting for {name}'s screen…")),
                            },
                        ),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(theme::sp(8.))
                            .bottom(theme::sp(8.))
                            .flex()
                            .items_center()
                            .gap(theme::sp(6.))
                            .pl(theme::sp(8.))
                            .pr(theme::sp(4.))
                            .py(theme::sp(2.))
                            .rounded(theme::RADIUS_CONTROL)
                            .bg(caption_bg)
                            .text_size(theme::TEXT_META)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Icon::new("cast").size(theme::sp(16.)).color(theme::TEXT))
                            .child(format!("{name}'s screen"))
                            .child(
                                IconButton::new(
                                    ("vstage-mute", user as usize),
                                    if quiet { "volume_off" } else { "volume_up" },
                                    if quiet {
                                        format!("Unmute {name}'s stream")
                                    } else {
                                        format!("Mute {name}'s stream")
                                    },
                                )
                                // 1.0.0 styled `.is-off` only in the voice
                                // bar: here the icon alone says it.
                                .pressed(quiet)
                                .title(if quiet {
                                    "Unmute this stream's sound"
                                } else {
                                    "Mute this stream's sound, for you only"
                                })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let session = this.session.read(cx);
                                        if let Some(v) = session.connected_view() {
                                            let mut audio = (*v.voice.audio).clone();
                                            if !audio.quiet.users.remove(&user) {
                                                audio.quiet.users.insert(user);
                                            }
                                            session.send(Command::Audio(audio));
                                        }
                                    },
                                )),
                            )
                            .child(
                                IconButton::new(
                                    ("vstage-full", user as usize),
                                    if full == Some(user) {
                                        "fullscreen_exit"
                                    } else {
                                        "fullscreen"
                                    },
                                    if full == Some(user) {
                                        "Exit full screen".to_string()
                                    } else {
                                        format!("Watch {name}'s screen full screen")
                                    },
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        let leaving = this.full == Some(user);
                                        this.full = if leaving { None } else { Some(user) };
                                        // Full screen as 1.0.0's requestFullscreen: the
                                        // window too, back out with the same button.
                                        if leaving == window.is_fullscreen() {
                                            window.toggle_fullscreen();
                                        }
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .when(hovered == Some(user), |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(theme::sp(8.))
                                .right(theme::sp(8.))
                                .rounded(theme::RADIUS_CONTROL)
                                .bg(caption_bg)
                                .child(
                                    IconButton::new(
                                        ("vstage-close", user as usize),
                                        "close",
                                        format!("Stop watching {name}'s screen"),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            if this.full == Some(user) {
                                                this.full = None;
                                                if window.is_fullscreen() {
                                                    window.toggle_fullscreen();
                                                }
                                            }
                                            this.watch(user, false, is_first, cx);
                                        },
                                    )),
                                ),
                        )
                    });
            #[cfg(windows)]
            let tile = {
                let cell = self.areas.entry(user).or_default().clone();
                if let Some(area) = cell.get()
                    && self.placed.get(&user) != Some(&area)
                {
                    self.placed.insert(user, area);
                    let session = self.session.read(cx);
                    session.send(if is_first {
                        Command::Watch {
                            user: Some(user),
                            area: Some(area),
                        }
                    } else {
                        Command::Tile {
                            user,
                            area: Some(area),
                        }
                    });
                }
                tile.child(place(cell).absolute().inset_0())
            };
            row = row.child(tile);
        }
        // Shares not watched yet.
        let waiting: Vec<&(u64, String)> = sharers
            .iter()
            .filter(|(u, _)| !watched.contains(u))
            .collect();
        if !waiting.is_empty() && full.is_none() {
            let max = invid_core::share::MAX_TILES;
            let room = watched.len() < max;
            let mut list = div().flex().flex_col().gap(theme::sp(6.)).justify_center();
            for (user, name) in waiting {
                let user = *user;
                let none_yet = watched.is_empty();
                list = list.child(
                    Button::new(
                        ("vstage-watch", user as usize),
                        format!("Watch {name}'s screen"),
                    )
                    .small()
                    .icon("cast")
                    .disabled(!room)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.watch(user, true, none_yet, cx)),
                    ),
                );
            }
            row = row.child(list);
        }
        let _ = SharedString::default();
        row.into_any_element()
    }
}

/// Windows: records where a tile is, in device pixels of this window, for
/// the engine's child window.
#[cfg(windows)]
fn place(cell: std::rc::Rc<std::cell::Cell<Option<Area>>>) -> impl IntoElement + gpui::Styled {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    gpui::canvas(
        move |bounds, window: &mut Window, _| {
            let parent = match HasWindowHandle::window_handle(&*window).map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
                _ => return,
            };
            let scale = window.scale_factor();
            let at = |value: gpui::Pixels| (f32::from(value) * scale).round() as i32;
            let area = Some(Area {
                parent,
                x: at(bounds.origin.x),
                y: at(bounds.origin.y),
                width: at(bounds.size.width),
                height: at(bounds.size.height),
            });
            if cell.replace(area) != area {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
}
