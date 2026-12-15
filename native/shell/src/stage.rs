//! Screen sharing in the window: the share controls in the voice bar and a
//! stage showing one person's share. The core and the engine do all media
//! work. On Linux the engine's viewer decodes authenticated frames on its own
//! thread and hands each picture to the presenter here, which keeps only the
//! newest for the stage to draw as a GPUI image. On Windows the engine draws
//! into a child of this window placed over the stage.
use super::ServerList;
use crate::focus::KeyboardButton as _;
use gpui::{
    Context, IntoElement, ObjectFit, ParentElement, RenderImage, Styled, Task, Window, div, img,
    prelude::*, px, rgb,
};
#[cfg(windows)]
use invid_core::share::Area;
use invid_core::{
    session::Member,
    share::{Choice, Local, ShareView, Sources},
    voice::Command,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

/// A decoded picture: width, height and BGRA pixels.
type Picture = (u32, u32, Vec<u8>);

/// The newest picture of each share shown, from the engine's viewer threads.
#[derive(Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Pictures {
    /// Tile → whose share it shows (the core names the person as the
    /// tile's parent on Linux).
    tiles: Mutex<HashMap<u64, u64>>,
    /// The newest picture of each person's share, until the stage takes it.
    newest: Mutex<HashMap<u64, Picture>>,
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
    pictures: Arc<Pictures>,
    picture: Option<Arc<RenderImage>>,
    /// Pictures replaced since the last frame, to free from the atlas.
    retired: Vec<Arc<RenderImage>>,
    /// Takes new pictures of the share shown.
    poll: Option<(u64, Task<()>)>,
    /// The share picker is open.
    picker: bool,
    /// Windows: where the stage was last drawn, for the engine's window.
    #[cfg(windows)]
    area: std::rc::Rc<std::cell::Cell<Option<Area>>>,
    #[cfg(windows)]
    placed: Option<Area>,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            pictures: pictures(),
            picture: None,
            retired: Vec::new(),
            poll: None,
            picker: false,
            #[cfg(windows)]
            area: Default::default(),
            #[cfg(windows)]
            placed: None,
        }
    }
}

/// What the share button says, and why it cannot be used when it cannot.
pub fn button(share: &ShareView) -> (String, Option<String>) {
    match &share.local {
        Local::Sharing { name, audio } => (
            format!(
                "■ Stop sharing · {name}{}",
                if *audio { " with sound" } else { "" }
            ),
            None,
        ),
        Local::Starting => ("■ Cancel · starting the share…".into(), None),
        Local::Idle => match &share.refusal {
            Some(reason) => ("Share screen".into(), Some(reason.clone())),
            None => ("Share screen ▸".into(), None),
        },
    }
}

/// What the picker offers: a label and the share it starts.
pub fn entries(sources: &Sources) -> Vec<(String, Choice)> {
    let choice = |source: Option<String>, sound_from: Option<String>, audio| Choice {
        source,
        sound_from,
        audio,
        ..Choice::default()
    };
    if sources.portal {
        // The desktop's picker asks what to share; the sound is an app's.
        let mut list = vec![(
            "Your screen or a window (your desktop asks which) · no sound".to_owned(),
            choice(None, None, false),
        )];
        list.extend(sources.apps.iter().map(|app| {
            (
                format!("…with sound from {}", app.name),
                choice(None, Some(app.id.clone()), true),
            )
        }));
        list.extend(sources.screens.iter().map(|source| {
            (
                source.name.clone(),
                choice(Some(source.id.clone()), None, false),
            )
        }));
        return list;
    }
    (sources.screens.iter())
        .map(|source| {
            let label = if source.detail.is_empty() {
                source.name.clone()
            } else {
                format!("{} · {}", source.name, source.detail)
            };
            (label, choice(Some(source.id.clone()), None, sources.audio))
        })
        .collect()
}

fn name(members: &[Member], user: u64) -> String {
    (members.iter())
        .find(|m| m.id == user)
        .map_or_else(|| format!("#{user}"), |m| m.username.clone())
}

impl Stage {
    /// Starts taking pictures of `user`'s share, if not already.
    fn follow(&mut self, user: u64, cx: &mut Context<ServerList>) {
        if self.poll.as_ref().is_some_and(|(shown, _)| *shown == user) {
            return;
        }
        self.retired.extend(self.picture.take());
        let pictures = self.pictures.clone();
        if let Ok(mut newest) = pictures.newest.lock() {
            newest.remove(&user);
        }
        let task = cx.spawn(async move |this, cx| {
            let timer = cx.background_executor().clone();
            loop {
                timer.timer(Duration::from_millis(16)).await;
                let newest = pictures
                    .newest
                    .lock()
                    .ok()
                    .and_then(|mut n| n.remove(&user));
                let Some((width, height, bgra)) = newest else {
                    continue;
                };
                // Pictures larger than the GPUI surface takes are skipped.
                let Some(frame) = invid_shell::video_frame(width, height, bgra) else {
                    continue;
                };
                let shown = this.update(cx, |view, cx| {
                    let stage = &mut view.stage;
                    stage.retired.extend(stage.picture.replace(frame));
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        });
        self.poll = Some((user, task));
    }

    fn close(&mut self) {
        self.poll = None;
        self.retired.extend(self.picture.take());
        #[cfg(windows)]
        {
            self.placed = None;
        }
    }
}

impl ServerList {
    fn watch(&mut self, user: Option<u64>, cx: &mut Context<Self>) {
        self.say(Command::Watch { user, area: None }, cx);
    }

    /// The share button, the picker, and whose shares can be watched.
    pub(super) fn share_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let share = &self.voice.share;
        let (label, refused) = button(share);
        let idle = share.local == Local::Idle;
        let button = div().id("share").child(match &refused {
            Some(reason) => format!("{label} · {reason}"),
            None => label.clone(),
        });
        let button = if refused.is_some() {
            button.text_color(rgb(0x7a7a85))
        } else {
            button
                .cursor_pointer()
                .keyboard_button()
                .aria_label(label)
                .on_click(cx.listener(move |v, _, _, cx| {
                    if !idle {
                        v.stage.picker = false;
                        return v.say(Command::StopShare, cx);
                    }
                    v.stage.picker = !v.stage.picker;
                    if v.stage.picker {
                        v.say(Command::ShareSources, cx);
                    }
                    cx.notify();
                }))
        };
        let picker = (self.stage.picker && idle && refused.is_none())
            .then(|| share.sources.as_ref().map(entries));
        let watching = share.watching;
        let watchable: Vec<(u64, String)> = (share.sharers.iter())
            .map(|&user| (user, name(&self.members, user)))
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .text_sm()
            .child(button)
            .when_some(picker, |bar, entries| match entries {
                None => bar.child(div().pl_4().child("Looking for what can be shared…")),
                Some(entries) if entries.is_empty() => {
                    bar.child(div().pl_4().child("Nothing can be shared right now."))
                }
                Some(entries) => bar.children(entries.into_iter().enumerate().map(
                    |(index, (label, choice))| {
                        div()
                            .id(("share-source", index))
                            .pl_4()
                            .cursor_pointer()
                            .hover(|style| style.bg(rgb(0x303036)))
                            .keyboard_button()
                            .aria_label(label.clone())
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.stage.picker = false;
                                v.say(Command::StartShare(choice.clone()), cx)
                            }))
                            .child(label)
                    },
                )),
            })
            .when_some(share.notice.clone(), |bar, notice| {
                bar.child(div().text_color(rgb(0xf0b35b)).child(notice))
            })
            .children(watchable.into_iter().map(|(user, name)| {
                let shown = watching == Some(user);
                let label = if shown {
                    format!("Stop watching {name}")
                } else {
                    format!("Watch {name}'s screen")
                };
                let icon = if shown { "■" } else { "▶" };
                div()
                    .id(("watch", user))
                    .cursor_pointer()
                    .keyboard_button()
                    .aria_label(label.clone())
                    .on_click(cx.listener(move |v, _, _, cx| v.watch((!shown).then_some(user), cx)))
                    .child(format!("{icon} {label}"))
            }))
    }

    /// The stage, while a share is watched: the newest picture, fitted and
    /// clipped to the panel.
    pub(super) fn stage_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        for image in self.stage.retired.drain(..) {
            let _ = window.drop_image(image);
        }
        let watching = self.voice.share.watching.filter(|_| self.connected);
        let Some(user) = watching else {
            self.stage.close();
            return None;
        };
        self.stage.follow(user, cx);
        #[cfg(windows)]
        if let Some(area) = self.stage.area.get()
            && self.stage.placed != Some(area)
        {
            self.stage.placed = Some(area);
            self.say(
                Command::Watch {
                    user: Some(user),
                    area: Some(area),
                },
                cx,
            );
        }
        let arriving = self.voice.share.sharers.contains(&user)
            || matches!(self.voice.share.local, Local::Sharing { .. });
        let name = name(&self.members, user);
        let picture = self.stage.picture.clone();
        let waiting = if arriving {
            format!("Waiting for {name}'s screen…")
        } else {
            format!("{name} is not sharing now.")
        };
        let surface = div()
            .relative()
            .h(px(360.))
            .w_full()
            .overflow_hidden()
            .bg(rgb(0x000000))
            .flex()
            .items_center()
            .justify_center()
            .map(|surface| match picture {
                Some(picture) => {
                    surface.child(img(picture).size_full().object_fit(ObjectFit::Contain))
                }
                None => surface.text_sm().text_color(rgb(0xc3c3cb)).child(waiting),
            });
        #[cfg(windows)]
        let surface = surface.child(place(self.stage.area.clone()).absolute().inset_0());
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_sm()
                        .text_color(rgb(0xc3c3cb))
                        .child(format!("{name}'s screen · end-to-end encrypted"))
                        .child(
                            div()
                                .id("close-stage")
                                .cursor_pointer()
                                .keyboard_button()
                                .aria_label("Close")
                                .on_click(cx.listener(|v, _, _, cx| v.watch(None, cx)))
                                .child("✕ Close"),
                        ),
                )
                .child(surface),
        )
    }
}

/// Windows: records where the stage is, in device pixels of this window,
/// for the engine's child window.
#[cfg(windows)]
fn place(cell: std::rc::Rc<std::cell::Cell<Option<Area>>>) -> impl IntoElement + Styled {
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
            // Drawn again so the engine's window follows the stage.
            if cell.replace(area) != area {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use invid_core::share::{Kind, Source};

    #[test]
    fn the_button_says_why_it_cannot_share() {
        let mut share = ShareView {
            refusal: Some("Screen sharing is turned off in this channel.".into()),
            ..Default::default()
        };
        assert_eq!(
            button(&share),
            (
                "Share screen".into(),
                Some("Screen sharing is turned off in this channel.".into())
            )
        );
        share.refusal = None;
        assert_eq!(button(&share), ("Share screen ▸".into(), None));
        share.local = Local::Sharing {
            name: "A window".into(),
            audio: true,
        };
        // A running share can always be stopped, even once refused.
        share.refusal = Some("You don't have permission.".into());
        assert_eq!(
            button(&share),
            ("■ Stop sharing · A window with sound".into(), None)
        );
    }

    #[test]
    fn the_picker_offers_the_desktop_or_the_listed_sources() {
        let app = Source {
            id: "firefox".into(),
            kind: Kind::App,
            name: "Firefox".into(),
            detail: String::new(),
        };
        let linux = Sources {
            apps: vec![app],
            audio: true,
            portal: true,
            ..Default::default()
        };
        let offered = entries(&linux);
        assert_eq!(offered.len(), 2);
        assert_eq!(offered[0].1.source, None);
        assert!(!offered[0].1.audio);
        assert_eq!(offered[1].1.sound_from.as_deref(), Some("firefox"));
        let windows = Sources {
            screens: vec![Source {
                id: "screen:1".into(),
                kind: Kind::Screen,
                name: "Screen 1".into(),
                detail: "2560 × 1440 · Main".into(),
            }],
            audio: true,
            ..Default::default()
        };
        let offered = entries(&windows);
        assert_eq!(offered[0].0, "Screen 1 · 2560 × 1440 · Main");
        assert_eq!(offered[0].1.source.as_deref(), Some("screen:1"));
        assert!(offered[0].1.audio);
    }
}
