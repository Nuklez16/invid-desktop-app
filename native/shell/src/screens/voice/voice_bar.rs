//! The voice bar (`VoiceBar.tsx`, `voicebar.css`): where voice is, mute,
//! deafen, and the options menu with screen sharing and Disconnect. It shows
//! on every screen while a server is connected, so it is its own view.
use super::{
    model::{self, Phase},
    mute::Toggle,
    session::VoiceSession,
    share::{self, SharePanel},
    whisper,
};
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{
        Button, Icon, IconButton, MenuRow, Popover, menu_rule, popover::Placement, popover_surface,
    },
};
use gpui::{
    App, Context, Entity, FontWeight, IntoElement, Render, SharedString, Subscription, Task,
    Window, div, prelude::*,
};
use invid_core::{community::Service, share::Local};

pub enum BarEvent {
    /// The person asked to see the server (`onOpen`).
    Open,
    /// They asked to edit their custom status.
    Status,
}

impl gpui::EventEmitter<BarEvent> for VoiceBar {}

pub struct VoiceBar {
    session: Entity<VoiceSession>,
    menu: bool,
    /// In a voice channel, when the session last changed.
    in_channel: bool,
    share: Option<Entity<SharePanel>>,
    /// "Unstable connection" under the channel's name.
    unstable: model::Unstable,
    /// Moves the time on while this device records.
    clock: Option<Task<()>>,
    /// No server is on screen: All servers, the bookmark manager or Messages
    /// is.
    covered: bool,
    _observe: Subscription,
}

impl VoiceBar {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |this: &mut Self, session, cx| {
            // Leaving the channel or disconnecting closes the menu and popover.
            let s = session.read(cx);
            let can = s.voice_view().is_some_and(share::can_share);
            if !can {
                this.share = None;
            }
            // The bar also shows outside a channel, where the session changes
            // as others talk: that leaves an open menu alone.
            let in_channel = s.voice_view().is_some_and(|v| v.voice.channel.is_some());
            if s.voice_view().is_none() || (this.in_channel && !in_channel) {
                this.menu = false;
            }
            this.in_channel = in_channel;
            // The engine's figures come every second while in voice.
            let own = s.voice_view().and_then(model::own_quality);
            this.unstable.observe(own, std::time::Instant::now());
            let recording = s.voice_view().is_some_and(|v| v.voice.recording.on());
            if !recording {
                this.clock = None;
            } else if this.clock.is_none() {
                this.clock = Some(cx.spawn(async move |this, cx| {
                    let timer = cx.background_executor().clone();
                    loop {
                        timer.timer(std::time::Duration::from_secs(1)).await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                }));
            }
            cx.notify();
        });
        let in_channel = session
            .read(cx)
            .voice_view()
            .is_some_and(|v| v.voice.channel.is_some());
        Self {
            session,
            menu: false,
            in_channel,
            share: None,
            unstable: Default::default(),
            clock: None,
            covered: false,
            _observe: observe,
        }
    }

    #[cfg(test)]
    pub fn covered(&self) -> bool {
        self.covered
    }

    /// Whether something other than a server is on screen, for the line that
    /// says which server voice is on.
    pub fn set_covered(&mut self, covered: bool, cx: &mut Context<Self>) {
        if self.covered != covered {
            self.covered = covered;
            cx.notify();
        }
    }

    /// Previews: the notice as if the connection had been poor for 5 s.
    pub fn fixture_unstable(&mut self, q: invid_core::community::Quality) {
        let start = std::time::Instant::now();
        for s in 0..=5 {
            self.unstable
                .observe(Some(q), start + std::time::Duration::from_secs(s));
        }
    }

    /// Opens the share popover (the toggle-share hotkey).
    /// Opens the options menu (Share your screen, Disconnect).
    pub fn open_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = true;
        cx.notify();
    }

    /// The share popover, while open.
    pub fn share_panel(&self) -> Option<Entity<SharePanel>> {
        self.share.clone()
    }

    pub fn open_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        let session = self.session.clone();
        let this = cx.entity().downgrade();
        let panel = cx.new(|cx| {
            SharePanel::new(
                session,
                move |_, cx| {
                    let _ = this.update(cx, |bar, cx| {
                        bar.share = None;
                        cx.notify();
                    });
                },
                window,
                cx,
            )
        });
        self.share = Some(panel);
        cx.notify();
    }
}

impl Render for VoiceBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session.read(cx);
        // After reconnecting gave up, the bar stays until Disconnect or the
        // pane is closed.
        let lost = session.voice_lost().is_some();
        if !lost && session.voice_live().is_none() {
            return div().into_any_element();
        }
        self.bar(lost, cx).into_any_element()
    }
}

impl VoiceBar {
    fn bar(&mut self, lost: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session.read(cx);
        let phase = session.voice_phase().filter(|_| !lost);
        // The server voice is on, whichever one is on screen.
        let view = session.voice_view().filter(|_| !lost);
        let address = match session.voice_lost() {
            Some(ended) => ended.address.clone(),
            None => session.voice_address().unwrap_or_default(),
        };
        let server = session.name_of_server(&address);
        // In voice, or on the way: Disconnect leaves voice. Else it is about
        // the server itself.
        let in_call = !lost
            && (session.in_voice().is_some()
                || view.is_some_and(|v| v.voice.joining || v.voice.back.pending));
        // Looking at another server, or none: which one voice is on is worth
        // a line.
        let away_from =
            (in_call && (self.covered || !session.voice_here())).then(|| server.clone());
        let voice = view.map(|v| &v.voice);
        // Whom this person whispers to, and who whispers to them.
        let whispering = view.and_then(|v| whisper::own(session, v));
        let whispered = view.and_then(whisper::heard);
        let channel = view.and_then(|v| {
            let id = v.voice.channel.as_deref()?;
            model::find_channel(&v.channels, id).map(|c| c.name.to_owned())
        });
        let in_voice = channel.is_some();
        // Nobody can talk in the AFK channel (`channel.afk`).
        let in_afk = view.is_some_and(|v| {
            v.community.server.has("channel.afk")
                && v.voice
                    .channel
                    .as_deref()
                    .and_then(|id| model::find_channel(&v.channels, id))
                    .is_some_and(|c| c.details.afk.is_some())
        });
        let voice_off = view.is_some_and(|v| v.community.service != Service::Running);
        let elsewhere = view.and_then(|v| {
            if v.voice.channel.is_some() {
                return None;
            }
            let id = v.community.elsewhere.as_deref()?;
            model::find_channel(&v.channels, id).map(|c| (c.id.to_owned(), c.name.to_owned()))
        });
        let joining = voice.is_some_and(|v| v.joining || (v.channel.is_some() && !v.secured));
        let waiting = phase.is_some() || voice_off || joining;
        let on = in_voice && !waiting;
        // Your own connection has been poor for 5 s: the icon turns amber
        // and the name has "Unstable connection" under it, the figures on
        // hover.
        let unstable = (self.unstable.shown() && on && !lost)
            .then(|| self.unstable.last.as_ref().map(model::unstable_text))
            .flatten();
        let where_ = model::voice_bar_where(
            lost,
            phase.as_ref(),
            voice_off,
            channel.as_deref(),
            elsewhere.is_some(),
        );
        let mut audio_label = None;
        let mut pending_mode = false;
        let mut status = voice
            .filter(|_| in_voice)
            .map(model::voice_status_label)
            .unwrap_or_default();
        if let Some(v) = view
            && let Some(active) = v.voice.audio_mode
            && let Some(channel) = v
                .voice
                .channel
                .as_deref()
                .and_then(|id| model::find_channel(&v.channels, id))
        {
            let label = |mode| match mode {
                invid_core::sidebar::ChannelAudio::Voice => "Voice",
                invid_core::sidebar::ChannelAudio::Music => "Music",
            };
            audio_label = Some(label(active));
            status.push_str(&format!(" · {} audio", label(active)));
            if let Some(next) = channel.details.audio_mode
                && next != active
            {
                pending_mode = true;
                status.push_str(&format!(" · Rejoin for {} audio", label(next)));
            }
        }
        // This device's recording, and what the others in the channel record.
        let recording = voice.map(|v| (*v.recording).clone()).unwrap_or_default();
        let now = session.frozen.unwrap_or_else(std::time::Instant::now);
        let recorded = (recording.since)
            .map(|since| super::recording::elapsed(now.saturating_duration_since(since)));
        let others_record = view.and_then(|v| {
            let channel = v.voice.channel.as_deref()?;
            let others: Vec<_> = (super::recording::recorders(v, channel).into_iter())
                .filter(Option::is_some)
                .collect();
            super::recording::notice(&others)
        });
        let muted = voice.is_some_and(|v| v.muted);
        let server_muted = voice.is_some_and(|v| v.server_muted);
        let deafened = voice.is_some_and(|v| v.deafened);
        let sharing = voice.is_some_and(|v| matches!(v.share.local, Local::Sharing { .. }));
        let can_share = view.is_some_and(share::can_share);
        // How many watch, beside your LIVE badge, where the server counts
        // (the share popover says "3 watching" in full).
        let watchers = view
            .filter(|_| sharing)
            .and_then(|v| super::viewers::watching(v, v.board.standing.me));
        let media_on = voice.is_some_and(|v| v.secured && v.channel.is_some());
        let icon_colour = if lost {
            theme::DANGER_TEXT
        } else if waiting || unstable.is_some() {
            theme::WARN
        } else if on {
            theme::ONLINE
        } else {
            theme::TEXT_3
        };
        // The other device's mute and deafen show here, and are changed there.
        let theirs = elsewhere.is_some()
            && view.is_some_and(|v| v.community.server.has(invid_core::voice::VOICE_DEVICE));
        let mic_label = if theirs {
            if muted {
                "Muted on your other device"
            } else {
                "Microphone on, on your other device"
            }
        } else if in_afk {
            "Nobody can talk in the AFK channel"
        } else if server_muted {
            "Muted by an admin"
        } else if muted {
            "Unmute microphone"
        } else {
            "Mute microphone"
        };
        let where_title = format!("Open {server}");
        let where_label = match &elsewhere {
            Some((_, name)) => format!("{where_}, {name} · {server}"),
            None => format!("{where_}, {server}"),
        };
        let where_button = div()
            .id("voicebar-where")
            .keyboard()
            .flex()
            .flex_1()
            .items_center()
            .gap(theme::sp(10.))
            .min_w_0()
            .h(theme::sp(40.))
            .px(theme::sp(6.))
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .hover(|s| s.bg(theme::RAISED))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(where_label))
            .aria_description(SharedString::from(status.clone()))
            .tooltip(crate::ui::tooltip(where_title))
            .on_click(cx.listener(|this, _, _, cx| {
                this.session.update(cx, |s, cx| match s.voice_lost() {
                    Some(ended) => {
                        let address = ended.address.clone();
                        s.view_server(&address, cx);
                    }
                    None => s.show_voice(cx),
                });
                cx.emit(BarEvent::Open);
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new("graphic_eq")
                            .size(theme::sp(20.))
                            .color(icon_colour),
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
                            .min_w_0()
                            .truncate()
                            .text_size(theme::TEXT_BODY)
                            .line_height(theme::sp(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT)
                            .child(if pending_mode {
                                format!("{where_} · Rejoin for new audio mode")
                            } else if let Some(mode) = audio_label {
                                format!("{where_} · {mode} audio")
                            } else if let Some((_, name)) = &elsewhere {
                                name.clone()
                            } else {
                                where_
                            }),
                    )
                    .when_some(away_from.filter(|_| unstable.is_none()), |d, server| {
                        d.child(
                            div()
                                .id("voicebar-server")
                                .min_w_0()
                                .truncate()
                                .text_size(theme::TEXT_META)
                                .line_height(theme::sp(15.))
                                .text_color(theme::TEXT_3)
                                .child(server),
                        )
                    })
                    .when_some(unstable, |d, why| {
                        d.child(
                            div()
                                .id("voicebar-unstable")
                                .min_w_0()
                                .truncate()
                                .text_size(theme::TEXT_META)
                                .line_height(theme::sp(15.))
                                .text_color(theme::WARN)
                                .role(gpui::Role::Status)
                                .aria_label(SharedString::from(format!(
                                    "Unstable connection. {why}"
                                )))
                                .tooltip(crate::ui::tooltip(why))
                                .child("Unstable connection"),
                        )
                    }),
            )
            .when_some(others_record, |d, words| {
                d.child(
                    div()
                        .id("voicebar-recorded")
                        .debug_selector(|| "voicebar-recorded".into())
                        .flex()
                        .flex_none()
                        .role(gpui::Role::Image)
                        .aria_label(SharedString::from(words.clone()))
                        .tooltip(crate::ui::tooltip(words))
                        .child(super::recording::mark(16.)),
                )
            })
            .when(sharing, |d| {
                d.child(
                    div()
                        .id("voicebar-live")
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(theme::sp(18.))
                        .px(theme::sp(5.))
                        .rounded(theme::RADIUS_CONTROL)
                        .bg(theme::ACCENT)
                        .tooltip(crate::ui::tooltip("You're sharing your screen"))
                        .child(
                            crate::ui::Spaced::new("LIVE")
                                .size(theme::sp(10.))
                                .weight(FontWeight::BOLD)
                                .tracking(0.1)
                                .color(theme::WHITE),
                        ),
                )
            })
            .when_some(watchers, |d, names| {
                d.child(super::viewers::badge(
                    "voicebar-viewers",
                    &names,
                    theme::TEXT_2,
                ))
            });
        // `.voicebar .icon-button.is-off`: crossed out and red, hovered
        // too; disabled, grey (an admin's mute, or the connection lost).
        let off = |b: IconButton, off: bool| {
            b.medium()
                .icon_size(theme::sp(20.))
                .surface(theme::SURFACE)
                .off(off)
                .pressed(off)
                .when(off, |b| {
                    b.color(theme::colour(theme::DANGER_TEXT))
                        .hover_color(theme::colour(theme::DANGER_TEXT))
                })
        };
        let mic = off(
            IconButton::new("voicebar-mic", "mic", mic_label),
            muted || server_muted || in_afk,
        )
        .disabled(server_muted || lost || in_afk || theirs)
        .on_click(cx.listener(|this, _, _, cx| {
            this.session.read(cx).toggle(Toggle::Mute);
        }));
        let deafen = off(
            IconButton::new(
                "voicebar-deafen",
                "headphones",
                if deafened { "Undeafen" } else { "Deafen" },
            ),
            deafened,
        )
        .title(if theirs {
            "Voice is on your other device. Move it here to deafen here."
        } else if deafened {
            "Undeafen: hear the channel again"
        } else {
            "Deafen: stop hearing the channel"
        })
        .disabled(lost || theirs)
        .on_click(cx.listener(|this, _, _, cx| {
            this.session.read(cx).toggle(Toggle::Deafen);
        }));
        let open = self.menu;
        // Only for a server that has them, while connected to it.
        let status = (self.session.read(cx).voice_view())
            .filter(|v| v.community.server.has("member.status"))
            .map(|v| v.community.status.is_some());
        let statuses = status.is_some();
        let status_label = super::status::menu_label(status == Some(true));
        let more = IconButton::new("voicebar-more", "more_horiz", "More voice options")
            .medium()
            .icon_size(theme::sp(20.))
            .active(open)
            .expanded(open)
            .on_click(cx.listener(|this, _, _, cx| {
                this.share = None;
                this.menu = !this.menu;
                cx.notify();
            }));
        let record = recording.can || recording.on() || recording.starting;
        let menu = open.then(|| {
            // `.voicebar__menu`: the menu's 6px padding and 2px gaps, with
            // 14px rows, 12px from their icon in the third text colour.
            popover_surface()
                .w(theme::sp(220.))
                .p(theme::sp(6.))
                .flex()
                .flex_col()
                .gap(theme::sp(2.))
                .id("vrole-3-284")
                .role(gpui::Role::Menu)
                .aria_label("Voice options")
                .when(can_share && !lost, |d| {
                    d.child(
                        MenuRow::new(
                            "voicebar-share",
                            if sharing {
                                "Screen share (live)"
                            } else {
                                "Share your screen"
                            },
                        )
                        .icon("cast")
                        .text_size(theme::TEXT_BODY)
                        .gap(theme::sp(12.))
                        .text_colour(theme::TEXT)
                        .icon_colour(if sharing {
                            theme::ACCENT_TEXT
                        } else {
                            theme::TEXT_3
                        })
                        .active(sharing)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if media_on {
                                    this.open_share(window, cx);
                                }
                            },
                        )),
                    )
                    .child(menu_rule())
                })
                .when(record && !lost, |d| {
                    d.child(
                        MenuRow::new(
                            "voicebar-record",
                            if recording.on() || recording.starting {
                                "Stop recording"
                            } else {
                                "Record"
                            },
                        )
                        .icon(super::recording::ICON)
                        .text_size(theme::TEXT_BODY)
                        .gap(theme::sp(12.))
                        .text_colour(theme::TEXT)
                        .icon_colour(if recording.on() {
                            theme::DANGER_TEXT
                        } else {
                            theme::TEXT_3
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = false;
                            this.session.update(cx, |s, cx| s.toggle_recording(cx));
                            cx.notify();
                        })),
                    )
                    .child(menu_rule())
                })
                .when(statuses, |d| {
                    d.child(
                        MenuRow::new("voicebar-status", status_label)
                            .icon("mood")
                            .text_size(theme::TEXT_BODY)
                            .gap(theme::sp(12.))
                            .text_colour(theme::TEXT)
                            .icon_colour(theme::TEXT_3)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.menu = false;
                                cx.emit(BarEvent::Status);
                                cx.notify();
                            })),
                    )
                    .child(menu_rule())
                })
                .child(
                    MenuRow::new(
                        "voicebar-disconnect",
                        if in_call || lost {
                            "Disconnect".to_owned()
                        } else {
                            format!("Disconnect from {server}")
                        },
                    )
                    .icon("link_off")
                    .text_size(theme::TEXT_BODY)
                    .gap(theme::sp(12.))
                    .danger(true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = false;
                        this.session.update(cx, |s, cx| {
                            if lost {
                                s.dismiss_ended(&address, cx);
                            } else if in_call {
                                s.leave_voice(cx);
                            } else {
                                s.disconnect(&address, cx);
                            }
                        });
                    })),
                )
        });
        let mut more = Popover::new(
            "voicebar-menu",
            open,
            more,
            cx.listener(|this, _: &(), _, cx| {
                this.menu = false;
                cx.notify();
            })
            .into_dismiss(),
        )
        .placement(Placement::AboveEnd)
        .gap(theme::sp(VOICEBAR_POPOVER_GAP));
        if let Some(menu) = menu {
            more = more.content(menu);
        }
        let share_panel = self.share.clone();
        let more = match share_panel {
            Some(panel) => Popover::new(
                "voicebar-share-panel",
                true,
                more,
                cx.listener(|this, _: &(), _, cx| {
                    this.share = None;
                    cx.notify();
                })
                .into_dismiss(),
            )
            .placement(Placement::AboveEnd)
            .gap(theme::sp(VOICEBAR_POPOVER_GAP))
            .content(panel)
            .into_any_element(),
            None => more.into_any_element(),
        };
        let _ = Phase::Connecting;
        // While this device records: for how long, and a way to stop.
        let strip = recorded.map(|time| {
            div()
                .id("voicebar-recording")
                .debug_selector(|| "voicebar-recording".into())
                .role(gpui::Role::Group)
                .aria_label("Recording this channel")
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::sp(8.))
                .h(theme::sp(40.))
                .pl(theme::sp(14.))
                .pr(theme::sp(8.))
                .bg(super::style::with_alpha(theme::DANGER_TEXT, 0.12))
                .text_size(theme::TEXT_CONTROL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::DANGER_TEXT)
                .child(super::recording::mark(18.))
                .child(div().flex_1().min_w_0().truncate().child("Recording"))
                .child(
                    div()
                        .flex_none()
                        .font_features(theme::tabular_nums())
                        .child(time),
                )
                .child(
                    Button::new("voicebar-recording-stop", "Stop")
                        .small()
                        .title("Stop recording")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.update(cx, |s, cx| s.toggle_recording(cx));
                        })),
                )
        });
        let bar = div()
            .id("voicebar")
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(2.))
            .h(theme::sp(52.))
            .px(theme::sp(8.))
            .border_t_1()
            .border_color(theme::BORDER)
            .bg(theme::SURFACE)
            .role(gpui::Role::Group)
            .aria_label("Voice")
            .child(where_button)
            .child(mic)
            .child(deafen)
            .child(more);
        // Voice is on another device: said here, with the way to bring it.
        let moving = elsewhere.map(|(id, name)| {
            div()
                .id("voicebar-elsewhere")
                .debug_selector(|| "voicebar-elsewhere".into())
                .role(gpui::Role::Group)
                .aria_label("Voice is on your other device")
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::sp(8.))
                .h(theme::sp(40.))
                .pl(theme::sp(14.))
                .pr(theme::sp(8.))
                .border_t_1()
                .border_color(theme::BORDER)
                .bg(theme::RAISED)
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_2)
                .child(Icon::new("devices").size(theme::sp(18.)).color(theme::TEXT_3))
                .child(div().flex_1().min_w_0().truncate().child("On your other device"))
                .child(
                    Button::new("voicebar-take", "Move here")
                        .small()
                        .title(format!(
                            "Move voice in {name} to this device. Your other device leaves, and mute and deafen stay as they are"
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.session.update(cx, |s, cx| {
                                if let Some(address) = s.voice_address() {
                                    s.join_on(&address, id.clone(), cx);
                                }
                            })
                        })),
                )
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .children(whispering.map(|words| whisper::strip("voicebar-whispering", words)))
            .children(whispered.map(|words| whisper::strip("voicebar-whispered", words)))
            .children(strip)
            .children(moving)
            .child(bar)
    }
}

/// How far above the More button the bar's popovers end. 1.0.0 put them
/// 6px above the bar's padding box (`bottom: calc(100% + 6px)`), at 687 in
/// an 800px window; the 36px button's top lands at 700 there.
const VOICEBAR_POPOVER_GAP: f32 = 13.;

/// A dismiss callback from a listener taking `()`.
trait IntoDismiss {
    fn into_dismiss(self) -> impl Fn(&mut Window, &mut App) + 'static;
}

impl<F: Fn(&(), &mut Window, &mut App) + 'static> IntoDismiss for F {
    fn into_dismiss(self) -> impl Fn(&mut Window, &mut App) + 'static {
        move |w, cx| self(&(), w, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures;
    use super::*;

    #[gpui::test]
    fn the_menu_stays_open_outside_a_channel_and_closes_on_leaving(cx: &mut gpui::TestAppContext) {
        let session = cx.update(|cx| fixtures::session("voice-server", cx));
        let bar = cx.update(|cx| cx.new(|cx| VoiceBar::new(session.clone(), cx)));
        let set = |channel: Option<&str>, cx: &mut gpui::TestAppContext| {
            session.update(cx, |s, cx| {
                let view = s.live_mut().unwrap().view.as_mut().unwrap();
                view.voice.channel = channel.map(Into::into);
                cx.notify();
            });
            cx.run_until_parked();
        };
        set(Some("lobby"), cx);
        bar.update(cx, |b, cx| b.open_menu(cx));
        set(Some("lobby"), cx);
        assert!(bar.read_with(cx, |b, _| b.menu));
        // Its items change on leaving.
        set(None, cx);
        assert!(!bar.read_with(cx, |b, _| b.menu));

        // Others talking changes the session too.
        bar.update(cx, |b, cx| b.open_menu(cx));
        set(None, cx);
        assert!(bar.read_with(cx, |b, _| b.menu));

        session.update(cx, |s, cx| s.disconnect("voice.fns.gg", cx));
        cx.run_until_parked();
        assert!(!bar.read_with(cx, |b, _| b.menu));
    }
}
