//! The screen share popover above the voice bar (`ScreenShareMenu.tsx`):
//! before sharing it picks a screen or window and how to share it; while
//! sharing it shows what is sent, and can switch the source or stop. On
//! Linux the desktop's own picker asks what to share, and the sound comes
//! from an app picked here.
use super::{pictures, session::VoiceSession, style};
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{Button, Icon, IconButton, Segmented, Select, Switch, overline},
};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, Render, RenderImage, SharedString,
    Subscription, Task, Window, div, img, prelude::*,
};
use invid_core::{
    session::View,
    share::{Arriving, Choice, Kind, Local, Reduced, Sending, Sources, Trouble},
    voice::Command,
};
use std::{collections::HashMap, sync::Arc, time::Duration};

/// How often the sources (and their thumbnails) are listed again while
/// the picker is open; less often while a share runs.
const REFRESH: Duration = Duration::from_secs(3);
const LIVE_REFRESH: Duration = Duration::from_secs(10);

pub const HEIGHTS: [u32; 2] = [720, 1080];
pub const RATES: [u32; 3] = [15, 30, 60];

/// A source's picture: 16:9 of the 110.5px inside a 124.5px column,
/// 62.16px, which Chrome drew 62 high.
const THUMB_HEIGHT: f32 = 62.;

/// Whether the share menu item shows: in a channel that allows sharing,
/// with the permission to share there.
pub fn can_share(view: &View) -> bool {
    let Some(id) = view.voice.channel.as_deref() else {
        return false;
    };
    let allowed =
        super::model::find_channel(&view.channels, id).is_some_and(|c| c.details.screenshare);
    allowed
        && !view
            .voice
            .share
            .refusal
            .as_deref()
            .is_some_and(|r| r.contains("permission") || r.contains("turned off"))
}

/// `shareSummary`: "1080p · 30 fps · audio on".
pub fn summary(height: u32, fps: u32, audio: bool) -> String {
    format!(
        "{height}p · {fps} fps · {}",
        if audio { "audio on" } else { "no audio" }
    )
}

/// A share's bit rate: "3.2 Mbps", or "80 kbps" under a tenth of one.
pub fn bitrate(kbps: u32) -> String {
    if kbps < 100 {
        format!("{kbps} kbps")
    } else {
        format!("{:.1} Mbps", f64::from(kbps) / 1000.)
    }
}

/// What your share is sent at now, by the engine's quality ladder:
/// "1080p · 30 fps · 3.2 Mbps". `chosen_height` stands in until the first
/// picture says its height.
pub fn sending_text(sending: &Sending, chosen_height: u32) -> String {
    let height = if sending.height > 0 {
        sending.height
    } else {
        chosen_height
    };
    format!(
        "{height}p · {} fps · {}",
        sending.fps,
        bitrate(sending.kbps)
    )
}

/// The tooltip of "Reduced for connection" while the ladder sends less
/// than the setting chosen (`chosen_height`, at most the source's), or
/// `None` while it sends that.
pub fn reduced_text(sending: &Sending, chosen_height: u32) -> Option<String> {
    if !sending.reduced() {
        return None;
    }
    let chosen = if sending.source_height > 0 {
        chosen_height.min(sending.source_height)
    } else {
        chosen_height
    };
    let why = match sending.reason {
        Some(Reduced::Viewers) => "Viewers are losing data.",
        Some(Reduced::Upload) | None => "Your upload can't keep up.",
    };
    Some(format!(
        "{why} Sending {} instead of {chosen}p · {} fps.",
        sending_text(sending, chosen_height),
        sending.chosen_fps
    ))
}

/// Why viewers can't see your share, when for 5 s they couldn't: the
/// tooltip of "Viewers can't see your screen".
pub fn trouble_text(sending: &Sending) -> Option<&'static str> {
    Some(match sending.trouble? {
        Trouble::Keyframes => {
            "Your upload hasn't been able to send a full picture. Try a lower resolution or frame rate."
        }
        Trouble::Viewers => {
            "A viewer is getting your share but no full picture reaches them. Their connection or yours may be too slow for this setting."
        }
    })
}

/// How a watched share arrives: "30 fps · 2% loss · 80 ms delay".
pub fn arriving_text(arriving: &Arriving) -> String {
    let tenths = arriving.loss_tenths;
    let loss = if tenths >= 100 || tenths.is_multiple_of(10) {
        format!("{}%", (tenths + 5) / 10)
    } else {
        format!("{}.{}%", tenths / 10, tenths % 10)
    };
    format!(
        "{} fps · {loss} loss · {} ms delay",
        arriving.fps, arriving.delay_ms
    )
}

/// Whether a watched share arrives badly enough to show in amber: 5% loss
/// or a quarter second late, the voice bars' "poor".
pub fn arriving_poor(arriving: &Arriving) -> bool {
    arriving.loss_tenths >= 50 || arriving.delay_ms >= 250
}

/// Which listed sources the picker shows for a kind.
pub fn shown(sources: &Sources, kind: Kind) -> Vec<&invid_core::share::Source> {
    sources.screens.iter().filter(|s| s.kind == kind).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Pick,
    Live,
}

/// A source's picture: its JPEG, and once decoded the image shown.
type Thumbnail = (Arc<[u8]>, Option<Arc<RenderImage>>);
/// Closes the popover the panel is in.
type Close = Box<dyn Fn(&mut Window, &mut App)>;

pub struct SharePanel {
    session: Entity<VoiceSession>,
    pane: Pane,
    height: u32,
    fps: u32,
    audio: bool,
    kind: Kind,
    picked: Option<String>,
    sound_from: Option<String>,
    busy: bool,
    thumbnails: HashMap<String, Thumbnail>,
    close: Close,
    /// While the live pane shows: the engine's preview of this device's
    /// share is open, and this redraws for its new pictures.
    previewing: Option<Task<()>>,
    _refresh: Task<()>,
    _observe: Subscription,
    _release: Subscription,
}

impl SharePanel {
    pub fn new(
        session: Entity<VoiceSession>,
        close: impl Fn(&mut Window, &mut App) + 'static,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = session
            .read(cx)
            .profile()
            .map(|p| p.voice_settings())
            .unwrap_or_default();
        let sharing = session
            .read(cx)
            .connected_view()
            .is_some_and(|v| matches!(v.voice.share.local, Local::Sharing { .. }));
        session.read(cx).send(Command::ShareSources);
        let refresh = cx.spawn({
            let session = session.clone();
            async move |this, cx| {
                loop {
                    let wait = if sharing { LIVE_REFRESH } else { REFRESH };
                    cx.background_executor().timer(wait).await;
                    let picking = this.update(cx, |p, _| p.pane == Pane::Pick);
                    match picking {
                        Ok(true) => {
                            session.update(cx, |s, _| s.send(Command::ShareSources));
                        }
                        Ok(false) => {}
                        Err(_) => break,
                    }
                }
            }
        });
        let observe = cx.observe(&session, |this: &mut Self, session, cx| {
            let sharing = session
                .read(cx)
                .connected_view()
                .is_some_and(|v| matches!(v.voice.share.local, Local::Sharing { .. }));
            // A share that ends leaves the live view.
            if !sharing && this.pane == Pane::Live {
                this.pane = Pane::Pick;
            }
            this.follow_preview(cx);
            cx.notify();
        });
        // The popover closed: the preview's decoding stops with it.
        let release = cx.on_release(|this: &mut Self, cx| {
            if this.previewing.take().is_some() {
                this.session.read(cx).send(Command::Preview(false));
            }
        });
        let mut panel = Self {
            session,
            pane: if sharing { Pane::Live } else { Pane::Pick },
            height: prefs.share_height,
            fps: prefs.share_fps,
            audio: prefs.share_audio,
            kind: Kind::Screen,
            picked: None,
            sound_from: None,
            busy: false,
            thumbnails: HashMap::new(),
            close: Box::new(close),
            previewing: None,
            _refresh: refresh,
            _observe: observe,
            _release: release,
        };
        panel.follow_preview(cx);
        panel
    }

    /// Whether the live pane shows a running share, so the preview is due.
    fn wants_preview(&self, cx: &App) -> bool {
        self.pane == Pane::Live
            && self
                .session
                .read(cx)
                .connected_view()
                .is_some_and(|v| matches!(v.voice.share.local, Local::Sharing { .. }))
    }

    /// Opens the engine's preview of this device's share while the live
    /// pane shows it, redrawing for each new picture, and closes it
    /// otherwise: nothing is decoded for it while it isn't seen.
    fn follow_preview(&mut self, cx: &mut Context<Self>) {
        let want = self.wants_preview(cx);
        if want == self.previewing.is_some() {
            return;
        }
        self.session.read(cx).send(Command::Preview(want));
        self.previewing = want.then(|| {
            cx.spawn(async move |this, cx| {
                let timer = cx.background_executor().clone();
                let mut seen = super::stage::generation();
                loop {
                    timer.timer(Duration::from_millis(33)).await;
                    let now = super::stage::generation();
                    if now == seen {
                        continue;
                    }
                    seen = now;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });
    }

    /// Previews: windows rather than screens, `picked` chosen, and the
    /// pictures for listed thumbnails (`bytes` as the listing holds them).
    #[cfg(any(test, feature = "preview"))]
    pub fn preview_pick(
        &mut self,
        picked: &str,
        thumbnails: Vec<(String, Arc<[u8]>, Arc<RenderImage>)>,
    ) {
        self.kind = Kind::Window;
        self.picked = Some(picked.to_owned());
        for (id, bytes, image) in thumbnails {
            self.thumbnails.insert(id, (bytes, Some(image)));
        }
    }

    /// Sets the resolution, frame rate and sound as saved choices would.
    pub fn choose(&mut self, height: u32, fps: u32, audio: bool) {
        self.height = height;
        self.fps = fps;
        self.audio = audio;
    }

    fn save_prefs(&self, cx: &App) {
        if let Some(profile) = self.session.read(cx).profile() {
            let mut s = profile.voice_settings();
            s.share_height = self.height;
            s.share_fps = self.fps;
            s.share_audio = self.audio;
            let _ = profile.save_voice_settings(&s);
        }
    }

    fn thumbnail(&mut self, id: &str, jpeg: &Arc<[u8]>) -> Option<Arc<RenderImage>> {
        if let Some((bytes, image)) = self.thumbnails.get(id)
            && Arc::ptr_eq(bytes, jpeg)
        {
            return image.clone();
        }
        let image = invid_core::share::thumbnail(jpeg).and_then(|a| pictures::image(&a));
        self.thumbnails
            .insert(id.to_owned(), (jpeg.clone(), image.clone()));
        image
    }

    fn go(&mut self, sources: Option<&Sources>, window: &mut Window, cx: &mut Context<Self>) {
        let portal = sources.is_some_and(|s| s.portal);
        let picking = sources.is_some_and(|s| !s.portal && !s.screens.is_empty());
        let chosen = sources.and_then(|s| {
            let shown = shown(s, self.kind);
            match &self.picked {
                None => shown.first().map(|s| s.id.clone()),
                Some(id) => shown.iter().find(|s| &s.id == id).map(|s| s.id.clone()),
            }
        });
        if picking && chosen.is_none() {
            return;
        }
        let audio_available = !picking || sources.is_some_and(|s| s.audio);
        let audio = if portal {
            self.sound_from.is_some()
        } else {
            self.audio && audio_available
        };
        self.busy = true;
        self.save_prefs(cx);
        self.session.read(cx).send(Command::StartShare(Choice {
            source: if picking { chosen } else { None },
            sound_from: self.sound_from.clone(),
            height: self.height,
            fps: self.fps,
            audio,
        }));
        (self.close)(window, cx);
    }
}

impl Render for SharePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = window;
        let session = self.session.read(cx);
        let share = session
            .connected_view()
            .map(|v| (*v.voice.share).clone())
            .unwrap_or_default();
        let sharing = matches!(share.local, Local::Sharing { .. });
        let me = session.connected_view().map_or(0, |v| v.board.standing.me);
        let watchers = session
            .connected_view()
            .and_then(|v| super::viewers::watching(v, me));
        let heading = if self.pane == Pane::Live {
            "You're sharing"
        } else if sharing {
            "Change source"
        } else {
            "Share your screen"
        };
        // `.vshare`: as wide as the bar less its 8px sides, a 44px head,
        // a 12px body and a foot with a rule above it.
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(theme::sp(44.))
            .pl(theme::sp(14.))
            .pr(theme::sp(6.))
            .border_b_1()
            .border_color(theme::BORDER)
            .child(
                div()
                    .text_size(theme::TEXT_BODY)
                    .font_weight(FontWeight::BOLD)
                    .child(heading),
            )
            .child(
                IconButton::new("vshare-close", "close", "Close")
                    .icon_size(theme::sp(18.))
                    .on_click(cx.listener(|this, _, window, cx| (this.close)(window, cx))),
            );
        let body = div()
            .flex()
            .flex_col()
            .gap(theme::sp(12.))
            .p(theme::sp(12.));
        let foot = div()
            .flex()
            .justify_end()
            .gap(theme::sp(8.))
            .py(theme::sp(10.))
            .px(theme::sp(12.))
            .border_t_1()
            .border_color(theme::BORDER);
        let panel = div()
            .flex()
            .flex_col()
            .w(theme::sp(WIDTH))
            .id("vrole-1-244")
            .role(gpui::Role::Dialog)
            .aria_label(heading)
            .child(head);
        if self.pane == Pane::Live
            && let Local::Sharing { name, audio } = &share.local
        {
            // What is sent now, once the engine says; the setting until then.
            let sending = share.sending;
            let summary = match &sending {
                Some(s) => format!(
                    "{} · {}",
                    sending_text(s, self.height),
                    if *audio { "audio on" } else { "no audio" }
                ),
                None => summary(self.height, self.fps, *audio),
            };
            let reduced = sending.and_then(|s| reduced_text(&s, self.height));
            let trouble = sending.as_ref().and_then(trouble_text);
            return crate::ui::popover_surface()
                .child(
                    panel
                        .child(
                            body.child(preview(super::stage::latest(me))).child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(theme::TEXT_CONTROL)
                                            .line_height(theme::sp(19.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::TEXT_META)
                                            .line_height(theme::sp(18.))
                                            .text_color(theme::TEXT_3)
                                            .truncate()
                                            .child(summary),
                                    )
                                    .when_some(reduced, |d, why| {
                                        d.child(
                                            div()
                                                .id("vshare-reduced")
                                                .flex()
                                                .items_center()
                                                .gap(theme::sp(4.))
                                                .text_size(theme::TEXT_META)
                                                .line_height(theme::sp(18.))
                                                .text_color(theme::WARN)
                                                .role(gpui::Role::Status)
                                                .aria_label(SharedString::from(format!(
                                                    "Reduced for connection. {why}"
                                                )))
                                                .tooltip(crate::ui::tooltip(why))
                                                .child(
                                                    Icon::new("warning")
                                                        .size(theme::sp(13.))
                                                        .color(theme::WARN),
                                                )
                                                .child("Reduced for connection"),
                                        )
                                    })
                                    .when_some(trouble, |d, why| {
                                        d.child(
                                            div()
                                                .id("vshare-trouble")
                                                .flex()
                                                .items_center()
                                                .gap(theme::sp(4.))
                                                .text_size(theme::TEXT_META)
                                                .line_height(theme::sp(18.))
                                                .text_color(theme::WARN)
                                                .role(gpui::Role::Status)
                                                .aria_label(SharedString::from(format!(
                                                    "Viewers can't see your screen. {why}"
                                                )))
                                                .tooltip(crate::ui::tooltip(why))
                                                .child(
                                                    Icon::new("warning")
                                                        .size(theme::sp(13.))
                                                        .color(theme::WARN),
                                                )
                                                .child("Viewers can't see your screen"),
                                        )
                                    })
                                    .when_some(watchers, |d, names| {
                                        d.child(
                                            div().pt(theme::sp(2.)).child(
                                                super::viewers::badge(
                                                    "vshare-viewers",
                                                    &names,
                                                    theme::TEXT_2,
                                                )
                                                .child(div().child("watching")),
                                            ),
                                        )
                                    }),
                            ),
                        )
                        .child(
                            foot.child(
                                Button::new("vshare-change", "Change source")
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pane = Pane::Pick;
                                        this.session.read(cx).send(Command::ShareSources);
                                        this.follow_preview(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("vshare-stop", "Stop sharing")
                                    .small()
                                    .danger(true)
                                    .icon("cancel")
                                    .icon_size(theme::sp(16.))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.session.read(cx).send(Command::StopShare);
                                        (this.close)(window, cx);
                                    })),
                            ),
                        ),
                )
                .into_any_element();
        }
        let sources = share.sources.clone();
        // Without the native capture (previews have no core) the system's
        // picker asks, as in 1.0.0's browser build.
        let native = self.session.read(cx).profile().is_some();
        let portal = sources.as_ref().is_some_and(|s| s.portal);
        let picking = sources
            .as_ref()
            .is_some_and(|s| !s.portal && !s.screens.is_empty())
            || (sources.is_none() && cfg!(windows));
        let mut body = body;
        if picking {
            let kind = self.kind;
            body = body.child(
                Segmented::new(
                    "vshare-kind",
                    ["Screens", "Windows"],
                    usize::from(kind == Kind::Window),
                )
                // `.vsegmented`: 28px buttons here; only the options
                // below are 24px (`.vshare__option .vsegmented`).
                .on_change(style::owned(cx.listener(|this, i: &usize, _, cx| {
                    this.kind = if *i == 0 { Kind::Screen } else { Kind::Window };
                    this.picked = None;
                    cx.notify();
                }))),
            );
            match &sources {
                None => {
                    body = body.child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .text_color(theme::TEXT_3)
                            .child(if kind == Kind::Screen {
                                "Looking for screens…"
                            } else {
                                "Looking for windows…"
                            }),
                    )
                }
                Some(list) => {
                    let shown: Vec<_> = shown(list, kind).into_iter().cloned().collect();
                    let chosen = match &self.picked {
                        None => shown.first().map(|s| s.id.clone()),
                        Some(id) => shown.iter().find(|s| &s.id == id).map(|s| s.id.clone()),
                    };
                    if shown.is_empty() {
                        body = body.child(
                            div()
                                .text_size(theme::TEXT_CONTROL)
                                .text_color(theme::TEXT_3)
                                .child(if kind == Kind::Screen {
                                    "No screens to share."
                                } else {
                                    "No windows to share."
                                }),
                        );
                    }
                    // `.vshare__sources`: two equal columns 8px apart
                    // (`1fr 1fr`); `.vsource`: a 16:9 picture over the name
                    // and its detail.
                    let mut tiles = Vec::new();
                    for (i, s) in shown.iter().enumerate() {
                        let picture = list
                            .thumbnails
                            .get(&s.id)
                            .and_then(|j| self.thumbnail(&s.id, j));
                        let on = chosen.as_deref() == Some(s.id.as_str());
                        let id = s.id.clone();
                        tiles.push(
                            div()
                                .id(("vshare-source", i))
                                .keyboard()
                                .flex()
                                .flex_col()
                                .gap(theme::sp(6.))
                                .flex_1()
                                .flex_basis(gpui::relative(0.))
                                .min_w_0()
                                .p(theme::sp(6.))
                                .rounded(theme::RADIUS_CONTROL)
                                .border_1()
                                .border_color(if on {
                                    theme::ACCENT
                                } else {
                                    theme::CONTROL_BORDER
                                })
                                .bg(if on {
                                    theme::ACCENT_TINT
                                } else {
                                    theme::SUNKEN
                                })
                                .cursor_pointer()
                                .when(!on, |d| d.hover(|st| st.border_color(theme::CONTROL_HOVER)))
                                .role(gpui::Role::RadioButton)
                                .aria_toggled(gpui::Toggled::from(on))
                                .aria_label(SharedString::from(s.name.clone()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.picked = Some(id.clone());
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .w_full()
                                        .h(theme::sp(THUMB_HEIGHT))
                                        .rounded(theme::sp(3.))
                                        .bg(theme::MUTED_FILL)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .overflow_hidden()
                                        .child(match picture {
                                            Some(p) => img(p)
                                                .size_full()
                                                .object_fit(gpui::ObjectFit::Contain)
                                                .into_any_element(),
                                            None => Icon::new(if kind == Kind::Screen {
                                                "desktop_windows"
                                            } else {
                                                "tab"
                                            })
                                            .size(theme::sp(24.))
                                            .color(theme::TEXT_3)
                                            .into_any_element(),
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(theme::sp(12.))
                                                .line_height(theme::sp(18.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::TEXT)
                                                .child(s.name.clone()),
                                        )
                                        .when(!s.detail.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .truncate()
                                                    .text_size(theme::sp(11.))
                                                    .line_height(theme::sp(16.5))
                                                    .text_color(theme::TEXT_3)
                                                    .child(s.detail.clone()),
                                            )
                                        }),
                                ),
                        );
                    }
                    let mut grid = div().flex().flex_col().gap(theme::sp(8.));
                    let mut tiles = tiles.into_iter().peekable();
                    while tiles.peek().is_some() {
                        let mut row = div().flex().gap(theme::sp(8.));
                        for _ in 0..2 {
                            row = row.child(match tiles.next() {
                                Some(tile) => tile.into_any_element(),
                                None => div()
                                    .flex_1()
                                    .flex_basis(gpui::relative(0.))
                                    .into_any_element(),
                            });
                        }
                        grid = grid.child(row);
                    }
                    body = body.child(grid);
                    if self.picked.is_some() && chosen.is_none() {
                        let what = if kind == Kind::Screen {
                            "screen"
                        } else {
                            "window"
                        };
                        body = body.child(note(format!(
                            "That {what} is no longer available. Pick another."
                        )));
                    }
                }
            }
        } else {
            body = body.child(note(if portal || (native && cfg!(target_os = "linux")) {
                "Your desktop will ask what to share."
            } else {
                "Your system will ask what to share."
            }));
        }
        let height_index = HEIGHTS.iter().position(|h| *h == self.height).unwrap_or(1);
        let fps_index = RATES.iter().position(|f| *f == self.fps).unwrap_or(1);
        // `.vshare__quality`: two options side by side, each an overline over
        // a full-width segmented control.
        let option = |label: &'static str, control: AnyElement| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                // 4px in 1.0.0, under a 15.39px overline after 116.66px
                // sources: Chrome drew the control at a whole 20px; GPUI
                // rounds both fractions down, so 1px more puts it there.
                .gap(theme::sp(5.))
                .child(overline(label))
                .child(control)
        };
        body = body.child(
            div()
                .flex()
                .gap(theme::sp(8.))
                .child(option(
                    "Resolution",
                    Segmented::new(
                        "vshare-height",
                        HEIGHTS.map(|h| format!("{h}p")),
                        height_index,
                    )
                    .compact()
                    .on_change(style::owned(cx.listener(|this, i: &usize, _, cx| {
                        this.height = HEIGHTS[*i];
                        cx.notify();
                    })))
                    .into_any_element(),
                ))
                .child(option(
                    "Frame rate",
                    Segmented::new("vshare-fps", RATES.map(|f| f.to_string()), fps_index)
                        .compact()
                        .on_change(style::owned(cx.listener(|this, i: &usize, _, cx| {
                            this.fps = RATES[*i];
                            cx.notify();
                        })))
                        .into_any_element(),
                )),
        );
        if portal {
            let apps = sources.as_ref().map(|s| s.apps.clone()).unwrap_or_default();
            let mut options = vec!["No sound".to_string()];
            options.extend(apps.iter().map(|a| a.name.clone()));
            let selected = self
                .sound_from
                .as_ref()
                .and_then(|id| apps.iter().position(|a| &a.id == id))
                .map_or(0, |i| i + 1);
            let ids: Vec<String> = apps.iter().map(|a| a.id.clone()).collect();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(6.))
                    .child(overline("Share sound from"))
                    .child(
                        Select::new("vshare-sound", options, selected)
                            .label("Share sound from")
                            .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                                this.sound_from =
                                    i.checked_sub(1).and_then(|i| ids.get(i).cloned());
                                cx.notify();
                            }))),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(if apps.is_empty() {
                                "Apps playing sound show up here."
                            } else {
                                "Only that app's sound is shared."
                            }),
                    ),
            );
        } else {
            let available = !picking || sources.as_ref().is_some_and(|s| s.audio);
            let mut toggle = Switch::new("vshare-audio", self.audio && available, "Share audio")
                .disabled(!available)
                .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                    this.audio = *on;
                    cx.notify();
                })));
            if !available {
                toggle = toggle.hint("Needs Windows 10 version 2004 or later");
            }
            body = body.child(toggle);
        }
        let can_go = !self.busy
            && (!picking
                || sources.as_ref().is_some_and(|s| {
                    let shown = shown(s, self.kind);
                    match &self.picked {
                        None => !shown.is_empty(),
                        Some(id) => shown.iter().any(|x| &x.id == id),
                    }
                }));
        let foot = foot
            .child(
                Button::new("vshare-cancel", "Cancel")
                    .small()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if sharing {
                            this.pane = Pane::Live;
                            this.follow_preview(cx);
                            cx.notify();
                        } else {
                            (this.close)(window, cx);
                        }
                    })),
            )
            .child(
                Button::new(
                    "vshare-go",
                    if sharing { "Switch source" } else { "Go live" },
                )
                .small()
                .primary()
                .icon("cast")
                .icon_size(theme::sp(16.))
                .disabled(!can_go)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let sources = this
                        .session
                        .read(cx)
                        .connected_view()
                        .and_then(|v| v.voice.share.sources.clone());
                    this.go(sources.as_ref(), window, cx)
                })),
            );
        crate::ui::popover_surface()
            .child(panel.child(body).child(foot))
            .into_any_element()
    }
}

/// The share popover's width: the 300px sidebar's bar less 8px each side.
pub const WIDTH: f32 = 283.;

/// `.vshare__preview`: what is being sent, 16:9, with the LIVE badge.
fn preview(frame: Option<Arc<RenderImage>>) -> impl IntoElement {
    div()
        .relative()
        .w_full()
        .h(theme::sp((WIDTH - 2. - 24.) * 9. / 16.))
        .overflow_hidden()
        .border_1()
        .border_color(theme::CONTROL_BORDER)
        .rounded(theme::RADIUS_CONTROL)
        .bg(theme::MUTED_FILL)
        .when_some(frame, |d, f| {
            d.child(img(f).size_full().object_fit(gpui::ObjectFit::Contain))
        })
        .child(
            div()
                .absolute()
                .top(theme::sp(6.))
                .left(theme::sp(6.))
                .flex()
                .items_center()
                .h(theme::sp(20.))
                .px(theme::sp(6.))
                .rounded(theme::RADIUS_CONTROL)
                .bg(theme::ACCENT)
                .child(
                    crate::ui::Spaced::new("LIVE")
                        .size(theme::TEXT_OVERLINE)
                        .weight(FontWeight::BOLD)
                        .tracking(0.1)
                        .color(theme::WHITE),
                ),
        )
}

fn note(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(theme::sp(8.))
        .text_size(theme::TEXT_CONTROL)
        .text_color(theme::TEXT_3)
        .child(Icon::new("info").size(theme::sp(16.)).color(theme::TEXT_3))
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reads_like_1_0_0() {
        assert_eq!(summary(1080, 30, true), "1080p · 30 fps · audio on");
        assert_eq!(summary(720, 60, false), "720p · 60 fps · no audio");
    }

    fn sending(level: u32, reason: Option<Reduced>) -> Sending {
        Sending {
            kbps: if level == 0 { 3_200 } else { 900 },
            cap_kbps: 6_000,
            fps: if level == 0 { 60 } else { 15 },
            chosen_fps: 60,
            height: if level == 0 { 1080 } else { 720 },
            source_height: 1440,
            level,
            reason,
            largest_keyframe: 0,
            trouble: None,
        }
    }

    #[test]
    fn the_sharer_sees_what_is_sent_and_why_it_is_less() {
        let full = sending(0, None);
        assert_eq!(sending_text(&full, 1080), "1080p · 60 fps · 3.2 Mbps");
        assert_eq!(reduced_text(&full, 1080), None);
        let upload = sending(2, Some(Reduced::Upload));
        assert_eq!(sending_text(&upload, 1080), "720p · 15 fps · 0.9 Mbps");
        assert_eq!(
            reduced_text(&upload, 1080).unwrap(),
            "Your upload can't keep up. Sending 720p · 15 fps · 0.9 Mbps instead of 1080p · 60 fps."
        );
        assert_eq!(
            reduced_text(&sending(1, Some(Reduced::Viewers)), 1080).unwrap(),
            "Viewers are losing data. Sending 720p · 15 fps · 0.9 Mbps instead of 1080p · 60 fps."
        );
        // A 900-line source shared at "1080p" is sent at most at 900.
        let small = Sending {
            source_height: 900,
            ..upload
        };
        assert!(
            reduced_text(&small, 1080)
                .unwrap()
                .ends_with("instead of 900p · 60 fps.")
        );
        // Before the first picture, the chosen height.
        let early = Sending { height: 0, ..full };
        assert_eq!(sending_text(&early, 720), "720p · 60 fps · 3.2 Mbps");
        assert_eq!(bitrate(80), "80 kbps");
        assert_eq!(bitrate(12_345), "12.3 Mbps");
    }

    /// The live pane opens the engine's preview of your own share, draws
    /// each new picture of it, and closes it with the popover.
    #[gpui::test]
    fn your_own_share_shows_live_while_the_popover_is_open(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::init);
        let (panel, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::scenes::session("share-sharing-viewers", cx).unwrap();
            SharePanel::new(session, |_, _| {}, window, cx)
        });
        cx.run_until_parked();
        let previews = |cx: &mut gpui::VisualTestContext| {
            panel.read_with(cx, |p, cx| p.session.read(cx).previews.borrow().clone())
        };
        assert_eq!(previews(cx), [true]);
        let me = panel.read_with(cx, |p, cx| {
            p.session
                .read(cx)
                .connected_view()
                .unwrap()
                .board
                .standing
                .me
        });
        // Each new picture of it redraws the popover.
        let drawn = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = drawn.clone();
        let _observe =
            cx.update(|_, cx| cx.observe(&panel, move |_, _| count.set(count.get() + 1)));
        let picture = crate::video_frame(16, 9, vec![200; 16 * 9 * 4]).unwrap();
        super::super::stage::put(me, picture.clone());
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert!(drawn.get() >= 1, "not redrawn for a new picture");
        assert!(super::super::stage::latest(me).is_some_and(|p| Arc::ptr_eq(&p, &picture)));
        // Nothing new: no redraws.
        let before = drawn.get();
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(drawn.get(), before);
        // Change source: the preview isn't on screen, so it closes; back,
        // and it opens again.
        panel.update(cx, |p, cx| {
            p.pane = Pane::Pick;
            p.follow_preview(cx);
        });
        assert_eq!(previews(cx), [true, false]);
        panel.update(cx, |p, cx| {
            p.pane = Pane::Live;
            p.follow_preview(cx);
        });
        assert_eq!(previews(cx), [true, false, true]);
        // The popover closes: so does the preview.
        let session = panel.read_with(cx, |p, _| p.session.clone());
        drop((panel, _observe));
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        assert_eq!(
            session.read_with(cx, |s, _| s.previews.borrow().clone()),
            [true, false, true, false]
        );
    }

    #[test]
    fn the_sharer_hears_when_viewers_cant_see_the_share() {
        let fine = sending(0, None);
        assert_eq!(trouble_text(&fine), None);
        let held = Sending {
            trouble: Some(Trouble::Keyframes),
            ..fine
        };
        assert!(trouble_text(&held).unwrap().starts_with("Your upload"));
        let blind = Sending {
            trouble: Some(Trouble::Viewers),
            ..fine
        };
        assert!(
            trouble_text(&blind)
                .unwrap()
                .contains("no full picture reaches them")
        );
    }

    #[test]
    fn viewers_see_how_the_share_arrives() {
        let a = |fps, loss_tenths, delay_ms| Arriving {
            fps,
            loss_tenths,
            delay_ms,
            keyframes_expired: 0,
        };
        assert_eq!(
            arriving_text(&a(30, 20, 80)),
            "30 fps · 2% loss · 80 ms delay"
        );
        assert_eq!(
            arriving_text(&a(24, 7, 40)),
            "24 fps · 0.7% loss · 40 ms delay"
        );
        assert_eq!(
            arriving_text(&a(12, 126, 300)),
            "12 fps · 13% loss · 300 ms delay"
        );
        assert!(!arriving_poor(&a(30, 49, 249)));
        assert!(arriving_poor(&a(30, 50, 0)));
        assert!(arriving_poor(&a(30, 0, 250)));
    }
}
