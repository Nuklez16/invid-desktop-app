//! The voice tabs of Settings (`VoiceSettings.tsx`, `DeveloperStats.tsx`):
//! Voice audio (with Troubleshooting and the developer figures), Voice
//! sounds, Hotkeys, Overlay, Away, Notifications and Security. The Settings dialog's
//! frame draws the tab list; each tab here is an id, a label, an icon and a
//! function that draws its panel ([`tabs`]).
//!
//! The tabs read and save through a [`Store`]: the signed-in profile's
//! sealed and protected files, or for previews, plain values the preview
//! supplies ([`VoicePrefs::with_store`]). A store holds settings only; it
//! carries no keys and signs nobody in.
use super::{hotkeys, model, session::VoiceSession, style};
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{
        Button, IconButton, Segmented, Select, Slider, Switch, TextField, Toast,
        confirm::{Confirm, ConfirmDialog},
        text_field::{FieldChrome, FieldEvent},
        toast,
    },
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FontWeight, IntoElement, KeyDownEvent, Render,
    SharedString, Subscription, Window, div, prelude::*,
};
use invid_core::{
    audio_profile::{Activation, AudioPrefs},
    away,
    community::Request,
    migration::NativeProfile,
    moderation::{Keep, MAX_LINES},
    sounds,
    voice::Command,
    voice_settings::{
        Hotkey, HotkeyAction, NotifyLevel, Overlay, OverlayCorner, OverlaySize, ServerNotify,
        VoiceSettings,
    },
};
use std::{io, path::Path, rc::Rc, sync::Arc};

mod whispers;

/// Lock keys as the Hotkeys tab would show them on Windows, for previews
/// and tests on other systems: the locks named here are on.
#[cfg(any(test, feature = "preview"))]
#[derive(Default)]
pub struct LocksForTest {
    pub on: Vec<&'static str>,
}

#[cfg(any(test, feature = "preview"))]
impl gpui::Global for LocksForTest {}

/// Whether bound lock keys are kept from their lock system-wide (Windows'
/// hooks), so the Hotkeys tab offers to keep it and says how to switch it.
fn locks_kept_from_system(cx: &App) -> bool {
    #[cfg(any(test, feature = "preview"))]
    if cx.has_global::<LocksForTest>() {
        return true;
    }
    let _ = cx;
    cfg!(windows)
}

/// Whether a lock key's lock ("CapsLock": capitals) is on now.
fn lock_is_on(key: &str, cx: &App) -> bool {
    #[cfg(any(test, feature = "preview"))]
    if let Some(test) = cx.try_global::<LocksForTest>() {
        return test.on.contains(&key);
    }
    let _ = cx;
    hotkeys::lock_virtual_key(key).is_some_and(invid_taskbar::hotkeys::lock_on)
}

/// Draws a tab's panel.
pub type Panel = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// One tab: its id, label and icon as 1.0.0 named them.
pub struct Tab {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    pub panel: Panel,
}

pub const TABS: [(&str, &str, &str); 7] = [
    ("audio", "Voice audio", "mic"),
    ("sounds", "Voice sounds", "music_note"),
    ("hotkeys", "Hotkeys", "keyboard"),
    ("overlay", "Overlay", "sports_esports"),
    ("away", "Away", "schedule"),
    ("notifications", "Notifications", "notifications"),
    ("security", "Security", "lock"),
];

/// Where the voice tabs read and save the settings kept on this computer.
pub trait Store {
    /// The audio settings while no server is connected.
    fn audio(&self) -> AudioPrefs;
    fn save_audio(&self, audio: &AudioPrefs);
    fn sounds(&self) -> sounds::Preferences;
    fn save_sounds(&self, prefs: &sounds::Preferences);
    /// Every pack by id and name: the built-in ones, then added ones.
    fn sound_packs(&self) -> Vec<(String, String)>;
    /// Adds the pack in a folder (its `pack.ini`, TeamSpeak's
    /// `settings.ini`, or files named after the events).
    fn import_pack(&self, folder: &Path) -> Result<sounds::Imported, String>;
    fn remove_pack(&self, id: &str) -> Result<(), &'static str>;
    /// An added pack's name, version and author, from its pack file.
    fn pack_info(&self, _id: &str) -> Option<sounds::PackInfo> {
        None
    }
    fn voice(&self) -> VoiceSettings;
    /// Reads, changes and saves them in one step, since more than one
    /// Connection may write them.
    fn change_voice(&self, change: &mut dyn FnMut(&mut VoiceSettings));
    fn away(&self) -> away::Preferences;
    fn save_away(&self, prefs: away::Preferences);
    /// A server's notification settings (changes go through its session).
    fn notify(&self, server: &str) -> ServerNotify;
    /// How long the Server log is kept on this computer.
    fn log_keep(&self) -> Keep {
        Keep::default()
    }
    /// Saves the choice. The answer comes once the lines it no longer keeps
    /// are deleted.
    fn set_log_keep(&self, _: Keep) -> io::Result<LogDeleted> {
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}

pub type LogDeleted = std::pin::Pin<Box<dyn Future<Output = Result<(), io::ErrorKind>>>>;

/// The signed-in profile.
struct ProfileStore(Arc<NativeProfile>);

impl Store for ProfileStore {
    fn audio(&self) -> AudioPrefs {
        self.0.audio_prefs()
    }
    fn save_audio(&self, audio: &AudioPrefs) {
        let _ = self.0.save_audio_prefs(audio);
    }
    fn sounds(&self) -> sounds::Preferences {
        self.0.sounds()
    }
    fn save_sounds(&self, prefs: &sounds::Preferences) {
        let _ = prefs.save(&self.0);
    }
    fn sound_packs(&self) -> Vec<(String, String)> {
        self.0.sound_packs()
    }
    fn import_pack(&self, folder: &Path) -> Result<sounds::Imported, String> {
        self.0.import_sound_folder(folder)
    }
    fn remove_pack(&self, id: &str) -> Result<(), &'static str> {
        self.0.remove_sound_pack(id)
    }
    fn pack_info(&self, id: &str) -> Option<sounds::PackInfo> {
        self.0.sound_pack_info(id)
    }
    fn voice(&self) -> VoiceSettings {
        self.0.voice_settings()
    }
    fn change_voice(&self, change: &mut dyn FnMut(&mut VoiceSettings)) {
        let _ = self.0.change_voice_settings(change);
    }
    fn away(&self) -> away::Preferences {
        self.0.away_preferences()
    }
    fn save_away(&self, prefs: away::Preferences) {
        let _ = self.0.save_away_preferences(prefs);
    }
    fn notify(&self, server: &str) -> ServerNotify {
        self.0.server_notify(server)
    }
    fn log_keep(&self) -> Keep {
        self.0.server_log_keep()
    }
    fn set_log_keep(&self, keep: Keep) -> io::Result<LogDeleted> {
        Ok(Box::pin(self.0.set_server_log_keep(keep)?))
    }
}

/// The voice tabs for the Settings dialog, drawn by one view.
pub fn tabs(session: Entity<VoiceSession>, cx: &mut App) -> Vec<Tab> {
    tabs_of(cx.new(|cx| VoicePrefs::new(session, cx)))
}

/// The tabs drawn by `view` (previews keep the view to arrange it).
pub fn tabs_of(view: Entity<VoicePrefs>) -> Vec<Tab> {
    TABS.iter()
        .map(|&(id, label, icon)| {
            let view = view.clone();
            Tab {
                id,
                label,
                icon,
                panel: Rc::new(move |_, cx| {
                    view.update(cx, |v, cx| {
                        if v.tab != id {
                            v.tab = id;
                            v.capturing = None;
                            cx.notify();
                        }
                    });
                    view.clone().into_any_element()
                }),
            }
        })
        .collect()
}

/// 1.0.0's `BUILT_IN_PACKS` names, where the native list differs.
fn pack_name(id: &str, name: &str) -> String {
    match id {
        "off" => "No sounds".into(),
        _ => name.into(),
    }
}

/// `.voice-form__hint` paragraphs under a tab's groups.
fn paragraphs(items: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(24.))
        .children(items)
        .into_any_element()
}

/// `.vmodes`: radio cards, one chosen.
fn modes(
    id: &'static str,
    label: impl Into<SharedString>,
    items: Vec<(&'static str, &'static str, bool, crate::ui::Handler)>,
) -> AnyElement {
    let mut cards = div()
        .id(id)
        .role(gpui::Role::RadioGroup)
        .aria_label(label.into())
        .flex()
        .flex_col()
        .gap(theme::sp(6.));
    for (i, (label, about, on, pick)) in items.into_iter().enumerate() {
        cards = cards.child(
            div()
                .id((id, i))
                .keyboard()
                .role(gpui::Role::RadioButton)
                .aria_toggled(gpui::Toggled::from(on))
                .aria_label(label)
                .flex()
                .items_start()
                .gap(theme::sp(10.))
                .py(theme::sp(10.))
                .px(theme::sp(12.))
                .rounded(theme::RADIUS_CONTROL)
                .border_1()
                .border_color(if on {
                    theme::ACCENT_LINE
                } else {
                    theme::BORDER
                })
                .when(on, |d| d.bg(theme::ACCENT_TINT))
                .cursor_pointer()
                .on_click(move |_, w, cx| pick(w, cx))
                .child(
                    div()
                        .mt(theme::sp(3.5))
                        .child(super::channel_form::radio(on)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(theme::TEXT_BODY)
                                .line_height(theme::sp(21.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::TEXT)
                                .child(label),
                        )
                        .child(small(about)),
                ),
        );
    }
    cards.into_any_element()
}

/// `.vsettings__row`: text taking the free width, then controls.
fn settings_row(
    text: impl IntoElement,
    controls: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(theme::sp(10.))
        .child(row_text(div().child(text)))
        .children(controls)
        .into_any_element()
}

/// Whose keys are being recorded in the Hotkeys tab.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Capturing {
    /// A row of the list, among all of the settings' hotkeys.
    Row(usize),
    /// A whisper list, by id.
    Whisper(String),
}

/// What a confirmation runs.
#[derive(Clone)]
enum Ask {
    RemoveDevice(String),
    ResetKeys(String),
    /// Removes a whisper list, by server and id.
    RemoveWhispers(String, String),
    /// Stops saving the Server log, which deletes what was saved.
    StopKeepingLog,
}

/// `.vsettings__group`: a legend, then its rows 12px apart.
/// `.vsettings__group > legend`: 12px bold capitals, 0.06em apart.
pub fn legend(text: impl Into<SharedString>) -> impl IntoElement {
    crate::ui::Spaced::new(text)
        .uppercase()
        .weight(FontWeight::BOLD)
        .size(theme::sp(12.))
        .line_height(theme::sp(18.))
        .tracking(0.06)
        .color(theme::TEXT_3)
}

pub fn group(
    title: impl Into<SharedString>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .child(div().mb(theme::sp(8.)).child(legend(title)))
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(theme::sp(12.))
                .children(rows),
        )
        .into_any_element()
}

/// The quietest and loudest levels the meter and the activation slider
/// span, in dBFS.
const METER_MIN: f32 = -70.;
const METER_MAX: f32 = 0.;
const MIC_FAILED: &str = "The microphone could not be opened.";

/// How far along the meter `db` sits, 0 to 1.
fn meter_share(db: f32) -> f32 {
    ((db - METER_MIN) / (METER_MAX - METER_MIN)).clamp(0., 1.)
}

/// The microphone test while it runs.
struct MicTest {
    meter: invid_core::audio_profile::Meter,
    run: Option<invid_core::audio_profile::MicTest>,
    /// dBFS, for the meter.
    level: f32,
    /// Over the activation level, so transmitting.
    open: bool,
    _tick: Option<gpui::Task<()>>,
}

/// `.field`: a 13px label 6px above its control.
fn field(label: impl Into<SharedString>, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(6.))
        .child(super::screen::field_label(label))
        .child(control)
        .into_any_element()
}

/// A [`field`] holding a select: the label's line is 19.5px, and Chrome
/// put the select on the next whole pixel down where GPUI rounds the half
/// away (measured on every tab with one).
fn select_field(label: impl Into<SharedString>, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(6.))
        .child(
            div()
                .pb(theme::sp(1.))
                .child(super::screen::field_label(label)),
        )
        .child(control)
        .into_any_element()
}

/// `.voice-form__hint` and `.vmode small`: 12px, quiet.
fn small(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_size(theme::sp(12.))
        .line_height(theme::sp(18.))
        .text_color(theme::TEXT_3)
        .child(text.into())
        .into_any_element()
}

/// `.vsettings__row > span`: 13px, the row's free width.
fn row_text(text: gpui::Div) -> gpui::Div {
    text.flex_1()
        .min_w_0()
        .text_size(theme::TEXT_CONTROL)
        .text_color(theme::TEXT_2)
}

pub struct VoicePrefs {
    session: Entity<VoiceSession>,
    pub tab: &'static str,
    test: Option<MicTest>,
    test_error: Option<String>,
    /// Whose keys are being recorded in the Hotkeys tab.
    capturing: Option<Capturing>,
    /// The whisper list being made or changed.
    whispers: Option<whispers::Editor>,
    /// Caps Lock's last known state, to see it change on Linux.
    caps_lock: Option<bool>,
    focus: gpui::FocusHandle,
    /// Plain values in place of the signed-in profile (previews).
    store: Option<Rc<dyn Store>>,
    away_message: Option<Entity<TextField>>,
    status: Option<Entity<super::status::StatusEditor>>,
    ask: Option<Ask>,
    /// The last pack added, for what it brought and left out.
    imported: Option<sounds::Imported>,
    /// Whether the TeamSpeak sounds it left out are listed.
    left_out: bool,
    _observe: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl VoicePrefs {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |_: &mut Self, _, cx| cx.notify());
        // Lock keys GPUI doesn't report on Windows (crate::lock_keys).
        let weak = cx.entity().downgrade();
        crate::lock_keys::on_key(
            true,
            move |keystroke, down, cx| {
                let Some(view) = weak.upgrade() else {
                    return crate::lock_keys::Handled::Gone;
                };
                if view.read(cx).capturing.is_none() {
                    // A lock switched: the Hotkeys tab says whether it's on.
                    view.update(cx, |_, cx| cx.notify());
                    return crate::lock_keys::Handled::Passed;
                }
                if down {
                    view.update(cx, |v, cx| v.capture(keystroke, cx));
                }
                crate::lock_keys::Handled::Taken
            },
            cx,
        );
        Self {
            session,
            tab: "audio",
            test: None,
            test_error: None,
            capturing: None,
            whispers: None,
            caps_lock: None,
            focus: cx.focus_handle(),
            store: None,
            away_message: None,
            status: None,
            ask: None,
            imported: None,
            left_out: false,
            _observe: observe,
            _subscriptions: Vec::new(),
        }
    }

    /// Previews: settings from `store` rather than a profile, which the
    /// preview has none of.
    pub fn with_store(mut self, store: Rc<dyn Store>) -> Self {
        self.store = Some(store);
        self
    }

    fn store(&self, cx: &App) -> Option<Rc<dyn Store>> {
        self.store.clone().or_else(|| {
            self.session
                .read(cx)
                .profile()
                .map(|p| Rc::new(ProfileStore(p.clone())) as Rc<dyn Store>)
        })
    }

    fn audio(&self, cx: &App) -> AudioPrefs {
        let s = self.session.read(cx);
        s.voice_view()
            .map(|v| (*v.voice.audio).clone())
            .or_else(|| self.store(cx).map(|s| s.audio()))
            .unwrap_or_default()
    }

    /// Applies audio settings: to the session when connected, else saved.
    fn set_audio(&self, audio: AudioPrefs, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        if s.voice_view().is_some() {
            s.send(Command::Audio(audio));
        } else if let Some(store) = self.store(cx) {
            store.save_audio(&audio);
        }
        self.session.update(cx, |s, cx| s.bind_hotkeys(cx));
        cx.notify();
    }

    /// Changes the sound settings, saved and used at once.
    fn change_sounds(&self, f: impl FnOnce(&mut sounds::Preferences), cx: &mut Context<Self>) {
        let Some(store) = self.store(cx) else {
            return;
        };
        let mut p = store.sounds();
        f(&mut p);
        store.save_sounds(&p);
        self.session.update(cx, |s, _| {
            if let Some(sounds) = s.sounds.as_mut() {
                sounds.prefs = p;
                sounds.warm();
            }
        });
        cx.notify();
    }

    /// Saves the hotkey list (and push to talk's key in the audio settings,
    /// where the microphone reads it), then binds it.
    fn set_hotkeys(&mut self, rows: Vec<Hotkey>, cx: &mut Context<Self>) {
        let Some(store) = self.store(cx) else {
            return;
        };
        store.change_voice(&mut |s| s.hotkeys.clone_from(&rows));
        let s = store.voice();
        let talk = s
            .keys_for(HotkeyAction::PushToTalk)
            .unwrap_or("")
            .to_owned();
        let mut a = self.audio(cx);
        if a.ptt_key != talk {
            a.ptt_key = talk;
            self.set_audio(a, cx);
        } else {
            self.session.update(cx, |s, cx| s.bind_hotkeys(cx));
        }
        cx.notify();
    }

    fn change_voice(&self, f: impl FnOnce(&mut VoiceSettings), cx: &mut Context<Self>) {
        let Some(store) = self.store(cx) else {
            return;
        };
        let mut f = Some(f);
        store.change_voice(&mut |s| {
            if let Some(f) = f.take() {
                f(s);
            }
        });
        let overlay = store.voice().overlay;
        self.session.update(cx, |s, cx| {
            s.set_overlay(overlay, cx);
            s.bind_hotkeys(cx);
        });
        cx.notify();
    }

    fn change_away(&self, f: impl FnOnce(&mut away::Preferences), cx: &mut Context<Self>) {
        let Some(store) = self.store(cx) else {
            return;
        };
        let mut p = store.away();
        f(&mut p);
        store.save_away(p);
        cx.notify();
    }

    /// Begins or stops the microphone test: the microphone played back
    /// through the speakers, its level on the meter.
    fn toggle_test(&mut self, cx: &mut Context<Self>) {
        if self.test.take().is_some() {
            cx.notify();
            return;
        }
        self.test_error = None;
        let audio = self.audio(cx);
        let devices = self.devices(cx);
        let meter = invid_core::audio_profile::Meter::default();
        match meter.test(&audio, &devices) {
            Ok(run) => {
                let tick = cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(60))
                            .await;
                        let Ok(going) = this.update(cx, |this, cx| this.read_meter(cx)) else {
                            break;
                        };
                        if !going {
                            break;
                        }
                    }
                });
                self.test = Some(MicTest {
                    meter,
                    run: Some(run),
                    level: METER_MIN,
                    open: false,
                    _tick: Some(tick),
                });
            }
            Err(error) => {
                self.test_error = Some(crate::debug::io_error(
                    cx,
                    MIC_FAILED,
                    "Meter::test",
                    &error,
                ))
            }
        }
        cx.notify();
    }

    /// The test's level now; false once it has ended.
    fn read_meter(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(test) = self.test.as_mut() else {
            return false;
        };
        if test.run.as_ref().is_some_and(|r| r.ended()) {
            self.test = None;
            self.test_error = Some(crate::debug::error(
                cx,
                MIC_FAILED,
                format_args!("Meter::test: audio stream stopped"),
            ));
            cx.notify();
            return false;
        }
        // The meter's 0 to 100 spans -70 to 0 dBFS, as the slider does.
        test.level = METER_MIN + f32::from(test.meter.percent()) / 100. * (METER_MAX - METER_MIN);
        let audio = self.audio(cx);
        if let Some(test) = self.test.as_mut() {
            test.open =
                audio.activation != Activation::Voice || test.level >= f32::from(audio.sensitivity);
        }
        cx.notify();
        true
    }

    /// Previews: the test as if running, at `level` dB, transmitting or not.
    /// Previews: a pack just added, and whether its left-out sounds show.
    pub fn show_import(&mut self, imported: sounds::Imported, left_out: bool) {
        self.imported = Some(imported);
        self.left_out = left_out;
    }

    pub fn show_test(&mut self, level: f32, open: bool) {
        self.test = Some(MicTest {
            meter: Default::default(),
            run: None,
            level,
            open,
            _tick: None,
        });
    }

    fn devices(&self, cx: &App) -> Vec<invid_core::audio_profile::AudioDevice> {
        self.session
            .read(cx)
            .voice_view()
            .and_then(|v| v.voice.devices.clone())
            .unwrap_or_else(|| {
                if self.store.is_some() {
                    // A preview lists no devices of the computer it runs on.
                    Vec::new()
                } else {
                    invid_core::audio_profile::list_devices()
                }
            })
    }

    /// `VoiceAudio`: the microphone, when it transmits, a test, processing,
    /// the speakers and troubleshooting.
    fn audio_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let audio = self.audio(cx);
        let devices = self.devices(cx);
        let pick = |capture: bool, current: &str| {
            let list: Vec<_> = devices.iter().filter(|d| d.capture == capture).collect();
            let mut names = vec!["System default".to_string()];
            names.extend(list.iter().map(|d| d.label.clone()));
            let ids: Vec<String> = list.iter().map(|d| d.id.clone()).collect();
            let at = ids.iter().position(|i| i == current).map_or(0, |i| i + 1);
            (names, ids, at)
        };
        let (in_names, in_ids, in_at) = pick(true, &audio.input_id);
        let (out_names, out_ids, out_at) = pick(false, &audio.output_id);
        // Each control changes one field of the current choices.
        let change = |f: fn(&mut AudioPrefs, f32)| {
            let audio = audio.clone();
            style::owned(cx.listener(move |this: &mut Self, v: &f32, _, cx| {
                let mut a = audio.clone();
                f(&mut a, *v);
                this.set_audio(a, cx);
            }))
        };
        let toggle = |f: fn(&mut AudioPrefs, bool)| {
            let audio = audio.clone();
            style::owned(cx.listener(move |this: &mut Self, on: &bool, _, cx| {
                let mut a = audio.clone();
                f(&mut a, *on);
                this.set_audio(a, cx);
            }))
        };

        let a = audio.clone();
        let microphone = group(
            "Microphone",
            [select_field(
                "Microphone",
                Select::new("vs-input", in_names, in_at)
                    .large()
                    .label("Microphone")
                    .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                        let mut a = a.clone();
                        a.input_id = i
                            .checked_sub(1)
                            .and_then(|i| in_ids.get(i).cloned())
                            .unwrap_or_default();
                        this.set_audio(a, cx);
                    }))),
            )],
        );

        let modes = [
            (
                Activation::Voice,
                "Voice activation",
                "Transmits when you speak above the level below.",
            ),
            (
                Activation::Ptt,
                "Push to talk",
                "Transmits only while you hold a key.",
            ),
            (
                Activation::Continuous,
                "Continuous",
                "Always transmits while you are unmuted.",
            ),
        ];
        let mut cards = div()
            .id("vs-modes")
            .role(gpui::Role::RadioGroup)
            .aria_label("When the microphone transmits")
            .flex()
            .flex_col()
            .gap(theme::sp(6.));
        for (i, (mode, label, about)) in modes.into_iter().enumerate() {
            let on = audio.activation == mode;
            let a = audio.clone();
            cards = cards.child(
                div()
                    .id(("vs-mode", i))
                    .keyboard()
                    .role(gpui::Role::RadioButton)
                    .aria_toggled(gpui::Toggled::from(on))
                    .aria_label(label)
                    .flex()
                    .items_start()
                    .gap(theme::sp(10.))
                    .py(theme::sp(10.))
                    .px(theme::sp(12.))
                    .rounded(theme::RADIUS_CONTROL)
                    .border_1()
                    .border_color(if on {
                        theme::ACCENT_LINE
                    } else {
                        theme::BORDER
                    })
                    .when(on, |d| d.bg(theme::ACCENT_TINT))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut a = a.clone();
                        a.activation = mode;
                        this.set_audio(a, cx);
                    }))
                    .child(
                        div()
                            .mt(theme::sp(3.5))
                            .child(super::channel_form::radio(on)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(theme::TEXT_BODY)
                                    .line_height(theme::sp(21.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::TEXT)
                                    .child(label),
                            )
                            .child(small(about)),
                    ),
            );
        }
        let mut transmit = vec![cards.into_any_element()];
        let level = self.test.as_ref().map_or(METER_MIN, |t| t.level);
        let open = self.test.as_ref().is_some_and(|t| t.open);
        match audio.activation {
            Activation::Voice => {
                let mark = meter_share(f32::from(audio.sensitivity));
                transmit.push(field(
                    format!("Voice activation level: {} dB", audio.sensitivity),
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(6.))
                        .child(
                            // `.vmeter__bar`: the level behind the marker.
                            div()
                                .id("vs-meter")
                                .role(gpui::Role::Meter)
                                .aria_label("Microphone level")
                                .relative()
                                .h(theme::sp(10.))
                                .rounded(theme::sp(5.))
                                .overflow_hidden()
                                .bg(theme::RAISED)
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .w(gpui::relative(meter_share(level)))
                                        .bg(if open { theme::ONLINE } else { theme::TEXT_3 }),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(gpui::relative(mark))
                                        .w(theme::sp(2.))
                                        .bg(theme::TEXT),
                                ),
                        )
                        .child(
                            Slider::new(
                                "vs-sensitivity",
                                f32::from(audio.sensitivity),
                                METER_MIN,
                                METER_MAX,
                            )
                            .step(1.)
                            .label("Voice activation level")
                            .on_change(change(|a, v| a.sensitivity = v.round() as i16)),
                        )
                        // The hint is the field's own, 6px below.
                        .child(small(
                            "Speech should pass the marker and background noise should stay below it. Begin the test to see your level.",
                        )),
                ));
                transmit.push(field(
                    format!(
                        "Voice activation release delay: {} ms",
                        audio.voice_release_ms
                    ),
                    Slider::new(
                        "vs-voice-release",
                        f32::from(audio.voice_release_ms),
                        50.,
                        1500.,
                    )
                    .step(10.)
                    .label("Voice activation release delay")
                    .on_change(change(|a, v| a.voice_release_ms = v.round() as u16)),
                ));
            }
            Activation::Ptt => {
                // `talkKey`: the first push-to-talk row with keys.
                let talk = self
                    .store(cx)
                    .map(|s| s.voice().rows(&audio.ptt_key))
                    .unwrap_or_default()
                    .into_iter()
                    .find(|h| h.action == HotkeyAction::PushToTalk && !h.keys.is_empty());
                let key = talk.map(|h| model::hotkey_label(&h.keys));
                transmit.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::sp(10.))
                        .child(
                            row_text(
                                div().child("Push-to-talk key: ").child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .child(key.clone().unwrap_or_else(|| "not set".into())),
                                ),
                            )
                            .flex(),
                        )
                        .child(
                            Button::new(
                                "vs-ptt-hotkeys",
                                if key.is_some() {
                                    "Change in Hotkeys"
                                } else {
                                    "Set a key in Hotkeys"
                                },
                            )
                            .small()
                            .on_click(|_, _, cx| {
                                crate::screens::settings::request_tab("hotkeys", cx)
                            }),
                        )
                        .into_any_element(),
                );
                if key.is_none() {
                    transmit.push(
                        crate::ui::Alert::new(
                            "info",
                            "Nobody will hear you until a push-to-talk key is set.",
                        )
                        .kind(crate::ui::alert::AlertKind::Info)
                        .into_any_element(),
                    );
                }
                transmit.push(
                    Switch::new("vs-ptt-toggle", audio.ptt_toggle, "Toggle mode")
                        .hint("Press the key once to talk and again to stop.")
                        .on_change(toggle(|a, on| a.ptt_toggle = on))
                        .into_any_element(),
                );
                transmit.push(field(
                    format!(
                        "Keep transmitting after release: {} ms",
                        audio.ptt_release_ms
                    ),
                    Slider::new("vs-ptt-release", f32::from(audio.ptt_release_ms), 0., 1000.)
                        .step(50.)
                        .label("Keep transmitting after release")
                        .on_change(change(|a, v| a.ptt_release_ms = v.round() as u16)),
                ));
            }
            Activation::Continuous => {}
        }
        let transmit = group("Transmit", transmit);

        let testing = self.test.is_some();
        let lamp = if testing {
            if open {
                "Transmitting: you should hear yourself"
            } else {
                "Not transmitting"
            }
        } else {
            "The test pauses your microphone in the channel. Use headphones to avoid echo."
        };
        let lit = open;
        let mut test_rows = vec![
            div()
                .flex()
                .items_center()
                .gap(theme::sp(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(theme::sp(8.))
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_2)
                        .child(
                            div()
                                .flex_none()
                                .size(theme::sp(8.))
                                .rounded_full()
                                .bg(if lit { theme::ONLINE } else { theme::TEXT_3 }),
                        )
                        .child(lamp),
                )
                .child({
                    let b =
                        Button::new("vs-test", if testing { "Stop test" } else { "Begin test" })
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_test(cx)));
                    if testing { b } else { b.primary() }
                })
                .into_any_element(),
        ];
        if let Some(error) = &self.test_error {
            test_rows.push(
                crate::ui::Alert::new("error", error.clone())
                    .kind(crate::ui::alert::AlertKind::Danger)
                    .into_any_element(),
            );
        }

        let mut processing = vec![
            Switch::new("vs-studio", audio.studio(), "Studio microphone")
                .on_change(toggle(|a, on| a.set_studio(on)))
                .into_any_element(),
            Switch::new(
                "vs-noise",
                audio.noise_suppression,
                "Remove background noise",
            )
            .on_change(toggle(|a, on| a.noise_suppression = on))
            .into_any_element(),
            Switch::new("vs-echo", audio.echo_cancellation, "Echo cancellation")
                .on_change(toggle(|a, on| a.echo_cancellation = on))
                .into_any_element(),
        ];
        if audio.activation == Activation::Voice {
            processing.push(
                Switch::new("vs-auto", audio.auto_sensitivity, "Automatic sensitivity")
                    .on_change(toggle(|a, on| a.auto_sensitivity = on))
                    .into_any_element(),
            );
        }
        processing.push(
            Switch::new("vs-gain", audio.auto_gain_control, "Automatic gain")
                .on_change(toggle(|a, on| a.auto_gain_control = on))
                .into_any_element(),
        );

        let a = audio.clone();
        let mut playback = vec![
            select_field(
                "Speakers",
                Select::new("vs-output", out_names, out_at)
                    .large()
                    .label("Speakers")
                    .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                        let mut a = a.clone();
                        a.output_id = i
                            .checked_sub(1)
                            .and_then(|i| out_ids.get(i).cloned())
                            .unwrap_or_default();
                        this.set_audio(a, cx);
                    }))),
            ),
            field(
                format!("Voice volume: {}%", (audio.output_volume * 100.).round()),
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(6.))
                    .child(
                        Slider::new("vs-volume", audio.output_volume, 0., 1.)
                            .step(0.05)
                            .label("Voice volume")
                            .on_change(change(|a, v| a.output_volume = v)),
                    )
                    .child(small(
                        "Everyone in the channel and their screen shares. Right-click a person to turn only them down.",
                    )),
            ),
        ];
        if let Some(store) = self.store(cx) {
            let volume = store.sounds().sound_volume;
            playback.push(field(
                format!("Sound pack volume: {}%", (volume * 100.).round()),
                Slider::new("vs-sound-pack-volume", volume, 0., 1.)
                    .step(0.05)
                    .label("Sound pack volume")
                    .on_change(style::owned(cx.listener(move |this, v: &f32, _, cx| {
                        this.change_sounds(|p| p.sound_volume = *v, cx);
                    }))),
            ));
        }
        playback.push(
            Switch::new(
                "vs-duck",
                audio.duck_priority,
                "Turn others down for priority speakers",
            )
            .on_change(toggle(|a, on| a.duck_priority = on))
            .into_any_element(),
        );
        {
            playback.push(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(10.))
                    .child(row_text(
                        div().child("Check that the speakers above are the ones you hear."),
                    ))
                    .child(
                        Button::new("vs-test-sound", "Play test sound")
                            .small()
                            .icon("volume_up")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = this.session.read(cx).sounds.as_ref() {
                                    s.player.play(&s.prefs, "test", true, &s.output);
                                }
                            })),
                    )
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(microphone)
            .child(transmit)
            .child(group("Test", test_rows))
            .child(group("Processing", processing))
            .child(group("Playback", playback))
            .children(self.recordings(cx).map(|rows| group("Recordings", rows)))
            .child(self.troubleshooting(cx))
            .into_any_element()
    }

    /// Where recordings are saved. None while signed out.
    fn recordings(&self, cx: &mut Context<Self>) -> Option<Vec<AnyElement>> {
        let settings = self.store(cx)?.voice();
        let usual = invid_core::recording::default_folder();
        let folder = (settings.recordings.as_ref().or(usual.as_ref()))
            .map_or_else(|| "No folder yet.".into(), |f| f.display().to_string());
        let changed = settings.recordings.is_some();
        Some(vec![
            field(
                "Save recordings in",
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(10.))
                    .child(row_text(div().truncate().child(folder)))
                    .when(changed, |d| {
                        d.child(
                            Button::new("vs-recordings-usual", "Use the usual folder")
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.change_voice(|s| s.recordings = None, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("vs-recordings-choose", "Change…")
                            .small()
                            .icon("folder_open")
                            .on_click(cx.listener(|this, _, _, cx| this.choose_recordings(cx))),
                    ),
            ),
            small(match settings.keys_for(HotkeyAction::ToggleRecording) {
                Some(keys) => format!(
                    "Record a voice channel from ⋯ in the voice bar, or with {}, where the server lets you. Everyone in the channel is told.",
                    model::hotkey_label(keys)
                ),
                None => "Record a voice channel from ⋯ in the voice bar, where the server lets you. Everyone in the channel is told."
                    .to_owned(),
            }),
        ])
    }

    fn choose_recordings(&mut self, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Save recordings here".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = dialog.await else {
                return;
            };
            if let Some(folder) = paths.into_iter().next() {
                let _ = this.update(cx, |this, cx| {
                    this.change_voice(|s| s.recordings = Some(folder), cx);
                });
            }
        })
        .detach();
    }

    /// `Troubleshooting`: Copy diagnostics, and the developer figures.
    fn troubleshooting(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let on = match session.voice_view() {
            Some(v) => v.community.developer_on,
            None => self.store(cx).is_some_and(|s| s.voice().developer_stats),
        };
        let mut rows = vec![settings_row(
            "Copy app and connection details for a bug report.",
            [Button::new("vs-diagnostics", "Copy diagnostics")
                .small()
                .icon("content_copy")
                .icon_size(theme::sp(18.))
                .on_click(cx.listener(|this, _, _, cx| {
                    let text = this.diagnostics(cx);
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    toast::show(
                        Toast::done("Diagnostics copied", "Paste them into your bug report."),
                        cx,
                    );
                }))
                .into_any_element()],
        )];
        rows.push(
            Switch::new("vs-dev", on, "Developer statistics")
                .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                    this.change_voice(|s| s.developer_stats = *on, cx);
                    this.session
                        .update(cx, |s, _| s.request(Request::DeveloperStats(*on)));
                })))
                .into_any_element(),
        );
        if on {
            rows.push(self.developer_figures(cx));
        }
        group("Troubleshooting", rows)
    }

    /// The diagnostics report: a fixed list of known values, as the
    /// Advanced tab's (`crate::diagnostics`).
    fn diagnostics(&self, cx: &App) -> String {
        let session = self.session.read(cx);
        let view = session.voice_view();
        let voice = view.map(|v| v.voice.clone()).unwrap_or_default();
        let audio = self.audio(cx);
        let devices = self.devices(cx);
        let mut text =
            crate::diagnostics::voice_diagnostics(view.is_some(), &voice, &audio, &devices);
        if let Some(v) = view.filter(|v| !v.community.developer.is_empty()) {
            text.push_str("Voice engine figures:\n");
            for (k, value) in &v.community.developer {
                text.push_str(&format!("  {k}: {value}\n"));
            }
        }
        text
    }

    /// `DeveloperStats`: the engine's figures while in voice.
    fn developer_figures(&self, cx: &App) -> AnyElement {
        let session = self.session.read(cx);
        let Some(view) = session.voice_view() else {
            return small("Join a voice channel to see figures. They update every second.");
        };
        let mut list = div()
            .flex()
            .flex_col()
            .text_size(theme::TEXT_META)
            .font(style::mono_font());
        if let Some(s) = view.community.stats {
            list = list
                .child(format!(
                    "sent {} ({}/s), loss {}",
                    model::format_bytes(s.bytes_sent),
                    model::format_bytes(s.rate_sent as u64),
                    model::percent(s.loss_sent)
                ))
                .child(format!(
                    "received {} ({}/s), loss {}",
                    model::format_bytes(s.bytes_received),
                    model::format_bytes(s.rate_received as u64),
                    model::percent(s.loss_received)
                ))
                .child(format!("voice bitrate {} kbps", s.voice_bitrate / 1000));
        }
        if view.community.developer.is_empty() && view.community.stats.is_none() {
            return small("Join a voice channel to see figures. They update every second.");
        }
        for (k, v) in &view.community.developer {
            list = list.child(
                div()
                    .flex()
                    .justify_between()
                    .child(k.clone())
                    .child(format!("{v}")),
            );
        }
        list.into_any_element()
    }

    /// `VoiceSounds`: the sound pack, which events play one, and the
    /// mention sound.
    fn sounds_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(store) = self.store(cx) else {
            return small("Sign in to change sounds.");
        };
        let prefs = store.sounds();
        let packs = store.sound_packs();
        let names: Vec<String> = packs.iter().map(|(i, n)| pack_name(i, n)).collect();
        let ids: Vec<String> = packs.iter().map(|(i, _)| i.clone()).collect();
        let at = ids.iter().position(|i| *i == prefs.sound_pack).unwrap_or(0);
        let off = prefs.sound_pack == "off";
        // Packs added on this computer can be removed (not the 1.0.0 ones
        // carried over).
        let added = packs
            .iter()
            .find(|(i, _)| *i == prefs.sound_pack && i.starts_with("local:"))
            .cloned();
        let mut pack_row = div()
            .flex()
            .items_center()
            .gap(theme::sp(10.))
            .child(
                div().flex_1().min_w_0().child(
                    Select::new("vs-pack", names, at)
                        .large()
                        .label("Sound pack")
                        .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                            if let Some(id) = ids.get(*i).cloned() {
                                this.change_sounds(|p| p.sound_pack = id, cx);
                            }
                        }))),
                ),
            )
            .child(
                Button::new("vs-pack-add", "Add a pack…")
                    .small()
                    .icon("folder_open")
                    .icon_size(theme::sp(18.))
                    .title("Choose a pack folder: one with a pack.ini or a TeamSpeak settings.ini, or audio files named after the events, such as mic_muted.wav.")
                    .on_click(cx.listener(|this, _, _, cx| this.add_pack(cx))),
            );
        if let Some((id, name)) = &added {
            let id = id.clone();
            pack_row = pack_row.child(
                IconButton::new("vs-pack-remove", "delete", format!("Remove {name}"))
                    .medium()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(store) = this.store(cx)
                            && let Err(e) = store.remove_pack(&id)
                        {
                            toast::show(Toast::danger("Couldn't remove the sound pack", e), cx);
                            return;
                        }
                        this.imported = None;
                        this.change_sounds(|p| p.sound_pack = "tones".into(), cx);
                    })),
            );
        }
        let mut pack_rows = vec![select_field("Sound pack", pack_row)];
        // The chosen pack's own description.
        if let Some(info) = added.as_ref().and_then(|(id, _)| store.pack_info(id)) {
            let mut line = vec![info.name.clone()];
            if !info.version.is_empty() {
                line.push(format!("version {}", info.version));
            }
            if !info.author.is_empty() {
                line.push(format!("by {}", info.author));
            }
            line.retain(|l| !l.is_empty());
            pack_rows.push(small(line.join(" · ")));
        }
        // What the last pack added brought, and what it left out.
        if let Some(imported) = self.imported.as_ref().filter(|i| i.id == prefs.sound_pack) {
            pack_rows.push(small(imported.summary()));
            let left: Vec<String> = imported
                .unmatched
                .iter()
                .map(|k| format!("{k}: no matching event"))
                .chain(imported.skipped.iter().cloned())
                .collect();
            if !left.is_empty() {
                let open = self.left_out;
                pack_rows.push(
                    div()
                        .flex()
                        .child(
                            Button::new(
                                "vs-pack-left-out",
                                if open {
                                    "Hide what was left out"
                                } else {
                                    "Show what was left out"
                                },
                            )
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.left_out = !this.left_out;
                                cx.notify();
                            })),
                        )
                        .into_any_element(),
                );
                if open {
                    pack_rows.push(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::sp(2.))
                            .children(left.into_iter().map(small))
                            .into_any_element(),
                    );
                }
            }
        }
        pack_rows.push(settings_row(
            "Make your own pack from a template with every event listed.",
            [Button::new("vs-pack-template", "Save a pack template…")
                .small()
                .icon("description")
                .icon_size(theme::sp(18.))
                .on_click(cx.listener(|this, _, _, cx| this.save_template(cx)))
                .into_any_element()],
        ));

        // `everyEvent`: what differs from each event's default.
        let all_on = sounds::EVENTS
            .iter()
            .filter(|e| !matches!(e.id, "mention" | "test"))
            .all(|e| prefs.enabled(e.id));
        let mut list = div()
            .id("vs-sound-events")
            .aria_label("Sound events")
            .flex()
            .flex_col()
            .gap(theme::sp(4.))
            .when(off, |d| d.opacity(0.5));
        for group in sounds::Group::ALL {
            list = list.child(
                div()
                    .mt(theme::sp(if group == sounds::Group::Connection {
                        0.
                    } else {
                        12.
                    }))
                    .text_size(theme::sp(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::TEXT_2)
                    .child(group.label()),
            );
            for (i, e) in sounds::EVENTS
                .iter()
                .enumerate()
                .filter(|(_, e)| e.group == group && e.id != "mention")
            {
                let id = e.id;
                let hint = match e.fallback {
                    sounds::Fallback::Parent(_) if id == "test" => {
                        Some("Play test sound in Voice audio".to_owned())
                    }
                    sounds::Fallback::Parent(parent) => {
                        let label = sounds::event(parent).map_or(parent, |p| p.label);
                        Some(format!("Like “{label}” unless the pack has its own"))
                    }
                    sounds::Fallback::Silent => Some("Only a pack can give it a sound".into()),
                    sounds::Fallback::Bundled => {
                        Some("The standard message sound unless the pack has its own".into())
                    }
                    sounds::Fallback::Tone => None,
                };
                let label: AnyElement = if id == "test" {
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_size(theme::sp(14.)).child(e.label))
                        .children(hint.map(small))
                        .into_any_element()
                } else {
                    let mut switch =
                        Switch::new(("vs-sound", i), prefs.enabled(id) && !off, e.label)
                            .disabled(off)
                            .on_change(style::owned(cx.listener(move |this, _: &bool, _, cx| {
                                this.change_sounds(|p| p.toggle(id), cx);
                            })));
                    if let Some(hint) = hint {
                        switch = switch.hint(hint);
                    }
                    switch.into_any_element()
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::sp(8.))
                        .min_h(theme::sp(44.))
                        .child(div().flex_1().min_w_0().child(label))
                        .when(!off, |d| {
                            d.child(
                                IconButton::new(
                                    ("vs-sound-play", i),
                                    "play_arrow",
                                    format!("Play: {}", e.label),
                                )
                                .medium()
                                .on_click(cx.listener(move |this, _, _, cx| this.play(id, cx))),
                            )
                        }),
                );
            }
        }
        let mention = prefs.mention_sound;
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group("Sound pack", pack_rows))
            .child(group(
                "Events",
                [
                    settings_row(
                        "Sound events",
                        [Button::new(
                            "vs-sounds-all",
                            if all_on {
                                "Switch all off"
                            } else {
                                "Switch all on"
                            },
                        )
                        .small()
                        .disabled(off)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change_sounds(|p| p.set_all(!all_on), cx);
                        }))
                        .into_any_element()],
                    ),
                    list.into_any_element(),
                ],
            ))
            .child(group(
                "Mention sound",
                [
                    Switch::new("vs-mention", mention, "Mention sound")
                        .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                            this.change_sounds(|p| p.mention_sound = *on, cx);
                        })))
                        .into_any_element(),
                    field(
                        "Mention sound volume",
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(10.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Slider::new("vs-mention-volume", prefs.mention_volume, 0., 1.)
                                        .step(0.05)
                                        .label("Mention sound volume")
                                        .disabled(!mention)
                                        .on_change(style::owned(cx.listener(
                                            |this, v: &f32, _, cx| {
                                                this.change_sounds(|p| p.mention_volume = *v, cx);
                                            },
                                        ))),
                                ),
                            )
                            .child(
                                Button::new("vs-mention-play", "Play")
                                    .small()
                                    .icon("play_arrow")
                                    .icon_size(theme::sp(18.))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.play("mention", cx)),
                                    ),
                            ),
                    ),
                ],
            ))
            .into_any_element()
    }

    /// Plays an event's sound as a preview, whatever is switched off.
    fn play(&self, id: &str, cx: &App) {
        if let Some(s) = self.session.read(cx).sounds.as_ref() {
            if id == "dm_received" {
                if let Some(clip) = crate::assets::get(crate::assets::NOTIFICATION_SOUND) {
                    let mut prefs = s.prefs.clone();
                    prefs.set(id, true);
                    s.player.play_direct(&prefs, clip, 0.6, &s.output);
                }
                return;
            }
            s.player.play(&s.prefs, id, true, &s.output);
        }
    }

    /// `Add a pack…`: a folder with a pack file, TeamSpeak's settings, or
    /// audio files named after the events.
    fn add_pack(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store(cx) else {
            return;
        };
        let dialog = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add pack".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = dialog.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let added = store.import_pack(&folder);
            let _ = this.update(cx, |this, cx| match added {
                Ok(imported) => {
                    let id = imported.id.clone();
                    // Events that are quiet without a pack, switched on
                    // where this pack gives them a sound.
                    let quiet: Vec<&'static str> = imported
                        .events
                        .iter()
                        .copied()
                        .filter(|e| {
                            sounds::event(e).is_some_and(|e| e.fallback == sounds::Fallback::Silent)
                        })
                        .collect();
                    toast::show(Toast::done("Sound pack added", imported.summary()), cx);
                    this.left_out = false;
                    this.imported = Some(imported);
                    this.change_sounds(
                        |p| {
                            p.sound_pack = id;
                            for e in quiet {
                                p.set(e, true);
                            }
                        },
                        cx,
                    );
                }
                Err(e) => toast::show(Toast::danger("Couldn't add the sound pack", e), cx),
            });
        })
        .detach();
    }

    /// `Save a pack template…`: writes a `pack.ini` listing every event into
    /// a folder the person picks.
    fn save_template(&mut self, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Save template here".into()),
        });
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = dialog.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let path = folder.join(sounds::PACK_FILE);
            let written = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .and_then(|mut f| {
                    use std::io::Write;
                    f.write_all(sounds::pack_template().as_bytes())
                });
            cx.update(|cx| match written {
                Ok(()) => toast::show(
                    Toast::done(
                        "Pack template saved",
                        format!("{} is in {}.", sounds::PACK_FILE, folder.display()),
                    ),
                    cx,
                ),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => toast::show(
                    Toast::danger(
                        "Couldn't save the pack template",
                        "That folder already has a pack.ini. Choose another folder.",
                    ),
                    cx,
                ),
                Err(_) => toast::show(
                    Toast::danger(
                        "Couldn't save the pack template",
                        "Choose a folder you can write to.",
                    ),
                    cx,
                ),
            });
        })
        .detach();
    }

    /// `Hotkeys`: 1.0.0's list (an action, its keys, remove), Add hotkey,
    /// and whether they work while another app has the focus.
    fn hotkeys_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(store) = self.store(cx) else {
            return small("Sign in to change hotkeys.");
        };
        if self.capturing.is_some() && !self.focus.is_focused(window) {
            // The focus moved away: as 1.0.0's blur, recording stops.
            self.capturing = None;
        }
        let settings = store.voice();
        let audio = self.audio(cx);
        let rows = settings.rows(&audio.ptt_key);
        // Whisper keys are set beside their lists, under this list; those of
        // another server's lists are at rest while connected here.
        let server = self.whisper_server(cx);
        let here = |h: &Hotkey| {
            let id = h.list.as_deref();
            id.is_none_or(|id| {
                (server.iter()).any(|s| settings.whisper_lists(s).iter().any(|l| l.id == id))
            })
        };
        let refs: Vec<(usize, &str)> = rows
            .iter()
            .enumerate()
            .filter(|(_, h)| here(h))
            .map(|(i, h)| (i, h.keys.as_str()))
            .collect();
        let clashes = model::hotkey_conflicts(&refs);
        let all_keys: Vec<&str> = refs
            .iter()
            .map(|(_, k)| *k)
            .filter(|k| !k.is_empty())
            .collect();
        let session = self.session.read(cx);
        let connected = session.voice_view().is_some();
        let bound = &session.hotkeys;
        let global = settings.global_hotkeys;
        let labels: Vec<&'static str> = HotkeyAction::ALL.iter().map(|a| a.label()).collect();

        let mut group_rows: Vec<AnyElement> = Vec::new();
        if rows.iter().all(|h| h.list.is_some()) {
            group_rows.push(small(
                "No hotkeys yet. Add one to mute, talk or switch microphone from the keyboard.",
            ));
        }
        if global && let Some(note) = &bound.note {
            group_rows.push(small(note.clone()));
        }
        let mut list = div()
            .id("vs-hotkeys")
            .aria_label("Hotkeys")
            .flex()
            .flex_col()
            .gap(theme::sp(4.));
        for (index, row) in rows.iter().enumerate().filter(|(_, h)| h.list.is_none()) {
            let label = row.action.label();
            let at = HotkeyAction::ALL
                .iter()
                .position(|a| *a == row.action)
                .unwrap_or(0);
            let (notes, keep_switch) = self.key_notes(
                &row.keys,
                clashes.contains(&index),
                &all_keys,
                &settings,
                cx,
            );
            let edit = rows.clone();
            let remove = rows.clone();
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(8.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Select::new(("vs-hotkey-action", index), labels.clone(), at)
                                        .label(format!("Action for hotkey {}", index + 1))
                                        .on_change(style::owned(cx.listener(
                                            move |this, i: &usize, _, cx| {
                                                let mut rows = edit.clone();
                                                if let (Some(row), Some(action)) =
                                                    (rows.get_mut(index), HotkeyAction::ALL.get(*i))
                                                {
                                                    row.action = *action;
                                                }
                                                this.set_hotkeys(rows, cx);
                                            },
                                        ))),
                                ),
                            )
                            .child(self.keys_button(
                                ("vs-hotkey-keys", index),
                                label,
                                &row.keys,
                                Capturing::Row(index),
                                cx,
                            ))
                            .child(
                                IconButton::new(
                                    ("vs-hotkey-remove", index),
                                    "delete",
                                    format!("Remove hotkey for {label}"),
                                )
                                .medium()
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let mut rows = remove.clone();
                                        if index < rows.len() {
                                            rows.remove(index);
                                        }
                                        this.capturing = None;
                                        this.set_hotkeys(rows, cx);
                                    },
                                )),
                            ),
                    )
                    .children(keep_switch)
                    .children(notes.into_iter().map(small)),
            );
        }
        group_rows.push(list.into_any_element());
        let add = rows.clone();
        group_rows.push(
            div()
                .flex()
                .child(
                    Button::new("vs-hotkey-add", "Add hotkey")
                        .small()
                        .icon("add")
                        .icon_size(theme::sp(18.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mut rows = add.clone();
                            rows.push(Hotkey::new(VoiceSettings::unused_action(&rows), ""));
                            this.set_hotkeys(rows, cx);
                        })),
                )
                .into_any_element(),
        );
        let mut other = vec![
            Switch::new("vs-global", global, "Work while another app has the focus")
                .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                    this.change_voice(|s| s.global_hotkeys = *on, cx);
                })))
                .into_any_element(),
        ];
        if !connected {
            other.push(small("Connect to a server to try your hotkeys."));
        }
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group("Hotkeys", group_rows))
            .child(self.whisper_lists(&settings, &all_keys, cx))
            .child(group("While in another app", other))
            .into_any_element()
    }

    /// What there is to say under a key: bound twice, or not system-wide;
    /// and the switch of a lock key kept from its lock.
    fn key_notes(
        &self,
        keys: &str,
        clash: bool,
        all_keys: &[&str],
        settings: &VoiceSettings,
        cx: &mut Context<Self>,
    ) -> (Vec<String>, Option<Switch>) {
        let bound = &self.session.read(cx).hotkeys;
        let global = settings.global_hotkeys;
        let mut notes: Vec<String> = Vec::new();
        if clash {
            notes.push("These keys are bound twice; both actions will run.".into());
        }
        if !keys.is_empty() && bound.failed.iter().any(|f| f == keys) {
            notes.push(format!(
                "{}, so they only work while Invid Desktop has the focus.",
                if cfg!(target_os = "linux") {
                    "Your desktop didn't take these keys"
                } else {
                    "Another app holds these keys"
                }
            ));
        }
        if let Some((_, trigger)) = bound.triggers.iter().find(|(k, _)| k == keys) {
            notes.push(format!(
                    "Your desktop triggers this with {trigger}. Change it in your desktop's keyboard settings."
                ));
        }
        if global && hotkeys::bare(keys) {
            notes.push(if cfg!(windows) {
                    "A single key also sets this off while you type, in any app. Pick a key you don't type with, or add Ctrl, Alt or Shift.".into()
                } else {
                    "A single key is taken from other apps while you are connected. Pick a key you don't type with, or add Ctrl, Alt or Shift.".into()
                });
        }
        // A lock key kept from its lock: a switch to keep the lock
        // working, and while it's off, how to switch the lock anyway.
        let lock = (locks_kept_from_system(cx) && global && hotkeys::lock_key(keys))
            .then(|| keys.rsplit('+').next().unwrap_or_default().to_owned());
        let keep = lock.as_deref().is_some_and(|k| settings.keeps_lock(k));
        if let Some(key) = lock.as_deref()
            && !keep
            && let Some(note) = hotkeys::lock_note(keys, all_keys, lock_is_on(key, cx))
        {
            notes.push(format!(
                "While you are connected, {} sets this off without switching its lock. {note}",
                model::hotkey_label(key)
            ));
        }
        let id_keys = keys.to_owned();
        let keep_switch = lock.map(|key| {
            let (name, job) = hotkeys::lock_job(&key);
            Switch::new(
                SharedString::from(format!("vs-hotkey-keep-lock-{id_keys}")),
                keep,
                format!("{name} also {job}"),
            )
            .on_change(style::owned(cx.listener(move |this, on: &bool, _, cx| {
                this.change_voice(|s| s.set_keep_lock(&key, *on), cx);
            })))
        });
        (notes, keep_switch)
    }

    /// The button that shows a key and, pressed, records another.
    fn keys_button(
        &self,
        id: (&'static str, usize),
        label: &str,
        keys: &str,
        of: Capturing,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let capturing = self.capturing.as_ref() == Some(&of);
        let keys_text = if capturing {
            "Press keys or a mouse button…".to_string()
        } else if keys.is_empty() {
            "Not set".to_string()
        } else {
            model::hotkey_label(keys)
        };
        div()
            .id(id)
            .keyboard()
            .role(gpui::Role::Button)
            .aria_label(if capturing {
                format!("Press the keys for {label}")
            } else {
                format!("Keys for {label}: {keys_text}")
            })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .min_w(theme::sp(140.))
            .min_h(theme::CONTROL_SM)
            .px(theme::sp(10.))
            .border_1()
            .rounded(theme::RADIUS_CONTROL)
            .border_color(if capturing {
                theme::ACCENT_LINE
            } else {
                theme::CONTROL_BORDER
            })
            .bg(if capturing {
                theme::ACCENT_TINT
            } else {
                theme::RAISED
            })
            .text_size(theme::TEXT_CONTROL)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::TEXT)
            .font_features(theme::tabular_nums())
            .whitespace_nowrap()
            .cursor_pointer()
            .when(!capturing, |d| {
                d.hover(|s| s.border_color(theme::CONTROL_HOVER).bg(theme::OVERLAY))
            })
            .child(keys_text)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.capturing = (this.capturing.as_ref() != Some(&of)).then(|| of.clone());
                window.focus(&this.focus, cx);
                cx.notify();
            }))
    }

    /// A key pressed while a row records: Escape cancels; a combination
    /// sets the row's keys. Lone modifiers wait for the key.
    fn record(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.capturing.is_none() {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
        if event.is_held {
            return;
        }
        if event.keystroke.key == "escape" {
            self.capturing = None;
            cx.notify();
            return;
        }
        self.capture(&event.keystroke, cx);
    }

    /// Caps Lock on Linux, which XKB reports only as a modifier change: a
    /// change of its state while a row records sets the row to it.
    fn record_caps_lock(
        &mut self,
        event: &gpui::ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let caps = event.capslock.on;
        let changed = self.caps_lock.replace(caps).is_some_and(|was| was != caps);
        // Windows reports the key itself (crate::lock_keys).
        if !changed || self.capturing.is_none() || cfg!(windows) {
            return;
        }
        let m = event.modifiers;
        let keystroke =
            crate::lock_keys::keystroke("caps_lock", m.control, m.alt, m.shift, m.platform);
        self.capture(&keystroke, cx);
    }

    /// A mouse button pressed while a row records: the middle button or a
    /// side button sets the row's keys. Left and right stay the app's own.
    fn record_button(
        &mut self,
        event: &gpui::MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.capturing.is_none() {
            return;
        }
        if let Some(keys) = hotkeys::button_shortcut(event.button, event.modifiers) {
            cx.stop_propagation();
            self.capture_keys(keys, cx);
        }
    }

    /// Sets the recording row to `keystroke`, if it makes a shortcut.
    fn capture(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) {
        if let Some(keys) = hotkeys::shortcut(keystroke) {
            self.capture_keys(keys, cx);
        }
    }

    /// Sets the recording row to a stored combination.
    fn capture_keys(&mut self, keys: String, cx: &mut Context<Self>) {
        let index = match self.capturing.take() {
            None => return,
            Some(Capturing::Row(index)) => index,
            Some(Capturing::Whisper(list)) => {
                self.change_voice(|s| s.bind_whisper(&list, &keys), cx);
                return;
            }
        };
        let Some(store) = self.store(cx) else { return };
        let mut rows = store.voice().rows(&self.audio(cx).ptt_key);
        if let Some(row) = rows.get_mut(index) {
            row.keys = keys;
        }
        self.set_hotkeys(rows, cx);
    }

    /// `Away`: mute carried over, going away when idle, the away message
    /// and muting while away.
    fn overlay_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(store) = self.store(cx) else {
            return small("Sign in to change the overlay.");
        };
        let settings = store.voice();
        let overlay = settings.overlay;
        let mut rows = Vec::new();
        if let Some(why) = super::overlay::problem(cx) {
            rows.push(
                crate::ui::Alert::new("info", why)
                    .kind(crate::ui::alert::AlertKind::Info)
                    .into_any_element(),
            );
        }
        rows.push(
            Switch::new("vs-overlay", overlay.on, "Show the overlay")
                .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                    this.change_voice(|s| s.overlay.on = *on, cx);
                })))
                .into_any_element(),
        );
        rows.push(small(
            "Shows who is in your voice channel and who is talking, over other windows on your main screen, while you are in a voice channel. Clicks go through it.",
        ));
        rows.push(small(
            "It shows over games in a window or in borderless full screen, not in exclusive full screen.",
        ));
        rows.push(small(
            match settings.keys_for(HotkeyAction::ToggleOverlay) {
                Some(keys) => format!("{} shows or hides it.", model::hotkey_label(keys)),
                None => {
                    "To show or hide it from the keyboard, add \"Show or hide overlay\" in Hotkeys."
                        .to_string()
                }
            },
        ));
        let looks = [
            select_field(
                "Corner",
                Select::new(
                    "vs-overlay-corner",
                    OverlayCorner::ALL.map(OverlayCorner::label),
                    OverlayCorner::ALL
                        .iter()
                        .position(|c| *c == overlay.corner)
                        .unwrap_or(0),
                )
                .large()
                .label("Corner")
                .on_change(style::owned(cx.listener(|this, i: &usize, _, cx| {
                    if let Some(corner) = OverlayCorner::ALL.get(*i) {
                        this.change_voice(|s| s.overlay.corner = *corner, cx);
                    }
                }))),
            ),
            field(
                "Size",
                Segmented::new(
                    "vs-overlay-size",
                    OverlaySize::ALL.map(OverlaySize::label),
                    OverlaySize::ALL
                        .iter()
                        .position(|s| *s == overlay.size)
                        .unwrap_or(0),
                )
                .on_change(style::owned(cx.listener(|this, i: &usize, _, cx| {
                    if let Some(size) = OverlaySize::ALL.get(*i) {
                        this.change_voice(|s| s.overlay.size = *size, cx);
                    }
                }))),
            ),
            field(
                format!("Opacity: {}%", overlay.opacity),
                Slider::new(
                    "vs-overlay-opacity",
                    f32::from(overlay.opacity),
                    f32::from(Overlay::FAINTEST),
                    100.,
                )
                .step(5.)
                .label("Opacity")
                .on_change(style::owned(cx.listener(|this, v: &f32, _, cx| {
                    this.change_voice(|s| s.overlay.opacity = v.round() as u8, cx);
                }))),
            ),
            Switch::new(
                "vs-overlay-talking",
                overlay.only_talking,
                "Only show people who are talking",
            )
            .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                this.change_voice(|s| s.overlay.only_talking = *on, cx);
            })))
            .into_any_element(),
        ];
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group("Overlay", rows))
            .child(group("How it looks", looks))
            .into_any_element()
    }

    fn away_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(store) = self.store(cx) else {
            return small("Sign in to change away settings.");
        };
        let prefs = store.away();
        let voice = store.voice();
        let field_entity = match &self.away_message {
            Some(f) => f.clone(),
            None => {
                let f = cx.new(|cx| {
                    TextField::new(cx)
                        .chrome(FieldChrome::Large)
                        .label("Away message")
                        .placeholder("Shown beside your name, such as Back in 5")
                });
                let text = voice.away_message.clone();
                f.update(cx, |f, cx| f.set_value(&text, cx));
                let sub = cx.subscribe(&f, |this: &mut Self, f, e: &FieldEvent, cx| {
                    if !matches!(e, FieldEvent::Changed) {
                        return;
                    }
                    let text: String = f
                        .read(cx)
                        .value()
                        .chars()
                        .take(invid_core::community::AWAY_MAX)
                        .collect();
                    let session = this.session.read(cx);
                    if session.voice_view().is_some() {
                        // Saved by the session, and used for the next away.
                        session.send(Command::Community(Request::AwayMessage(text)));
                    } else {
                        this.change_voice(|s| s.away_message = text, cx);
                    }
                });
                self._subscriptions.push(sub);
                self.away_message = Some(f.clone());
                f
            }
        };
        let _ = window;
        // Not on a server without them; with none, it is kept for the next.
        let statuses = (self.session.read(cx).voice_view())
            .is_none_or(|v| v.community.server.has("member.status"));
        let status = statuses.then(|| {
            let session = self.session.clone();
            (self.status)
                .get_or_insert_with(|| {
                    cx.new(|cx| super::status::StatusEditor::new(session, false, cx))
                })
                .clone()
        });
        let choices: [u16; 6] = [0, 5, 10, 15, 30, 60];
        let names: Vec<String> = choices
            .iter()
            .map(|m| {
                if *m == 0 {
                    "Never".into()
                } else {
                    format!("After {m} minutes")
                }
            })
            .collect();
        let mut names = names;
        let mut minutes: Vec<u16> = choices.to_vec();
        // A value set outside these choices (1.0.0 kept any) stays listed.
        let at = match minutes.iter().position(|m| *m == prefs.minutes) {
            Some(at) => at,
            None => {
                minutes.push(prefs.minutes);
                names.push(format!("After {} minutes", prefs.minutes));
                minutes.len() - 1
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group(
                "Away",
                [
                    Switch::new("vs-remember-mute", voice.remember_mute, "Remember mute and deafen")
                        .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                            this.change_voice(|s| s.remember_mute = *on, cx);
                        })))
                        .into_any_element(),
                    select_field(
                        "Go away when idle",
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::sp(6.))
                            .child(
                                Select::new("vs-away", names, at)
                                    .large()
                                    .label("Go away when idle")
                                    .on_change(style::owned(cx.listener(
                                        move |this, i: &usize, _, cx| {
                                            if let Some(m) = minutes.get(*i).copied() {
                                                this.change_away(|p| p.minutes = m, cx);
                                            }
                                        },
                                    ))),
                            )
                            .child(small(
                                "Idle means no keyboard or mouse input and no talking. You come back as soon as you return.",
                            )),
                    ),
                    field("Away message", field_entity),
                    Switch::new("vs-away-mute", prefs.mute, "Mute and deafen while away")
                        .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                            this.change_away(|p| p.mute = *on, cx);
                        })))
                        .into_any_element(),
                ],
            ))
            .children(status.map(|editor| {
                group(
                    "Custom status",
                    [
                        small("Shown by your name on voice servers, away or not. Unlike the settings above, it changes when you press Save."),
                        editor.into_any_element(),
                    ],
                )
            }))
            .into_any_element()
    }

    /// `VoiceNotifications`: the connected server's, apart from Invid.au's.
    fn notifications_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let after = small(
            "Voice server notifications are separate from Invid.au's messages. Mute all notifications (Messages tab, or the tray menu) silences both.",
        );
        let store = self.store(cx);
        let session = self.session.read(cx);
        let (Some(view), Some(store)) = (session.connected_view(), store) else {
            let items = [
                small("Connect to a server to change its notifications."),
                after,
            ];
            return paragraphs(items.into_iter().chain(self.server_log(cx)));
        };
        let server = view.community.server.id.clone();
        let name = view.community.server.name.clone();
        let prefs = store.notify(&server);
        let send = {
            let session = self.session.clone();
            move |f: &dyn Fn(&mut ServerNotify), p: &ServerNotify, cx: &mut App| {
                let mut p = p.clone();
                f(&mut p);
                session.read(cx).send(Command::Notify(p));
            }
        };
        let send = Rc::new(send);
        let level = |id: NotifyLevel, label: &'static str, about: &'static str| {
            let (send, p) = (send.clone(), prefs.clone());
            let pick: crate::ui::Handler = Rc::new(move |_, cx| send(&|p| p.level = id, &p, cx));
            (label, about, prefs.level == id, pick)
        };
        let levels = vec![
            level(
                NotifyLevel::All,
                "All messages",
                "A notification for every message in the channels you can see.",
            ),
            level(
                NotifyLevel::Mentions,
                "Only @mentions",
                "Only when someone mentions you, your role, @everyone or @here.",
            ),
            level(
                NotifyLevel::Nothing,
                "Nothing",
                "No notifications from this server.",
            ),
        ];
        let switch =
            |id: &'static str, on: bool, label: &'static str, f: fn(&mut ServerNotify, bool)| {
                let (send, p) = (send.clone(), prefs.clone());
                Switch::new(id, on, label)
                    .on_change(move |on: bool, _, cx| send(&|p| f(p, on), &p, cx))
                    .into_any_element()
            };
        let items = [
            group(
                name.clone(),
                [
                    modes("vs-notify", format!("Notifications for {name}"), levels),
                    switch(
                        "vs-everyone",
                        prefs.suppress_everyone,
                        "Suppress @everyone and @here",
                        |p, on| p.suppress_everyone = on,
                    ),
                    switch(
                        "vs-roles",
                        prefs.suppress_roles,
                        "Suppress role mentions",
                        |p, on| p.suppress_roles = on,
                    ),
                    switch(
                        "vs-mute-server",
                        prefs.muted,
                        "Mute this server",
                        |p, on| p.muted = on,
                    ),
                ],
            ),
            after,
        ];
        paragraphs(items.into_iter().chain(self.server_log(cx)))
    }

    /// Server Log Settings: how long the Server log is kept here.
    fn server_log(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let keep = self.store(cx)?.log_keep();
        let this = cx.weak_entity();
        let choices = Select::new(
            "vs-server-log",
            Keep::ALL.map(Keep::label),
            Keep::ALL.iter().position(|k| *k == keep).unwrap_or(1),
        )
        .label("Server Log Settings")
        .on_change(move |at, _, cx| {
            let _ = this.update(cx, |v, cx| {
                let next = Keep::ALL[at];
                if keep.saves() && !next.saves() {
                    v.ask = Some(Ask::StopKeepingLog);
                    cx.notify();
                } else if next != keep {
                    v.keep_log(next, cx);
                }
            });
        });
        let about = if keep.saves() {
            format!(
                "Saved on this computer only, for each server, and encrypted. Choosing a shorter time deletes older lines at once. At most the newest {},{:03} lines are kept for each server; past that the oldest go.",
                MAX_LINES / 1000,
                MAX_LINES % 1000
            )
        } else {
            "The Server log lasts while you're connected, and nothing is saved. The other choices save it on this computer, for each server, and show it again next time.".to_owned()
        };
        Some(group(
            "Server log",
            [select_field("Server Log Settings", choices), small(about)],
        ))
    }

    fn keep_log(&mut self, keep: Keep, cx: &mut Context<Self>) {
        let Some(store) = self.store(cx) else {
            return;
        };
        let failed = |title: &'static str, plain: &'static str, error: io::Error, cx: &mut App| {
            let why =
                crate::debug::io_error(cx, plain, "NativeProfile::set_server_log_keep", &error);
            toast::show(Toast::danger(title, why), cx);
        };
        match store.set_log_keep(keep) {
            Ok(deleted) => cx
                .spawn(async move |_, cx| {
                    if let Err(kind) = deleted.await {
                        cx.update(|cx| {
                            failed(
                                "Couldn't delete all of the saved log",
                                "Invid Desktop tries again within the hour.",
                                kind.into(),
                                cx,
                            )
                        });
                    }
                })
                .detach(),
            Err(error) => failed(
                "Couldn't save the setting",
                "Unlock your keyring and try again.",
                error,
                cx,
            ),
        }
        // An open Server log follows the choice.
        self.session.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `Security`: your devices on the connected server,
    /// resetting this computer's keys there, and the codec credit.
    fn security_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return paragraphs(
                [
                    Some(small("Connect to a server to see your devices there.")),
                    codec_notice(),
                ]
                .into_iter()
                .flatten(),
            );
        };
        let address = Some(session.viewed_address());
        let server = view.community.server.name.clone();
        let label = session.viewed_name();
        let security = view.community.security.clone();
        let mut devices = vcode("devices", "Your devices on this server");
        if security.own_devices.is_empty() {
            devices = devices.child(super::dialogs::muted("None registered yet."));
        }
        let count = security.own_devices.len();
        for (i, d) in security.own_devices.iter().enumerate() {
            let added = invid_core::local_time::date_time(d.created_at as i64);
            let id = d.device_id.clone();
            devices = devices.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(theme::sp(16.))
                    .min_h(theme::sp(36.))
                    .py(theme::sp(4.))
                    .when(i + 1 < count, |d| {
                        d.border_b_1().border_color(theme::BORDER)
                    })
                    .child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .text_color(theme::TEXT_3)
                            .child(format!("Added {added}")),
                    )
                    .child(if d.current {
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .text_color(theme::TEXT_3)
                            .child("This computer")
                            .into_any_element()
                    } else {
                        Button::new(("vs-device-remove", i), "Remove")
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask = Some(Ask::RemoveDevice(id.clone()));
                                cx.notify();
                            }))
                            .into_any_element()
                    }),
            );
        }
        devices = devices.child(super::dialogs::code_hint(
            "Devices unseen for 90 days are removed by the server.",
        ));
        let mut items = vec![
            Some(small(format!(
                "Encryption keys are per server: this is {server}."
            ))),
            Some(devices.into_any_element()),
        ];
        if let Some(address) = address {
            items.push(Some(
                vcode("lock_open", "Reset keys for this server")
                    .child(small(format!(
                        "If this computer's keys for {label} stop working (after {} or a reinstall), give it a new device here. You are reconnected.",
                        if cfg!(target_os = "linux") {
                            "a keyring reset"
                        } else {
                            "a Windows profile change"
                        }
                    )))
                    .child(
                        div().flex().child(
                            Button::new("vs-reset-keys", "Reset keys for this server")
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.ask = Some(Ask::ResetKeys(address.clone()));
                                    cx.notify();
                                })),
                        ),
                    )
                    .into_any_element(),
            ));
        }
        items.push(codec_notice());
        div()
            .flex()
            .flex_col()
            .children(items.into_iter().flatten())
            .into_any_element()
    }

    /// The question a Security button asked, over the dialog.
    fn ask_dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = self.ask.clone()?;
        let confirm = match &ask {
            Ask::RemoveDevice(id) => {
                let added = self
                    .session
                    .read(cx)
                    .connected_view()
                    .and_then(|v| {
                        v.community
                            .security
                            .own_devices
                            .iter()
                            .find(|d| d.device_id == *id)
                            .map(|d| invid_core::local_time::date_time(d.created_at as i64))
                    })
                    .unwrap_or_default();
                Confirm {
                    title: "Remove device".into(),
                    body: format!("Remove the device added {added}? It won't get keys for new messages or voice on this server. If it connects again it is added back as a new device.").into(),
                    label: "Remove".into(),
                }
            }
            Ask::ResetKeys(address) => {
                super::screen::reset_confirm(&self.session.read(cx).name_of_server(address))
            }
            Ask::RemoveWhispers(server, list) => self.remove_whispers(server, list, cx)?,
            Ask::StopKeepingLog => Confirm {
                title: "Stop saving the Server log?".into(),
                body: "This deletes the saved logs of all your servers from this computer. You can't undo this.".into(),
                label: "Delete saved logs".into(),
            },
        };
        let this = cx.entity().downgrade();
        let close = this.clone();
        Some(
            ConfirmDialog::new(
                "vs-confirm",
                confirm,
                move |_, cx| {
                    let _ = close.update(cx, |v, cx| {
                        v.ask = None;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = this.update(cx, |v, cx| {
                        match v.ask.take() {
                            Some(Ask::RemoveDevice(id)) => v
                                .session
                                .update(cx, |s, _| s.request(Request::RemoveDevice(id))),
                            Some(Ask::ResetKeys(address)) => {
                                v.session.update(cx, |s, cx| s.reset_keys_at(address, cx))
                            }
                            Some(Ask::RemoveWhispers(server, list)) => v.change_voice(
                                |s| {
                                    let mut lists = s.whisper_lists(&server).to_vec();
                                    lists.retain(|l| l.id != list);
                                    s.set_whisper_lists(&server, lists);
                                },
                                cx,
                            ),
                            Some(Ask::StopKeepingLog) => v.keep_log(Keep::OnConnection, cx),
                            None => {}
                        }
                        cx.notify();
                    });
                },
            )
            .into_any_element(),
        )
    }
}

/// `.vcode`: a titled section under a rule.
fn vcode(icon: &'static str, title: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(8.))
        .mt(theme::sp(16.))
        .pt(theme::sp(14.))
        .border_t_1()
        .border_color(theme::BORDER)
        .child(super::dialogs::code_title(icon, title))
}

/// `CodecNotice`: on Linux, screen shares use Cisco's OpenH264, which the
/// app downloads, and Cisco's terms ask for this credit.
fn codec_notice() -> Option<AnyElement> {
    cfg!(target_os = "linux").then(|| {
        small(
            "Screen shares use the OpenH264 Video Codec provided by Cisco Systems, Inc. Invid Desktop downloads it from Cisco the first time you watch or share a screen, and checks it before use.",
        )
    })
}

impl Render for VoicePrefs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            "sounds" => self.sounds_tab(cx),
            "hotkeys" => self.hotkeys_tab(window, cx),
            "overlay" => self.overlay_tab(cx),
            "away" => self.away_tab(window, cx),
            "notifications" => self.notifications_tab(cx),
            "security" => self.security_tab(cx),
            _ => self.audio_tab(cx),
        };
        let ask = self.ask_dialog(cx);
        let editor = (self.tab == "hotkeys")
            .then(|| self.whisper_editor(cx))
            .flatten();
        if self.capturing.is_none() {
            self.caps_lock = Some(window.capslock().on);
        }
        div()
            .id("voice-settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::record))
            .on_any_mouse_down(cx.listener(Self::record_button))
            .on_modifiers_changed(cx.listener(Self::record_caps_lock))
            .w_full()
            .child(body)
            .children(ask)
            .children(editor)
    }
}

#[cfg(test)]
mod meter_tests {
    use super::*;

    #[test]
    fn the_meter_and_the_activation_slider_share_one_scale() {
        assert_eq!(meter_share(METER_MIN), 0.);
        assert_eq!(meter_share(METER_MAX), 1.);
        assert_eq!(meter_share(-35.), 0.5);
        assert_eq!(meter_share(-100.), 0.);
        assert_eq!(meter_share(6.), 1.);
    }

    #[test]
    fn packs_carry_1_0_0_s_names() {
        assert_eq!(pack_name("off", "Off"), "No sounds");
        assert_eq!(pack_name("tones", "Tones"), "Tones");
    }
}
