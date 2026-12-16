//! H.264 as MP4 carries it: the `avcC` record, the sequence parameter set
//! (picture size, profile, colour), and samples rewritten from length
//! prefixes to the start codes decoders take. Every length is checked.
use super::limits::{MAX_HEIGHT, MAX_PIXELS, MAX_VIDEO_SAMPLE, MAX_WIDTH};
use super::mp4::Refusal;

/// Colour as the stream describes it (VUI), for the conversion to RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colour {
    /// Full range (0–255) rather than limited (16–235).
    pub full_range: bool,
    pub matrix: Matrix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
    Bt601,
    Bt709,
    Bt2020,
    Smpte240,
}

/// What a sequence parameter set says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sps {
    pub profile: u8,
    /// The displayed picture, after cropping.
    pub width: u32,
    pub height: u32,
    /// Sample aspect ratio, horizontal over vertical.
    pub aspect: Option<(u32, u32)>,
    /// Full range, as the stream says (limited when it does not).
    pub full_range: bool,
    /// The matrix, when the stream says.
    pub matrix: Option<Matrix>,
}

impl Sps {
    /// The colour to convert with: the stream's, with an unstated matrix
    /// guessed as browsers do (BT.601 below HD, BT.709 from HD up).
    pub fn colour(&self) -> Colour {
        Colour {
            full_range: self.full_range,
            matrix: self
                .matrix
                .unwrap_or(if self.width >= 1280 || self.height >= 720 {
                    Matrix::Bt709
                } else {
                    Matrix::Bt601
                }),
        }
    }
}

/// The `avcC` record: NAL length size and parameter sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub length_size: usize,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
    pub info: Sps,
}

impl Config {
    pub fn read(avcc: &[u8]) -> Result<Self, Refusal> {
        let mut at = 0;
        let mut take = |n: usize| -> Result<&[u8], Refusal> {
            let end = at + n;
            let bytes = avcc.get(at..end).ok_or(Refusal::Damaged)?;
            at = end;
            Ok(bytes)
        };
        let head = take(6)?;
        if head[0] != 1 {
            return Err(Refusal::Damaged);
        }
        let length_size = usize::from(head[4] & 3) + 1;
        let sps_count = usize::from(head[5] & 31);
        let mut sets = [Vec::new(), Vec::new()];
        for (which, list) in sets.iter_mut().enumerate() {
            let count = if which == 0 {
                sps_count
            } else {
                usize::from(take(1)?[0])
            };
            for _ in 0..count {
                let len = take(2)?;
                let len = usize::from(u16::from_be_bytes([len[0], len[1]]));
                if len == 0 {
                    return Err(Refusal::Damaged);
                }
                list.push(take(len)?.to_vec());
            }
        }
        let [sps, pps] = sets;
        let first = sps.first().ok_or(Refusal::Damaged)?;
        if pps.is_empty() {
            return Err(Refusal::Damaged);
        }
        let info = parse_sps(first)?;
        Ok(Self {
            length_size,
            sps,
            pps,
            info,
        })
    }

    /// A sample in Annex B form, with the parameter sets in front of a sync
    /// sample so that decoding can start there (and after a seek).
    pub fn annex_b(&self, sample: &[u8], sync: bool, out: &mut Vec<u8>) -> Result<(), Refusal> {
        out.clear();
        if sample.len() > MAX_VIDEO_SAMPLE {
            return Err(Refusal::TooLarge);
        }
        if sync {
            for set in self.sps.iter().chain(&self.pps) {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(set);
            }
        }
        let mut at = 0;
        let mut units = 0;
        while at < sample.len() {
            let head = sample
                .get(at..at + self.length_size)
                .ok_or(Refusal::Damaged)?;
            let len = head.iter().fold(0usize, |n, b| (n << 8) | usize::from(*b));
            at += self.length_size;
            let unit = sample.get(at..at + len).ok_or(Refusal::Damaged)?;
            at += len;
            if unit.is_empty() {
                continue;
            }
            units += 1;
            if units > 1024 {
                return Err(Refusal::Damaged);
            }
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
        if units == 0 {
            return Err(Refusal::Damaged);
        }
        Ok(())
    }
}

/// Removes emulation prevention bytes (00 00 03 → 00 00).
fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// Reads bits, most significant first; None past the end.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = self.data.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u32::from(bit))
    }
    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some((v << 1) | self.bit()?))
    }
    fn flag(&mut self) -> Option<bool> {
        self.bit().map(|b| b == 1)
    }
    /// Exp-Golomb, unsigned; at most 32 leading zeros.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let rest = self.bits(zeros)?;
        Some(((1u64 << zeros) - 1 + u64::from(rest)).min(u64::from(u32::MAX)) as u32)
    }
    fn se(&mut self) -> Option<i32> {
        let v = self.ue()?;
        Some(if v % 2 == 1 {
            v.div_ceil(2) as i32
        } else {
            -((v / 2) as i32)
        })
    }
}

/// Reads a sequence parameter set (with its NAL header). Refuses streams
/// OpenH264 and Media Foundation do not decode: interlaced, not 4:2:0, or
/// more than 8 bits.
pub fn parse_sps(nal: &[u8]) -> Result<Sps, Refusal> {
    if nal.first().is_none_or(|h| h & 0x1f != 7) {
        return Err(Refusal::Damaged);
    }
    let rbsp = unescape(&nal[1..]);
    let mut b = Bits { data: &rbsp, at: 0 };
    read_sps(&mut b).ok_or(Refusal::Damaged)?
}

fn read_sps(b: &mut Bits) -> Option<Result<Sps, Refusal>> {
    let profile = b.bits(8)? as u8;
    b.bits(16)?;
    if b.ue()? > 31 {
        return None;
    }
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma = b.ue()?;
        if chroma == 3 {
            b.flag()?;
        }
        let luma_depth = b.ue()?;
        let chroma_depth = b.ue()?;
        b.flag()?;
        if chroma != 1 || luma_depth != 0 || chroma_depth != 0 {
            return Some(Err(Refusal::Profile));
        }
        if b.flag()? {
            for i in 0..8 {
                if b.flag()? {
                    let size = if i < 6 { 16 } else { 64 };
                    let (mut last, mut next) = (8i32, 8i32);
                    for _ in 0..size {
                        if next != 0 {
                            let delta = b.se()?;
                            next = last.wrapping_add(delta).rem_euclid(256);
                        }
                        last = if next == 0 { last } else { next };
                    }
                }
            }
        }
    } else if !matches!(profile, 66 | 77 | 88) {
        return Some(Err(Refusal::Profile));
    }
    if b.ue()? > 12 {
        return None;
    }
    match b.ue()? {
        0 => {
            if b.ue()? > 12 {
                return None;
            }
        }
        1 => {
            b.flag()?;
            b.se()?;
            b.se()?;
            let cycle = b.ue()?;
            if cycle > 255 {
                return None;
            }
            for _ in 0..cycle {
                b.se()?;
            }
        }
        2 => {}
        _ => return None,
    }
    b.ue()?;
    b.flag()?;
    let width_mbs = u64::from(b.ue()?) + 1;
    let height_units = u64::from(b.ue()?) + 1;
    let frames_only = b.flag()?;
    if !frames_only {
        return Some(Err(Refusal::Profile));
    }
    b.flag()?;
    let (mut left, mut right, mut top, mut bottom) = (0, 0, 0, 0);
    if b.flag()? {
        left = u64::from(b.ue()?);
        right = u64::from(b.ue()?);
        top = u64::from(b.ue()?);
        bottom = u64::from(b.ue()?);
    }
    // 4:2:0 progressive crops in steps of two.
    let coded_w = width_mbs * 16;
    let coded_h = height_units * 16;
    let crop_w = (left + right) * 2;
    let crop_h = (top + bottom) * 2;
    if crop_w >= coded_w || crop_h >= coded_h {
        return None;
    }
    let (width, height) = (coded_w - crop_w, coded_h - crop_h);
    if width > u64::from(MAX_WIDTH)
        || height > u64::from(MAX_HEIGHT)
        || width * height > MAX_PIXELS as u64
    {
        return Some(Err(Refusal::TooLarge));
    }
    let mut sps = Sps {
        profile,
        width: width as u32,
        height: height as u32,
        aspect: None,
        full_range: false,
        matrix: None,
    };
    // VUI: what is cut off here only loses the description.
    if b.flag() == Some(true) {
        sps.aspect = vui_aspect(b);
        if let Some((full_range, matrix)) = vui_colour(b) {
            sps.full_range = full_range;
            sps.matrix = matrix;
        }
    }
    Some(Ok(sps))
}

fn vui_aspect(b: &mut Bits) -> Option<(u32, u32)> {
    if !b.flag()? {
        return None;
    }
    const TABLE: [(u32, u32); 17] = [
        (0, 0),
        (1, 1),
        (12, 11),
        (10, 11),
        (16, 11),
        (40, 33),
        (24, 11),
        (20, 11),
        (32, 11),
        (80, 33),
        (18, 11),
        (15, 11),
        (64, 33),
        (160, 99),
        (4, 3),
        (3, 2),
        (2, 1),
    ];
    let idc = b.bits(8)? as usize;
    let (h, v) = if idc == 255 {
        (b.bits(16)?, b.bits(16)?)
    } else {
        *TABLE.get(idc)?
    };
    (h > 0 && v > 0).then_some((h, v))
}

fn vui_colour(b: &mut Bits) -> Option<(bool, Option<Matrix>)> {
    // overscan_info_present → overscan_appropriate.
    if b.flag()? {
        b.flag()?;
    }
    if !b.flag()? {
        return None;
    }
    b.bits(3)?;
    let full_range = b.flag()?;
    let mut matrix = None;
    if b.flag()? {
        b.bits(16)?;
        matrix = match b.bits(8)? {
            1 => Some(Matrix::Bt709),
            5 | 6 => Some(Matrix::Bt601),
            7 => Some(Matrix::Smpte240),
            9 | 10 => Some(Matrix::Bt2020),
            _ => None,
        };
    }
    Some((full_range, matrix))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn exp_golomb() {
        // 1, 010, 011, 00100 → 0, 1, 2, 3.
        let data = [0b1010_0110, 0b0100_0000];
        let mut b = Bits { data: &data, at: 0 };
        assert_eq!(
            (b.ue(), b.ue(), b.ue(), b.ue()),
            (Some(0), Some(1), Some(2), Some(3))
        );
        // All zeros runs out rather than looping or overflowing.
        let mut b = Bits {
            data: &[0; 8],
            at: 0,
        };
        assert_eq!(b.ue(), None);
    }

    #[test]
    fn unescapes() {
        assert_eq!(unescape(&[0, 0, 3, 1, 0, 0, 3]), [0, 0, 1, 0, 0]);
    }

    #[test]
    fn rejects_short_and_strange() {
        for bad in [&[][..], &[0x67], &[0x67, 100], &[0x68, 66, 0, 30, 0xff]] {
            assert!(parse_sps(bad).is_err());
        }
        assert!(Config::read(&[]).is_err());
        assert!(Config::read(&[1, 66, 0, 30, 0xff, 0xe1, 0, 200]).is_err());
    }
}
