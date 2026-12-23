//! Ogg pages holding one Opus stream, as voice notes and recordings are saved.

/// Page flags: the stream's first page, and its last.
pub const BOS: u8 = 2;
pub const EOS: u8 = 4;
pub const SERIAL: u32 = 0x696e_7664;
/// Packets on one page at most: a second of 20 ms packets.
const PAGE_PACKETS: usize = 50;

/// One logical bitstream whose packets never span pages. Finished pages are
/// added to `out`, which a caller writing as it goes may empty.
#[derive(Default)]
pub struct Ogg {
    pub out: Vec<u8>,
    sequence: u32,
    lacing: Vec<u8>,
    body: Vec<u8>,
    packets: usize,
}

impl Ogg {
    /// A stream whose header pages are already in `out`. Its sound is
    /// 48 kHz, and a player leaves out the first `pre_skip` samples.
    pub fn opus(channels: u8, pre_skip: u16) -> Self {
        let mut ogg = Self::default();
        let mut head = Vec::with_capacity(19);
        head.extend_from_slice(b"OpusHead");
        head.extend_from_slice(&[1, channels]);
        head.extend_from_slice(&pre_skip.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        ogg.packet(&head);
        ogg.flush(0, BOS);
        let mut tags = Vec::new();
        tags.extend_from_slice(b"OpusTags");
        tags.extend_from_slice(&5u32.to_le_bytes());
        tags.extend_from_slice(b"invid");
        tags.extend_from_slice(&0u32.to_le_bytes());
        ogg.packet(&tags);
        ogg.flush(0, 0);
        ogg
    }

    /// Add a packet to the page being filled.
    pub fn packet(&mut self, data: &[u8]) {
        // A packet that is a whole number of 255s ends with a 0 lace.
        self.lacing
            .extend(std::iter::repeat_n(255, data.len() / 255));
        self.lacing.push((data.len() % 255) as u8);
        self.body.extend_from_slice(data);
        self.packets += 1;
    }

    /// Whether the page has its second of sound, or might not hold the
    /// largest packet as well.
    pub fn full(&self) -> bool {
        self.packets == PAGE_PACKETS || self.lacing.len() > 255 - 17
    }

    /// End the page. `granule` is how many samples the stream has up to here.
    pub fn flush(&mut self, granule: u64, flags: u8) {
        let start = self.out.len();
        self.out.extend_from_slice(b"OggS");
        self.out.push(0);
        self.out.push(flags);
        self.out.extend_from_slice(&granule.to_le_bytes());
        self.out.extend_from_slice(&SERIAL.to_le_bytes());
        self.out.extend_from_slice(&self.sequence.to_le_bytes());
        self.out.extend_from_slice(&[0; 4]);
        self.out.push(self.lacing.len() as u8);
        self.out.extend_from_slice(&self.lacing);
        self.out.extend_from_slice(&self.body);
        let crc = crc(&self.out[start..]);
        self.out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
        self.sequence += 1;
        self.lacing.clear();
        self.body.clear();
        self.packets = 0;
    }
}

const CRC: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut r = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            r = if r & 0x8000_0000 != 0 {
                (r << 1) ^ 0x04c1_1db7
            } else {
                r << 1
            };
            bit += 1;
        }
        table[i] = r;
        i += 1;
    }
    table
};

/// Ogg's CRC-32: polynomial 0x04c11db7, unreflected, starting from 0.
pub fn crc(data: &[u8]) -> u32 {
    data.iter()
        .fold(0, |c, &b| (c << 8) ^ CRC[((c >> 24) as u8 ^ b) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_of_255_bytes_ends_with_a_zero_lace() {
        let mut ogg = Ogg::default();
        ogg.packet(&[7; 255]);
        ogg.packet(&[8; 3]);
        assert_eq!(ogg.lacing, [255, 0, 3]);
        ogg.flush(0, EOS);
        assert_eq!(ogg.out.len(), 27 + 3 + 258);
    }

    #[test]
    fn the_crc_matches_ogg() {
        // CRC-32/POSIX's check value without its final inversion.
        assert_eq!(crc(b""), 0);
        assert_eq!(crc(b"123456789"), 0x89a1_897f);
    }
}
