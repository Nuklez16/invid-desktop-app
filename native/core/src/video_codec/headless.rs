//! Stands in for `video_codec.rs` in a headless build, which has no video:
//! nothing is downloaded, and shares and videos say they can't be shown.
use std::path::{Path, PathBuf};

pub(crate) fn folder(_profile: Option<&Path>) -> Option<PathBuf> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) fn library(folder: &Path) -> PathBuf {
    folder.to_owned()
}

pub fn ready() -> bool {
    false
}

pub(crate) async fn prepare(_folder: Option<PathBuf>) -> Result<(), String> {
    Err("This program has no video.".into())
}
