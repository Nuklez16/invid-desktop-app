//! Voice notes in a conversation, as the website has them (voicePlayer.js,
//! voiceWave.js, the composer's recorder): a play dot, 50 bars to seek in,
//! the time and a speed button; and a recording bar in place of the box
//! with Cancel and Stop and send.
use super::*;
use crate::ui::voice_note::{self as shared, BARS, Seek, speed};
use invid_core::{
    inbox::VoiceNote,
    sounds::Playback,
    voice_note::{MAX_SECONDS, MIN_SECONDS, Recorder, Recording},
};
use std::time::Duration;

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
}

/// `barHeights` for a note's media.
pub(super) fn bar_heights(media: &Media, n: usize) -> Vec<f32> {
    shared::bar_heights(&media.waveform, media.attachment_id.unwrap_or(1), n)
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
        let next = shared::next_speed();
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

    fn seek(&mut self, key: NoteKey, how: Seek, at: f32, cx: &mut Context<Self>) {
        let active = self.notes.playing.as_ref().filter(|p| p.key == key);
        match how {
            Seek::Down => {
                self.toggle_note(key, Some(at), cx);
                if let Some(p) = self.notes.playing.as_mut().filter(|p| p.key == key) {
                    p.seeking = true;
                }
            }
            Seek::Move if active.is_some_and(|p| p.seeking) => self.toggle_note(key, Some(at), cx),
            Seek::Move => {}
            Seek::Up => {
                if let Some(p) = self.notes.playing.as_mut().filter(|p| p.key == key) {
                    p.seeking = false;
                    cx.notify();
                }
            }
        }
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
        let (at, total) = playback.map_or((0., 0.), |p| p.times());
        let note = shared::Note {
            element,
            bars: bar_heights(media, BARS),
            active: active.is_some(),
            playing: playback.is_some_and(|p| p.playing()),
            loading: active.is_some() && playback.is_none(),
            at,
            total,
            duration: media.duration_ms.map(|ms| ms as f64 / 1000.),
            sending: sending.as_ref().map(|(failed, _)| *failed),
        };
        let this = cx.entity().downgrade();
        let toggle: shared::Click = match sending {
            Some((true, client)) => {
                Box::new(cx.listener(move |t, _, window, cx| t.retry_note(&client, window, cx)))
            }
            _ => Box::new(cx.listener(move |t, _, _, cx| t.toggle_note(key, None, cx))),
        };
        shared::note(
            note,
            shared::Handlers {
                toggle: Some(toggle),
                seek: Some(Rc::new(move |how, at, _, cx| {
                    let _ = this.update(cx, |t, cx| t.seek(key, how, at, cx));
                })),
                speed: Some(Box::new(cx.listener(|t, _, _, cx| t.cycle_speed(cx)))),
            },
        )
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
        Some(shared::recording_bar(
            taking.recorder.elapsed(),
            taking.recorder.level(),
            taking.ending,
            cx.reduce_motion(),
            cx.listener(|t, _, window, cx| t.cancel_recording(window, cx)),
            cx.listener(|t, _, window, cx| t.finish_recording(window, cx)),
        ))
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
}
