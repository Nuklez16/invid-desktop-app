//! The MP4 (and QuickTime) container, read for one H.264 video track and one
//! AAC sound track. symphonia's reader skips composition offsets (`ctts`)
//! and edit lists, which B-frames and AAC priming need, so the sample
//! tables are read here. Files come from other people: every size, count
//! and offset is checked against the bytes before it is used, tables are
//! bounded before anything is allocated, and nothing here panics.
use super::limits::{MAX_DURATION, MAX_SAMPLES};

/// Why a file is not played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not an MP4 or QuickTime file (WebM, Ogg, AVI…).
    NotMp4,
    /// An MP4 whose video is not H.264 (HEVC, AV1, VP9, MPEG-4 Part 2…).
    Codec,
    /// H.264 the decoder does not take: interlaced, 4:2:2 or 4:4:4, more
    /// than 8 bits, or an unknown profile.
    Profile,
    /// Larger than the player decodes.
    TooLarge,
    /// Longer than the player plays, or with more samples than it reads.
    TooLong,
    /// Fragmented MP4 (streaming segments), which the player does not read.
    Fragmented,
    /// No video track.
    NoVideo,
    /// Broken: bad sizes, offsets or tables.
    Damaged,
    /// The decoder could not be loaded, or decoded nothing.
    Decoder,
}

/// One sample (a coded picture or sound frame), in decode order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub offset: u64,
    pub size: u32,
    /// Presentation time in the track's timescale (decode time plus the
    /// composition offset).
    pub pts: i64,
    pub sync: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// H.264 with its `avcC` record.
    Avc { config: Vec<u8> },
    /// AAC with its AudioSpecificConfig.
    Aac {
        config: Vec<u8>,
        channels: u16,
        rate: u32,
    },
    /// A video format this player does not decode.
    OtherVideo,
    /// A sound format this player does not decode.
    OtherSound,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub timescale: u32,
    pub samples: Vec<Sample>,
    pub entry: Entry,
    /// Seconds before the first sample shows (a leading empty edit).
    pub delay: f64,
    /// The media time (track timescale) that shows first (the first edit's
    /// start; B-frame streams and AAC priming start past zero).
    pub start: i64,
    /// Seconds the edit shows, when the edit list says.
    pub length: Option<f64>,
    /// Clockwise rotation from the track matrix: 0, 90, 180 or 270.
    pub rotation: u16,
    /// Pixel aspect (`pasp`), horizontal over vertical spacing.
    pub pixel_aspect: Option<(u32, u32)>,
    /// How long the samples last, in the track timescale: the last
    /// presentation end, from the decode times.
    pub span: i64,
}

impl Track {
    /// When a sample shows, in seconds from the start of the movie.
    pub fn seconds(&self, pts: i64) -> f64 {
        (pts.saturating_sub(self.start)) as f64 / f64::from(self.timescale) + self.delay
    }

    /// The media time (track timescale) for `seconds` of the movie.
    pub fn media_time(&self, seconds: f64) -> i64 {
        let t = ((seconds - self.delay).max(0.) * f64::from(self.timescale)).round();
        (t as i64).saturating_add(self.start)
    }

    /// The seconds this track shows for.
    pub fn duration(&self) -> f64 {
        let end = self.seconds(self.span);
        match self.length {
            Some(length) => end.min(self.delay + length),
            None => end,
        }
        .clamp(0., MAX_DURATION)
    }
}

#[derive(Debug, Default)]
pub struct Movie {
    pub video: Option<Track>,
    pub audio: Option<Track>,
}

impl Movie {
    pub fn duration(&self) -> f64 {
        let v = self.video.as_ref().map_or(0., Track::duration);
        let a = self.audio.as_ref().map_or(0., Track::duration);
        v.max(a)
    }
}

/// Reads the movie's tracks: the first video track and the first sound
/// track. A video track that is not H.264 is returned with
/// `Entry::OtherVideo` so the caller can say why it does not play.
pub fn read(data: &[u8]) -> Result<Movie, Refusal> {
    if data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) || data.starts_with(b"OggS") {
        return Err(Refusal::NotMp4);
    }
    // An MP4 opens with ftyp; QuickTime files may open with moov, a free
    // or wide box, or mdat.
    let opening = data.get(4..8).unwrap_or_default();
    if !matches!(
        opening,
        b"ftyp" | b"moov" | b"free" | b"wide" | b"mdat" | b"skip"
    ) {
        return Err(Refusal::NotMp4);
    }
    let mut moov = None;
    let mut fragments = false;
    for b in Boxes::new(data, 0, data.len()) {
        // A file cut off inside its last box (usually the media data)
        // still plays up to the cut, once its movie box has been read.
        let Ok(b) = b else { break };
        match &b.kind {
            b"moov" if moov.is_none() => moov = Some(b),
            b"moof" => fragments = true,
            _ => {}
        }
    }
    let moov = moov.ok_or(Refusal::Damaged)?;
    let mut movie = Movie::default();
    let mut movie_scale = 0u32;
    let mut traks = Vec::new();
    for b in Boxes::new(data, moov.start, moov.end) {
        let b = b?;
        match &b.kind {
            b"mvhd" => movie_scale = mvhd(b.body(data))?,
            b"mvex" => fragments = true,
            b"trak" if traks.len() < 32 => traks.push(b),
            _ => {}
        }
    }
    if fragments {
        return Err(Refusal::Fragmented);
    }
    for trak in traks {
        let Some((handler, track)) = track(data, &trak, movie_scale)? else {
            continue;
        };
        match handler {
            Handler::Video if movie.video.is_none() => movie.video = Some(track),
            Handler::Sound if movie.audio.is_none() => movie.audio = Some(track),
            _ => {}
        }
    }
    Ok(movie)
}

/// A box: its type and where its body lies.
#[derive(Clone, Copy, Debug)]
struct Bx {
    kind: [u8; 4],
    start: usize,
    end: usize,
}

impl Bx {
    fn body<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        data.get(self.start..self.end).unwrap_or(&[])
    }
}

/// The boxes between `start` and `end`, each checked to lie inside.
struct Boxes<'a> {
    data: &'a [u8],
    at: usize,
    end: usize,
    count: usize,
    failed: bool,
}

impl<'a> Boxes<'a> {
    fn new(data: &'a [u8], start: usize, end: usize) -> Self {
        Self {
            data,
            at: start,
            end: end.min(data.len()),
            count: 0,
            failed: false,
        }
    }
}

impl Iterator for Boxes<'_> {
    type Item = Result<Bx, Refusal>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.at >= self.end {
            return None;
        }
        self.count += 1;
        let header = self.data.get(self.at..self.end)?;
        let parsed = (|| {
            if self.count > 100_000 || header.len() < 8 {
                return Err(Refusal::Damaged);
            }
            let size = u32::from_be_bytes(header[..4].try_into().map_err(|_| Refusal::Damaged)?);
            let kind: [u8; 4] = header[4..8].try_into().map_err(|_| Refusal::Damaged)?;
            let (head, size) = match size {
                // To the end of the enclosing box (or file).
                0 => (8, header.len() as u64),
                1 => {
                    let large = header.get(8..16).ok_or(Refusal::Damaged)?;
                    (
                        16,
                        u64::from_be_bytes(large.try_into().map_err(|_| Refusal::Damaged)?),
                    )
                }
                n => (8, u64::from(n)),
            };
            if size < head as u64 || size > header.len() as u64 {
                return Err(Refusal::Damaged);
            }
            let start = self.at + head;
            let end = self.at + size as usize;
            Ok(Bx { kind, start, end })
        })();
        match parsed {
            Ok(b) => {
                self.at = b.end;
                Some(Ok(b))
            }
            Err(e) => {
                // A box cut off at the end of the file stops the walk; one
                // inside a box is damage.
                self.failed = true;
                Some(Err(e))
            }
        }
    }
}

/// A big-endian reader over a box body that refuses to read past it.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], Refusal> {
        let end = self.at.checked_add(n).ok_or(Refusal::Damaged)?;
        let bytes = self.data.get(self.at..end).ok_or(Refusal::Damaged)?;
        self.at = end;
        Ok(bytes)
    }
    fn skip(&mut self, n: usize) -> Result<(), Refusal> {
        self.take(n).map(|_| ())
    }
    fn u8(&mut self) -> Result<u8, Refusal> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, Refusal> {
        Ok(u16::from_be_bytes(
            self.take(2)?.try_into().map_err(|_| Refusal::Damaged)?,
        ))
    }
    fn u32(&mut self) -> Result<u32, Refusal> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().map_err(|_| Refusal::Damaged)?,
        ))
    }
    fn u64(&mut self) -> Result<u64, Refusal> {
        Ok(u64::from_be_bytes(
            self.take(8)?.try_into().map_err(|_| Refusal::Damaged)?,
        ))
    }
    fn left(&self) -> usize {
        self.data.len().saturating_sub(self.at)
    }
    /// A table's entry count, refused when the entries cannot fit in what
    /// is left of the box, or when there are more than any track may have.
    fn count(&mut self, entry: usize) -> Result<usize, Refusal> {
        let n = self.u32()? as usize;
        if n > MAX_SAMPLES {
            return Err(Refusal::TooLong);
        }
        if n.checked_mul(entry).is_none_or(|bytes| bytes > self.left()) {
            return Err(Refusal::Damaged);
        }
        Ok(n)
    }
}

fn mvhd(body: &[u8]) -> Result<u32, Refusal> {
    let mut r = Reader::new(body);
    let version = r.u8()?;
    r.skip(3)?;
    r.skip(if version == 1 { 16 } else { 8 })?;
    r.u32()
}

enum Handler {
    Video,
    Sound,
    Other,
}

/// A trak's handler and samples; None for a track of no use (no samples,
/// or neither video nor sound).
fn track(data: &[u8], trak: &Bx, movie_scale: u32) -> Result<Option<(Handler, Track)>, Refusal> {
    let mut rotation = 0;
    let mut elst = None;
    let mut mdia = None;
    for b in Boxes::new(data, trak.start, trak.end) {
        let b = b?;
        match &b.kind {
            b"tkhd" => rotation = tkhd(b.body(data))?,
            b"edts" => {
                for e in Boxes::new(data, b.start, b.end) {
                    let e = e?;
                    if &e.kind == b"elst" {
                        elst = Some(e);
                    }
                }
            }
            b"mdia" => mdia = Some(b),
            _ => {}
        }
    }
    let Some(mdia) = mdia else {
        return Ok(None);
    };
    let mut timescale = 0;
    let mut handler = Handler::Other;
    let mut minf = None;
    for b in Boxes::new(data, mdia.start, mdia.end) {
        let b = b?;
        match &b.kind {
            b"mdhd" => timescale = mdhd(b.body(data))?,
            b"hdlr" => {
                let mut r = Reader::new(b.body(data));
                r.skip(8)?;
                handler = match r.take(4)? {
                    b"vide" => Handler::Video,
                    b"soun" => Handler::Sound,
                    _ => Handler::Other,
                };
            }
            b"minf" => minf = Some(b),
            _ => {}
        }
    }
    if matches!(handler, Handler::Other) {
        return Ok(None);
    }
    if timescale == 0 {
        return Err(Refusal::Damaged);
    }
    let stbl = minf
        .and_then(|m| {
            Boxes::new(data, m.start, m.end)
                .filter_map(Result::ok)
                .find(|b| &b.kind == b"stbl")
        })
        .ok_or(Refusal::Damaged)?;
    let tables = Tables::read(data, &stbl)?;
    let (entry, pixel_aspect) = match &handler {
        Handler::Video => video_entry(tables.stsd.ok_or(Refusal::Damaged)?)?,
        _ => (sound_entry(tables.stsd.ok_or(Refusal::Damaged)?)?, None),
    };
    let (samples, span) = tables.samples(data.len() as u64, timescale)?;
    if samples.is_empty() {
        return Ok(None);
    }
    let (delay, start, length) = match elst {
        Some(e) => edits(e.body(data), movie_scale)?,
        None => (0., 0, None),
    };
    // Without an edit list, B-frame streams start at the first sample's
    // presentation time.
    let start = if elst.is_none() {
        samples.iter().map(|s| s.pts).min().unwrap_or(0).max(0)
    } else {
        start
    };
    let track = Track {
        timescale,
        samples,
        entry,
        delay,
        start,
        length,
        rotation: if matches!(handler, Handler::Video) {
            rotation
        } else {
            0
        },
        pixel_aspect,
        span,
    };
    if track.duration() >= MAX_DURATION {
        return Err(Refusal::TooLong);
    }
    Ok(Some((handler, track)))
}

/// The rotation in a track header's matrix (only quarter turns; anything
/// else draws upright).
fn tkhd(body: &[u8]) -> Result<u16, Refusal> {
    let mut r = Reader::new(body);
    let version = r.u8()?;
    r.skip(3)?;
    // Times, track id, reserved, duration; reserved, layer, group, volume,
    // reserved.
    r.skip(if version == 1 { 32 } else { 20 })?;
    r.skip(16)?;
    let mut m = [0i32; 9];
    for v in &mut m {
        *v = r.u32()? as i32;
    }
    let one = 0x1_0000;
    Ok(match (m[0], m[1], m[3], m[4]) {
        (0, b, c, 0) if b == one && c == -one => 90,
        (a, 0, 0, d) if a == -one && d == -one => 180,
        (0, b, c, 0) if b == -one && c == one => 270,
        _ => 0,
    })
}

fn mdhd(body: &[u8]) -> Result<u32, Refusal> {
    let mut r = Reader::new(body);
    let version = r.u8()?;
    r.skip(3)?;
    r.skip(if version == 1 { 16 } else { 8 })?;
    r.u32()
}

/// The first edits: a leading empty edit's length in seconds, then the
/// first media edit's start (track timescale) and length in seconds.
/// Later edits (cuts within the file) are not followed.
fn edits(body: &[u8], movie_scale: u32) -> Result<(f64, i64, Option<f64>), Refusal> {
    let mut r = Reader::new(body);
    let version = r.u8()?;
    r.skip(3)?;
    let n = r.count(if version == 1 { 20 } else { 12 })?;
    let scale = f64::from(movie_scale.max(1));
    let mut delay = 0.;
    for _ in 0..n.min(64) {
        let (duration, time) = if version == 1 {
            (r.u64()?, r.u64()? as i64)
        } else {
            (u64::from(r.u32()?), i64::from(r.u32()? as i32))
        };
        let _rate = r.u32()?;
        let seconds = duration as f64 / scale;
        if !seconds.is_finite() || seconds > MAX_DURATION {
            return Err(Refusal::TooLong);
        }
        if time == -1 {
            delay += seconds;
            continue;
        }
        if time < 0 {
            return Err(Refusal::Damaged);
        }
        return Ok((delay, time, (duration > 0).then_some(seconds)));
    }
    Ok((delay, 0, None))
}

/// A sample table's boxes.
#[derive(Default)]
struct Tables<'a> {
    stsd: Option<&'a [u8]>,
    stts: Option<&'a [u8]>,
    ctts: Option<&'a [u8]>,
    stss: Option<&'a [u8]>,
    stsc: Option<&'a [u8]>,
    stsz: Option<(&'a [u8], bool)>,
    stco: Option<(&'a [u8], bool)>,
}

impl<'a> Tables<'a> {
    fn read(data: &'a [u8], stbl: &Bx) -> Result<Self, Refusal> {
        let mut t = Self::default();
        for b in Boxes::new(data, stbl.start, stbl.end) {
            let b = b?;
            let body = b.body(data);
            match &b.kind {
                b"stsd" => t.stsd = Some(body),
                b"stts" => t.stts = Some(body),
                b"ctts" => t.ctts = Some(body),
                b"stss" => t.stss = Some(body),
                b"stsc" => t.stsc = Some(body),
                b"stsz" => t.stsz = Some((body, false)),
                b"stz2" => t.stsz = Some((body, true)),
                b"stco" => t.stco = Some((body, false)),
                b"co64" => t.stco = Some((body, true)),
                _ => {}
            }
        }
        Ok(t)
    }

    /// Every sample, in decode order, with its place and time. Samples past
    /// the end of a cut-off file are left out. Also the end of the last
    /// sample in the track's time.
    fn samples(&self, file: u64, timescale: u32) -> Result<(Vec<Sample>, i64), Refusal> {
        // Sizes.
        let (stsz, compact) = self.stsz.ok_or(Refusal::Damaged)?;
        let mut r = Reader::new(stsz);
        r.skip(4)?;
        let sizes: Vec<u32> = if compact {
            r.skip(3)?;
            let bits = r.u8()?;
            if !matches!(bits, 4 | 8 | 16) {
                return Err(Refusal::Damaged);
            }
            let n = r.u32()? as usize;
            if n > MAX_SAMPLES {
                return Err(Refusal::TooLong);
            }
            let bytes = (n * usize::from(bits)).div_ceil(8);
            let table = r.take(bytes)?;
            (0..n)
                .map(|i| match bits {
                    4 => u32::from((table[i / 2] >> if i % 2 == 0 { 4 } else { 0 }) & 15),
                    8 => u32::from(table[i]),
                    _ => u32::from(u16::from_be_bytes([table[2 * i], table[2 * i + 1]])),
                })
                .collect()
        } else {
            let fixed = r.u32()?;
            if fixed != 0 {
                let n = r.u32()? as usize;
                if n > MAX_SAMPLES {
                    return Err(Refusal::TooLong);
                }
                vec![fixed; n]
            } else {
                let n = r.count(4)?;
                (0..n).map(|_| r.u32()).collect::<Result<_, _>>()?
            }
        };
        let n = sizes.len();
        if n == 0 {
            return Ok((Vec::new(), 0));
        }

        // Chunk offsets.
        let (stco, wide) = self.stco.ok_or(Refusal::Damaged)?;
        let mut r = Reader::new(stco);
        r.skip(4)?;
        let chunks = r.count(if wide { 8 } else { 4 })?;
        let offsets: Vec<u64> = (0..chunks)
            .map(|_| {
                if wide {
                    r.u64()
                } else {
                    r.u32().map(u64::from)
                }
            })
            .collect::<Result<_, _>>()?;

        // Samples per chunk.
        let mut r = Reader::new(self.stsc.ok_or(Refusal::Damaged)?);
        r.skip(4)?;
        let runs = r.count(12)?;
        let mut stsc = Vec::with_capacity(runs);
        for _ in 0..runs {
            let first = r.u32()?;
            let per = r.u32()?;
            r.skip(4)?;
            if first == 0 || stsc.last().is_some_and(|&(f, _)| first <= f) {
                return Err(Refusal::Damaged);
            }
            stsc.push((first, per));
        }

        // Decode times.
        let mut r = Reader::new(self.stts.ok_or(Refusal::Damaged)?);
        r.skip(4)?;
        let entries = r.count(8)?;
        let mut deltas = Vec::with_capacity(entries);
        let mut total = 0usize;
        for _ in 0..entries {
            let count = r.u32()? as usize;
            let delta = r.u32()?;
            total = total.saturating_add(count);
            deltas.push((count, delta));
        }
        if total < n {
            return Err(Refusal::Damaged);
        }

        // Composition offsets.
        let mut offsets_ct = Vec::new();
        if let Some(ctts) = self.ctts {
            let mut r = Reader::new(ctts);
            r.skip(4)?;
            let entries = r.count(8)?;
            for _ in 0..entries {
                let count = r.u32()? as usize;
                // Version 0 says unsigned; writers put negative offsets in
                // it anyway, as players read it signed.
                let offset = r.u32()? as i32;
                offsets_ct.push((count, offset));
            }
        }

        // Sync samples (1-based numbers); all are sync without the table.
        let mut sync = None;
        if let Some(stss) = self.stss {
            let mut r = Reader::new(stss);
            r.skip(4)?;
            let entries = r.count(4)?;
            let mut marks = vec![false; n];
            for _ in 0..entries {
                let i = r.u32()? as usize;
                if let Some(m) = i.checked_sub(1).and_then(|i| marks.get_mut(i)) {
                    *m = true;
                }
            }
            sync = Some(marks);
        }

        let limit = (MAX_DURATION * f64::from(timescale)) as i64 * 2;
        let mut samples = Vec::with_capacity(n);
        let mut dts: i64 = 0;
        let mut span: i64 = 0;
        let (mut delta_run, mut delta_left) = (0, deltas.first().map_or(0, |d| d.0));
        let (mut ct_run, mut ct_left) = (0, offsets_ct.first().map_or(0, |c| c.0));
        let mut index = 0;
        let mut run = 0;
        'chunks: for (c, &chunk_offset) in offsets.iter().enumerate() {
            let number = c as u32 + 1;
            // Runs are in order of their first chunk, so one walk over both
            // tables is enough, however long a file makes them.
            while stsc.get(run).is_some_and(|(first, _)| *first <= number) {
                run += 1;
            }
            let per = run.checked_sub(1).map_or(0, |r| stsc[r].1) as usize;
            if per > n {
                return Err(Refusal::Damaged);
            }
            let mut offset = chunk_offset;
            for _ in 0..per {
                if index == n {
                    break 'chunks;
                }
                let size = sizes[index];
                let end = offset
                    .checked_add(u64::from(size))
                    .ok_or(Refusal::Damaged)?;
                // A cut-off file plays up to where it was cut.
                if end > file || size == 0 {
                    break 'chunks;
                }
                while delta_left == 0 {
                    delta_run += 1;
                    delta_left = deltas.get(delta_run).ok_or(Refusal::Damaged)?.0;
                }
                delta_left -= 1;
                let delta = i64::from(deltas[delta_run].1);
                let mut ct = 0;
                if !offsets_ct.is_empty() {
                    while ct_left == 0 && ct_run + 1 < offsets_ct.len() {
                        ct_run += 1;
                        ct_left = offsets_ct[ct_run].0;
                    }
                    ct_left = ct_left.saturating_sub(1);
                    ct = i64::from(offsets_ct[ct_run].1);
                }
                let pts = dts + ct;
                if dts > limit || pts.abs() > limit {
                    return Err(Refusal::TooLong);
                }
                samples.push(Sample {
                    offset,
                    size,
                    pts,
                    sync: sync.as_ref().is_none_or(|s| s[index]),
                });
                span = span.max(pts + delta);
                dts += delta;
                offset = end;
                index += 1;
            }
        }
        Ok((samples, span))
    }
}

/// The first sample description of a video track: H.264's `avcC`, or a
/// format this player does not decode.
fn video_entry(stsd: &[u8]) -> Result<(Entry, Option<(u32, u32)>), Refusal> {
    let (kind, start, end) = first_entry(stsd)?;
    if !matches!(&kind, b"avc1" | b"avc3") {
        return Ok((Entry::OtherVideo, None));
    }
    // VisualSampleEntry: 78 bytes, then its boxes.
    let body = stsd.get(start..end).ok_or(Refusal::Damaged)?;
    let mut config = None;
    let mut aspect = None;
    if body.len() < 78 {
        return Err(Refusal::Damaged);
    }
    for b in Boxes::new(body, 78, body.len()) {
        let Ok(b) = b else { break };
        match &b.kind {
            b"avcC" => config = Some(b.body(body).to_vec()),
            b"pasp" => {
                let mut r = Reader::new(b.body(body));
                let (h, v) = (r.u32()?, r.u32()?);
                if h > 0 && v > 0 {
                    aspect = Some((h, v));
                }
            }
            _ => {}
        }
    }
    let config = config.ok_or(Refusal::Damaged)?;
    if config.len() > 64 * 1024 {
        return Err(Refusal::Damaged);
    }
    Ok((Entry::Avc { config }, aspect))
}

/// The first sample description of a sound track: AAC's config, or a
/// format this player does not decode.
fn sound_entry(stsd: &[u8]) -> Result<Entry, Refusal> {
    let (kind, start, end) = first_entry(stsd)?;
    if &kind != b"mp4a" {
        return Ok(Entry::OtherSound);
    }
    let body = stsd.get(start..end).ok_or(Refusal::Damaged)?;
    let mut r = Reader::new(body);
    r.skip(8)?;
    let version = r.u16()?;
    r.skip(6)?;
    let channels = r.u16()?;
    r.skip(6)?;
    let rate = r.u32()? >> 16;
    // QuickTime's sound description versions add fields.
    let boxes_at = 28
        + match version {
            0 => 0,
            1 => 16,
            2 => 36,
            _ => return Ok(Entry::OtherSound),
        };
    let mut esds = None;
    for b in Boxes::new(body, boxes_at, body.len()) {
        let Ok(b) = b else { break };
        match &b.kind {
            b"esds" => esds = Some(b.body(body)),
            // QuickTime keeps esds inside a wave box.
            b"wave" => {
                for w in Boxes::new(body, b.start, b.end) {
                    let Ok(w) = w else { break };
                    if &w.kind == b"esds" {
                        esds = Some(w.body(body));
                    }
                }
            }
            _ => {}
        }
    }
    let Some(config) = esds.and_then(|e| aac_config(e).ok().flatten()) else {
        return Ok(Entry::OtherSound);
    };
    Ok(Entry::Aac {
        config,
        channels,
        rate,
    })
}

/// The first entry of an `stsd`: its format and where its body lies
/// within the `stsd` body.
fn first_entry(stsd: &[u8]) -> Result<([u8; 4], usize, usize), Refusal> {
    let mut r = Reader::new(stsd);
    r.skip(4)?;
    if r.u32()? == 0 {
        return Err(Refusal::Damaged);
    }
    let b = Boxes::new(stsd, 8, stsd.len())
        .next()
        .ok_or(Refusal::Damaged)??;
    Ok((b.kind, b.start, b.end))
}

/// The AudioSpecificConfig in an ES descriptor, when the stream is AAC.
fn aac_config(esds: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
    let mut r = Reader::new(esds);
    r.skip(4)?;
    // Descriptor lengths are 1–4 bytes of 7 bits.
    fn header(r: &mut Reader) -> Result<(u8, usize), Refusal> {
        let tag = r.u8()?;
        let mut len = 0usize;
        for _ in 0..4 {
            let b = r.u8()?;
            len = (len << 7) | usize::from(b & 0x7f);
            if b & 0x80 == 0 {
                break;
            }
        }
        Ok((tag, len))
    }
    let (tag, _) = header(&mut r)?;
    if tag != 3 {
        return Ok(None);
    }
    r.skip(2)?;
    let flags = r.u8()?;
    if flags & 0x80 != 0 {
        r.skip(2)?;
    }
    if flags & 0x40 != 0 {
        let n = r.u8()?;
        r.skip(usize::from(n))?;
    }
    if flags & 0x20 != 0 {
        r.skip(2)?;
    }
    let (tag, _) = header(&mut r)?;
    if tag != 4 {
        return Ok(None);
    }
    let object = r.u8()?;
    // MPEG-4 AAC, and MPEG-2 AAC Main, LC and SSR.
    if !matches!(object, 0x40 | 0x66 | 0x67 | 0x68) {
        return Ok(None);
    }
    r.skip(12)?;
    let (tag, len) = header(&mut r)?;
    if tag != 5 || !(2..=64).contains(&len) {
        return Ok(None);
    }
    Ok(Some(r.take(len)?.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
        let mut out = vec![0; 4];
        for v in values {
            out.extend(v.to_be_bytes());
        }
        out
    }

    fn sizes(n: u32) -> Vec<u8> {
        table([1, n])
    }

    /// A file may name as many chunks and runs as a track may have samples.
    /// Looking each chunk up among all runs would take hours of work.
    #[test]
    fn huge_chunk_tables_are_read_in_one_walk() {
        let n = MAX_SAMPLES as u32;
        let stsz = sizes(n);
        let stco = table(std::iter::once(n).chain((0..n).map(|_| 0)));
        // Every run holds no samples, so no chunk ends the walk early.
        let stsc = table(std::iter::once(n).chain((1..=n).flat_map(|c| [c, 0, 1])));
        let stts = table([1, n, 1]);
        let tables = Tables {
            stts: Some(&stts),
            stsc: Some(&stsc),
            stsz: Some((&stsz, false)),
            stco: Some((&stco, false)),
            ..Tables::default()
        };
        let started = std::time::Instant::now();
        let (samples, _) = tables.samples(1 << 30, 1000).unwrap();
        assert!(samples.is_empty());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// Chunks before the first run hold nothing; later ones follow the
    /// latest run that has started.
    #[test]
    fn chunks_follow_their_run() {
        let stsz = sizes(5);
        let stco = table([4, 100, 200, 300, 400]);
        let stsc = table([2, 2, 1, 1, 4, 3, 1]);
        let stts = table([1, 5, 10]);
        let tables = Tables {
            stts: Some(&stts),
            stsc: Some(&stsc),
            stsz: Some((&stsz, false)),
            stco: Some((&stco, false)),
            ..Tables::default()
        };
        let (samples, span) = tables.samples(1000, 1000).unwrap();
        let offsets: Vec<u64> = samples.iter().map(|s| s.offset).collect();
        assert_eq!(offsets, [200, 300, 400, 401, 402]);
        assert_eq!(span, 50);
    }
}
