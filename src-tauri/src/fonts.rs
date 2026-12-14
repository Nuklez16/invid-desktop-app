//! Keeps WebKitGTK away from the system's colour fonts on Linux.
//!
//! WebKitGTK draws text with Skia, and some of its builds stop the whole app
//! on the first COLRv1 colour glyph they draw: an assertion in Skia's
//! `colrv1_configure_skpaint` reads the first stop of a colour gradient that
//! has none. Newer Noto Color Emoji is a COLRv1 font, so one emoji on screen
//! was enough. The app draws emoji with its own Twemoji font (COLR version 0,
//! `src/styles/fonts.css`); this stops fontconfig from offering WebKit any
//! system colour font when a character falls back. Fonts loaded by the page
//! itself don't go through fontconfig, so Twemoji is unaffected.
//!
//! It works by pointing `FONTCONFIG_FILE` at a small file that includes the
//! configuration fontconfig would have read anyway, then rejects every font
//! whose `color` property is true. The web process inherits the variable.
//! `INVID_SYSTEM_COLOUR_FONTS=1` leaves the configuration alone, to compare.

use std::path::PathBuf;

/// Call first thing, before GTK, WebKit or any other thread starts.
pub fn avoid_system_colour_fonts() {
    if std::env::var_os("INVID_SYSTEM_COLOUR_FONTS").is_some() {
        return;
    }
    let base = std::env::var_os("FONTCONFIG_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/fonts/fonts.conf"));
    // The per-user runtime folder when there is one: private, and cleared at sign-out.
    let folder = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let file = folder.join("invid-desktop-fonts.conf");
    if std::fs::write(&file, config(&base.to_string_lossy())).is_err() {
        return;
    }
    // SAFETY: called at the top of `run`, before any other thread exists.
    unsafe { std::env::set_var("FONTCONFIG_FILE", &file) };
}

fn config(base: &str) -> String {
    let base = base
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    format!(
        r#"<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<!-- Written by Invid Desktop at start-up (src-tauri/src/fonts.rs). -->
<fontconfig>
  <include ignore_missing="yes">{base}</include>
  <selectfont>
    <rejectfont>
      <pattern><patelt name="color"><bool>true</bool></patelt></pattern>
    </rejectfont>
  </selectfont>
</fontconfig>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::config;

    #[test]
    fn includes_the_usual_configuration_and_rejects_colour_fonts() {
        let text = config("/etc/fonts/fonts.conf");
        assert!(text.contains(r#"<include ignore_missing="yes">/etc/fonts/fonts.conf</include>"#));
        assert!(text.contains(r#"<patelt name="color"><bool>true</bool></patelt>"#));
    }

    #[test]
    fn a_path_is_escaped_for_xml() {
        assert!(config("/opt/a&b<c>/fonts.conf").contains("/opt/a&amp;b&lt;c&gt;/fonts.conf"));
    }
}
