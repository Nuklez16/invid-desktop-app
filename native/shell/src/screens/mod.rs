//! One module per screen of 1.0.0. The messages side and the voice side are
//! separate trees so they can be built at the same time without touching
//! the same files. Until a screen is written here, the legacy panel in the
//! binary stands in for it inside the new frame (see `root.rs`).
pub mod boot;
pub mod devices;
pub mod messages;
pub mod settings;
pub mod tray_menu;
pub mod voice;
