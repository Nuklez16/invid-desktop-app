//! H.264 decoding as screen share does it: on Linux Cisco's OpenH264,
//! downloaded from Cisco and checked by video_codec.rs (the openh264 crate
//! checks its SHA-256 again on load); on Windows the system's Media
//! Foundation decoder through the engine's `Codec`.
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
        // Media Foundation's transform keeps no more than the engine's
        // `Codec` hands back; the last reordered pictures are not drained.
        #[cfg(not(target_os = "linux"))]
        let _ = out;
    }
}

/// Windows: the engine's Media Foundation H.264 transform, as screen share
/// uses it. NOT COMPILED OR RUN on the Linux machine this was written on.
#[cfg(windows)]
mod mf {
    use super::{Planes, Refusal};

    pub struct Codec {
        codec: invid_devices::video::Codec,
        width: u32,
        height: u32,
        time: u32,
    }

    impl Codec {
        pub fn new(width: u32, height: u32, fps: u32) -> Result<Self, Refusal> {
            let codec = invid_devices::video::Codec::new(false, width, height, fps.clamp(1, 60), 0)
                .map_err(|_| Refusal::Decoder)?;
            Ok(Self {
                codec,
                width,
                height,
                time: 0,
            })
        }

        pub fn push(&mut self, unit: &[u8], out: &mut dyn FnMut(&Planes)) -> Result<(), ()> {
            // Sample times only need to rise; the picture's place comes
            // from the sample table.
            self.time = self.time.wrapping_add(3000);
            let Some(frame) = self.codec.push(unit, self.time).map_err(|_| ())? else {
                return Ok(());
            };
            // The engine checked the length: I420, width × height × 3/2.
            let (w, h) = (self.width as usize, self.height as usize);
            let luma = w * h;
            let chroma = luma / 4;
            let bytes = &frame.bytes;
            if bytes.len() < luma + 2 * chroma {
                return Err(());
            }
            out(&Planes {
                width: w,
                height: h,
                y: &bytes[..luma],
                u: &bytes[luma..luma + chroma],
                v: &bytes[luma + chroma..luma + 2 * chroma],
                y_stride: w,
                uv_stride: w / 2,
            });
            Ok(())
        }
    }
}
