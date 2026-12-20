//! A voice message as the website draws one (voicePlayer.js, voiceWave.js,
//! the composer's recorder): a play dot, 50 bars to seek in, the time and a
//! speed button; and the recording bar shown in place of the message box.
//! Direct messages and voice-server channels both draw them from here.
use crate::theme::{self, sp};
use crate::ui::{Button, Icon, Keyboard as _};
use gpui::{
    AnimationExt, AnyElement, App, Bounds, ClickEvent, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, SharedString, Window, div, prelude::*, relative,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    time::Duration,
};

pub const BARS: usize = 50;
const BAR_MIN: f32 = 3.;
const BAR_RANGE: f32 = 19.;
const SPEEDS: [f32; 3] = [1., 1.5, 2.];

/// The speed notes play at, kept while the app is open (the website keeps
/// it in the browser). f32 bits.
static SPEED: AtomicU32 = AtomicU32::new(0x3f80_0000);

pub fn speed() -> f32 {
    f32::from_bits(SPEED.load(Relaxed))
}

/// Moves to the next speed and returns it.
pub fn next_speed() -> f32 {
    let now = speed();
    let next = SPEEDS
        .iter()
        .position(|s| (*s - now).abs() < 0.01)
        .map_or(1., |i| SPEEDS[(i + 1) % SPEEDS.len()]);
    SPEED.store(next.to_bits(), Relaxed);
    next
}

/// `formatSeconds`: whole seconds as m:ss.
pub fn clock(seconds: f64) -> String {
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

/// `barHeights`: 3 to 22 px each, from up to 64 peaks of 0 to 100, or the
/// placeholder for `seed` without them.
pub fn bar_heights(waveform: &[u8], seed: u64, n: usize) -> Vec<f32> {
    if (1..=64).contains(&waveform.len()) {
        return resample(waveform, n)
            .into_iter()
            .map(|v| (BAR_MIN + (v as f32 / 100.).max(0.08) * BAR_RANGE).round())
            .collect();
    }
    placeholder(seed, n)
        .into_iter()
        .map(|h| (BAR_MIN + h * BAR_RANGE).round())
        .collect()
}

pub fn speed_label(rate: f32) -> &'static str {
    if rate >= 2. {
        "2×"
    } else if rate >= 1.5 {
        "1.5×"
    } else {
        "1×"
    }
}

/// Where a note stands, for drawing it.
pub struct Note {
    /// Unique among the notes on screen, for element ids.
    pub element: usize,
    pub bars: Vec<f32>,
    /// This note is the one playing or paused.
    pub active: bool,
    pub playing: bool,
    /// Fetching before it plays.
    pub loading: bool,
    /// Seconds played and in all, once it plays.
    pub at: f64,
    pub total: f64,
    /// Its length as sent, shown before it plays.
    pub duration: Option<f64>,
    /// Sending (false) or not sent (true); None once sent.
    pub sending: Option<bool>,
}

/// A press, drag or release on the bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seek {
    Down,
    Move,
    Up,
}

pub type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type SeekHandler = Rc<dyn Fn(Seek, f32, &mut Window, &mut App)>;

/// What the note's controls do. `seek` gets the place from 0 to 1.
#[derive(Default)]
pub struct Handlers {
    pub toggle: Option<Click>,
    pub seek: Option<SeekHandler>,
    pub speed: Option<Click>,
}

/// `.dm-voice`: one note.
pub fn note(n: Note, on: Handlers) -> AnyElement {
    let Note {
        element,
        bars,
        active,
        playing,
        loading,
        at,
        total,
        duration,
        sending,
    } = n;
    let playing = playing || loading;
    let duration = duration.filter(|_| total <= 0.).unwrap_or(total);
    let played = if active && total > 0. {
        ((at / total).clamp(0., 1.) * bars.len() as f64).round() as usize
    } else {
        0
    };
    let failed = sending == Some(true);
    let time = match sending {
        Some(true) => "Not sent · Retry".to_owned(),
        Some(false) => "Sending…".to_owned(),
        None if active => clock(at),
        None if duration > 0. => clock(duration),
        None => "--:--".to_owned(),
    };
    let (glyph, label) = match (sending, playing) {
        (Some(false), _) => ("arrow_upward", "Sending voice message"),
        (Some(true), _) => ("refresh", "Retry sending voice message"),
        (None, true) => ("pause", "Pause voice message"),
        (None, false) => ("play_arrow", "Play voice message"),
    };
    let dim = loading || sending.is_some();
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
        .when(sending != Some(false), |d| {
            d.cursor_pointer()
                .hover(|s| s.border_1().border_color(theme::CONTROL_HOVER))
        })
        .child(Icon::new(glyph).size(sp(20.)).color(theme::TEXT));
    let toggle = match on.toggle {
        Some(f) if sending != Some(false) => toggle.on_click(f),
        _ => toggle,
    };
    let place: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
    let measured = place.clone();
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
                move |bounds, _, _| measured.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
    let fraction = move |x: Pixels| {
        place.get().map(|b| {
            let width = f32::from(b.size.width).max(1.);
            (f32::from(x - b.origin.x) / width).clamp(0., 1.)
        })
    };
    let wave = match on.seek.filter(|_| sending.is_none()) {
        Some(seek) => {
            let (down, moved, up) = (seek.clone(), seek.clone(), seek);
            let (at_down, at_move) = (fraction.clone(), fraction);
            wave.on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                if let Some(f) = at_down(e.position.x) {
                    down(Seek::Down, f, w, cx);
                }
            })
            .on_mouse_move(move |e: &MouseMoveEvent, w, cx| {
                if e.pressed_button == Some(MouseButton::Left)
                    && let Some(f) = at_move(e.position.x)
                {
                    moved(Seek::Move, f, w, cx);
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, w, cx| up(Seek::Up, 0., w, cx))
        }
        None => wave,
    };
    let speed_button = active.then(|| {
        let button = div()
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
            .child(speed_label(speed()));
        match on.speed {
            Some(f) => button.on_click(f),
            None => button,
        }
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

/// `.inbox-composer-recording`: in place of the box while recording, with
/// the seconds so far, the microphone's level from 0 to 1, and whether
/// Stop and send was already pressed.
pub fn recording_bar(
    elapsed: f64,
    level: f32,
    ending: bool,
    still: bool,
    cancel: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    stop: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let level = level.clamp(0., 1.);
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
                .child(format!("Recording {}", clock(elapsed))),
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
                .on_click(cancel),
        )
        .child(
            Button::new("recording-stop", "Stop and send")
                .small()
                .primary()
                .icon_filled("stop")
                .disabled(ending)
                .on_click(stop),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_match_the_website() {
        let bars = bar_heights(&[0, 50, 100], 1, BARS);
        assert_eq!(bars.len(), BARS);
        assert!(bars.iter().all(|h| (3. ..=22.).contains(h)));
        assert_eq!(bars[BARS - 1], 22.);
        // No peaks: the same placeholder for the same note.
        assert_eq!(bar_heights(&[], 7, BARS), bar_heights(&[], 7, BARS));
        assert_ne!(bar_heights(&[], 7, BARS), bar_heights(&[], 8, BARS));
    }

    #[test]
    fn clock_reads_like_the_website() {
        assert_eq!(clock(0.), "0:00");
        assert_eq!(clock(20.9), "0:20");
        assert_eq!(clock(61.9), "1:01");
        assert_eq!(clock(120.), "2:00");
        assert_eq!(clock(-3.), "0:00");
    }
}
