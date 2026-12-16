//! Decoded pictures to the BGRA frames GPUI draws: shrunk by a whole factor
//! when the player is drawn smaller than the video, converted with the
//! stream's range and matrix, then turned upright.
use super::h264::{Colour, Matrix};
use super::limits::{MAX_HEIGHT, MAX_PIXELS, MAX_WIDTH};

/// A frame to draw: `width` × `height` BGRA, and when it shows.
#[derive(Clone, PartialEq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// Seconds from the start of the video.
    pub time: f64,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("time", &self.time)
            .finish_non_exhaustive()
    }
}

/// A 4:2:0 picture as a decoder hands it over (planes with strides).
pub struct Planes<'a> {
    pub width: usize,
    pub height: usize,
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub y_stride: usize,
    pub uv_stride: usize,
}

impl Planes<'_> {
    /// Whether the picture is one the player draws. The stream can change its
    /// size after the header that was checked, so decoded pictures are held
    /// to the same limits.
    fn allowed(&self) -> bool {
        self.width <= MAX_WIDTH as usize
            && self.height <= MAX_HEIGHT as usize
            && self.width * self.height <= MAX_PIXELS as usize
    }

    /// Whether every row the size and strides name lies in the planes.
    fn fits(&self) -> bool {
        let (cw, ch) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let need = |stride: usize, w: usize, h: usize| {
            (stride >= w && h > 0)
                .then(|| (h - 1).checked_mul(stride)?.checked_add(w))
                .flatten()
        };
        self.width > 0
            && self.height > 0
            && need(self.y_stride, self.width, self.height).is_some_and(|n| n <= self.y.len())
            && need(self.uv_stride, cw, ch).is_some_and(|n| n <= self.u.len() && n <= self.v.len())
    }
}

/// How a picture becomes a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub colour: Colour,
    /// Clockwise quarter turns to stand it upright: 0, 90, 180 or 270.
    pub rotation: u16,
    /// Shrink by this whole factor (1 to 4).
    pub shrink: usize,
}

/// The whole factor that keeps a `width` × `height` picture at least as
/// large as `target` (device pixels, after rotation is applied), from 1 to 4.
pub fn shrink_for(width: u32, height: u32, rotation: u16, target: (u32, u32)) -> usize {
    let (w, h) = if rotation % 180 == 90 {
        (height, width)
    } else {
        (width, height)
    };
    if target.0 == 0 || target.1 == 0 {
        return 1;
    }
    let (tw, th) = target;
    (w / tw).min(h / th).clamp(1, 4) as usize
}

/// Scratch kept between frames so converting allocates only the frame.
#[derive(Default)]
pub struct Converter {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    upright: Vec<u8>,
}

impl Converter {
    /// The frame for a picture; None when its planes are not as large as
    /// it says.
    pub fn convert(&mut self, p: &Planes, shape: Shape, time: f64) -> Option<Frame> {
        if !p.allowed() || !p.fits() {
            return None;
        }
        let k = shape.shrink.clamp(1, 4);
        let (w, h) = ((p.width / k).max(1), (p.height / k).max(1));
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let (y, u, v, ys, uvs): (&[u8], &[u8], &[u8], usize, usize) = if k == 1 {
            (p.y, p.u, p.v, p.y_stride, p.uv_stride)
        } else {
            shrink_plane(p.y, p.y_stride, p.width, p.height, k, w, h, &mut self.y);
            let (sw, sh) = (p.width.div_ceil(2), p.height.div_ceil(2));
            shrink_plane(p.u, p.uv_stride, sw, sh, k, cw, ch, &mut self.u);
            shrink_plane(p.v, p.uv_stride, sw, sh, k, cw, ch, &mut self.v);
            (&self.y, &self.u, &self.v, w, cw)
        };
        let image = yuv::YuvPlanarImage {
            width: w as u32,
            height: h as u32,
            y_plane: y,
            y_stride: ys as u32,
            u_plane: u,
            u_stride: uvs as u32,
            v_plane: v,
            v_stride: uvs as u32,
        };
        let range = if shape.colour.full_range {
            yuv::YuvRange::Full
        } else {
            yuv::YuvRange::Limited
        };
        let matrix = match shape.colour.matrix {
            Matrix::Bt601 => yuv::YuvStandardMatrix::Bt601,
            Matrix::Bt709 => yuv::YuvStandardMatrix::Bt709,
            Matrix::Bt2020 => yuv::YuvStandardMatrix::Bt2020,
            Matrix::Smpte240 => yuv::YuvStandardMatrix::Smpte240,
        };
        let rotation = shape.rotation % 360;
        let target = if rotation == 0 {
            &mut Vec::new()
        } else {
            &mut self.upright
        };
        target.clear();
        target.resize(w * h * 4, 0);
        yuv::yuv420_to_bgra(&image, target, (w * 4) as u32, range, matrix).ok()?;
        if rotation == 0 {
            return Some(Frame {
                width: w as u32,
                height: h as u32,
                bgra: std::mem::take(target),
                time,
            });
        }
        let (bgra, width, height) = rotate(&self.upright, w, h, rotation);
        Some(Frame {
            width: width as u32,
            height: height as u32,
            bgra,
            time,
        })
    }
}

/// Averages `k` × `k` blocks of a plane into `out` (`w` × `h`, packed).
#[allow(clippy::too_many_arguments)]
fn shrink_plane(
    src: &[u8],
    stride: usize,
    sw: usize,
    sh: usize,
    k: usize,
    w: usize,
    h: usize,
    out: &mut Vec<u8>,
) {
    out.clear();
    out.resize(w * h, 0);
    for oy in 0..h {
        let y0 = (oy * k).min(sh - 1);
        let y1 = (y0 + k).min(sh);
        for ox in 0..w {
            let x0 = (ox * k).min(sw - 1);
            let x1 = (x0 + k).min(sw);
            let mut sum = 0u32;
            for row in src[y0 * stride..].chunks(stride).take(y1 - y0) {
                sum += row[x0..x1].iter().map(|&b| u32::from(b)).sum::<u32>();
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            out[oy * w + ox] = ((sum + n / 2) / n) as u8;
        }
    }
}

/// Turns a packed BGRA picture clockwise by 90, 180 or 270 degrees.
fn rotate(src: &[u8], w: usize, h: usize, rotation: u16) -> (Vec<u8>, usize, usize) {
    let (ow, oh) = if rotation == 180 { (w, h) } else { (h, w) };
    let mut out = vec![0; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let (ox, oy) = match rotation {
                90 => (h - 1 - y, x),
                180 => (w - 1 - x, h - 1 - y),
                _ => (y, w - 1 - x),
            };
            let s = (y * w + x) * 4;
            let d = (oy * ow + ox) * 4;
            out[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
    (out, ow, oh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_over_the_limit_are_not_converted() {
        // The stream can grow after the header the player checked.
        for (w, h) in [(3840usize, 2160usize), (1936, 16), (16, 1936), (1920, 1104)] {
            let (y, u, v) = flat(w, h, 16, 128, 128);
            let planes = Planes {
                width: w,
                height: h,
                y: &y,
                u: &u,
                v: &v,
                y_stride: w,
                uv_stride: w.div_ceil(2),
            };
            let shape = Shape {
                colour: Colour {
                    full_range: false,
                    matrix: Matrix::Bt709,
                },
                rotation: 0,
                shrink: 1,
            };
            assert!(Converter::default().convert(&planes, shape, 0.).is_none());
        }
    }

    fn flat(width: usize, height: usize, y: u8, u: u8, v: u8) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        (vec![y; width * height], vec![u; cw * ch], vec![v; cw * ch])
    }

    fn convert(
        w: usize,
        h: usize,
        yuv: (u8, u8, u8),
        colour: Colour,
        rotation: u16,
        shrink: usize,
    ) -> Frame {
        let (y, u, v) = flat(w, h, yuv.0, yuv.1, yuv.2);
        let planes = Planes {
            width: w,
            height: h,
            y: &y,
            u: &u,
            v: &v,
            y_stride: w,
            uv_stride: w.div_ceil(2),
        };
        Converter::default()
            .convert(
                &planes,
                Shape {
                    colour,
                    rotation,
                    shrink,
                },
                0.,
            )
            .unwrap()
    }

    const LIMITED_709: Colour = Colour {
        full_range: false,
        matrix: Matrix::Bt709,
    };

    #[test]
    fn limited_and_full_range() {
        // Limited black and white are 16 and 235; full are 0 and 255.
        let px = |f: Frame| [f.bgra[0], f.bgra[1], f.bgra[2]];
        assert_eq!(
            px(convert(4, 4, (16, 128, 128), LIMITED_709, 0, 1)),
            [0, 0, 0]
        );
        assert_eq!(
            px(convert(4, 4, (235, 128, 128), LIMITED_709, 0, 1)),
            [255, 255, 255]
        );
        let full = Colour {
            full_range: true,
            matrix: Matrix::Bt709,
        };
        assert_eq!(px(convert(4, 4, (0, 128, 128), full, 0, 1)), [0, 0, 0]);
        assert_eq!(
            px(convert(4, 4, (255, 128, 128), full, 0, 1)),
            [255, 255, 255]
        );
        // Limited 128 is a lighter grey than full 128 reads as.
        let mid = px(convert(4, 4, (128, 128, 128), LIMITED_709, 0, 1))[0];
        assert!((128..=132).contains(&mid), "{mid}");
    }

    #[test]
    fn bt601_and_bt709_differ_as_they_should() {
        // A strong red in BT.709 (Y 63, Cb 102, Cr 240): BT.601 reads the
        // same numbers as a less saturated red with more green.
        let red709 = convert(2, 2, (63, 102, 240), LIMITED_709, 0, 1);
        let red601 = convert(
            2,
            2,
            (63, 102, 240),
            Colour {
                full_range: false,
                matrix: Matrix::Bt601,
            },
            0,
            1,
        );
        let (b7, g7, r7) = (red709.bgra[0], red709.bgra[1], red709.bgra[2]);
        let (_, g6, r6) = (red601.bgra[0], red601.bgra[1], red601.bgra[2]);
        assert!(r7 > 240 && g7 < 20 && b7 < 20, "{r7} {g7} {b7}");
        assert!(g6 < g7 || r6 != r7, "601 {r6} {g6}");
        assert_ne!(red709.bgra, red601.bgra);
    }

    #[test]
    fn odd_sizes_convert() {
        for (w, h) in [(1, 1), (3, 5), (97, 57), (2, 7)] {
            let f = convert(w, h, (235, 128, 128), LIMITED_709, 0, 1);
            assert_eq!((f.width as usize, f.height as usize), (w, h));
            assert_eq!(f.bgra.len(), w * h * 4);
            assert!(f.bgra.chunks(4).all(|p| p[..3] == [255, 255, 255]));
        }
    }

    #[test]
    fn short_planes_are_refused() {
        let y = vec![0; 15];
        let uv = vec![0; 4];
        let planes = Planes {
            width: 4,
            height: 4,
            y: &y,
            u: &uv,
            v: &uv,
            y_stride: 4,
            uv_stride: 2,
        };
        let shape = Shape {
            colour: LIMITED_709,
            rotation: 0,
            shrink: 1,
        };
        assert!(Converter::default().convert(&planes, shape, 0.).is_none());
        let planes = Planes {
            y_stride: 3,
            ..planes
        };
        assert!(Converter::default().convert(&planes, shape, 0.).is_none());
    }

    #[test]
    fn rotation_turns_clockwise() {
        // 2 × 1: left pixel A, right pixel B. A quarter turn clockwise puts
        // A on top.
        let src = [1, 1, 1, 1, 2, 2, 2, 2];
        let (out, w, h) = rotate(&src, 2, 1, 90);
        assert_eq!((w, h), (1, 2));
        assert_eq!(out, [1, 1, 1, 1, 2, 2, 2, 2]);
        let (out, ..) = rotate(&src, 2, 1, 270);
        assert_eq!(out, [2, 2, 2, 2, 1, 1, 1, 1]);
        let (out, w, h) = rotate(&src, 2, 1, 180);
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, [2, 2, 2, 2, 1, 1, 1, 1]);
        let f = convert(6, 4, (235, 128, 128), LIMITED_709, 90, 1);
        assert_eq!((f.width, f.height), (4, 6));
    }

    #[test]
    fn shrinks_by_whole_factors() {
        assert_eq!(shrink_for(1920, 1080, 0, (480, 270)), 4);
        assert_eq!(shrink_for(1920, 1080, 0, (960, 540)), 2);
        assert_eq!(shrink_for(1920, 1080, 0, (1000, 600)), 1);
        assert_eq!(shrink_for(1080, 1920, 90, (480, 270)), 4);
        assert_eq!(shrink_for(100, 100, 0, (0, 0)), 1);
        assert_eq!(shrink_for(100, 100, 0, (1, 1)), 4);
        let f = convert(9, 7, (235, 128, 128), LIMITED_709, 0, 2);
        assert_eq!((f.width, f.height), (4, 3));
        assert!(f.bgra.chunks(4).all(|p| p[..3] == [255, 255, 255]));
    }
}
