//! Track interaction with the desktop window and local voice activity.
use super::ServerList;
use crate::focus::KeyboardButton as _;
use gpui::{Context, IntoElement, div, prelude::*, rgb};
use invid_core::{
    away::{Preferences, Status},
    voice::Command,
};
use std::time::{Duration, Instant};

pub struct Away {
    pub prefs: Preferences,
    last: Instant,
    reported: Option<Instant>,
    failed: bool,
}
impl Away {
    pub fn new(prefs: Preferences) -> Self {
        Self {
            prefs,
            last: Instant::now(),
            reported: None,
            failed: false,
        }
    }
    pub fn input(&mut self) {
        self.last = Instant::now();
    }
}
impl ServerList {
    pub fn check_away(&mut self, cx: &mut Context<Self>) {
        if !self.connected {
            return;
        }
        if self.voice.talking {
            self.away.input();
            if self
                .away
                .reported
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
            {
                self.away.reported = Some(Instant::now());
                self.say(Command::Activity, cx);
            }
        }
        if let Some(next) = self
            .away
            .prefs
            .change(self.voice.away, self.away.last.elapsed())
        {
            self.say(Command::Away(next, self.away.prefs.mute), cx);
        }
    }
    pub fn watch_away(cx: &mut Context<Self>) {
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                timer.timer(Duration::from_secs(5)).await;
                if this.update(cx, |view, cx| view.check_away(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }
    pub fn toggle_away(&mut self, cx: &mut Context<Self>) {
        let next = if self.voice.away == Status::Here {
            Status::Manual
        } else {
            Status::Here
        };
        self.away.input();
        self.say(Command::Away(next, self.away.prefs.mute), cx);
        self.identity.menu = false;
        cx.notify();
    }
    pub fn away_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = if self.voice.away == Status::Here {
            "Set away"
        } else {
            "Come back"
        };
        div()
            .id("away-state")
            .cursor_pointer()
            .child(label)
            .keyboard_button()
            .aria_label(label)
            .on_click(cx.listener(|v, _, _, cx| v.toggle_away(cx)))
    }
    pub fn change_away(&mut self, mute: bool, cx: &mut Context<Self>) {
        let mut p = self.away.prefs;
        if mute {
            p.mute = !p.mute;
        } else {
            p.minutes = [0, 5, 10, 15, 30, 60]
                .into_iter()
                .find(|&m| m > p.minutes)
                .unwrap_or(0);
        }
        self.away.failed = self.profile.save_away_preferences(p).is_err();
        if !self.away.failed {
            self.away.prefs = p;
        }
        cx.notify();
    }
    pub fn away_settings(&self, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.away.prefs;
        let time = if p.minutes == 0 {
            "Automatic Away off · Enter".into()
        } else {
            format!("Away after {} min · Enter", p.minutes)
        };
        div().flex().flex_col().gap_3().text_sm()
            .child("Server status follows typing, clicks and speaking in Invid. Manual Away stays on until you come back.")
            .child(div().id("away-time").cursor_pointer().text_color(rgb(0x9bbafa)).aria_label(time.clone()).child(time).keyboard_button().on_click(cx.listener(|v,_,_,cx|v.change_away(false,cx))))
            .child(div().id("away-mute").cursor_pointer().text_color(rgb(0x9bbafa)).aria_label("Mute and deafen when away").aria_toggled(if p.mute { gpui::Toggled::True } else { gpui::Toggled::False }).child(if p.mute{"Mute and deafen when away · On · M"}else{"Mute and deafen when away · Off · M"}).keyboard_button().on_click(cx.listener(|v,_,_,cx|v.change_away(true,cx))))
            .child("Mute changes apply next time you go away. Returning restores the microphone and sound settings you had before.")
            .when(self.connected,|d|d.child(self.away_button(cx)))
            .when(self.away.failed,|d|d.child("Could not save Away preferences."))
    }
}
