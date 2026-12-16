//! H.264 decoding as screen share does it: on Linux Cisco's OpenH264,
//! downloaded from Cisco and checked by video_codec.rs (the openh264 crate
//! checks its SHA-256 again on load); on Windows the system's Media
//! Foundation decoder through the engine's `FileDecoder` (share's `Codec`
//! set up for recorded files: display order, draining, coded size).
//!
//! The engine's own Linux decoder is private to its share viewer (it draws
//! through the share presenter, assumes BT.709 limited range and has no
//! presentation times), so the same library is loaded here with the
//! openh264 crate's safe interface. Decoders give pictures in display
//! order; which sample each picture is comes from the sample table (see
//! `Reorder`), so neither decoder needs to carry timestamps.
use super::mp4::Refusal;
use super::picture::Planes;
use std::path::Path;

pub struct Decoder {
    #[cfg(target_os = "linux")]
    inner: openh264::decoder::Decoder,
    #[cfg(windows)]
    inner: mf::Codec,
}

impl Decoder {
    /// A decoder for pictures of `width` × `height` at about `fps`.
    #[allow(unused_variables)]
    pub fn new(library: Option<&Path>, width: u32, height: u32, fps: u32) -> Result<Self, Refusal> {
        #[cfg(target_os = "linux")]
        {
            use openh264::decoder::{DecoderConfig, Flush};
            let api = openh264::OpenH264API::from_blob_path(library.ok_or(Refusal::Decoder)?)
                .map_err(|_| Refusal::Decoder)?;
            // No flushing after each picture: that would push B-frame
            // streams out of order.
            let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
            let inner = openh264::decoder::Decoder::with_api_config(api, config)
                .map_err(|_| Refusal::Decoder)?;
            Ok(Self { inner })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                inner: mf::Codec::new(width, height, fps)?,
            })
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        Err(Refusal::Decoder)
    }

    /// Decodes one access unit (Annex B) and passes on the picture that
    /// comes out, if one does. Err when the unit could not be decoded.
    pub fn push(&mut self, unit: &[u8], out: &mut dyn FnMut(&Planes)) -> Result<(), ()> {
        #[cfg(target_os = "linux")]
        {
            use openh264::formats::YUVSource;
            let picture = self.inner.decode(unit).map_err(|_| ())?;
            if let Some(p) = picture {
                let (width, height) = p.dimensions();
                let (y_stride, uv_stride, _) = p.strides();
                out(&Planes {
                    width,
                    height,
                    y: p.y(),
                    u: p.u(),
                    v: p.v(),
                    y_stride,
                    uv_stride,
                });
            }
            Ok(())
        }
        #[cfg(windows)]
        {
            self.inner.push(unit, out)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (unit, out);
            Err(())
        }
    }

    /// The pictures still held for reordering, at the end of the stream.
    pub fn flush(&mut self, out: &mut dyn FnMut(&Planes)) {
        #[cfg(target_os = "linux")]
        {
            use openh264::formats::YUVSource;
            if let Ok(pictures) = self.inner.flush_remaining() {
                for p in pictures {
                    let (width, height) = p.dimensions();
                    let (y_stride, uv_stride, _) = p.strides();
                    out(&Planes {
                        width,
                        height,
                        y: p.y(),
                        u: p.u(),
                        v: p.v(),
                        y_stride,
                        uv_stride,
                    });
                }
            }
        }
        #[cfg(windows)]
        self.inner.drain(out);
        #[cfg(not(any(target_os = "linux", windows)))]
        let _ = out;
    }

    /// Readies the decoder for a new start (a seek or a replay), dropping
    /// what it holds. False when it cannot, and a new one is needed: always
    /// on Linux, where a new decoder is cheap.
    pub fn restart(&mut self) -> bool {
        #[cfg(windows)]
        {
            self.inner.flush()
        }
        #[cfg(not(windows))]
        false
    }
}

/// Windows: the engine's Media Foundation H.264 decoder for files. Written
/// on Linux; compiled and run on the Windows test machine.
#[cfg(windows)]
mod mf {
    use super::{Planes, Refusal};
    use crate::video::limits::{MAX_HEIGHT, MAX_PIXELS, MAX_WIDTH};
    use invid_devices::video::{FileDecoder, FileLimits, Picture};

    pub struct Codec {
        decoder: FileDecoder,
        /// The size the stream's SPS shows, for decoders that give no
        /// display aperture: anything past it is cropped off.
        shown: (u32, u32),
    }

    impl Codec {
        pub fn new(width: u32, height: u32, fps: u32) -> Result<Self, Refusal> {
            let limits = FileLimits {
                max_width: MAX_WIDTH,
                max_height: MAX_HEIGHT,
                max_pixels: u64::from(MAX_PIXELS),
            };
            // Below the decoder's minimum (48 × 48), too large, or no
            // decoder on this machine: the Save card.
            let decoder =
                FileDecoder::new(width, height, fps, limits).map_err(|_| Refusal::Decoder)?;
            Ok(Self {
                decoder,
                shown: (width, height),
            })
        }

        pub fn push(&mut self, unit: &[u8], out: &mut dyn FnMut(&Planes)) -> Result<(), ()> {
            let pictures = self.decoder.push(unit).map_err(|_| ())?;
            for picture in &pictures {
                self.emit(picture, out)?;
            }
            Ok(())
        }

        pub fn drain(&mut self, out: &mut dyn FnMut(&Planes)) {
            if let Ok(pictures) = self.decoder.drain() {
                for picture in &pictures {
                    if self.emit(picture, out).is_err() {
                        break;
                    }
                }
            }
        }

        pub fn flush(&mut self) -> bool {
            self.decoder.flush().is_ok()
        }

        fn emit(&self, p: &Picture, out: &mut dyn FnMut(&Planes)) -> Result<(), ()> {
            let width = p.width.min(self.shown.0) as usize;
            let height = p.height.min(self.shown.1) as usize;
            // The engine checked each plane lies inside the buffer; slicing
            // checks the starts again, and the converter the lengths.
            let plane = |start: usize| p.bytes.get(start..).ok_or(());
            out(&Planes {
                width,
                height,
                y: plane(p.y)?,
                u: plane(p.u)?,
                v: plane(p.v)?,
                y_stride: p.y_stride,
                uv_stride: p.uv_stride,
            });
            Ok(())
        }
    }
}
