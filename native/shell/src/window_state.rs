//! Main window placement persistence and hidden-window redraw gating.
//!
//! The pure parts (parse, sanitise, resolve against displays, atomic save) have
//! no GPUI dependency and are unit tested. `Tracker` wires them into a window.
use gpui::{
    App, AppContext, Bounds, Context, Entity, Pixels, Subscription, Task, Window, WindowBounds,
    bounds, point, px, size,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

pub const FILE: &str = "window-state.json";
const DEBOUNCE: Duration = Duration::from_millis(600);
const MAX_FILE: u64 = 4096;
/// Smallest usable window, and the part of the title area that must stay on a display.
const MIN_W: f32 = crate::theme::WINDOW_MIN.0;
const MIN_H: f32 = crate::theme::WINDOW_MIN.1;
const MIN_VISIBLE: f32 = 100.0;
pub const DEFAULT_SIZE: (f32, f32) = crate::theme::WINDOW_DEFAULT;

/// A plain rectangle in logical pixels (the same space GPUI reports).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn finite(&self) -> bool {
        [self.x, self.y, self.w, self.h]
            .iter()
            .all(|v| v.is_finite() && v.abs() < 1.0e6)
    }
    fn overlap(&self, other: &Rect) -> f32 {
        let w = (self.x + self.w).min(other.x + other.w) - self.x.max(other.x);
        let h = (self.y + self.h).min(other.y + other.h) - self.y.max(other.y);
        if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
    }
}

/// Restore (non-maximised) rectangle plus whether to start maximised.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub rect: Rect,
    pub maximised: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// Use the saved (clamped) rectangle.
    Restore(Saved),
    /// Nothing usable saved: centre the default size on the primary display.
    Default,
}

pub fn parse(bytes: &[u8]) -> Option<Saved> {
    let saved: Saved = serde_json::from_slice(bytes).ok()?;
    (saved.rect.finite() && saved.rect.w > 0.0 && saved.rect.h > 0.0).then_some(saved)
}

pub fn load(dir: &Path) -> Option<Saved> {
    use io::Read;
    let mut bytes = Vec::new();
    fs::File::open(dir.join(FILE))
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    parse(&bytes)
}

/// Atomic: write a sibling temp file, flush it, then rename over the target.
pub fn save(dir: &Path, saved: &Saved) -> io::Result<()> {
    let bytes = serde_json::to_vec(saved).map_err(io::Error::other)?;
    let tmp = dir.join(format!("{FILE}.tmp"));
    let mut file = fs::File::create(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, dir.join(FILE)).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Pick the display holding most of the window; reject if too little is on any display.
/// Clamp the size to that display and shift the window fully onto it.
pub fn resolve(saved: Option<Saved>, displays: &[Rect]) -> Placement {
    let Some(saved) = saved else {
        return Placement::Default;
    };
    let r = saved.rect;
    let best = displays
        .iter()
        .filter(|d| d.finite() && d.w > 0.0 && d.h > 0.0)
        .map(|d| (d, r.overlap(d)))
        .filter(|(_, area)| *area >= MIN_VISIBLE.min(r.w) * MIN_VISIBLE.min(r.h))
        .max_by(|a, b| a.1.total_cmp(&b.1));
    let Some((d, _)) = best else {
        return Placement::Default;
    };
    let w = r.w.clamp(MIN_W.min(d.w), d.w);
    let h = r.h.clamp(MIN_H.min(d.h), d.h);
    let x = r.x.clamp(d.x, d.x + d.w - w);
    let y = r.y.clamp(d.y, d.y + d.h - h);
    Placement::Restore(Saved {
        rect: Rect { x, y, w, h },
        maximised: saved.maximised,
    })
}

fn to_rect(b: Bounds<Pixels>) -> Rect {
    Rect {
        x: b.origin.x.as_f32(),
        y: b.origin.y.as_f32(),
        w: b.size.width.as_f32(),
        h: b.size.height.as_f32(),
    }
}

fn to_bounds(r: Rect) -> Bounds<Pixels> {
    bounds(point(px(r.x), px(r.y)), size(px(r.w), px(r.h)))
}

/// Capture the current window. Fullscreen is stored as its restore rectangle.
pub fn capture(window: &Window) -> Saved {
    match window.window_bounds() {
        WindowBounds::Windowed(b) | WindowBounds::Fullscreen(b) => Saved {
            rect: to_rect(b),
            maximised: false,
        },
        WindowBounds::Maximized(b) => Saved {
            rect: to_rect(b),
            maximised: true,
        },
    }
}

/// Bounds to open the first window with: restored when possible, else centred default.
pub fn initial_bounds(dir: Option<&Path>, cx: &App) -> WindowBounds {
    let displays: Vec<Rect> = cx.displays().iter().map(|d| to_rect(d.bounds())).collect();
    match resolve(dir.and_then(load), &displays) {
        Placement::Restore(s) if s.maximised => WindowBounds::Maximized(to_bounds(s.rect)),
        Placement::Restore(s) => WindowBounds::Windowed(to_bounds(s.rect)),
        Placement::Default => WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1)),
            cx,
        )),
    }
}

/// Shared "is the window being presented" flag. Periodic UI refresh (timers,
/// speaking indicators, polling) must go through `notify_if_visible`; network
/// and voice work should never consult it.
#[derive(Clone)]
pub struct UiGate(Rc<Cell<bool>>);

impl UiGate {
    pub fn is_visible(&self) -> bool {
        self.0.get()
    }
    /// `cx.notify()` unless the window is minimised or fully hidden. The
    /// tracker repaints once when the window becomes visible again.
    pub fn notify_if_visible<T: 'static>(&self, cx: &mut Context<T>) {
        if self.0.get() {
            cx.notify();
        }
    }
}

/// Keep alive (store in the root view) to persist window placement.
pub struct Tracker {
    dir: Option<PathBuf>,
    gate: UiGate,
    pending: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl Tracker {
    pub fn new(window: &mut Window, cx: &mut App, dir: Option<PathBuf>) -> Entity<Self> {
        let gate = UiGate(Rc::new(Cell::new(window.is_visible())));
        let flag = gate.0.clone();
        let visibility = window.observe_window_visibility(move |state, window, _| {
            flag.set(state.is_visible());
            if state.is_visible() {
                // Repaint once on restore; nothing was drawn while hidden.
                window.refresh();
            }
        });
        let close_dir = dir.clone();
        window.on_window_should_close(cx, move |window, _| {
            // A minimised window can report meaningless bounds; keep the last good save.
            if let (Some(dir), true) = (&close_dir, window.is_visible()) {
                let _ = save(dir, &capture(window));
            }
            true
        });
        cx.new(|cx| {
            let bounds = cx.observe_window_bounds(window, |this: &mut Self, window, cx| {
                this.schedule(window, cx)
            });
            Self {
                dir,
                gate,
                pending: None,
                _subs: vec![visibility, bounds],
            }
        })
    }

    pub fn gate(&self) -> UiGate {
        self.gate.clone()
    }

    /// Debounce: replacing the task drops (cancels) the previous timer.
    fn schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dir.is_none() {
            return;
        }
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update_in(cx, |this, window, _| {
                this.pending = None;
                if let (Some(dir), true) = (&this.dir, window.is_visible()) {
                    let _ = save(dir, &capture(window));
                }
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D1: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1920.0,
        h: 1080.0,
    };
    const D2: Rect = Rect {
        x: 1920.0,
        y: 0.0,
        w: 1280.0,
        h: 1024.0,
    };
    fn saved(x: f32, y: f32, w: f32, h: f32) -> Saved {
        Saved {
            rect: Rect { x, y, w, h },
            maximised: false,
        }
    }

    #[test]
    fn parse_roundtrip_and_rejects_garbage() {
        let s = saved(10.0, 20.0, 800.0, 600.0);
        assert_eq!(parse(&serde_json::to_vec(&s).unwrap()), Some(s));
        for bad in [
            &b""[..],
            b"{",
            b"[]",
            br#"{"rect":{"x":0,"y":0,"w":0,"h":5},"maximised":false}"#,
            br#"{"rect":{"x":1e30,"y":0,"w":5,"h":5},"maximised":false}"#,
            br#"{"rect":{"x":0,"y":0,"w":-5,"h":5},"maximised":false}"#,
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn restores_inside_display_unchanged() {
        let s = saved(100.0, 100.0, 1000.0, 700.0);
        assert_eq!(resolve(Some(s), &[D1]), Placement::Restore(s));
        // An old, smaller window grows to the minimum.
        let Placement::Restore(r) = resolve(Some(saved(100.0, 100.0, 480.0, 560.0)), &[D1]) else {
            panic!()
        };
        assert_eq!((r.rect.w, r.rect.h), (940.0, 600.0));
    }

    #[test]
    fn no_save_or_no_displays_is_default() {
        assert_eq!(resolve(None, &[D1]), Placement::Default);
        assert_eq!(
            resolve(Some(saved(0.0, 0.0, 500.0, 500.0)), &[]),
            Placement::Default
        );
    }

    #[test]
    fn removed_monitor_falls_back() {
        // Saved on the second display, which is gone.
        let s = saved(2500.0, 100.0, 800.0, 600.0);
        assert_eq!(resolve(Some(s), &[D1]), Placement::Default);
        assert!(matches!(resolve(Some(s), &[D1, D2]), Placement::Restore(_)));
        // Only a sliver on screen is also rejected.
        assert_eq!(
            resolve(Some(saved(1900.0, 1070.0, 800.0, 600.0)), &[D1]),
            Placement::Default
        );
    }

    #[test]
    fn clamps_size_and_pulls_onto_display() {
        let Placement::Restore(r) = resolve(Some(saved(-50.0, -20.0, 5000.0, 4000.0)), &[D1])
        else {
            panic!()
        };
        assert_eq!(r.rect, D1);
        let Placement::Restore(r) = resolve(Some(saved(1500.0, 800.0, 1000.0, 700.0)), &[D1])
        else {
            panic!()
        };
        assert_eq!(
            r.rect,
            Rect {
                x: 920.0,
                y: 380.0,
                w: 1000.0,
                h: 700.0
            }
        );
    }

    #[test]
    fn picks_display_with_most_overlap_and_keeps_maximised() {
        let mut s = saved(1800.0, 100.0, 800.0, 600.0);
        s.maximised = true;
        let Placement::Restore(r) = resolve(Some(s), &[D1, D2]) else {
            panic!()
        };
        assert!(r.maximised);
        assert_eq!(r.rect.x, D2.x); // mostly on D2, pulled fully onto it
    }

    #[test]
    fn save_is_atomic_and_loads_back() {
        let dir = tempfile::tempdir().unwrap();
        let a = saved(1.0, 2.0, 640.0, 480.0);
        save(dir.path(), &a).unwrap();
        assert_eq!(load(dir.path()), Some(a));
        let b = Saved {
            maximised: true,
            ..a
        };
        save(dir.path(), &b).unwrap();
        assert_eq!(load(dir.path()), Some(b));
        assert!(!dir.path().join(format!("{FILE}.tmp")).exists());
        fs::write(dir.path().join(FILE), b"junk").unwrap();
        assert_eq!(load(dir.path()), None);
        fs::write(dir.path().join(FILE), vec![b' '; 5000]).unwrap();
        assert_eq!(load(dir.path()), None);
        assert_eq!(load(&dir.path().join("missing")), None);
    }
}
