//! Recording the voice channel: starting and stopping it, saying what became
//! of it, and showing everyone in the channel that someone records.
use super::{model, session::VoiceSession, style};
use crate::{
    theme,
    ui::{Icon, Toast, toast},
};
use gpui::{AnyElement, App, Context, SharedString, Window, div, prelude::*};
use invid_core::{
    recording::{Start, Told, Why, default_folder},
    session::View,
    voice::Command,
};
use std::{path::Path, time::Duration};

/// The server's feature.
const FEATURE: &str = "voice.record";

/// How the mark reads and shows, everywhere.
pub const ICON: &str = "radio_button_checked";
/// A priority speaker's mark.
pub const PRIORITY_ICON: &str = "campaign";

/// Who records `channel`, this person first: by the name shown, None being
/// this person.
pub fn recorders(view: &View, channel: &str) -> Vec<Option<String>> {
    let me = view.board.standing.me;
    let mut found: Vec<Option<String>> = (view.members.iter())
        .filter(|m| m.recording && m.channel_id.as_deref() == Some(channel))
        .map(|m| (m.id != me).then(|| super::stage::name_of(view, m.id)))
        .collect();
    found.sort_by_key(Option::is_some);
    found
}

/// "ben is recording", or None when nobody is.
pub fn notice(recorders: &[Option<String>]) -> Option<String> {
    let name = |at: usize| recorders[at].clone().unwrap_or_else(|| "You".into());
    Some(match recorders {
        [] => return None,
        [None] => "You are recording".into(),
        [Some(one)] => format!("{one} is recording"),
        [_, _] => format!("{} and {} are recording", name(0), name(1)),
        [_, _, _] => format!("{}, {} and {} are recording", name(0), name(1), name(2)),
        all => format!(
            "{}, {} and {} others are recording",
            name(0),
            name(1),
            all.len() - 2
        ),
    })
}

/// How long a recording has run: "0:07", "12:34", "1:02:03".
pub fn elapsed(time: Duration) -> String {
    let s = time.as_secs();
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The line under a channel's head while someone records in it. The server
/// makes sure that everyone there has an app that shows this.
pub fn banner(view: &View, channel: &model::Channel) -> Option<AnyElement> {
    let words = notice(&recorders(view, channel.id))?;
    Some(
        div()
            .id("vrecording")
            .debug_selector(|| "vrecording".into())
            .role(gpui::Role::Status)
            .aria_label(SharedString::from(words.clone()))
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(8.))
            .mt(theme::sp(12.))
            .mx(theme::sp(20.))
            .py(theme::sp(8.))
            .px(theme::sp(12.))
            .border_1()
            .border_color(style::with_alpha(theme::DANGER_TEXT, 0.35))
            .rounded(theme::RADIUS_PANEL)
            .bg(style::with_alpha(theme::DANGER_TEXT, 0.1))
            .text_size(theme::TEXT_CONTROL)
            .line_height(theme::sp(19.5))
            .text_color(theme::TEXT)
            .child(mark(18.))
            .child(div().flex_1().min_w_0().whitespace_normal().child(words))
            .into_any_element(),
    )
}

/// The red mark of someone recording.
pub fn mark(size: f32) -> Icon {
    Icon::new(ICON)
        .size(theme::sp(size))
        .color(theme::DANGER_TEXT)
}

/// The mark of a priority speaker.
pub fn priority_mark(size: f32) -> Icon {
    Icon::new(PRIORITY_ICON)
        .size(theme::sp(size))
        .color(theme::INFO)
}

/// What to say of a recording that ended, or didn't start.
fn told(outcome: Told) -> Toast {
    let (path, why) = match outcome {
        Told::Failed(why) => return Toast::danger("Not recording", why),
        Told::Saved { path, why, .. } => (path, why),
    };
    let name = (path.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let toast = match why {
        Why::Stopped => Toast::done("Recording saved", name),
        Why::File(why) => Toast::danger(
            "Recording stopped",
            format!("{why} What was recorded is in {name}."),
        ),
        _ => Toast::info("Recording saved", format!("{} {name}", why.words())),
    };
    toast.action("Show in folder", move |_: &mut Window, cx: &mut App| {
        show(&path, cx)
    })
}

fn show(path: &Path, cx: &mut App) {
    cx.reveal_path(path)
}

impl VoiceSession {
    /// The Record item, the Stop button and the hotkey.
    pub fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.connected_view() else {
            return;
        };
        let recording = &view.voice.recording;
        if recording.on() || recording.starting {
            self.send(Command::Record(None));
            return;
        }
        let refusal = if !view.community.server.has(FEATURE) {
            Some("This server doesn't have recording.")
        } else if view.voice.channel.is_none() {
            Some("Join a voice channel to record it.")
        } else if !recording.can {
            Some("You can't record in this channel.")
        } else {
            None
        };
        let chosen = self.profile().and_then(|p| p.voice_settings().recordings);
        let folder = chosen.or_else(default_folder);
        let folder = match (refusal, folder) {
            (None, Some(folder)) => folder,
            (why, _) => {
                let why = why.unwrap_or("Choose a folder for recordings in Voice settings.");
                self.recording_told(Told::Failed(why.into()), cx);
                return;
            }
        };
        let (start, mut news) = Start::new(folder);
        self.send(Command::Record(Some(start)));
        // Ends with the recording: the core then drops its sender. The
        // connection may be long gone.
        cx.spawn(async move |this, cx| {
            while let Some(outcome) = news.recv().await {
                if this
                    .update(cx, |this, cx| this.recording_told(outcome, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    fn recording_told(&self, outcome: Told, cx: &mut Context<Self>) {
        if matches!(outcome, Told::Failed(_))
            && let Some(sounds) = &self.sounds
            && !self.quiet
        {
            sounds.cue("error");
        }
        toast::show(told(outcome), cx);
    }

    /// Previews: the message for a recording that didn't start or ended.
    #[cfg(any(test, feature = "preview"))]
    pub fn tell_recording_for_preview(&self, outcome: Told, cx: &mut Context<Self>) {
        self.recording_told(outcome, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::voice::fixtures::{self, ANA, BEN};
    use std::sync::Arc;

    fn mark_recording(view: &mut View, ids: &[u64]) {
        for m in Arc::make_mut(&mut view.members) {
            m.recording = ids.contains(&m.id);
        }
    }

    #[test]
    fn the_notice_names_everyone_who_records_in_that_channel() {
        let mut view = fixtures::overlay_view();
        let said = |view: &View, channel| notice(&recorders(view, channel));
        assert_eq!(said(&view, "lobby"), None);
        // Eli is in another channel.
        mark_recording(&mut view, &[ANA, 5]);
        assert_eq!(said(&view, "lobby").as_deref(), Some("ana is recording"));
        assert_eq!(said(&view, "gaming").as_deref(), Some("eli is recording"));
        // This person comes first.
        mark_recording(&mut view, &[ANA, BEN]);
        assert_eq!(
            said(&view, "lobby").as_deref(),
            Some("You and ana are recording")
        );
        mark_recording(&mut view, &[BEN]);
        assert_eq!(said(&view, "lobby").as_deref(), Some("You are recording"));
        mark_recording(&mut view, &[ANA, BEN, 3, 4]);
        assert_eq!(
            said(&view, "lobby").as_deref(),
            Some("You, ana and 2 others are recording")
        );
    }

    #[test]
    fn elapsed_time_reads_like_a_clock() {
        let at = |s| elapsed(Duration::from_secs(s));
        assert_eq!(
            [at(0), at(7), at(754), at(3_723)],
            ["0:00", "0:07", "12:34", "1:02:03"]
        );
    }

    #[gpui::test]
    fn the_record_item_and_hotkey_start_and_stop(cx: &mut gpui::TestAppContext) {
        use invid_core::voice_settings::HotkeyAction::ToggleRecording;
        let session = cx.update(|cx| fixtures::session("voice-server", cx));
        session.update(cx, |s, cx| {
            let press = |s: &mut VoiceSession, cx: &mut Context<VoiceSession>| {
                s.hotkey(ToggleRecording, true, cx);
                s.hotkey(ToggleRecording, false, cx);
            };
            // Not on this server, then not allowed here: nothing is sent.
            press(s, cx);
            let live = s.live.as_mut().unwrap().view.as_mut().unwrap();
            live.community.server.features.push(FEATURE.into());
            press(s, cx);
            assert!(s.records.borrow().is_empty());
            let live = s.live.as_mut().unwrap().view.as_mut().unwrap();
            live.voice.recording.can = true;
            press(s, cx);
            assert_eq!(*s.records.borrow(), [true]);
            let live = s.live.as_mut().unwrap().view.as_mut().unwrap();
            live.voice.recording.since = Some(std::time::Instant::now());
            press(s, cx);
            assert_eq!(*s.records.borrow(), [true, false]);
        });
    }

    #[gpui::test]
    fn the_priority_key_is_held_and_let_go_when_the_window_loses_focus(
        cx: &mut gpui::TestAppContext,
    ) {
        use invid_core::voice_settings::HotkeyAction::PrioritySpeaker;
        let session = cx.update(|cx| fixtures::session("voice-server", cx));
        session.update(cx, |s, cx| {
            // The keyboard repeats a held key.
            for pressed in [true, true, false] {
                s.hotkey(PrioritySpeaker, pressed, cx);
            }
            assert_eq!(*s.priorities.borrow(), [true, false]);
            s.hotkey(PrioritySpeaker, true, cx);
            s.window_blurred(cx);
            assert_eq!(*s.priorities.borrow(), [true, false, true, false]);
        });
    }
}
