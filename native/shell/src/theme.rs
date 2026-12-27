//! Every value from 1.0.0's `src/styles/tokens.css`, plus the sizes that
//! `base.css` and `docs/frontend/design-system.md` repeat. Screens take their
//! colours and sizes from here, never from literals.
use crate::assets;
use gpui::{
    BoxShadow, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, Hsla, Pixels, Rems, Rgba,
    point, px,
};

const fn hex(value: u32) -> Rgba {
    Rgba {
        r: ((value >> 16) & 0xff) as f32 / 255.0,
        g: ((value >> 8) & 0xff) as f32 / 255.0,
        b: (value & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

const fn alpha(value: u32, a: f32) -> Rgba {
    let mut colour = hex(value);
    colour.a = a;
    colour
}

// Surfaces, lowest first.
pub const CANVAS: Rgba = hex(0x0b0b0c);
pub const SUNKEN: Rgba = hex(0x0f0f10);
pub const SURFACE: Rgba = hex(0x141415);
pub const RAISED: Rgba = hex(0x1b1b1d);
pub const OVERLAY: Rgba = hex(0x232325);
pub const MUTED_FILL: Rgba = hex(0x26262a);

// Text.
pub const TEXT: Rgba = hex(0xf4f4f5);
pub const TEXT_2: Rgba = hex(0xd4d4d8);
pub const TEXT_3: Rgba = hex(0x8b8b91);
pub const DISABLED: Rgba = hex(0x5e5e64);
pub const WHITE: Rgba = hex(0xffffff);

// Accent and states.
pub const ACCENT: Rgba = hex(0xf22043);
pub const ACCENT_HOVER: Rgba = hex(0xd01a3a);
pub const ACCENT_TEXT: Rgba = hex(0xff5c78);
pub const ACCENT_TINT: Rgba = alpha(0xf22043, 0.12);
pub const ACCENT_LINE: Rgba = alpha(0xf22043, 0.45);
pub const DANGER_TEXT: Rgba = hex(0xff8a9e);
pub const INFO: Rgba = hex(0x7fb0f0);
pub const INFO_TINT: Rgba = alpha(0x3b7dd8, 0.12);
pub const INFO_LINE: Rgba = alpha(0x3b7dd8, 0.45);
pub const WARN: Rgba = hex(0xfbbf24);
pub const WARN_TINT: Rgba = alpha(0xfbbf24, 0.12);
pub const ONLINE: Rgba = hex(0x4ade80);
pub const ONLINE_TINT: Rgba = alpha(0x4ade80, 0.12);

// Code in a message, on `SURFACE`: each at least 4.5:1 there.
pub const SYNTAX_KEYWORD: Rgba = hex(0xc4a1ff);
pub const SYNTAX_STRING: Rgba = hex(0xa5d97a);
pub const SYNTAX_NUMBER: Rgba = hex(0xf5a56b);
pub const SYNTAX_COMMENT: Rgba = TEXT_3;
pub const SYNTAX_NAME: Rgba = INFO;
pub const SYNTAX_TYPE: Rgba = hex(0x5fd3d8);
pub const SYNTAX_ADDED: Rgba = ONLINE;
pub const SYNTAX_REMOVED: Rgba = DANGER_TEXT;
pub const SYNTAX_HEADING: Rgba = WARN;

// Lines.
pub const BORDER: Rgba = hex(0x232325);
pub const CONTROL_BORDER: Rgba = hex(0x2e2e31);
pub const CONTROL_HOVER: Rgba = hex(0x45454a);
/// `--ui-focus-ring`: a 3px ring of the accent at 25%.
pub const FOCUS_RING: Rgba = alpha(0xf22043, 0.25);
pub const SELECTION: Rgba = alpha(0xf22043, 0.35);
/// The dialog backdrop, `rgb(0 0 0 / 60%)`. 1.0.0 also blurred it by 3px,
/// which GPUI cannot do.
pub const SCRIM: Rgba = alpha(0x000000, 0.6);
/// Behind a video (`.vattach--video video { background: #000 }`).
pub const VIDEO_BACKDROP: Rgba = hex(0x000000);
/// The shade under a video's controls, as Chromium's player draws it.
pub const VIDEO_SHADE: Rgba = alpha(0x000000, 0.6);
/// Where that shade fades out, at the top of the controls.
pub const VIDEO_SHADE_CLEAR: Rgba = alpha(0x000000, 0.);
/// The log-in card's busy cover, `rgb(20 20 21 / 92%)`.
pub const BUSY_COVER: Rgba = alpha(0x141415, 0.92);
/// The drop zone over a conversation, `rgb(11 11 12 / 95%)`.
pub const DROP_COVER: Rgba = alpha(0x0b0b0c, 0.95);

/// 1rem at 100% scale. Sizes are written as their pixels at 100% through
/// [`sp`], which turns them into rems; the root sets the window's rem size to
/// `REM * scale`, so the whole interface follows the scale setting and 100%
/// is exactly the pixels written.
pub const REM: f32 = 16.;

/// `n` pixels at 100% scale, as rems that follow the interface scale.
pub const fn sp(n: f32) -> Rems {
    Rems(n / REM)
}

/// The pixels at 100% scale that `r` stands for, for arithmetic before
/// turning the result back into rems with [`sp`].
pub const fn design(r: Rems) -> f32 {
    r.0 * REM
}

/// `n` pixels at 100% scale in this window's current scale, for the few
/// places that need `Pixels` (canvas maths, breakpoints, list measurements).
pub fn scaled(n: f32, window: &gpui::Window) -> Pixels {
    sp(n).to_pixels(window.rem_size())
}

// Radii.
pub const RADIUS_CONTROL: Rems = sp(4.);
pub const RADIUS_PANEL: Rems = sp(6.);
pub const RADIUS_PILL: Rems = sp(999.);

// Fixed heights and widths.
pub const NAV_HEIGHT: Rems = sp(64.);
pub const PANE_HEAD: Rems = sp(72.);
pub const CONTROL_SM: Rems = sp(28.);
pub const CONTROL: Rems = sp(36.);
pub const CONTROL_LG: Rems = sp(44.);
/// The server rail, left of every screen.
pub const RAIL_WIDTH: Rems = sp(72.);
pub const SIDEBAR_WIDTH: Rems = sp(300.);
pub const DETAILS_WIDTH: Rems = sp(300.);
pub const DIALOG_WIDTH: Rems = sp(520.);
pub const ICON: Rems = sp(20.);

// Window.
pub const WINDOW_DEFAULT: (f32, f32) = (1280., 800.);
pub const WINDOW_MIN: (f32, f32) = (940., 600.);
/// Width of the invisible band at the window's edges that resizes it.
pub const RESIZE_EDGE: Pixels = gpui::px(6.);

// Type sizes from base.css and the design system.
pub const TEXT_BODY: Rems = sp(14.);
pub const TEXT_CONTROL: Rems = sp(13.);
pub const TEXT_META: Rems = sp(12.);
pub const TEXT_OVERLINE: Rems = sp(11.);
pub const TEXT_TITLE: Rems = sp(20.);
pub const TEXT_LOGIN_TITLE: Rems = sp(28.);
/// `body { line-height: 1.5 }`.
pub const LINE_HEIGHT: f32 = 1.5;
/// Overlines: 0.1em tracking, 1.4 line height.
pub const OVERLINE_TRACKING: f32 = 0.1;
pub const OVERLINE_LINE_HEIGHT: f32 = 1.4;
/// `.display-title`: 0.02em tracking, 1.2 line height.
pub const DISPLAY_TRACKING: f32 = 0.02;
pub const DISPLAY_LINE_HEIGHT: f32 = 1.2;

/// Stacking for everything over the page (`--ui-z-*`), lowest first. Used as
/// `deferred` priorities, so a higher value paints over a lower one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Z {
    /// Menus and pickers anchored in the page.
    Popover = 30,
    TitleBar = 50,
    /// The reaction picker, which may reach up over the title bar.
    Floating = 55,
    /// Dialogs and their backdrop.
    Dialog = 60,
    /// Photo and image viewers.
    Viewer = 65,
    /// The update card opened from the tray menu.
    Overlay = 75,
    /// The right-click menu.
    Menu = 80,
    /// Toasts, over everything.
    Toast = 90,
}

impl Z {
    pub const fn priority(self) -> usize {
        self as usize
    }
}

pub fn colour(value: Rgba) -> Hsla {
    value.into()
}

/// `font-variant-numeric: tabular-nums`: every digit as wide, and Inter's
/// "1" with its foot, for counts and times.
pub fn tabular_nums() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

fn font(family: &'static str, weight: FontWeight) -> Font {
    Font {
        family: family.into(),
        features: FontFeatures::default(),
        fallbacks: Some(FontFallbacks::from_fonts(vec![assets::FONT_EMOJI.into()])),
        weight,
        style: FontStyle::Normal,
    }
}

/// Inter at a weight (`--ui-font-ui`), with the emoji face behind it.
pub fn ui_font(weight: FontWeight) -> Font {
    font(assets::FONT_UI, weight)
}

/// The system's monospace face (`--ui-font-mono`: ui-monospace, Menlo,
/// Consolas, monospace), for the version under the start-up card.
pub fn mono_font() -> Font {
    #[cfg(target_os = "windows")]
    const FAMILY: &str = "Consolas";
    #[cfg(target_os = "macos")]
    const FAMILY: &str = "Menlo";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    const FAMILY: &str = "DejaVu Sans Mono";
    font(FAMILY, FontWeight::NORMAL)
}

/// Saira Condensed 700 (`--ui-font-display`).
pub fn display_font() -> Font {
    font(assets::FONT_DISPLAY, FontWeight::BOLD)
}

/// Causten Bold (`--ui-font-brand`), the wordmark.
pub fn brand_font() -> Font {
    font(assets::FONT_BRAND, FontWeight::BOLD)
}

/// Whether 1.0.0's WebView placed this font's glyphs on whole-pixel
/// advances. It does so for fonts with hinting instructions, which Saira
/// and Causten have and Inter does not; `Spaced` copies it.
pub fn whole_pixel_advances(font: &Font) -> bool {
    font.family == assets::FONT_DISPLAY || font.family == assets::FONT_BRAND
}

/// A CSS shadow. GPUI's blur radius is the Gaussian's sigma, half of CSS's.
fn shadow(y: f32, blur: f32, a: f32) -> BoxShadow {
    BoxShadow {
        color: colour(alpha(0, a)),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur / 2.),
        spread_radius: px(0.),
        inset: false,
    }
}

/// `--ui-shadow-pop`: popovers, menus, toasts, a message's toolbar.
pub fn shadow_pop() -> Vec<BoxShadow> {
    vec![shadow(8., 24., 0.5)]
}

/// `--ui-shadow-dialog`: dialogs and cards.
pub fn shadow_dialog() -> Vec<BoxShadow> {
    vec![shadow(24., 64., 0.6)]
}

/// `--ui-focus-ring` on a focused field.
pub fn focus_ring() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: colour(FOCUS_RING),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(3.),
        inset: false,
    }]
}

/// `:focus-visible` on a custom control: a 2px accent line inside its edge
/// (an outer one would fill a control without a background).
pub fn keyboard_ring() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: colour(ACCENT),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: true,
    }]
}

/// The 2px left edge of a mention or a selected row: `inset 2px 0 0 colour`.
pub fn inset_left(colour_value: Rgba) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: colour(colour_value),
        offset: point(px(2.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's contrast between two solid colours.
    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let light = |c: Rgba| {
            let part = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b) + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn code_is_readable_on_its_block() {
        assert!((contrast(WHITE, hex(0)) - 21.).abs() < 0.01);
        for (name, colour) in [
            ("plain", TEXT_2),
            ("keyword", SYNTAX_KEYWORD),
            ("string", SYNTAX_STRING),
            ("number", SYNTAX_NUMBER),
            ("comment", SYNTAX_COMMENT),
            ("name", SYNTAX_NAME),
            ("type", SYNTAX_TYPE),
            ("added", SYNTAX_ADDED),
            ("removed", SYNTAX_REMOVED),
            ("heading", SYNTAX_HEADING),
        ] {
            let ratio = contrast(colour, SURFACE);
            println!("{name}: {ratio:.1}");
            assert!(ratio >= 4.5, "{name}: {ratio}");
        }
    }
}
