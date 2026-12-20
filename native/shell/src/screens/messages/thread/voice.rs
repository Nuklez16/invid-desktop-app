//! Voice notes in a conversation, as the website has them (voicePlayer.js,
//! voiceWave.js, the composer's recorder): a play dot, 50 bars to seek in,
//! the time and a speed button; and a recording bar in place of the box
//! with Cancel and Stop and send.
use super::*;
use gpui::{Bounds, MouseDownEvent, MouseMoveEvent};
use invid_core::{
    inbox::VoiceNote,
    sounds::Playback,
    voice_note::{MAX_SECONDS, MIN_SECONDS, Recorder, Recording},
};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    time::Duration,
};

const BARS: usize = 50;
const BAR_MIN: f32 = 3.;
const BAR_RANGE: f32 = 19.;
const SPEEDS: [f32; 3] = [1., 1.5, 2.];

/// The speed notes play at, kept while the app is open (the website keeps
/// it in the browser). f32 bits.
static SPEED: AtomicU32 = AtomicU32::new(0x3f80_0000);

fn speed() -> f32 {
    f32::from_bits(SPEED.load(Relaxed))
}

/// A note in the conversation: its message and its place among the files.
pub(super) type NoteKey = (u64, usize);

/// The note playing or paused; one at a time, as on the website.
pub(super) struct Playing {
    pub key: NoteKey,
    playback: Option<Playback>,
    /// Where to start once fetched, 0 to 1.
    start_at: Option<f32>,
    seeking: bool,
    _tick: Task<()>,
}

/// A recording under way.
pub(super) struct Taking {
    recorder: Recorder,
    /// Ending: Stop and send was pressed, or the limit was reached.
    ending: bool,
    _tick: Task<()>,
}

/// A voice note that did not send, kept to try again.
#[derive(Clone)]
pub(super) struct Unsent {
    note: VoiceNote,
    reply: Option<Message>,
}

#[derive(Default)]
pub(super) struct Notes {
    pub playing: Option<Playing>,
    pub taking: Option<Taking>,
    /// By client id.
    pub unsent: HashMap<String, Unsent>,
    /// Each wave's place on screen, for seeking.
    waves: Rc<RefCell<HashMap<NoteKey, Bounds<Pixels>>>>,
}

/// `formatSeconds`: whole seconds as m:ss.
fn clock(seconds: f64) -> String {
    let total = seconds.max(0.).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// `wave`: the design's placeholder shape for a note without bars, the
/// same for the same note.
fn placeholder(seed: u64, n: usize) -> Vec<f32> {
    let mut x = (seed.wrapping_mul(7919)) % 233_280;
    if x == 0 {
        x = 1;
    }
    (0..n)
        .map(|i| {
            x = (x * 9301 + 49297) % 233_280;
            let r = x as f64 / 233_280.;
            let env = 0.45 + 0.55 * (std::f64::consts::PI * (i as f64 + 0.5) / n as f64).sin();
            ((0.25 + r * 0.9) * env).clamp(0.08, 1.) as f32
        })
        .collect()
}

/// `resample`: n buckets, each the loudest it covers.
fn resample(peaks: &[u8], n: usize) -> Vec<u8> {
    let l = peaks.len();
    if l == 0 {
        return Vec::new();
    }
    (0..n)
        .map(|i| {
            let start = (i * l / n).min(l - 1);
            let end = ((i + 1) * l).div_ceil(n).max(start + 1).min(l);
            peaks[start..end]
                .iter()
                .copied()
                .max()
                .unwrap_or(0)
                .min(100)
        })
        .collect()
}

/// `barHeights`: 3 to 22 px each.
pub(super) fn bar_heights(media: &Media, n: usize) -> Vec<f32> {
    if (1..=64).contains(&media.waveform.len()) {
        return resample(&media.waveform, n)
            .into_iter()
            .map(|v| (BAR_MIN + (v as f32 / 100.).max(0.08) * BAR_RANGE).round())
            .collect();
    }
    placeholder(media.attachment_id.unwrap_or(1), n)
        .into_iter()
        .map(|h| (BAR_MIN + h * BAR_RANGE).round())
        .collect()
}

fn speed_label(rate: f32) -> &'static str {
    if rate >= 2. {
        "2×"
    } else if rate >= 1.5 {
        "1.5×"
    } else {
        "1×"
    }
}

impl ThreadView {
    fn output(&self, cx: &App) -> Option<(Arc<invid_core::migration::NativeProfile>, u64)> {
        let m = self.messenger.read(cx);
        Some((m.backend.as_ref()?.profile.clone(), m.me.id))
    }

    /// The note at `key`, if the conversation still has it.
    fn note_media(&self, key: NoteKey) -> Option<Media> {
        self.entries
            .iter()
            .find(|e| !e.sending && e.message.id == key.0)
            .and_then(|e| e.message.media.get(key.1))
            .filter(|m| m.kind == MediaKind::Audio)
            .cloned()
    }

    /// Play or pause a note; another one playing stops.
    pub(super) fn toggle_note(&mut self, key: NoteKey, at: Option<f32>, cx: &mut Context<Self>) {
        if let Some(p) = self.notes.playing.as_mut().filter(|p| p.key == key) {
            match (&p.playback, at) {
                (Some(playback), Some(at)) => {
                    let (_, total) = playback.times();
                    playback.seek(total * at as f64);
                }
                (Some(playback), None) => playback.set_playing(!playback.playing()),
                // Still fetching: pressing again stops it.
                (None, None) => self.notes.playing = None,
                (None, Some(at)) => p.start_at = Some(at),
            }
            cx.notify();
            return;
        }
        let Some(media) = self.note_media(key) else {
            return;
        };
        let (Some((profile, me)), Some(inbox)) =
            (self.output(cx), self.messenger.read(cx).inbox().cloned())
        else {
            return;
        };
        let job = inbox.fetch_voice_note(me, self.id.clone(), media);
        let tick = cx.spawn(async move |this, cx| {
            let fetched = job.await;
            let output = profile.audio_prefs().output_id;
            let ok = this.update(cx, |t, cx| {
                let Some(p) = t.notes.playing.as_mut().filter(|p| p.key == key) else {
                    return false;
                };
                match fetched {
                    Ok(bytes) => {
                        let playback = Playback::start(bytes, output, 1.);
                        playback.set_rate(speed());
                        p.playback = Some(playback);
                        cx.notify();
                        true
                    }
                    Err(e) => {
                        t.notes.playing = None;
                        fail("Couldn't play the voice message", e, cx);
                        cx.notify();
                        false
                    }
                }
            });
            if !matches!(ok, Ok(true)) {
                return;
            }
            // Redraws the bars and time while it plays; the end returns it
            // to rest, as on the website.
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let alive = this.update(cx, |t, cx| {
                    let Some(p) = t.notes.playing.as_mut().filter(|p| p.key == key) else {
                        return false;
                    };
                    let Some(playback) = p.playback.as_ref() else {
                        return false;
                    };
                    if playback.failed() {
                        t.notes.playing = None;
                        toast::show(
                            crate::ui::Toast::danger(
                                "Couldn't play the voice message",
                                "This sound can't be played here.",
                            ),
                            cx,
                        );
                        cx.notify();
                        return false;
                    }
                    let (at, total) = playback.times();
                    if let Some(start) = p.start_at.take().filter(|_| total > 0.) {
                        playback.seek(total * start as f64);
                    }
                    if !playback.playing() && total > 0. && at >= total && !p.seeking {
                        t.notes.playing = None;
                        cx.notify();
                        return false;
                    }
                    if playback.playing() {
                        cx.notify();
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        self.notes.playing = Some(Playing {
            key,
            playback: None,
            start_at: at,
            seeking: false,
            _tick: tick,
        });
        cx.notify();
    }

    fn cycle_speed(&mut self, cx: &mut Context<Self>) {
        let now = speed();
        let next = SPEEDS
            .iter()
            .position(|s| (*s - now).abs() < 0.01)
            .map_or(1., |i| SPEEDS[(i + 1) % SPEEDS.len()]);
        SPEED.store(next.to_bits(), Relaxed);
        if let Some(playback) = self
            .notes
            .playing
            .as_ref()
            .and_then(|p| p.playback.as_ref())
        {
            playback.set_rate(next);
        }
        cx.notify();
    }

    fn seek_to(&mut self, key: NoteKey, x: Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.notes.waves.borrow().get(&key).copied() else {
            return;
        };
        let width = f32::from(bounds.size.width).max(1.);
        let at = ((f32::from(x - bounds.origin.x)) / width).clamp(0., 1.);
        self.toggle_note(key, Some(at), cx);
    }

    /// `.dm-voice`: one note in a message. `state` is the website's: a note
    /// sending, one that did not send (with its client id), or a sent one.
    pub(super) fn voice_note(
        &mut self,
        key: NoteKey,
        media: &Media,
        sending: Option<(bool, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let element = key.0.wrapping_mul(16).wrapping_add(key.1 as u64) as usize;
        let active = self
            .notes
            .playing
            .as_ref()
            .filter(|p| p.key == key && sending.is_none());
        let playback = active.and_then(|p| p.playback.as_ref());
        let loading = active.is_some() && playback.is_none();
        let playing = playback.is_some_and(|p| p.playing()) || loading;
        let (at, total) = playback.map_or((0., 0.), |p| p.times());
        let duration = media
            .duration_ms
            .map(|ms| ms as f64 / 1000.)
            .filter(|_| total <= 0.)
            .unwrap_or(total);
        let played = if active.is_some() && total > 0. {
            ((at / total).clamp(0., 1.) * BARS as f64).round() as usize
        } else {
            0
        };
        let failed = sending.as_ref().is_some_and(|(failed, _)| *failed);
        let time = match &sending {
            Some((true, _)) => "Not sent · Retry".to_owned(),
            Some((false, _)) => "Sending…".to_owned(),
            None if active.is_some() => clock(at),
            None if duration > 0. => clock(duration),
            None => "--:--".to_owned(),
        };
        let (glyph, label) = match (&sending, playing) {
            (Some((false, _)), _) => ("arrow_upward", "Sending voice message"),
            (Some((true, _)), _) => ("refresh", "Retry sending voice message"),
            (None, true) => ("pause", "Pause voice message"),
            (None, false) => ("play_arrow", "Play voice message"),
        };
        let dim = loading || sending.is_some();
        let waves = self.notes.waves.clone();
        let toggle = div()
            .id(("voice-toggle", element))
            .keyboard()
            .role(gpui::Role::Button)
            .aria_label(label)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(sp(32.))
            .rounded_full()
            .bg(theme::MUTED_FILL)
            .when(!matches!(sending, Some((false, _))), |d| {
                d.cursor_pointer()
                    .hover(|s| s.border_1().border_color(theme::CONTROL_HOVER))
            })
            .child(Icon::new(glyph).size(sp(20.)).color(theme::TEXT));
        let toggle = match sending.clone() {
            Some((true, client)) => toggle
                .on_click(cx.listener(move |t, _, window, cx| t.retry_note(&client, window, cx))),
            Some((false, _)) => toggle,
            None => toggle.on_click(cx.listener(move |t, _, _, cx| t.toggle_note(key, None, cx))),
        };
        let bars = bar_heights(media, BARS);
        let wave = div()
            .id(("voice-wave", element))
            .role(gpui::Role::Slider)
            .aria_label("Seek within voice message")
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .gap(sp(2.))
            .w(sp(198.))
            .h(sp(24.))
            .when(sending.is_none(), |d| d.cursor_pointer())
            .children(bars.into_iter().enumerate().map(|(n, h)| {
                let on = n < played;
                div()
                    .flex_none()
                    .w(sp(2.))
                    .h(sp(h))
                    .rounded(sp(1.))
                    .bg(if on { theme::ACCENT } else { theme::TEXT_3 })
                    .when(dim && !on, |d| d.opacity(0.5))
            }))
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        waves.borrow_mut().insert(key, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        let wave = if sending.is_none() {
            wave.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    t.seek_to(key, e.position.x, cx);
                    if let Some(p) = t.notes.playing.as_mut().filter(|p| p.key == key) {
                        p.seeking = true;
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |t, e: &MouseMoveEvent, _, cx| {
                let dragging = t
                    .notes
                    .playing
                    .as_ref()
                    .is_some_and(|p| p.key == key && p.seeking);
                if dragging && e.pressed_button == Some(MouseButton::Left) {
                    t.seek_to(key, e.position.x, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |t, _, _, cx| {
                    if let Some(p) = t.notes.playing.as_mut().filter(|p| p.key == key) {
                        p.seeking = false;
                        cx.notify();
                    }
                }),
            )
        } else {
            wave
        };
        let speed_button = active.is_some().then(|| {
            div()
                .id(("voice-speed", element))
                .keyboard()
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!(
                    "Playback speed {}",
                    speed_label(speed())
                )))
                .flex_none()
                .flex()
                .items_center()
                .h(theme::CONTROL_SM)
                .px(sp(6.))
                .rounded(theme::RADIUS_CONTROL)
                .text_size(theme::TEXT_META)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::TEXT_2)
                .cursor_pointer()
                .hover(|s| s.bg(theme::MUTED_FILL))
                .child(speed_label(speed()))
                .on_click(cx.listener(|t, _, _, cx| t.cycle_speed(cx)))
        });
        div()
            .flex()
            .items_center()
            .gap(sp(10.))
            .h(sp(32.))
            .max_w_full()
            .child(toggle)
            .child(wave)
            .child(
                div()
                    .flex_none()
                    .min_w(sp(28.))
                    .whitespace_nowrap()
                    .text_size(theme::TEXT_META)
                    .text_color(if failed {
                        theme::DANGER_TEXT
                    } else {
                        theme::TEXT_3
                    })
                    .child(time),
            )
            .children(speed_button)
            .into_any_element()
    }

    /// The microphone button: start a recording from the saved microphone.
    pub(super) fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notes.taking.is_some() {
            return;
        }
        let Some((profile, _)) = self.output(cx) else {
            return;
        };
        let recorder = match Recorder::start(profile.audio_prefs().input_id) {
            Ok(r) => r,
            Err(e) => {
                toast::show(
                    crate::ui::Toast::danger(
                        "Recording unavailable",
                        match e {
                            invid_core::voice_note::RecordError::NoDevice => {
                                "No microphone was found. Connect one, or choose it in Settings."
                            }
                            invid_core::voice_note::RecordError::Failed => {
                                "The microphone couldn't be opened."
                            }
                        },
                    ),
                    cx,
                );
                return;
            }
        };
        self.messenger.read(cx).stop_typing();
        let tick = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let alive = this.update_in(cx, |t, window, cx| {
                    let Some(taking) = t.notes.taking.as_ref() else {
                        return false;
                    };
                    if taking.recorder.failed() {
                        t.notes.taking = None;
                        toast::show(
                            crate::ui::Toast::danger(
                                "Recording failed",
                                "Your microphone stopped before the recording finished.",
                            ),
                            cx,
                        );
                        cx.notify();
                        return false;
                    }
                    // The website stops and sends at two minutes.
                    if taking.recorder.at_limit() && !taking.ending {
                        t.finish_recording(window, cx);
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        self.notes.taking = Some(Taking {
            recorder,
            ending: false,
            _tick: tick,
        });
        cx.notify();
    }

    pub(super) fn cancel_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notes.taking = None;
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    /// Stop and send: encoded away from the window, then sent as a message
    /// of its own, replying to what the box was replying to.
    pub(super) fn finish_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(taking) = self.notes.taking.as_mut().filter(|t| !t.ending) else {
            return;
        };
        taking.ending = true;
        let Some(taking) = self.notes.taking.take() else {
            return;
        };
        let recorder = taking.recorder;
        let encoding = cx
            .background_executor()
            .spawn(async move { recorder.finish() });
        cx.spawn_in(window, async move |this, cx| {
            let recording: Option<Recording> = encoding.await;
            let _ = this.update_in(cx, |t, window, cx| match recording {
                Some(r) if r.seconds >= MIN_SECONDS => {
                    let reply = t.banner.take().filter(|b| !b.edit).map(|b| b.message);
                    let note = VoiceNote {
                        ogg: r.ogg,
                        seconds: r.seconds.min(MAX_SECONDS),
                        waveform: r.waveform,
                    };
                    t.send_note(note, reply, None, window, cx);
                }
                Some(_) => toast::show(
                    crate::ui::Toast::info("Recording too short", "Record for at least a second."),
                    cx,
                ),
                None => toast::show(
                    crate::ui::Toast::danger(
                        "Recording failed",
                        "Your microphone stopped before the recording finished.",
                    ),
                    cx,
                ),
            });
        })
        .detach();
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    fn retry_note(&mut self, client: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(unsent) = self.notes.unsent.remove(client) else {
            return;
        };
        self.send_note(
            unsent.note,
            unsent.reply,
            Some(client.to_owned()),
            window,
            cx,
        );
    }

    /// Shows the note as sending at the end of the conversation and sends
    /// it; one that fails stays, to try again.
    fn send_note(
        &mut self,
        note: VoiceNote,
        reply: Option<Message>,
        retry: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
            return;
        };
        let me = self.messenger.read(cx).me.clone();
        let client = retry.clone().unwrap_or_else(client_msg_id);
        if retry.is_none() {
            let message = Message {
                id: u64::MAX,
                text: String::new(),
                deleted: false,
                edited_at: None,
                media: vec![Media {
                    path: None,
                    attachment_id: None,
                    kind: MediaKind::Audio,
                    url: None,
                    duration_ms: Some((note.seconds * 1000.) as u32),
                    waveform: note.waveform.clone(),
                }],
                sender_id: Some(me.id),
                sender: Some(me.username.clone()),
                sender_avatar: None,
                created_at: chrono_now(),
                system: false,
                client_msg_id: Some(client.clone()),
                reactions: Vec::new(),
                reply_to: reply.as_ref().map(|r| Reply {
                    id: r.id,
                    sender: r.sender.clone(),
                    preview: r.text.clone(),
                    deleted: r.deleted,
                }),
                pending_attachments: 0,
            };
            self.entries.push(Entry {
                message,
                sending: true,
            });
            self.list.set_follow_mode(gpui::FollowMode::Tail);
        }
        self.relayout(cx);
        let job = inbox.send_voice_note(
            me.id,
            self.id.clone(),
            note.clone(),
            reply.as_ref().map(|r| r.id),
            client.clone(),
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |t, _, cx| {
                match result {
                    Ok(mut saved) => {
                        saved.client_msg_id = Some(client.clone());
                        let landed = t.entries.iter().any(|e| {
                            !e.sending && e.message.client_msg_id.as_deref() == Some(&client)
                        });
                        if landed {
                            t.entries.retain(|e| {
                                !(e.sending && e.message.client_msg_id.as_deref() == Some(&client))
                            });
                        } else if let Some(e) = t.entries.iter_mut().find(|e| {
                            e.sending && e.message.client_msg_id.as_deref() == Some(&client)
                        }) {
                            t.newest = t.newest.max(saved.id);
                            *e = Entry {
                                message: saved,
                                sending: false,
                            };
                        }
                        t.unread_from = None;
                        t.messenger.update(cx, |m, cx| m.changed(cx));
                    }
                    Err(e) => {
                        fail("Voice message not sent", e, cx);
                        t.notes
                            .unsent
                            .insert(client.clone(), Unsent { note, reply });
                    }
                }
                t.relayout(cx);
            });
        })
        .detach();
    }

    /// `.inbox-composer-recording`: in place of the box while recording.
    pub(super) fn recording_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let taking = self.notes.taking.as_ref()?;
        let still = cx.reduce_motion();
        let level = taking.recorder.level().clamp(0., 1.);
        let dot = div()
            .flex_none()
            .size(sp(10.))
            .rounded_full()
            .bg(theme::ACCENT);
        let dot = if still {
            dot.into_any_element()
        } else {
            dot.with_animation(
                "recording-dot",
                gpui::Animation::new(Duration::from_secs(1))
                    .repeat()
                    .with_max_fps(30.),
                |dot, progress| {
                    let rise = 1. - (2. * progress - 1.).abs();
                    dot.opacity(1. - 0.6 * rise)
                },
            )
            .into_any_element()
        };
        Some(
            div()
                .id("recording-bar")
                .role(gpui::Role::Group)
                .aria_label("Recording a voice message")
                .flex()
                .items_center()
                .gap(sp(12.))
                .p(sp(12.))
                .child(dot)
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::TEXT_CONTROL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::TEXT)
                        .child(format!("Recording {}", clock(taking.recorder.elapsed()))),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child("Max 2:00"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(sp(24.))
                        .h(sp(4.))
                        .overflow_hidden()
                        .rounded_full()
                        .bg(theme::MUTED_FILL)
                        .child(div().h_full().w(relative(level)).bg(theme::ACCENT)),
                )
                .child(
                    Button::new("recording-cancel", "Cancel")
                        .small()
                        .on_click(cx.listener(|t, _, window, cx| t.cancel_recording(window, cx))),
                )
                .child(
                    Button::new("recording-stop", "Stop and send")
                        .small()
                        .primary()
                        .icon_filled("stop")
                        .disabled(taking.ending)
                        .on_click(cx.listener(|t, _, window, cx| t.finish_recording(window, cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(waveform: Vec<u8>, id: Option<u64>) -> Media {
        Media {
            path: None,
            attachment_id: id,
            kind: MediaKind::Audio,
            url: None,
            duration_ms: None,
            waveform,
        }
    }

    #[test]
    fn bars_match_the_website() {
        // voiceWave.test.js
        assert_eq!(
            bar_heights(&audio(vec![0, 50, 100], None), 3),
            [5., 13., 22.]
        );
        assert_eq!(
            bar_heights(&audio(vec![0, 50, 100, 25], None), 4),
            [5., 13., 22., 8.]
        );
        assert_eq!(
            bar_heights(&audio(vec![], Some(11)), 5),
            [9., 22., 13., 12., 13.]
        );
        assert_eq!(bar_heights(&audio(vec![7; 64], Some(3)), BARS).len(), BARS);
    }

    #[test]
    fn clock_reads_like_the_website() {
        assert_eq!(clock(0.), "0:00");
        assert_eq!(clock(20.9), "0:20");
        assert_eq!(clock(120.), "2:00");
    }
}
