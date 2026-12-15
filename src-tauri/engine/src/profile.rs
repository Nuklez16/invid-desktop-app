//! Voice profiles: a person's preference for latency against quality. A
//! profile only ever lowers what the channel's grant allows; it never asks
//! the server for more.
//!
//! | Profile     | Frame | Bitrate  | Channels | Jitter target |
//! |-------------|-------|----------|----------|---------------|
//! | Competitive | 5 ms  | 64 kbps  | Mono     | 20 ms         |
//! | Balanced    | 10 ms | 48 kbps  | Mono     | 35 ms         |
//! | Studio      | 10 ms | 128 kbps | Stereo   | 35 ms         |
//! | Unstable    | 20 ms | 24 kbps  | Mono     | 60 ms         |
//!
//! What applies end to end today (see `Profile::bitrate`, `Profile::frame`
//! and `Profile::stereo`): the bitrate, clamped to the grant, and the jitter
//! target. The frame always comes from the grant, and voice stays mono.
use crate::audio::FrameSize;
use std::{fmt, str::FromStr, time::Duration};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Profile {
    /// Lowest delay, for a steady wired connection.
    Competitive,
    #[default]
    Balanced,
    /// Music and high quality microphones, at the channel's highest bitrate.
    Studio,
    /// A lossy or congested connection: a deeper buffer and fewer bits.
    Unstable,
}

impl Profile {
    pub const ALL: [Profile; 4] = [
        Profile::Competitive,
        Profile::Balanced,
        Profile::Studio,
        Profile::Unstable,
    ];

    /// The name used in settings and `local.config`.
    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Competitive => "competitive",
            Profile::Balanced => "balanced",
            Profile::Studio => "studio",
            Profile::Unstable => "unstable",
        }
    }

    /// The name shown to people.
    pub fn label(self) -> &'static str {
        match self {
            Profile::Competitive => "Competitive",
            Profile::Balanced => "Balanced",
            Profile::Studio => "Studio",
            Profile::Unstable => "Unstable network",
        }
    }

    /// The next profile in `ALL`, for a control that cycles through them.
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }

    /// The packet length this profile would prefer, in milliseconds.
    pub fn preferred_frame_ms(self) -> u32 {
        match self {
            Profile::Competitive => 5,
            Profile::Balanced | Profile::Studio => 10,
            Profile::Unstable => 20,
        }
    }

    /// The Opus bitrate this profile would prefer, in bits a second.
    pub fn preferred_bitrate(self) -> u32 {
        match self {
            Profile::Competitive => 64_000,
            Profile::Balanced => 48_000,
            Profile::Studio => 128_000,
            Profile::Unstable => 24_000,
        }
    }

    /// Whether this profile would prefer stereo voice.
    pub fn prefers_stereo(self) -> bool {
        self == Profile::Studio
    }

    /// The bitrate to encode at: the profile's, never above the channel's
    /// grant. The grant is a cap the relay enforces per channel (16 to 128
    /// kbps), so a profile may send less than the grant but never more. The
    /// encoder's own 16 kbps floor still applies below that.
    pub fn bitrate(self, granted: u32) -> u32 {
        self.preferred_bitrate().min(granted)
    }

    /// The packet length to send: always the grant's. The grant's `frameMs`
    /// is one value for the whole channel (5 or 10 ms), and every receiver
    /// builds its playout queues and decode buffers for exactly that length
    /// (`voice::Mixer`), so a sender that chose its own would be heard as
    /// loss. A profile's preferred frame is therefore advisory only: 5 ms
    /// Competitive applies in a 5 ms channel, and 20 ms Unstable never does,
    /// since the server grants no 20 ms channels.
    pub fn frame(self, granted: FrameSize) -> FrameSize {
        granted
    }

    /// Whether voice is sent in stereo: never yet. Capture is mono from the
    /// device layer through echo cancellation, noise suppression and the
    /// gate, and receivers decode voice streams in mono, so Studio sends mono
    /// at its higher bitrate.
    pub fn stereo(self) -> bool {
        false
    }

    /// The playout delay a voice stream starts from. Measured jitter adds to
    /// it (see `audio::Playout::target`).
    pub fn jitter_target(self) -> Duration {
        Duration::from_millis(match self {
            Profile::Competitive => 20,
            Profile::Balanced | Profile::Studio => 35,
            Profile::Unstable => 60,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownProfile;
impl fmt::Display for UnknownProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unknown voice profile")
    }
}
impl std::error::Error for UnknownProfile {}

impl FromStr for Profile {
    type Err = UnknownProfile;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(s.trim()))
            .ok_or(UnknownProfile)
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl serde::Serialize for Profile {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for Profile {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        name.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_name_and_rejects_others() {
        for profile in Profile::ALL {
            assert_eq!(profile.as_str().parse(), Ok(profile));
            assert_eq!(profile.to_string().parse(), Ok(profile));
        }
        assert_eq!("Studio".parse(), Ok(Profile::Studio));
        assert_eq!(" unstable ".parse(), Ok(Profile::Unstable));
        for bad in ["", "music", "balanced2", "low"] {
            assert_eq!(bad.parse::<Profile>(), Err(UnknownProfile));
        }
    }

    #[test]
    fn balanced_is_the_default() {
        assert_eq!(Profile::default(), Profile::Balanced);
    }

    #[test]
    fn serde_uses_the_settings_names() {
        assert_eq!(
            serde_json::to_string(&Profile::Competitive).unwrap(),
            "\"competitive\""
        );
        let parsed: Profile = serde_json::from_str("\"studio\"").unwrap();
        assert_eq!(parsed, Profile::Studio);
        assert!(serde_json::from_str::<Profile>("\"loud\"").is_err());
    }

    #[test]
    fn the_table() {
        let table = Profile::ALL.map(|p| {
            (
                p.preferred_frame_ms(),
                p.preferred_bitrate(),
                p.prefers_stereo(),
                p.jitter_target().as_millis(),
            )
        });
        assert_eq!(
            table,
            [
                (5, 64_000, false, 20),
                (10, 48_000, false, 35),
                (10, 128_000, true, 35),
                (20, 24_000, false, 60),
            ]
        );
    }

    #[test]
    fn bitrate_never_exceeds_the_grant() {
        // The server's default channel grant.
        assert_eq!(Profile::Competitive.bitrate(64_000), 64_000);
        assert_eq!(Profile::Balanced.bitrate(64_000), 48_000);
        assert_eq!(Profile::Studio.bitrate(64_000), 64_000);
        assert_eq!(Profile::Unstable.bitrate(64_000), 24_000);
        // The server's limits.
        for profile in Profile::ALL {
            assert_eq!(profile.bitrate(16_000), 16_000);
            assert_eq!(profile.bitrate(128_000), profile.preferred_bitrate());
            for granted in (16_000..=128_000).step_by(8_000) {
                assert!(profile.bitrate(granted) <= granted);
            }
        }
    }

    #[test]
    fn the_frame_is_always_the_grant() {
        for profile in Profile::ALL {
            assert!(matches!(profile.frame(FrameSize::Five), FrameSize::Five));
            assert!(matches!(profile.frame(FrameSize::Ten), FrameSize::Ten));
            assert!(!profile.stereo());
        }
    }

    #[test]
    fn next_cycles_through_every_profile() {
        let mut seen = vec![Profile::default()];
        while seen.len() < 5 {
            seen.push(seen.last().unwrap().next());
        }
        assert_eq!(seen[4], seen[0]);
        assert_eq!(seen[1..].len(), 4);
        for profile in Profile::ALL {
            assert!(seen.contains(&profile));
        }
    }
}
