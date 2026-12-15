use super::ServerList;
use crate::focus::KeyboardButton as _;
use gpui::{Context, Div, div, prelude::*, rgb};
use invid_core::{
    migration::NativeProfile,
    moderation::Board,
    session::Member,
    sounds::{EVENTS, Player, Preferences},
    voice::Voice,
};
use std::sync::Arc;
pub struct Sounds {
    prefs: Preferences,
    packs: Vec<(String, String)>,
    player: Player,
    output: String,
    event: usize,
    failed: bool,
    busy: bool,
    note: Option<&'static str>,
    ready: bool,
    poke: u64,
}
impl Sounds {
    pub fn new(profile: &Arc<NativeProfile>) -> Self {
        Self {
            prefs: profile.sounds(),
            packs: profile.sound_packs(),
            player: Player::start(profile),
            output: profile.audio_prefs().output_id,
            event: 0,
            failed: false,
            busy: false,
            note: None,
            ready: false,
            poke: 0,
        }
    }
    pub fn play(&self, id: &str) {
        self.player.play(&self.prefs, id, false, &self.output);
    }
    pub fn end(&mut self, reason: &str, quiet: bool) {
        if self.ready && !quiet {
            self.play(reason);
        }
        self.ready = false;
        self.poke = 0;
    }
}
impl ServerList {
    pub fn voice_feedback(&mut self, v: &Voice, members: &[Member], board: &Board) {
        let sounds = &mut self.alerts.sounds;
        sounds.output = v.audio.resolve_opt(v.devices.as_deref(), false).to_owned();
        let old = &self.voice;
        let poke = board.pokes.last().map_or(0, |p| p.id);
        let event = if !sounds.ready {
            Some("connected")
        } else if poke > sounds.poke {
            Some("poke")
        } else if v.server_muted && !old.server_muted {
            Some("server_muted")
        } else if v.deafened != old.deafened {
            Some(if v.deafened {
                "sound_muted"
            } else {
                "sound_unmuted"
            })
        } else if v.muted != old.muted {
            Some(if v.muted { "mic_muted" } else { "mic_unmuted" })
        } else if v.channel != old.channel {
            Some(
                if v.notice.as_deref() == Some("You were moved to another channel.") {
                    "moved"
                } else {
                    "channel_switched"
                },
            )
        } else if v
            .share
            .sharers
            .iter()
            .any(|id| !old.share.sharers.contains(id))
        {
            Some("share_started")
        } else if let Some(room) = &v.channel {
            let count = |list: &[Member]| {
                list.iter()
                    .filter(|m| m.id != board.standing.me && m.channel_id.as_ref() == Some(room))
                    .count()
            };
            match count(members).cmp(&count(&self.members)) {
                std::cmp::Ordering::Greater => Some("user_joined"),
                std::cmp::Ordering::Less => Some("user_left"),
                _ => None,
            }
        } else {
            None
        };
        sounds.poke = poke;
        sounds.ready = true;
        if let Some(event) = event
            && !self.alerts.quiet
        {
            sounds.play(event);
        }
    }

    fn import_pack(&mut self, cx: &mut Context<Self>) {
        if self.alerts.sounds.busy {
            return;
        }
        self.alerts.sounds.busy = true;
        self.alerts.sounds.note = None;
        let dialog = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Select sounds named for events".into()),
        });
        let profile = self.profile.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = match dialog.await {
                Ok(Ok(Some(files))) => Some(
                    executor
                        .spawn(async move {
                            let id = profile.import_sounds(files)?;
                            Ok((id, profile.sound_packs()))
                        })
                        .await,
                ),
                Ok(Ok(None)) => None,
                _ => Some(Err("Cannot open the file picker.")),
            };
            let _ = this.update(cx, |v, cx| {
                let s = &mut v.alerts.sounds;
                s.busy = false;
                match result {
                    Some(Ok((id, packs))) => {
                        s.packs = packs;
                        let mut prefs = s.prefs.clone();
                        prefs.sound_pack = id;
                        s.failed = prefs.save(&v.profile).is_err();
                        if !s.failed {
                            s.prefs = prefs;
                            s.note = Some("Imported and selected the protected pack.");
                        }
                    }
                    Some(Err(message)) => s.note = Some(message),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn remove_pack(&mut self, id: String, cx: &mut Context<Self>) {
        let sounds = &mut self.alerts.sounds;
        let mut prefs = sounds.prefs.clone();
        prefs.sound_pack = "tones".into();
        sounds.failed = prefs.save(&self.profile).is_err();
        if sounds.failed {
            cx.notify();
            return;
        }
        sounds.prefs = prefs;
        sounds.busy = true;
        let profile = self.profile.clone();
        let task = cx.background_executor().spawn(async move {
            let result = profile.remove_sound_pack(&id);
            (result, profile.sound_packs())
        });
        cx.spawn(async move |this, cx| {
            let (result, packs) = task.await;
            let _ = this.update(cx, |v, cx| {
                let s = &mut v.alerts.sounds;
                s.busy = false;
                s.packs = packs;
                s.note = Some(
                    result
                        .err()
                        .unwrap_or("Removed the local pack. Original files are unchanged."),
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn sound_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(panel) = self.settings.as_mut() else {
            return;
        };
        let sounds = &mut self.alerts.sounds;
        if sounds.busy {
            return;
        }
        sounds.note = None;
        let confirm = panel.remove_pack.take();
        cx.notify();
        if key == "delete" && sounds.prefs.sound_pack.starts_with("local:") {
            panel.remove_pack = Some(sounds.prefs.sound_pack.clone());
            return;
        }
        if key == "y"
            && let Some(id) = confirm
            && id == sounds.prefs.sound_pack
        {
            self.remove_pack(id, cx);
            return;
        }
        if key == "i" {
            self.import_pack(cx);
            return;
        }
        if let Some(panel) = &self.settings {
            self.alerts.sounds.output = panel.audio.resolve(&panel.devices, false).to_owned();
        }
        let s = &mut self.alerts.sounds;
        let event = EVENTS[s.event].id;
        let mut p = s.prefs.clone();
        match key {
            "p" => {
                let next = s
                    .packs
                    .iter()
                    .position(|(id, _)| id == &p.sound_pack)
                    .map_or(0, |i| (i + 1) % s.packs.len());
                p.sound_pack = s.packs[next].0.clone();
            }
            "up" | "down" => {
                s.event = (s.event + if key == "up" { EVENTS.len() - 1 } else { 1 }) % EVENTS.len();
                cx.notify();
                return;
            }
            "space" => p.toggle(event),
            "enter" => {
                s.player.play(&s.prefs, event, true, &s.output);
                return;
            }
            "left" | "right" => {
                let level = if event == "mention" {
                    &mut p.mention_volume
                } else {
                    &mut p.sound_volume
                };
                *level = (*level + if key == "right" { 0.1 } else { -0.1 }).clamp(0., 1.);
            }
            _ => return,
        }
        s.failed = p.save(&self.profile).is_err();
        if !s.failed {
            s.prefs = p;
        }
        cx.notify();
    }
    pub fn sound_settings(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.alerts.sounds;
        let p = &s.prefs;
        let event = &EVENTS[s.event];
        let pack = s
            .packs
            .iter()
            .find(|(id, _)| id == &p.sound_pack)
            .map_or("Missing pack (tones)", |(_, name)| name.as_str());
        let (label, level) = if event.id == "mention" {
            ("Mention", p.mention_volume)
        } else {
            ("Event", p.sound_volume)
        };
        let button = |key: &'static str, label: String| {
            let name = match key {
                "up" => "Previous sound event".into(),
                "down" => "Next sound event".into(),
                "space" => format!(
                    "{} sound for {}",
                    if p.enabled(event.id) {
                        "Disable"
                    } else {
                        "Enable"
                    },
                    event.label
                ),
                "left" => "Decrease volume".into(),
                "right" => "Increase volume".into(),
                "enter" => format!("Preview {}", event.label),
                _ => label.clone(),
            };
            div()
                .id(key)
                .cursor_pointer()
                .text_color(rgb(0x9bbafa))
                .child(label)
                .keyboard_button()
                .aria_label(name)
                .on_click(cx.listener(move |v, _, _, cx| v.sound_key(key, cx)))
        };
        div().child(div().id("sound-settings").overflow_y_scroll().size_full().flex().flex_col().gap_3().text_sm()
            .child(button("p",format!("Pack · {pack} · P")))
            .child(div().flex().gap_3().child(button("up","↑".into())).child(event.label).child(button("down","↓".into())))
            .child(button("space",format!("{} · Space",if p.enabled(event.id){"Enabled"}else{"Disabled"})))
            .child(div().flex().gap_3().child(button("left","−".into())).child(format!("{label} volume · {:.0}%",level*100.)).child(button("right","+".into())))
            .child(button("enter","Preview · Enter".into()))
            .child(button("i",if s.busy{"Working…"}else{"Import audio files · I"}.into()))
            .when(!s.busy && p.sound_pack.starts_with("local:"), |d| {
                if self.settings.as_ref().and_then(|panel|panel.remove_pack.as_ref()) == Some(&p.sound_pack) {
                    d.child(button("y",format!("Remove {pack}? · Y to confirm"))).child(button("cancel","Cancel".into()))
                }else{
                    d.child(button("delete","Remove local pack · Delete".into()))
                }
            })
            .child(format!("File name · {}.wav or {}.mp3",event.id,event.id))
            .child("Use ↑ ↓ to choose an event and ← → to adjust volume. Mentions have their own volume and switch.")
            .when_some(s.note,|d,n|d.child(n))
            .when(s.failed,|row|row.child("Could not save sound preferences.")))
            .flex_1().min_h_0()
    }
}
