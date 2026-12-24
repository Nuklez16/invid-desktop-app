//! Native communications for protocol 2. Keep frame processing independent
//! of the WebView, device callback sizes and transport scheduling.
pub mod audio;
pub mod groups;
pub mod media;
pub mod ogg;
pub mod profile;
pub mod protection;
pub mod recording;
pub mod room;
pub mod session;
pub mod transport;
pub mod voice;
pub mod whisper;
#[cfg(devices)]
pub use invid_devices::endpoints;
pub mod share;
pub mod text;
#[cfg(devices)]
pub use invid_devices::video;
/// The share encoder's controls (devices/src/encoding.rs, pure Rust).
#[cfg(devices)]
pub use invid_devices::encoding;
#[cfg(not(devices))]
#[path = "../devices/src/encoding.rs"]
pub mod encoding;
pub mod identity;
#[cfg(devices)]
pub mod monitor;

#[cfg(devices)]
pub mod handoff;
