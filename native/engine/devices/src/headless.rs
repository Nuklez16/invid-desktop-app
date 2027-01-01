//! What stands in for sound devices, share video and the Linux keyring in a
//! build without the `desktop` feature. Each says there is none, so the
//! engine and invid-core need no cases of their own.
use crate::{Audio, Endpoint, Result};

const NO_SOUND: &str = "this build has no sound devices";

pub fn endpoints() -> Result<Vec<Endpoint>> {
    Err(NO_SOUND.into())
}

pub(crate) fn run(_id: &str, _capture: bool, _stereo: bool, _audio: &Audio) -> Result<()> {
    Err(NO_SOUND.into())
}

#[derive(Default)]
pub struct TimerResolution;
impl TimerResolution {
    pub fn new() -> Self {
        Self
    }
    pub fn active(&self) -> bool {
        false
    }
}

pub struct AudioPriority;
impl AudioPriority {
    pub fn new(_pro: bool) -> Self {
        Self
    }
    pub fn active(&self) -> bool {
        false
    }
}

/// Nothing encodes or shows video: opening either fails, so no `Viewer` or
/// `Encoder` ever exists.
pub mod video {
    use crate::{
        Result,
        encoding::{Control, ViewerStatus},
    };
    use std::sync::Arc;

    const NO_VIDEO: &str = "this build has no video";

    #[derive(Clone, Copy)]
    pub struct Surface {
        pub parent: isize,
        pub x: i32,
        pub y: i32,
        pub width: i32,
        pub height: i32,
    }

    pub struct Frame {
        pub bytes: Vec<u8>,
        pub timestamp: u32,
        pub keyframe: bool,
    }

    pub enum Viewer {}
    impl Viewer {
        pub fn open(_rect: Surface) -> Result<Self> {
            Err(NO_VIDEO.into())
        }
        pub fn status(&self) -> &ViewerStatus {
            match *self {}
        }
        pub fn place(&self, _rect: Surface) {
            match *self {}
        }
        pub fn frame(&self, _seq: u64, _time: u32, _key: bool, _data: Vec<u8>) {
            match *self {}
        }
    }

    pub enum Encoder {}
    impl Encoder {
        pub fn start(
            _fps: u32,
            _bitrate: u32,
            _control: Arc<Control>,
            _output: impl FnMut(Result<Frame>) -> bool + Send + 'static,
        ) -> Result<Self> {
            Err(NO_VIDEO.into())
        }
        pub fn push(&self, _frame: Arc<Vec<u8>>, _time: u32) {
            match *self {}
        }
    }

    pub fn has_frame_sink() -> bool {
        false
    }
}

/// Windows keeps DPAPI, which needs no desktop. Linux has only the keyring,
/// which does: such a build seals with a key file (sealing.rs).
#[cfg(target_os = "linux")]
pub mod protection {
    use std::io;
    use zeroize::Zeroizing;

    pub fn protect(_data: &mut [u8], _entropy: &mut [u8], _seal: bool) -> io::Result<Zeroizing<Vec<u8>>> {
        Err(io::Error::new(io::ErrorKind::NotConnected, "no keyring: this build uses a key file"))
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    #[test]
    fn no_stream_starts() {
        for capture in [false, true] {
            let failed = |_| panic!("said on the stream's thread");
            let error = crate::Stream::start(String::new(), capture, failed).err();
            assert_eq!(error.expect("no stream").kind(), ErrorKind::Unsupported);
        }
    }
}
