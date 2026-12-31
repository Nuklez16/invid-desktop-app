//! Stands in for `decoder.rs` in a headless build: no video opens.
use super::{mp4::Refusal, picture::Planes};
use std::path::Path;

pub enum Decoder {}

impl Decoder {
    pub fn new(_: Option<&Path>, _: u32, _: u32, _: u32) -> Result<Self, Refusal> {
        Err(Refusal::Decoder)
    }
    pub fn push(&mut self, _: &[u8], _: &mut dyn FnMut(&Planes)) -> Result<(), ()> {
        match *self {}
    }
    pub fn flush(&mut self, _: &mut dyn FnMut(&Planes)) {
        match *self {}
    }
    pub fn restart(&mut self) -> bool {
        match *self {}
    }
}
