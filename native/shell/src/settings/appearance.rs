//! Local appearance preferences for the main GPUI window.
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

const FILE: &str = "native-display-v1.json";
const MAX_FILE_BYTES: u64 = 1024;
const DEFAULT_SCALE: u16 = 100;
pub(crate) const SCALES: [u16; 6] = [80, 90, DEFAULT_SCALE, 110, 125, 150];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct DisplayPreferences {
    scale: u16,
    reduce_motion: bool,
}

impl Default for DisplayPreferences {
    fn default() -> Self {
        Self {
            scale: DEFAULT_SCALE,
            reduce_motion: false,
        }
    }
}

impl DisplayPreferences {
    pub(crate) fn load(folder: &Path) -> Self {
        let read = || {
            let mut data = Vec::new();
            File::open(folder.join(FILE))
                .ok()?
                .take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut data)
                .ok()?;
            if data.len() as u64 > MAX_FILE_BYTES {
                return None;
            }
            serde_json::from_slice::<Self>(&data).ok()
        };
        let mut display = read().unwrap_or_default();
        if !SCALES.contains(&display.scale) {
            display.scale = DEFAULT_SCALE;
        }
        display
    }

    pub(crate) fn save(self, folder: &Path) -> io::Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(temporary.as_file_mut(), &self)?;
        temporary.as_file().sync_all()?;
        temporary.persist(folder.join(FILE))?;
        Ok(())
    }

    /// Makes every window follow this scale (see `state::UiScale`).
    pub(crate) fn apply_scale(self, cx: &mut gpui::App) {
        invid_shell::state::UiScale::set(f32::from(self.scale) / 100.0, cx);
    }

    pub(crate) fn scale(self) -> u16 {
        self.scale
    }

    pub(crate) fn with_scale(mut self, scale: u16) -> Self {
        if SCALES.contains(&scale) {
            self.scale = scale;
        }
        self
    }

    pub(crate) fn with_reduce_motion(mut self, on: bool) -> Self {
        self.reduce_motion = on;
        self
    }

    pub(crate) fn reduce_motion(self) -> bool {
        self.reduce_motion
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_persist_and_invalid_scale_does_not_discard_motion() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(
            DisplayPreferences::load(root),
            DisplayPreferences::default()
        );
        let prefs = DisplayPreferences {
            scale: 125,
            reduce_motion: true,
        };
        prefs.save(root).unwrap();
        assert_eq!(DisplayPreferences::load(root), prefs);
        std::fs::write(root.join(FILE), r#"{"scale":65535,"reduce_motion":true}"#).unwrap();
        let sanitised = DisplayPreferences::load(root);
        assert_eq!(sanitised.scale, DEFAULT_SCALE);
        assert!(sanitised.reduce_motion());
        std::fs::write(root.join(FILE), vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert_eq!(
            DisplayPreferences::load(root),
            DisplayPreferences::default()
        );
    }
}
