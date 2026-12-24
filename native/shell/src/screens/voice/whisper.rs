//! Whispers as the voice screens show them: who whispers to this person,
//! which list this person whispers to while its key is held, and why a key
//! whispers to nobody. The lists themselves are kept in Settings
//! (`settings/whispers.rs`).
use super::{session::VoiceSession, stage, style};
use crate::{
    theme,
    ui::{Icon, Toast, toast},
};
use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*};
use invid_core::{audio_profile::Activation, session::View};

/// How the mark shows, everywhere.
pub const ICON: &str = "whisper";
/// What the mark beside someone says.
pub const MARK: &str = "Whispering to you";

/// The mark of someone whispering to this person.
pub fn mark(size: f32) -> Icon {
    Icon::new(ICON).size(theme::sp(size)).color(theme::INFO)
}

/// Whether `user` whispers to this person now.
pub fn from(view: &View, user: u64) -> bool {
    view.voice.whisper.from.contains(&user)
}

/// "ana is whispering to you", or None when nobody is.
pub fn heard(view: &View) -> Option<String> {
    let names: Vec<String> = (view.voice.whisper.from.iter())
        .map(|id| stage::name_of(view, *id))
        .collect();
    Some(match names.as_slice() {
        [] => return None,
        [one] => format!("{one} is whispering to you"),
        [one, two] => format!("{one} and {two} are whispering to you"),
        [one, two, three] => format!("{one}, {two} and {three} are whispering to you"),
        [one, two, rest @ ..] => {
            format!(
                "{one}, {two} and {} others are whispering to you",
                rest.len()
            )
        }
    })
}

/// "Whispering to Raid leads", or None while this person whispers to nobody.
pub fn own(session: &VoiceSession, view: &View) -> Option<String> {
    let list = view.voice.whisper.to.as_deref()?;
    Some(match session.hotkeys.whisper_name(list) {
        Some(name) => format!("Whispering to {name}"),
        None => "Whispering".into(),
    })
}

/// The voice bar's line for one of these.
pub fn strip(id: &'static str, words: String) -> AnyElement {
    let words = SharedString::from(words);
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui::Role::Status)
        .aria_label(words.clone())
        .tooltip(crate::ui::tooltip(words.clone()))
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sp(8.))
        .h(theme::sp(40.))
        .px(theme::sp(14.))
        .bg(style::with_alpha(theme::INFO, 0.12))
        .text_size(theme::TEXT_CONTROL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::INFO)
        .child(mark(18.))
        .child(div().flex_1().min_w_0().truncate().child(words))
        .into_any_element()
}

impl VoiceSession {
    /// Tells the core which lists' keys are held.
    pub(super) fn whisper(&self, lists: Vec<String>) {
        #[cfg(test)]
        self.whispers.borrow_mut().push(lists.clone());
        if let Some(remote) = self.live.as_ref().and_then(|l| l.remote.as_ref()) {
            remote.whisper(lists);
        }
    }

    /// The sounds as a whisper starts and ends, and why one didn't start.
    pub(super) fn whisper_told(&mut self, view: &View, old: Option<&View>, cx: &mut Context<Self>) {
        let now = &view.voice.whisper;
        let was = old.is_some_and(|v| v.voice.whisper.to.is_some());
        // As push to talk sounds, for those whose microphone a key opens.
        if now.to.is_some() != was
            && view.voice.audio.activation == Activation::Ptt
            && !self.quiet
            && let Some(sounds) = &self.sounds
        {
            sounds.play(if was { "ptt_off" } else { "ptt_on" });
        }
        if let Some((seq, why)) = &now.refused
            && *seq > self.not_whispered
        {
            self.not_whispered = *seq;
            if let Some(sounds) = &self.sounds
                && !self.quiet
            {
                sounds.cue("error");
            }
            toast::show(Toast::danger("Not whispering", why.clone()), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        fixtures::{self, ANA},
        hotkeys::Job,
    };
    use super::*;
    use invid_core::voice_settings::HotkeyAction;

    #[test]
    fn it_names_everyone_who_whispers() {
        let mut view = fixtures::overlay_view();
        assert_eq!(heard(&view), None);
        for (from, words) in [
            (vec![ANA], "ana is whispering to you"),
            (vec![ANA, 5], "ana and eli are whispering to you"),
            (vec![ANA, 5, 3], "ana, eli and cara are whispering to you"),
            (
                vec![ANA, 5, 3, 4],
                "ana, eli and 2 others are whispering to you",
            ),
        ] {
            view.voice.whisper.from = from;
            assert_eq!(heard(&view).as_deref(), Some(words));
        }
        assert!(self::from(&view, 5) && !self::from(&view, 6));
    }

    #[gpui::test]
    fn the_core_hears_of_every_press_and_release(cx: &mut gpui::TestAppContext) {
        let session = cx.update(|cx| fixtures::session("voice-server", cx));
        let ids = |lists: &[&[&str]]| -> Vec<Vec<String>> {
            (lists.iter())
                .map(|l| l.iter().map(|id| id.to_string()).collect())
                .collect()
        };
        session.update(cx, |s, cx| {
            // The keyboard repeats a held key.
            for pressed in [true, true, false] {
                s.hotkey(Job::whisper("a"), pressed, cx);
            }
            assert_eq!(s.whispers.take(), ids(&[&["a"], &[]]));
            // Two keys: the last pressed counts, then the one still held.
            s.hotkey(Job::whisper("a"), true, cx);
            s.hotkey(Job::whisper("b"), true, cx);
            s.hotkey(Job::whisper("b"), false, cx);
            s.hotkey(Job::whisper("a"), false, cx);
            assert_eq!(s.whispers.take(), ids(&[&["a"], &["a", "b"], &["a"], &[]]));
            // Push to talk isn't one, and doesn't end one.
            s.hotkey(Job::whisper("a"), true, cx);
            s.hotkey(HotkeyAction::PushToTalk, true, cx);
            s.hotkey(HotkeyAction::PushToTalk, false, cx);
            assert_eq!(s.whispers.take(), ids(&[&["a"]]));
            // The window loses the focus: nothing stays held.
            s.window_blurred(cx);
            assert_eq!(s.whispers.take(), ids(&[&[]]));
            // Let go while reconnecting: still told.
            s.hotkey(Job::whisper("a"), true, cx);
            let live = s.live.as_mut().unwrap();
            live.phase = Some(super::super::model::Phase::Reconnecting(Default::default()));
            s.hotkey(Job::whisper("a"), false, cx);
            assert_eq!(s.whispers.take(), ids(&[&["a"], &[]]));
        });
    }

    #[gpui::test]
    fn a_refusal_is_told_once(cx: &mut gpui::TestAppContext) {
        let session = cx.update(|cx| fixtures::session("voice-server", cx));
        session.update(cx, |s, cx| {
            let mut view = fixtures::server_view();
            let told = |s: &mut VoiceSession, view: &View, cx: &mut Context<VoiceSession>| {
                let before = s.not_whispered;
                s.whisper_told(view, None, cx);
                s.not_whispered != before
            };
            assert!(!told(s, &view, cx));
            view.voice.whisper.refused = Some((7, "Unmute to whisper.".into()));
            assert!(told(s, &view, cx));
            assert!(!told(s, &view, cx));
            view.voice.whisper.refused = Some((8, "Unmute to whisper.".into()));
            assert!(told(s, &view, cx));
        });
    }
}
