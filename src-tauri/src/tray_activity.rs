// The unread dot occupies the lower right. Draw voice in the upper left,
// keeping the two original icons byte-for-byte when outside voice.
use std::sync::LazyLock;

const NORMAL: &[u8] = include_bytes!("../icons/tray.rgba");
const UNREAD: &[u8] = include_bytes!("../icons/tray-unread.rgba");

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Voice {
    #[default]
    Off,
    Silent,
    Speaking,
    Muted,
    Deafened,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub count: u32,
    pub voice: Voice,
}

impl Activity {
    pub fn tooltip(self) -> String {
        let voice = match self.voice {
            Voice::Off => "",
            Voice::Silent => " — In voice",
            Voice::Speaking => " — Speaking",
            Voice::Muted => " — Microphone muted",
            Voice::Deafened => " — Deafened",
        };
        let unread = match self.count {
            0 => String::new(),
            1 => " — 1 unread message".to_string(),
            n => format!(" — {n} unread messages"),
        };
        format!("Invid Desktop{voice}{unread}")
    }

    pub fn pixels(self) -> &'static [u8] {
        static ICONS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
            [
                Voice::Silent,
                Voice::Speaking,
                Voice::Muted,
                Voice::Deafened,
            ]
            .into_iter()
            .flat_map(|voice| [NORMAL, UNREAD].map(|base| compose(base, voice)))
            .collect()
        });
        let unread = self.count > 0;
        if self.voice == Voice::Off {
            return if unread { UNREAD } else { NORMAL };
        }
        &ICONS[2 * (self.voice as usize - 1) + usize::from(unread)]
    }
}

fn compose(base: &[u8], voice: Voice) -> Vec<u8> {
    let mut pixels = base.to_vec();
    let dark = [22, 24, 32, 255];
    let red = [255, 56, 67, 255];
    let white = [255, 255, 255, 255];
    // Two source pixels per cell keep the slash and the outlines distinct
    // at the 16px tray size. The existing unread dot stays at bottom right.
    let glyph = match voice {
        Voice::Muted => Some([
            b"   ##   ",
            b" / ##   ",
            b"  /##   ",
            b" # /# # ",
            b" #  / # ",
            b"  ###/  ",
            b"   ## / ",
            b"  ####  ",
        ]),
        Voice::Deafened => Some([
            b"  ####  ",
            b" #    # ",
            b"#    / #",
            b"#   /  #",
            b"## /  ##",
            b"##/   ##",
            b"#/    ##",
            b"        ",
        ]),
        _ => None,
    };
    for y in 0_i32..16 {
        for x in 0_i32..16 {
            let colour = if let Some(rows) = glyph {
                match rows[y as usize / 2][x as usize / 2] {
                    b'#' => white,
                    b'/' => red,
                    _ if (2 * x - 15).pow(2) + (2 * y - 15).pow(2) <= 256 => dark,
                    _ => continue,
                }
            } else {
                let r = (2 * x - 13).pow(2) + (2 * y - 13).pow(2);
                if r > 196 {
                    continue;
                }
                if r > 144 || (voice == Voice::Silent && r < 56) {
                    dark
                } else {
                    red
                }
            };
            let offset = ((y * 32 + x) * 4) as usize;
            pixels[offset..offset + 4].copy_from_slice(&colour);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_badges() {
        for voice in [
            Voice::Off,
            Voice::Silent,
            Voice::Speaking,
            Voice::Muted,
            Voice::Deafened,
        ] {
            let plain = Activity { count: 0, voice }.pixels();
            let unread = Activity { count: 1, voice }.pixels();
            assert_eq!(plain.len(), 4096);
            assert_ne!(plain, unread);
            assert_eq!(unread, Activity { count: 23, voice }.pixels());
            for (i, (a, b)) in plain.iter().zip(unread).enumerate() {
                if NORMAL[i] != UNREAD[i] {
                    assert_eq!((*a, *b), (NORMAL[i], UNREAD[i]));
                } else {
                    assert_eq!(a, b);
                }
            }
        }
        assert_ne!(
            Activity {
                count: 0,
                voice: Voice::Silent
            }
            .pixels(),
            Activity {
                count: 0,
                voice: Voice::Speaking
            }
            .pixels()
        );
    }
}
