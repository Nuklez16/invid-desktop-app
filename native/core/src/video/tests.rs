//! Player tests on clips built here: H.264 written by hand (every
//! macroblock I_PCM, so each picture's colour is exact and B-frames can be
//! made without an encoder), silent AAC frames, and a small MP4 writer.
//! Tests that decode need Cisco's OpenH264: set INVID_TEST_OPENH264 to the
//! checked library (libopenh264-2.7.0-linux64.8.so); without it they say so
//! and pass, as CI has no codec.
use super::*;
use std::sync::OnceLock;

pub(super) const NULL_OUTPUT: &str = "\0test-null-output";

// ---- Bits ------------------------------------------------------------------

#[derive(Default)]
pub(super) struct BitWriter {
    bytes: Vec<u8>,
    bit: u8,
}

impl BitWriter {
    fn bit(&mut self, b: bool) {
        if self.bit == 0 {
            self.bytes.push(0);
        }
        if b {
            *self.bytes.last_mut().unwrap() |= 0x80 >> self.bit;
        }
        self.bit = (self.bit + 1) % 8;
    }
    fn bits(&mut self, n: u32, v: u32) {
        for i in (0..n).rev() {
            self.bit(v >> i & 1 == 1);
        }
    }
    fn ue(&mut self, v: u32) {
        let v = v + 1;
        let len = 32 - v.leading_zeros();
        self.bits(len - 1, 0);
        self.bits(len, v);
    }
    fn se(&mut self, v: i32) {
        self.ue(if v > 0 {
            2 * v as u32 - 1
        } else {
            (-2 * v) as u32
        });
    }
    fn align_zero(&mut self) {
        while self.bit != 0 {
            self.bit(false);
        }
    }
    fn trailing(&mut self) {
        self.bit(true);
        self.align_zero();
    }
    fn byte(&mut self, b: u8) {
        debug_assert_eq!(self.bit, 0);
        self.bytes.push(b);
    }
}

/// A NAL unit with emulation prevention.
fn nal(header: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = vec![header];
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

// ---- H.264 written by hand ---------------------------------------------------

#[derive(Clone, Copy)]
pub(super) struct Picture {
    /// Y, Cb, Cr of the left and right halves.
    pub left: (u8, u8, u8),
    pub right: (u8, u8, u8),
}

impl Picture {
    pub fn flat(y: u8) -> Self {
        Self {
            left: (y, 128, 128),
            right: (y, 128, 128),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Stream264 {
    pub mbs_w: u32,
    pub mbs_h: u32,
    /// Crop right and bottom, in pixels (even).
    pub crop: (u32, u32),
    pub full_range: bool,
    /// matrix_coefficients: 1 BT.709, 6 BT.601, None to leave it out.
    pub matrix: Option<u8>,
    /// High profile rather than Main.
    pub high: bool,
}

impl Default for Stream264 {
    fn default() -> Self {
        Self {
            mbs_w: 2,
            mbs_h: 2,
            crop: (0, 0),
            full_range: false,
            matrix: Some(1),
            high: false,
        }
    }
}

impl Stream264 {
    pub fn sps(&self) -> Vec<u8> {
        let mut w = BitWriter::default();
        w.bits(8, if self.high { 100 } else { 77 });
        w.bits(8, 0);
        w.bits(8, 30);
        w.ue(0);
        if self.high {
            w.ue(1);
            w.ue(0);
            w.ue(0);
            w.bit(false);
            w.bit(false);
        }
        w.ue(0); // log2_max_frame_num - 4
        w.ue(0); // poc type 0
        w.ue(2); // log2_max_poc_lsb - 4
        w.ue(2); // max_num_ref_frames
        w.bit(false);
        w.ue(self.mbs_w - 1);
        w.ue(self.mbs_h - 1);
        w.bit(true); // frame_mbs_only
        w.bit(true); // direct_8x8_inference
        let cropped = self.crop != (0, 0);
        w.bit(cropped);
        if cropped {
            w.ue(0);
            w.ue(self.crop.0 / 2);
            w.ue(0);
            w.ue(self.crop.1 / 2);
        }
        w.bit(true); // vui
        w.bit(false); // aspect
        w.bit(false); // overscan
        w.bit(true); // video signal type
        w.bits(3, 5);
        w.bit(self.full_range);
        w.bit(self.matrix.is_some());
        if let Some(m) = self.matrix {
            w.bits(8, u32::from(m));
            w.bits(8, u32::from(m));
            w.bits(8, u32::from(m));
        }
        w.bit(false); // chroma loc
        w.bit(false); // timing
        w.bit(false); // nal hrd
        w.bit(false); // vcl hrd
        w.bit(false); // pic struct
        w.bit(true); // bitstream restriction
        w.bit(true);
        w.ue(0);
        w.ue(0);
        w.ue(16);
        w.ue(16);
        w.ue(2); // max_num_reorder_frames
        w.ue(2); // max_dec_frame_buffering
        w.trailing();
        nal(0x67, &w.bytes)
    }

    pub fn pps(&self) -> Vec<u8> {
        let mut w = BitWriter::default();
        w.ue(0);
        w.ue(0);
        w.bit(false); // CAVLC
        w.bit(false);
        w.ue(0);
        w.ue(0);
        w.ue(0);
        w.bit(false);
        w.bits(2, 0);
        w.se(0);
        w.se(0);
        w.se(0);
        w.bit(true); // deblocking control present
        w.bit(false);
        w.bit(false);
        w.trailing();
        nal(0x68, &w.bytes)
    }

    /// One coded picture: `kind` 'I' (IDR), 'P' or 'B' (not a reference).
    pub fn slice(&self, kind: char, frame_num: u32, poc: u32, p: Picture) -> Vec<u8> {
        self.coded(kind, frame_num, poc, Some(p))
    }

    /// A P picture that repeats the last one: every macroblock skipped.
    pub fn skipped(&self, frame_num: u32, poc: u32) -> Vec<u8> {
        self.coded('P', frame_num, poc, None)
    }

    fn coded(&self, kind: char, frame_num: u32, poc: u32, p: Option<Picture>) -> Vec<u8> {
        let (nal_type, ref_idc) = match kind {
            'I' => (5, 3),
            'P' => (1, 2),
            _ => (1, 0),
        };
        let mut w = BitWriter::default();
        w.ue(0);
        w.ue(match kind {
            'I' => 7,
            'P' => 5,
            _ => 6,
        });
        w.ue(0);
        w.bits(4, frame_num % 16);
        if kind == 'I' {
            w.ue(0);
        }
        w.bits(6, poc % 64);
        if kind == 'B' {
            w.bit(true); // direct spatial
        }
        if kind != 'I' {
            w.bit(false); // override
            w.bit(false); // l0 modification
            if kind == 'B' {
                w.bit(false);
            }
        }
        if ref_idc != 0 {
            if kind == 'I' {
                w.bit(false);
                w.bit(false);
            } else {
                w.bit(false);
            }
        }
        w.se(0); // qp delta
        w.ue(1); // no deblocking
        let pcm = match kind {
            'I' => 25,
            'P' => 30,
            _ => 48,
        };
        let Some(p) = p else {
            w.ue(self.mbs_w * self.mbs_h); // mb_skip_run: all of them
            w.trailing();
            return nal((ref_idc << 5) | nal_type, &w.bytes);
        };
        for _y in 0..self.mbs_h {
            for x in 0..self.mbs_w {
                if kind != 'I' {
                    w.ue(0);
                }
                w.ue(pcm);
                w.align_zero();
                let (yy, cb, cr) = if x < self.mbs_w / 2 { p.left } else { p.right };
                for _ in 0..256 {
                    w.byte(yy);
                }
                for _ in 0..64 {
                    w.byte(cb);
                }
                for _ in 0..64 {
                    w.byte(cr);
                }
            }
        }
        w.trailing();
        nal((ref_idc << 5) | nal_type, &w.bytes)
    }
}

/// Pictures in display order coded as I B B P B B P…: returns (sample,
/// display index, sync) in decode order.
pub(super) fn ibbp(s: &Stream264, pictures: &[Picture]) -> Vec<(Vec<u8>, usize, bool)> {
    let mut order: Vec<(usize, char)> = Vec::new();
    if pictures.is_empty() {
        return Vec::new();
    }
    order.push((0, 'I'));
    let mut anchor = 0;
    while anchor + 1 < pictures.len() {
        let next = (anchor + 3).min(pictures.len() - 1);
        order.push((next, 'P'));
        for b in anchor + 1..next {
            order.push((b, 'B'));
        }
        anchor = next;
    }
    let mut refs = 0;
    order
        .into_iter()
        .map(|(d, kind)| {
            let frame_num = if kind == 'I' { 0 } else { refs };
            if kind != 'B' {
                refs += 1;
            }
            let unit = s.slice(kind, frame_num, 2 * d as u32, pictures[d]);
            (unit, d, kind == 'I')
        })
        .collect()
}

// ---- AAC ---------------------------------------------------------------------

/// AAC-LC, 48 kHz, mono.
pub(super) const ASC: [u8; 2] = [0x11, 0x88];

/// One silent AAC frame (a single channel element with no bands).
pub(super) fn silent_aac() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.bits(3, 0); // SCE
    w.bits(4, 0);
    w.bits(8, 100); // global gain
    w.bit(false); // ics_reserved_bit
    w.bits(2, 0); // ONLY_LONG
    w.bit(false); // window shape
    w.bits(6, 0); // max_sfb
    w.bit(false); // predictor
    w.bit(false); // pulse
    w.bit(false); // tns
    w.bit(false); // gain control
    w.bits(3, 7); // END
    w.align_zero();
    w.bytes
}

// ---- MP4 ---------------------------------------------------------------------

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn full(kind: &[u8; 4], version: u8, body: &[u8]) -> Vec<u8> {
    let mut b = vec![version, 0, 0, 0];
    b.extend_from_slice(body);
    bx(kind, &b)
}

#[derive(Clone)]
pub(super) struct Mux {
    pub timescale: u32,
    /// (data, decode time, presentation time, sync), in decode order.
    pub video: Vec<(Vec<u8>, i64, i64, bool)>,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    pub sample_entry: [u8; 4],
    /// The track matrix's rotation.
    pub rotation: u16,
    /// Edit list: media start (track time), and a leading empty edit
    /// (movie time, 1000 a second).
    pub edit: Option<(i64, u32)>,
    /// AAC frames of 1024 at 48 kHz.
    pub audio: Vec<Vec<u8>>,
    pub audio_edit: Option<i64>,
    /// Samples already carry their length prefixes.
    pub prefixed: bool,
}

impl Mux {
    pub fn new(timescale: u32) -> Self {
        Self {
            timescale,
            video: Vec::new(),
            sps: Vec::new(),
            pps: Vec::new(),
            sample_entry: *b"avc1",
            rotation: 0,
            edit: None,
            audio: Vec::new(),
            audio_edit: None,
            prefixed: false,
        }
    }

    /// The file. Samples are length-prefixed (4 bytes); one chunk each.
    pub fn build(&self) -> Vec<u8> {
        let ftyp = bx(b"ftyp", b"isom\0\0\x02\0isomavc1mp41");
        let video: Vec<Vec<u8>> = self
            .video
            .iter()
            .map(|(unit, ..)| {
                if self.prefixed {
                    return unit.clone();
                }
                let mut s = (unit.len() as u32).to_be_bytes().to_vec();
                s.extend_from_slice(unit);
                s
            })
            .collect();
        // Twice: the first pass measures moov so chunk offsets are right.
        let mut moov = self.moov(&video, 0);
        let base = (ftyp.len() + moov.len() + 8) as u64;
        moov = self.moov(&video, base);
        let mut out = ftyp;
        out.extend(moov);
        let mut mdat = Vec::new();
        for s in &video {
            mdat.extend_from_slice(s);
        }
        for a in &self.audio {
            mdat.extend_from_slice(a);
        }
        out.extend(bx(b"mdat", &mdat));
        out
    }

    fn moov(&self, video: &[Vec<u8>], base: u64) -> Vec<u8> {
        let mut mvhd = vec![0; 8];
        mvhd.extend(1000u32.to_be_bytes());
        mvhd.extend(0u32.to_be_bytes());
        mvhd.extend([0; 80]);
        let mut body = full(b"mvhd", 0, &mvhd);
        let mut offset = base;
        let mut offsets = Vec::new();
        for s in video {
            offsets.push(offset);
            offset += s.len() as u64;
        }
        body.extend(self.video_trak(video, &offsets));
        if !self.audio.is_empty() {
            let mut offsets = Vec::new();
            for a in &self.audio {
                offsets.push(offset);
                offset += a.len() as u64;
            }
            body.extend(self.audio_trak(&offsets));
        }
        bx(b"moov", &body)
    }

    fn tkhd(rotation: u16) -> Vec<u8> {
        let mut t = vec![0; 20];
        t.extend([0; 16]);
        let one = 0x1_0000i32;
        let (a, b, c, d) = match rotation {
            90 => (0, one, -one, 0),
            180 => (-one, 0, 0, -one),
            270 => (0, -one, one, 0),
            _ => (one, 0, 0, one),
        };
        for v in [a, b, 0, c, d, 0, 0, 0, 0x4000_0000] {
            t.extend(v.to_be_bytes());
        }
        t.extend([0; 8]);
        full(b"tkhd", 0, &t)
    }

    fn mdhd(timescale: u32) -> Vec<u8> {
        let mut m = vec![0; 8];
        m.extend(timescale.to_be_bytes());
        m.extend([0; 8]);
        full(b"mdhd", 0, &m)
    }

    fn hdlr(kind: &[u8; 4]) -> Vec<u8> {
        let mut h = vec![0; 4];
        h.extend(kind);
        h.extend([0; 13]);
        full(b"hdlr", 0, &h)
    }

    fn elst(media: i64, empty: u32) -> Vec<u8> {
        let mut e = Vec::new();
        let n: u32 = if empty > 0 { 2 } else { 1 };
        e.extend(n.to_be_bytes());
        if empty > 0 {
            e.extend(empty.to_be_bytes());
            e.extend((-1i32).to_be_bytes());
            e.extend(0x1_0000u32.to_be_bytes());
        }
        e.extend(0u32.to_be_bytes());
        e.extend((media as i32).to_be_bytes());
        e.extend(0x1_0000u32.to_be_bytes());
        bx(b"edts", &full(b"elst", 0, &e))
    }

    /// stts, stsc, stsz and stco for samples of the given sizes and
    /// decode times.
    fn tables(sizes: &[usize], dts: &[i64], offsets: &[u64], last: i64) -> Vec<u8> {
        let mut stts = Vec::new();
        stts.extend((sizes.len() as u32).to_be_bytes());
        for i in 0..sizes.len() {
            let next = dts.get(i + 1).copied().unwrap_or(dts[i] + last);
            stts.extend(1u32.to_be_bytes());
            stts.extend(((next - dts[i]) as u32).to_be_bytes());
        }
        let mut out = full(b"stts", 0, &stts);
        let mut stsc = 1u32.to_be_bytes().to_vec();
        for v in [1u32, 1, 1] {
            stsc.extend(v.to_be_bytes());
        }
        out.extend(full(b"stsc", 0, &stsc));
        let mut stsz = vec![0; 4];
        stsz.extend((sizes.len() as u32).to_be_bytes());
        for s in sizes {
            stsz.extend((*s as u32).to_be_bytes());
        }
        out.extend(full(b"stsz", 0, &stsz));
        let mut stco = (offsets.len() as u32).to_be_bytes().to_vec();
        for o in offsets {
            stco.extend((*o as u32).to_be_bytes());
        }
        out.extend(full(b"stco", 0, &stco));
        out
    }

    fn video_trak(&self, video: &[Vec<u8>], offsets: &[u64]) -> Vec<u8> {
        let mut avcc = vec![1, self.sps.get(1).copied().unwrap_or(77), 0, 30, 0xff, 0xe1];
        avcc.extend((self.sps.len() as u16).to_be_bytes());
        avcc.extend(&self.sps);
        avcc.push(1);
        avcc.extend((self.pps.len() as u16).to_be_bytes());
        avcc.extend(&self.pps);
        let mut entry = vec![0; 6];
        entry.extend(1u16.to_be_bytes());
        entry.extend([0; 16]);
        entry.extend(64u16.to_be_bytes());
        entry.extend(64u16.to_be_bytes());
        entry.extend([0; 50]);
        entry.extend(bx(b"avcC", &avcc));
        let mut stsd = 1u32.to_be_bytes().to_vec();
        stsd.extend(bx(&self.sample_entry, &entry));
        let mut stbl = full(b"stsd", 0, &stsd);
        let sizes: Vec<usize> = video.iter().map(Vec::len).collect();
        let dts: Vec<i64> = self.video.iter().map(|v| v.1).collect();
        let last = if dts.len() > 1 { dts[1] - dts[0] } else { 1000 };
        stbl.extend(Self::tables(&sizes, &dts, offsets, last));
        if self.video.iter().any(|v| v.2 != v.1) {
            let mut ctts = (self.video.len() as u32).to_be_bytes().to_vec();
            for v in &self.video {
                ctts.extend(1u32.to_be_bytes());
                ctts.extend(((v.2 - v.1) as i32).to_be_bytes());
            }
            stbl.extend(full(b"ctts", 0, &ctts));
        }
        if self.video.iter().any(|v| !v.3) {
            let sync: Vec<u32> = (1..=self.video.len() as u32)
                .filter(|i| self.video[*i as usize - 1].3)
                .collect();
            let mut stss = (sync.len() as u32).to_be_bytes().to_vec();
            for s in sync {
                stss.extend(s.to_be_bytes());
            }
            stbl.extend(full(b"stss", 0, &stss));
        }
        let minf = bx(b"minf", &bx(b"stbl", &stbl));
        let mut mdia = Self::mdhd(self.timescale);
        mdia.extend(Self::hdlr(b"vide"));
        mdia.extend(minf);
        let mut trak = Self::tkhd(self.rotation);
        if let Some((media, empty)) = self.edit {
            trak.extend(Self::elst(media, empty));
        }
        trak.extend(bx(b"mdia", &mdia));
        bx(b"trak", &trak)
    }

    fn audio_trak(&self, offsets: &[u64]) -> Vec<u8> {
        let mut entry = vec![0; 6];
        entry.extend(1u16.to_be_bytes());
        entry.extend([0; 8]);
        entry.extend(1u16.to_be_bytes());
        entry.extend(16u16.to_be_bytes());
        entry.extend([0; 4]);
        entry.extend((48_000u32 << 16).to_be_bytes());
        // ES descriptor: ES_ID, flags; decoder config (AAC); its config.
        let mut dsi = vec![5, ASC.len() as u8];
        dsi.extend(ASC);
        let mut dcd = vec![0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        dcd.extend(&dsi);
        let mut es = vec![0, 1, 0];
        es.push(4);
        es.push(dcd.len() as u8);
        es.extend(dcd);
        es.extend([6, 1, 2]);
        let mut esds = vec![3, es.len() as u8];
        esds.extend(es);
        entry.extend(full(b"esds", 0, &esds));
        let mut stsd = 1u32.to_be_bytes().to_vec();
        stsd.extend(bx(b"mp4a", &entry));
        let mut stbl = full(b"stsd", 0, &stsd);
        let sizes: Vec<usize> = self.audio.iter().map(Vec::len).collect();
        let dts: Vec<i64> = (0..sizes.len() as i64).map(|i| i * 1024).collect();
        stbl.extend(Self::tables(&sizes, &dts, offsets, 1024));
        let minf = bx(b"minf", &bx(b"stbl", &stbl));
        let mut mdia = Self::mdhd(48_000);
        mdia.extend(Self::hdlr(b"soun"));
        mdia.extend(minf);
        let mut trak = Self::tkhd(0);
        if let Some(media) = self.audio_edit {
            trak.extend(Self::elst(media, 0));
        }
        trak.extend(bx(b"mdia", &mdia));
        bx(b"trak", &trak)
    }
}

/// A clip of hand-written pictures at 30 a second (timescale 3000):
/// I B B P with composition offsets and the usual one-frame edit.
pub(super) fn pcm_clip(s: &Stream264, pictures: &[Picture], seconds_audio: f64) -> Vec<u8> {
    let mut mux = Mux::new(3000);
    mux.sps = s.sps();
    mux.pps = s.pps();
    for (i, (unit, d, sync)) in ibbp(s, pictures).into_iter().enumerate() {
        let dts = i as i64 * 100;
        let pts = (d as i64 + 1) * 100;
        mux.video.push((unit, dts, pts, sync));
    }
    mux.edit = Some((100, 0));
    let frames = (seconds_audio * 48_000. / 1024.).ceil() as usize;
    mux.audio = (0..frames).map(|_| silent_aac()).collect();
    mux.build()
}

/// Display index → its luma, for checking order.
fn luma(d: usize) -> u8 {
    (20 + 7 * d % 200) as u8
}

fn pictures(n: usize) -> Vec<Picture> {
    (0..n).map(|d| Picture::flat(luma(d))).collect()
}

// ---- The codec ---------------------------------------------------------------

/// Linux: Cisco's library, when the tests are given it. Windows: an empty
/// path when Media Foundation's H.264 decoder can be created (Windows
/// Server may lack it). Elsewhere: none.
fn codec() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let path = std::env::var_os("INVID_TEST_OPENH264").map(PathBuf::from)?;
        path.is_file().then_some(path)
    }
    #[cfg(windows)]
    {
        static FOUND: OnceLock<bool> = OnceLock::new();
        let found = *FOUND.get_or_init(|| super::decoder::Decoder::new(None, 64, 64, 30).is_ok());
        found.then(PathBuf::new)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    None
}

/// Why decoding tests are skipped here.
const NO_CODEC: &str = if cfg!(windows) {
    "no Media Foundation H.264 decoder on this machine"
} else {
    "set INVID_TEST_OPENH264 to Cisco's OpenH264 2.7.0"
};

/// The codec, or the test is skipped with a line saying so. With
/// INVID_TEST_REQUIRE_CODEC set, a missing codec fails the test instead.
macro_rules! need_codec {
    () => {
        match codec() {
            Some(c) => c,
            None => {
                assert!(
                    std::env::var_os("INVID_TEST_REQUIRE_CODEC").is_none(),
                    "no codec: {NO_CODEC}"
                );
                eprintln!("SKIPPED (decoding): {NO_CODEC}");
                return;
            }
        }
    };
}

/// The smallest clip every decoder takes: Media Foundation's minimum is
/// 48 × 48.
fn decodable() -> Stream264 {
    Stream264 {
        mbs_w: 3,
        mbs_h: 3,
        ..Default::default()
    }
}

/// A folder laid out as a profile's, with the codec kept in it, so
/// `Player::open` finds it without downloading.
#[cfg(target_os = "linux")]
fn codec_home() -> Option<&'static Path> {
    static HOME: OnceLock<Option<tempfile::TempDir>> = OnceLock::new();
    HOME.get_or_init(|| {
        let library = codec()?;
        let home = tempfile::tempdir().ok()?;
        let folder = crate::video_codec::folder(Some(home.path()))?;
        std::fs::create_dir_all(&folder).ok()?;
        std::fs::copy(library, crate::video_codec::library(&folder)).ok()?;
        Some(home)
    })
    .as_ref()
    .map(|h| h.path())
}

#[cfg(not(target_os = "linux"))]
fn codec_home() -> Option<&'static Path> {
    None
}

use std::path::Path;

/// Every frame a whole decode gives, from `seconds`.
fn decode_all(data: &[u8], library: &Path, from: f64) -> Result<Vec<Frame>, Refusal> {
    let parsed = Parsed::read(data)?;
    let shared = shared_for_tests();
    let mut stream = Stream::new(&parsed, data, Some(library.to_owned()))?;
    stream.start(from)?;
    let mut frames = Vec::new();
    for _ in 0..100_000 {
        if !stream.step(&shared, &mut frames) {
            break;
        }
    }
    Ok(frames)
}

fn shared_for_tests() -> Shared {
    Shared {
        stop: AtomicBool::new(false),
        status: Mutex::new(Status::Loading),
        info: Mutex::new(None),
        poster: Mutex::new(None),
        control: Mutex::new(Control::default()),
        wake: Condvar::new(),
        frames: Mutex::new(VecDeque::new()),
        clock: Mutex::new(Clock {
            at: 0.,
            since: Instant::now(),
            running: false,
            sound: false,
        }),
        target: AtomicU64::new(0),
        volume: AtomicU32::new(0),
        muted: AtomicBool::new(false),
        stats: Mutex::new(Stats::default()),
    }
}

/// The Y a frame's pixel came from (limited range, grey).
fn grey(f: &Frame, x: u32, y: u32) -> u8 {
    let i = ((y * f.width + x) * 4) as usize;
    f.bgra[i + 1]
}

fn expected_grey(y: u8) -> u8 {
    ((f32::from(y) - 16.) * 255. / 219.).round().clamp(0., 255.) as u8
}

// ---- Reading -----------------------------------------------------------------

#[test]
fn reads_a_clip_with_b_frames_and_sound() {
    let s = Stream264::default();
    let clip = pcm_clip(&s, &pictures(10), 0.5);
    let info = inspect(&clip).unwrap();
    assert_eq!((info.width, info.height), (32, 32));
    assert_eq!(info.sound, Sound::Plays);
    // Ten frames at 30 a second; the sound (24 frames of 1024) is longer.
    assert!(
        (info.duration - 24. * 1024. / 48_000.).abs() < 1e-6,
        "{}",
        info.duration
    );
    let movie = mp4::read(&clip).unwrap();
    let v = movie.video.unwrap();
    assert_eq!(v.start, 100);
    // Decode order I P B B: presentation times out of order.
    let pts: Vec<i64> = v.samples.iter().take(4).map(|s| s.pts).collect();
    assert_eq!(pts, [100, 400, 200, 300]);
    assert_eq!(v.seconds(100), 0.);
    assert!((v.duration() - 10. / 30.).abs() < 1e-9);
}

#[test]
fn refuses_other_formats_with_a_reason() {
    // WebM (EBML header) and Ogg.
    assert_eq!(
        inspect(&[0x1a, 0x45, 0xdf, 0xa3, 0x9f, 0x42, 0x86, 0x81, 1]),
        Err(Refusal::NotMp4)
    );
    assert_eq!(inspect(b"OggS\0\x02"), Err(Refusal::NotMp4));
    assert_eq!(inspect(b"RIFF\0\0\0\0AVI LIST"), Err(Refusal::NotMp4));
    assert_eq!(inspect(&[]), Err(Refusal::NotMp4));
    // HEVC in MP4.
    let s = Stream264::default();
    let mut mux = Mux::new(3000);
    mux.sps = s.sps();
    mux.pps = s.pps();
    mux.video
        .push((s.slice('I', 0, 0, Picture::flat(50)), 0, 0, true));
    mux.sample_entry = *b"hvc1";
    assert_eq!(inspect(&mux.build()), Err(Refusal::Codec));
    // Sound only.
    let mut sound = Mux::new(3000);
    sound.audio = vec![silent_aac(); 4];
    sound.sps = s.sps();
    sound.pps = s.pps();
    assert_eq!(inspect(&sound.build()), Err(Refusal::NoVideo));
}

#[test]
fn refuses_what_the_decoder_cannot_take() {
    // 4K: larger than the player decodes.
    let big = Stream264 {
        mbs_w: 240,
        mbs_h: 135,
        ..Default::default()
    };
    assert_eq!(
        h264::parse_sps(&big.sps()).map(|_| ()),
        Err(Refusal::TooLarge)
    );
    // 4:2:2 (High 4:2:2 profile).
    let mut w = BitWriter::default();
    w.bits(8, 122);
    w.bits(16, 30);
    w.ue(0);
    w.ue(2);
    w.ue(0);
    w.ue(0);
    w.bit(false);
    w.bit(false);
    w.trailing();
    assert_eq!(
        h264::parse_sps(&nal(0x67, &w.bytes)).map(|_| ()),
        Err(Refusal::Profile)
    );
}

#[test]
fn reads_colour_size_and_rotation() {
    let s = Stream264 {
        mbs_w: 7,
        mbs_h: 4,
        crop: (14, 6),
        full_range: true,
        matrix: Some(6),
        high: true,
    };
    let sps = h264::parse_sps(&s.sps()).unwrap();
    assert_eq!((sps.width, sps.height), (98, 58));
    assert_eq!(
        sps.colour(),
        h264::Colour {
            full_range: true,
            matrix: h264::Matrix::Bt601
        }
    );
    // No matrix: BT.601 below HD.
    let s = Stream264 {
        matrix: None,
        ..Default::default()
    };
    assert_eq!(
        h264::parse_sps(&s.sps()).unwrap().colour().matrix,
        h264::Matrix::Bt601
    );
    let s = Stream264::default();
    let mut mux = Mux::new(3000);
    mux.sps = s.sps();
    mux.pps = s.pps();
    mux.video
        .push((s.slice('I', 0, 0, Picture::flat(50)), 0, 0, true));
    for rotation in [90, 180, 270] {
        mux.rotation = rotation;
        assert_eq!(
            mp4::read(&mux.build()).unwrap().video.unwrap().rotation,
            rotation
        );
    }
}

/// Finds a box by path in a built clip: its header's offset.
fn find(data: &[u8], path: &[&[u8; 4]]) -> usize {
    let mut start = 0;
    let mut end = data.len();
    let mut at = 0;
    for (depth, kind) in path.iter().enumerate() {
        at = start;
        loop {
            assert!(at + 8 <= end, "{:?} not found", std::str::from_utf8(*kind));
            let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            if &data[at + 4..at + 8] == *kind {
                break;
            }
            at += size;
        }
        let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let skip = match *kind {
            b"stsd" => 16,
            _ => 8,
        };
        start = at + skip;
        end = at + size;
        let _ = depth;
    }
    at
}

fn set_u32(data: &mut [u8], at: usize, v: u32) {
    data[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

#[test]
fn malformed_lengths_are_refused_without_panicking() {
    let s = Stream264::default();
    let clip = pcm_clip(&s, &pictures(6), 0.2);
    let stbl: &[&[u8; 4]] = &[b"moov", b"trak", b"mdia", b"minf", b"stbl"];
    let at = |kind: &[u8; 4]| {
        let mut p = stbl.to_vec();
        p.push(kind);
        find(&clip, &p)
    };
    // A box larger than its parent, smaller than its header, or 1 (a
    // 64-bit size that is not there).
    for size in [u32::MAX, 0x7fff_ffff, 3, 7, 1] {
        let mut bad = clip.clone();
        set_u32(&mut bad, at(b"stsz"), size);
        assert!(inspect(&bad).is_err(), "stsz size {size}");
    }
    // A zero size inside a box: to the end of the parent, which then holds
    // the wrong things.
    let mut bad = clip.clone();
    set_u32(&mut bad, at(b"stco"), 0);
    let _ = inspect(&bad);
    // Oversized declarations: four billion samples in a small table, or
    // more than any track may have, refused before any allocation.
    for (kind, field) in [
        (b"stsz", 16),
        (b"stts", 12),
        (b"stco", 12),
        (b"stsc", 12),
        (b"ctts", 12),
    ] {
        for n in [u32::MAX, 600_001, 600_000, 1000] {
            let mut bad = clip.clone();
            set_u32(&mut bad, at(kind) + field, n);
            assert!(
                inspect(&bad).is_err(),
                "{} {n}",
                std::str::from_utf8(kind).unwrap()
            );
        }
    }
    // A zero-length declaration: no samples.
    let mut bad = clip.clone();
    set_u32(&mut bad, at(b"stsz") + 16, 0);
    assert!(inspect(&bad).is_err());
    // A sample offset past the end of the file: playing stops there.
    let mut bad = clip.clone();
    set_u32(&mut bad, at(b"stco") + 16, u32::MAX - 4);
    assert!(inspect(&bad).is_err());
    // Fixed sample size claiming 600,001 samples.
    let mut bad = clip.clone();
    set_u32(&mut bad, at(b"stsz") + 12, 10);
    set_u32(&mut bad, at(b"stsz") + 16, 600_001);
    assert_eq!(inspect(&bad), Err(Refusal::TooLong));
    // A timescale of zero, and an edit hours long.
    let mut bad = clip.clone();
    set_u32(
        &mut bad,
        find(&clip, &[b"moov", b"trak", b"mdia", b"mdhd"]) + 20,
        0,
    );
    assert!(inspect(&bad).is_err());
}

/// A small deterministic generator, for damage.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn damaged_and_cut_files_never_panic() {
    let s = Stream264::default();
    let clip = pcm_clip(&s, &pictures(8), 0.3);
    // Cut at every length.
    for len in 0..clip.len() {
        let _ = inspect(&clip[..len]);
    }
    // Random damage, in the header area and anywhere.
    let mut rng = Lcg(7);
    let moov_end = find(&clip, &[b"mdat"]);
    for round in 0..3000 {
        let mut bad = clip.clone();
        for _ in 0..1 + rng.next() % 4 {
            let limit = if round % 2 == 0 { moov_end } else { bad.len() };
            let i = rng.next() as usize % limit;
            bad[i] = rng.next() as u8;
        }
        if let Ok(parsed) = Parsed::read(&bad) {
            // The sample tables point inside the file.
            for t in [&parsed.movie.video, &parsed.movie.audio]
                .into_iter()
                .flatten()
            {
                for smp in &t.samples {
                    assert!(smp.offset + u64::from(smp.size) <= bad.len() as u64);
                }
            }
            // Rewriting every sample is bounded and never panics.
            let mut unit = Vec::new();
            for smp in &parsed.video().samples {
                let b = &bad[smp.offset as usize..][..smp.size as usize];
                let _ = parsed.config.annex_b(b, smp.sync, &mut unit);
            }
        }
    }
}

#[test]
fn a_cut_file_plays_up_to_the_cut() {
    let s = Stream264::default();
    let clip = pcm_clip(&s, &pictures(12), 0.);
    let full = mp4::read(&clip).unwrap().video.unwrap().samples.len();
    let cut = &clip[..clip.len() - 2000];
    let short = mp4::read(cut).unwrap().video.unwrap().samples.len();
    assert!(short < full && short > 0, "{short} of {full}");
}

#[test]
fn annex_b_checks_every_length() {
    let s = Stream264::default();
    let config = {
        let mut avcc = vec![1, 77, 0, 30, 0xff, 0xe1];
        let sps = s.sps();
        avcc.extend((sps.len() as u16).to_be_bytes());
        avcc.extend(&sps);
        let pps = s.pps();
        avcc.push(1);
        avcc.extend((pps.len() as u16).to_be_bytes());
        avcc.extend(&pps);
        h264::Config::read(&avcc).unwrap()
    };
    let mut out = Vec::new();
    // Length past the end, empty, zero-length only.
    assert!(
        config
            .annex_b(&[0, 0, 0, 9, 1, 2], false, &mut out)
            .is_err()
    );
    assert!(config.annex_b(&[], false, &mut out).is_err());
    assert!(config.annex_b(&[0, 0, 0, 0], false, &mut out).is_err());
    assert!(config.annex_b(&[0, 0], false, &mut out).is_err());
    assert!(
        config
            .annex_b(&[0, 0, 0, 2, 0x65, 1], true, &mut out)
            .is_ok()
    );
    assert!(out.starts_with(&[0, 0, 0, 1, 0x67]));
    assert!(out.ends_with(&[0, 0, 0, 1, 0x65, 1]));
}

#[test]
fn silent_aac_decodes_on_time() {
    let s = Stream264::default();
    let clip = pcm_clip(&s, &pictures(3), 1.);
    let movie = mp4::read(&clip).unwrap();
    let track = movie.audio.unwrap();
    let mut sound = audio::Sound::new(&track).unwrap();
    sound.seek(&track, 0.);
    let mut out = VecDeque::new();
    while sound.next(&track, &clip, &mut out) {}
    // 47 frames of 1024 at 48 kHz, to stereo.
    assert_eq!(out.len(), 47 * 1024 * 2);
    assert!(out.iter().all(|v| *v == 0.));
    // From half a second: what is left.
    sound.seek(&track, 0.5);
    out.clear();
    while sound.next(&track, &clip, &mut out) {}
    assert_eq!(out.len(), (47 * 1024 - 24_000) * 2);
}

// ---- Decoding (needs the codec) ---------------------------------------------

#[test]
fn b_frames_come_out_in_display_order() {
    let library = need_codec!();
    let s = decodable();
    let clip = pcm_clip(&s, &pictures(20), 0.);
    let frames = decode_all(&clip, &library, 0.).unwrap();
    assert_eq!(frames.len(), 20);
    for (d, f) in frames.iter().enumerate() {
        assert!((f.time - d as f64 / 30.).abs() < 1e-6, "{d}: {}", f.time);
        assert_eq!(grey(f, 5, 5), expected_grey(luma(d)), "frame {d}");
    }
}

#[test]
fn skipped_pictures_repeat_the_last() {
    let library = need_codec!();
    let s = decodable();
    let mut mux = Mux::new(3000);
    mux.sps = s.sps();
    mux.pps = s.pps();
    for i in 0..5u32 {
        let unit = if i == 0 {
            s.slice('I', 0, 0, Picture::flat(luma(4)))
        } else {
            s.skipped(i, 2 * i)
        };
        mux.video
            .push((unit, i64::from(i) * 100, i64::from(i) * 100, i == 0));
    }
    let frames = decode_all(&mux.build(), &library, 0.).unwrap();
    assert_eq!(frames.len(), 5);
    for f in &frames {
        assert_eq!(grey(f, 20, 20), expected_grey(luma(4)));
    }
}

#[test]
fn high_profile_with_crop_and_odd_shrink() {
    let library = need_codec!();
    let s = Stream264 {
        mbs_w: 7,
        mbs_h: 4,
        crop: (14, 6),
        high: true,
        ..Default::default()
    };
    let clip = pcm_clip(&s, &pictures(4), 0.);
    let frames = decode_all(&clip, &library, 0.).unwrap();
    assert_eq!(frames.len(), 4);
    assert_eq!((frames[0].width, frames[0].height), (98, 58));
    // Shrunk by two: 49 × 29, odd both ways.
    let parsed = Parsed::read(&clip).unwrap();
    let shared = shared_for_tests();
    shared.target.store(49 << 32 | 29, Relaxed);
    let mut stream = Stream::new(&parsed, &clip, Some(library)).unwrap();
    stream.start(0.).unwrap();
    let mut out = Vec::new();
    while stream.step(&shared, &mut out) {}
    assert_eq!((out[0].width, out[0].height), (49, 29));
    assert_eq!(grey(&out[3], 48, 28), expected_grey(luma(3)));
}

#[test]
fn colour_range_and_matrix_follow_the_stream() {
    let library = need_codec!();
    // A strong red, as BT.709 limited range codes it.
    let red = Picture {
        left: (63, 102, 240),
        right: (63, 102, 240),
    };
    let decode = |s: Stream264| {
        let clip = pcm_clip(&s, &[red], 0.);
        let f = decode_all(&clip, &library, 0.).unwrap().remove(0);
        (f.bgra[2], f.bgra[1], f.bgra[0])
    };
    let (r, g, b) = decode(decodable());
    assert!(r > 240 && g < 20 && b < 20, "709 limited: {r} {g} {b}");
    let as601 = decode(Stream264 {
        matrix: Some(6),
        ..decodable()
    });
    assert_ne!(as601, (r, g, b));
    // BT.601 reads the same numbers as R 233, G below zero, B 3.
    assert!(
        as601.0.abs_diff(233) <= 2 && as601.1 <= 1 && as601.2 <= 4,
        "601: {as601:?}"
    );
    let full = decode(Stream264 {
        full_range: true,
        ..decodable()
    });
    // Full range reads the same numbers as a darker, less clipped red.
    assert!(full.0 < r, "full {full:?}");
}

#[test]
fn rotated_video_stands_upright() {
    let library = need_codec!();
    // Left half dark, right half light; 64 × 48.
    let s = Stream264 {
        mbs_w: 4,
        mbs_h: 3,
        ..Default::default()
    };
    let p = Picture {
        left: (30, 128, 128),
        right: (200, 128, 128),
    };
    let mut mux = Mux::new(3000);
    mux.sps = s.sps();
    mux.pps = s.pps();
    mux.video.push((s.slice('I', 0, 0, p), 0, 0, true));
    mux.rotation = 90;
    let clip = mux.build();
    let info = inspect(&clip).unwrap();
    assert_eq!((info.width, info.height), (48, 64));
    let f = decode_all(&clip, &library, 0.).unwrap().remove(0);
    assert_eq!((f.width, f.height), (48, 64));
    // Turned clockwise: the left half is now on top.
    assert_eq!(grey(&f, 16, 5), expected_grey(30));
    assert_eq!(grey(&f, 16, 60), expected_grey(200));
}

#[test]
fn seeking_lands_on_the_frame_showing_then() {
    let library = need_codec!();
    let s = decodable();
    let clip = pcm_clip(&s, &pictures(30), 0.);
    // Keyframe only at the start: seeking decodes forward from it.
    for (seconds, first) in [(0.5, 15), (0.51, 15), (0.99, 29), (0.0, 0), (2.0, 29)] {
        let frames = decode_all(&clip, &library, seconds).unwrap();
        assert_eq!(
            grey(&frames[0], 1, 1),
            expected_grey(luma(first)),
            "at {seconds}"
        );
        assert_eq!(frames.len(), 30 - first);
    }
}

#[test]
fn damaged_pictures_are_skipped_not_shown() {
    let library = need_codec!();
    let s = decodable();
    let clip = pcm_clip(&s, &pictures(12), 0.);
    let mut rng = Lcg(3);
    for _ in 0..200 {
        let mut bad = clip.clone();
        let mdat = find(&clip, &[b"mdat"]) + 8;
        for _ in 0..4 {
            let i = mdat + rng.next() as usize % (bad.len() - mdat);
            bad[i] = rng.next() as u8;
        }
        if let Ok(frames) = decode_all(&bad, &library, 0.) {
            assert!(frames.len() <= 12);
            for f in &frames {
                assert_eq!(f.bgra.len(), (f.width * f.height * 4) as usize);
            }
        }
    }
}

#[test]
fn an_encoded_clip_plays_pauses_seeks_and_ends() {
    let _ = need_codec!();
    let clip = encoded_clip(64, 48, 45, true);
    let player = Player::open(
        Arc::new(clip),
        Options {
            output: NULL_OUTPUT.into(),
            codec_home: codec_home().map(Path::to_owned),
            volume: 1.,
            muted: false,
        },
    );
    wait_for(|| player.status() != Status::Loading);
    assert_eq!(player.status(), Status::Ready);
    let info = player.info().unwrap();
    assert_eq!(info.sound, Sound::Plays);
    assert!(player.take_poster().is_some());
    // Paused: nothing moves.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(player.position(), 0.);
    // Play half a second.
    player.play();
    let mut shown = run(&player, Duration::from_millis(500));
    assert!(player.position() > 0.35, "{}", player.position());
    // Late pictures are skipped by design, and a busy build machine makes
    // some late: the rest must still come well before the clip ends.
    let start = Instant::now();
    while shown < 8 && start.elapsed() < Duration::from_millis(500) {
        shown += run(&player, Duration::from_millis(50));
    }
    assert!(shown >= 8, "{shown}");
    player.pause();
    let at = player.position();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(player.position(), at);
    assert!(run(&player, Duration::from_millis(100)) <= 1);
    // Seek back, play to the end.
    player.seek(1.);
    let f = (0..100).find_map(|_| {
        std::thread::sleep(Duration::from_millis(5));
        player.take_frame()
    });
    assert!(f.is_some_and(|f| (f.time - 1.).abs() < 0.04));
    player.play();
    let start = Instant::now();
    while !player.ended() && start.elapsed() < Duration::from_secs(3) {
        let _ = player.take_frame();
        std::thread::sleep(Duration::from_millis(8));
    }
    assert!(player.ended());
    assert!((player.position() - info.duration).abs() < 1e-6);
    // Play again starts over.
    player.play();
    std::thread::sleep(Duration::from_millis(50));
    assert!(player.playing() && player.position() < 0.5);
}

#[test]
fn a_clip_without_sound_runs_on_its_own_clock() {
    let _ = need_codec!();
    let clip = encoded_clip(48, 32, 30, false);
    let player = Player::open(
        Arc::new(clip),
        Options {
            output: NULL_OUTPUT.into(),
            codec_home: codec_home().map(Path::to_owned),
            ..Default::default()
        },
    );
    wait_for(|| player.status() != Status::Loading);
    assert_eq!(player.info().unwrap().sound, Sound::None);
    player.play();
    let started = Instant::now();
    run(&player, Duration::from_millis(400));
    let drift = player.position() - started.elapsed().as_secs_f64();
    assert!(drift.abs() < 0.05, "{drift}");
}

#[test]
fn dropping_the_player_stops_its_threads() {
    let _ = need_codec!();
    let clip = Arc::new(encoded_clip(48, 32, 30, true));
    let player = Player::open(
        clip.clone(),
        Options {
            output: NULL_OUTPUT.into(),
            codec_home: codec_home().map(Path::to_owned),
            ..Default::default()
        },
    );
    wait_for(|| player.status() != Status::Loading);
    player.play();
    run(&player, Duration::from_millis(100));
    drop(player);
    // Both threads let go of the bytes.
    wait_for(|| Arc::strong_count(&clip) == 1);
    assert_eq!(Arc::strong_count(&clip), 1);
}

#[test]
fn players_refuse_what_they_cannot_play() {
    let player = Player::open(
        Arc::new(b"\x1a\x45\xdf\xa3 not really webm".to_vec()),
        Options::default(),
    );
    wait_for(|| player.status() != Status::Loading);
    assert_eq!(player.status(), Status::Failed(Refusal::NotMp4));
    player.play();
    assert!(!player.playing());
}

/// Measures sync and memory over a longer clip: run with
/// `cargo test -p invid-core --lib video::tests::long_clip -- --ignored --nocapture`.
#[test]
#[ignore = "takes 30 seconds"]
fn long_clip_keeps_sync_and_memory() {
    let _ = need_codec!();
    let seconds = 30;
    let clip = encoded_clip(320, 240, seconds * 30, true);
    let rss = || {
        std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
            .unwrap_or(0)
            * 4096
    };
    let player = Player::open(
        Arc::new(clip),
        Options {
            output: NULL_OUTPUT.into(),
            codec_home: codec_home().map(Path::to_owned),
            volume: 1.,
            muted: false,
        },
    );
    wait_for(|| player.status() != Status::Loading);
    player.set_target(320, 240);
    player.play();
    let started = Instant::now();
    let mut peak = 0;
    let mut after_warmup = 0;
    let mut worst_clock = 0f64;
    while !player.ended() && started.elapsed() < Duration::from_secs(seconds as u64 + 5) {
        let _ = player.take_frame();
        std::thread::sleep(Duration::from_millis(8));
        let clock_drift = player.position() - started.elapsed().as_secs_f64();
        if started.elapsed() > Duration::from_secs(1) {
            worst_clock = worst_clock.max(clock_drift.abs());
        }
        if after_warmup == 0 && started.elapsed() > Duration::from_secs(3) {
            after_warmup = rss();
        }
        peak = peak.max(rss());
    }
    let stats = player.stats();
    eprintln!(
        "{seconds} s: shown {} dropped {} worst late {:.1} ms; clock vs wall {:.1} ms; RSS at 3 s {} KB, peak {} KB",
        stats.shown,
        stats.dropped,
        stats.worst_late * 1000.,
        worst_clock * 1000.,
        after_warmup / 1024,
        peak / 1024
    );
    assert!(player.ended());
    assert!(stats.worst_late < 0.05);
    assert!(stats.shown as f64 >= seconds as f64 * 30. * 0.9);
    // Memory does not grow with the length played.
    assert!(
        peak < after_warmup + 8 * 1024 * 1024,
        "{after_warmup} → {peak}"
    );
}

fn wait_for(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Takes frames as the interface would for `time`; how many were shown.
fn run(player: &Player, time: Duration) -> usize {
    let start = Instant::now();
    let mut shown = 0;
    while start.elapsed() < time {
        if player.take_frame().is_some() {
            shown += 1;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    shown
}

/// A clip encoded by OpenH264 (constrained baseline, as screen share
/// sends): a bar moving over a gradient, 30 frames a second, a keyframe
/// each second, with silent AAC when `sound`.
#[cfg(target_os = "linux")]
pub(super) fn encoded_clip(width: usize, height: usize, frames: usize, sound: bool) -> Vec<u8> {
    use openh264::encoder::{Encoder, EncoderConfig, FrameRate};
    use openh264::formats::YUVBuffer;
    let api = openh264::OpenH264API::from_blob_path(codec().unwrap()).unwrap();
    let config = EncoderConfig::new().max_frame_rate(FrameRate::from_hz(30.));
    let mut encoder = Encoder::with_api_config(api, config).unwrap();
    let mut mux = Mux::new(3000);
    for i in 0..frames {
        if i % 30 == 0 {
            encoder.force_intra_frame();
        }
        let mut yuv = vec![128u8; width * height * 3 / 2];
        for y in 0..height {
            for x in 0..width {
                let bar = (x + width - (i * 2) % width) % width < width / 8;
                yuv[y * width + x] = if bar { 235 } else { (16 + (x + y) % 200) as u8 };
            }
        }
        let buffer = YUVBuffer::from_vec(yuv, width, height);
        let encoded = encoder.encode(&buffer).unwrap();
        let annex_b = encoded.to_vec();
        // Annex B → one length-prefixed sample; keep SPS/PPS for avcC.
        let mut sample = Vec::new();
        let mut sync = false;
        for unit in openh264::nal_units(&annex_b) {
            let unit = unit
                .strip_prefix(&[0, 0, 0, 1])
                .or_else(|| unit.strip_prefix(&[0, 0, 1]))
                .unwrap_or(unit);
            match unit.first().map(|h| h & 0x1f) {
                Some(7) => mux.sps = unit.to_vec(),
                Some(8) => mux.pps = unit.to_vec(),
                Some(t) => {
                    sync |= t == 5;
                    sample.extend((unit.len() as u32).to_be_bytes());
                    sample.extend_from_slice(unit);
                }
                None => {}
            }
        }
        mux.video
            .push((sample, i as i64 * 100, i as i64 * 100, sync));
    }
    if sound {
        let n = (frames as f64 / 30. * 48_000. / 1024.).ceil() as usize;
        mux.audio = vec![silent_aac(); n];
    }
    mux.prefixed = true;
    mux.build()
}

/// Without OpenH264's encoder: hand-written pictures, a keyframe each
/// second (its grey changing) and skipped P pictures between, at least
/// 48 × 48 for Media Foundation, with silent AAC when `sound`.
#[cfg(not(target_os = "linux"))]
pub(super) fn encoded_clip(width: usize, height: usize, frames: usize, sound: bool) -> Vec<u8> {
    let s = Stream264 {
        mbs_w: width.div_ceil(16).max(3) as u32,
        mbs_h: height.div_ceil(16).max(3) as u32,
        ..Default::default()
    };
    let mut mux = Mux::new(3000);
    mux.sps = s.sps();
    mux.pps = s.pps();
    for i in 0..frames {
        let k = (i % 30) as u32;
        let unit = if k == 0 {
            s.slice('I', 0, 0, Picture::flat(luma(i / 30)))
        } else {
            s.skipped(k, 2 * k)
        };
        mux.video
            .push((unit, i as i64 * 100, i as i64 * 100, k == 0));
    }
    if sound {
        let n = (frames as f64 / 30. * 48_000. / 1024.).ceil() as usize;
        mux.audio = vec![silent_aac(); n];
    }
    mux.build()
}

/// Real files, kept out of the repository (their licences are not ours):
/// `INVID_TEST_VIDEO_FILES=a.mp4:b.mp4 cargo test -p invid-core --lib
/// video::tests::real_files -- --ignored --nocapture`.
#[test]
#[ignore = "needs files named in INVID_TEST_VIDEO_FILES"]
fn real_files() {
    let library = need_codec!();
    let Some(list) = std::env::var_os("INVID_TEST_VIDEO_FILES") else {
        return;
    };
    for path in std::env::split_paths(&list) {
        let data = std::fs::read(&path).unwrap();
        let started = Instant::now();
        let result = decode_all(&data, &library, 0.);
        let name = path.file_name().unwrap().to_string_lossy();
        let info = inspect(&data);
        let frames = match result {
            Ok(f) => f,
            Err(e) => {
                eprintln!("{name}: refused, {e:?}");
                continue;
            }
        };
        let info = info.unwrap();
        let ordered = frames.windows(2).all(|w| w[1].time > w[0].time);
        let movie = mp4::read(&data).unwrap();
        let mut level = 0f32;
        let mut samples = 0usize;
        if let Some(track) = movie.audio.as_ref()
            && let Some(mut sound) = audio::Sound::new(track)
        {
            sound.seek(track, 0.);
            let mut out = VecDeque::new();
            while sound.next(track, &data, &mut out) {
                samples += out.len();
                level = out.iter().fold(level, |m, v| m.max(v.abs()));
                out.clear();
            }
        }
        // The same sound through symphonia's own MP4 reader, to compare.
        let reference = {
            use symphonia::core::{
                formats::{TrackType, probe::Hint},
                io::MediaSourceStream,
            };
            let input = MediaSourceStream::new(
                Box::new(std::io::Cursor::new(data.clone())),
                Default::default(),
            );
            let mut peak = 0f32;
            if let Ok(mut reader) = symphonia::default::get_probe().probe(
                &Hint::new(),
                input,
                Default::default(),
                Default::default(),
            ) && let Some(track) = reader.default_track(TrackType::Audio)
                && let Some(params) = track.codec_params.as_ref().and_then(|p| p.audio()).cloned()
                && let Ok(mut d) = symphonia::default::get_codecs()
                    .make_audio_decoder(&params, &Default::default())
            {
                let id = track.id;
                let mut buf = Vec::new();
                while let Ok(Some(p)) = reader.next_packet() {
                    if p.track_id != id {
                        continue;
                    }
                    if let Ok(a) = d.decode(&p) {
                        buf.resize(a.samples_interleaved(), 0.);
                        a.copy_to_slice_interleaved(&mut buf);
                        peak = buf.iter().fold(peak, |m, v: &f32| m.max(v.abs()));
                    }
                }
            }
            peak
        };
        eprintln!("{name}: symphonia's reader peak {reference:.3}, ours {level:.3}");
        eprintln!(
            "{name}: {}x{} {:.2} s {:?}; {} frames in {:.0} ms, first at {:.3} s, in order {ordered}; sound {:.2} s peak {level:.2}",
            info.width,
            info.height,
            info.duration,
            info.sound,
            frames.len(),
            started.elapsed().as_secs_f64() * 1000.,
            frames.first().map_or(-1., |f| f.time),
            samples as f64 / 96_000.
        );
        assert!(ordered && !frames.is_empty());
        // Seeking to the middle starts at the frame showing then.
        let mid = info.duration / 2.;
        let from = decode_all(&data, &library, mid).unwrap();
        assert!(from[0].time <= mid + 1e-6 && from.get(1).is_none_or(|f| f.time > mid));
    }
}

#[test]
fn extreme_scaling_deltas_do_not_overflow() {
    let mut w = BitWriter::default();
    w.bits(8, 100);
    w.bits(16, 30);
    w.ue(0);
    w.ue(1);
    w.ue(0);
    w.ue(0);
    w.bit(false);
    w.bit(true); // scaling matrix
    w.bit(true); // first list
    w.bits(31, 0); // the largest positive delta
    w.bits(32, u32::MAX - 1);
    w.trailing();
    let _ = h264::parse_sps(&nal(0x67, &w.bytes));
}
