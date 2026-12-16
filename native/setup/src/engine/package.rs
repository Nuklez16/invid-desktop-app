//! The setup file: this program, then the app compressed with xz, then a
//! trailer giving the lengths and SHA-256 digests. The uninstaller is the
//! program alone.
//!
//! Trailer, little-endian: program length, compressed length, app length
//! (u64 each), SHA-256 of everything before the trailer, SHA-256 of the
//! app, `MAGIC`.
use liblzma::{
    read::XzDecoder,
    stream::{Check, Filters, LzmaOptions, PRESET_EXTREME, Stream},
    write::XzEncoder,
};
use sha2::{Digest, Sha256};
use std::{
    io::{self, ErrorKind, Read, Write},
    ops::Range,
};

pub const MAGIC: &[u8; 8] = b"InvidPk1";
const TRAILER: usize = 3 * 8 + 2 * 32 + MAGIC.len();

/// The parts of this setup file.
#[derive(Clone, Debug, PartialEq)]
pub enum Contents {
    Setup(Payload),
    /// The program alone: the uninstaller.
    Stub,
    /// Cut short, altered or not ours.
    Damaged,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Payload {
    /// The program's length: the uninstaller is `file[..stub]`.
    pub stub: usize,
    pub packed: Range<usize>,
    pub app_len: u64,
    pub app_hash: [u8; 32],
}

fn u16_at(file: &[u8], at: usize) -> Option<u64> {
    Some(u16::from_le_bytes(file.get(at..at + 2)?.try_into().ok()?).into())
}

fn u32_at(file: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?).into())
}

fn u64_at(file: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(file.get(at..at + 8)?.try_into().ok()?))
}

/// Where a 64-bit Windows program's own bytes end: its headers, sections,
/// symbol table (MinGW builds keep one) and certificate. Anything after
/// that was appended.
pub fn pe_end(file: &[u8]) -> Option<u64> {
    if file.get(..2)? != b"MZ" {
        return None;
    }
    let pe = usize::try_from(u32_at(file, 0x3c)?).ok()?;
    if file.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let coff = pe + 4;
    let sections = u16_at(file, coff + 2)?;
    let symbols_at = u32_at(file, coff + 8)?;
    let symbols = u32_at(file, coff + 12)?;
    let optional = coff + 20;
    let optional_len = usize::try_from(u16_at(file, coff + 16)?).ok()?;
    // PE32+ only.
    if u16_at(file, optional)? != 0x20b {
        return None;
    }
    let mut end = u32_at(file, optional + 60)?;
    let table = optional + optional_len;
    for index in 0..usize::try_from(sections).ok()? {
        let section = table + index * 40;
        let size = u32_at(file, section + 16)?;
        if size > 0 {
            end = end.max(u32_at(file, section + 20)? + size);
        }
    }
    if symbols_at > 0 {
        let strings = symbols_at + symbols * 18;
        let strings_len = u32_at(file, usize::try_from(strings).ok()?).unwrap_or(0);
        end = end.max(strings + strings_len.max(4));
    }
    // The certificate table's entry holds a file offset, not an address.
    if u32_at(file, optional + 108)? > 4 {
        let certificate = optional + 112 + 4 * 8;
        let size = u32_at(file, certificate + 4)?;
        if size > 0 {
            end = end.max(u32_at(file, certificate)? + size);
        }
    }
    Some(end)
}

pub fn inspect(file: &[u8]) -> Contents {
    let len = file.len();
    if len < TRAILER || &file[len - MAGIC.len()..] != MAGIC {
        return if pe_end(file) == Some(len as u64) {
            Contents::Stub
        } else {
            Contents::Damaged
        };
    }
    let at = len - TRAILER;
    let read = || -> Option<Payload> {
        let stub = usize::try_from(u64_at(file, at)?).ok()?;
        let packed = usize::try_from(u64_at(file, at + 8)?).ok()?;
        let app_len = u64_at(file, at + 16)?;
        let digest = &file[at + 24..at + 56];
        let app_hash = file[at + 56..at + 88].try_into().ok()?;
        let packed = stub..stub.checked_add(packed)?;
        (packed.end == at
            && pe_end(&file[..stub]) == Some(stub as u64)
            && Sha256::digest(&file[..at])[..] == *digest)
            .then_some(Payload {
                stub,
                packed,
                app_len,
                app_hash,
            })
    };
    read().map_or(Contents::Damaged, Contents::Setup)
}

/// Builds a setup file from the program and the app.
pub fn pack(stub: &[u8], app: &[u8]) -> io::Result<Vec<u8>> {
    if inspect(stub) != Contents::Stub {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "the setup program must be a 64-bit Windows program with nothing appended",
        ));
    }
    if pe_end(app).is_none() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "the app must be a 64-bit Windows program",
        ));
    }
    let mut options = LzmaOptions::new_preset(9 | PRESET_EXTREME)?;
    // The whole app fits the dictionary.
    options.dict_size(64 << 20);
    let mut filters = Filters::new();
    filters.x86().lzma2(&options);
    let stream = Stream::new_stream_encoder(&filters, Check::Crc64)?;
    let mut encoder = XzEncoder::new_stream(stub.to_vec(), stream);
    encoder.write_all(app)?;
    let mut file = encoder.finish()?;
    let packed = file.len() - stub.len();
    let digest = Sha256::digest(&file);
    for field in [stub.len() as u64, packed as u64, app.len() as u64] {
        file.extend_from_slice(&field.to_le_bytes());
    }
    file.extend_from_slice(&digest);
    file.extend_from_slice(&Sha256::digest(app));
    file.extend_from_slice(MAGIC);
    Ok(file)
}

/// Decompresses the app into `out`, reporting the bytes written so far.
/// Fails unless the result has the length and digest the trailer gives.
pub fn unpack(
    file: &[u8],
    payload: &Payload,
    out: &mut dyn Write,
    progress: &mut dyn FnMut(u64),
) -> io::Result<()> {
    let mut decoder = XzDecoder::new(&file[payload.packed.clone()]);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    let mut written = 0u64;
    loop {
        let read = decoder.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        written += read as u64;
        if written > payload.app_len {
            break;
        }
        hasher.update(&buffer[..read]);
        out.write_all(&buffer[..read])?;
        progress(written);
    }
    if written != payload.app_len || hasher.finalize()[..] != payload.app_hash {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "the app in this setup file is damaged",
        ));
    }
    out.flush()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal PE32+ image: headers, then one section of `body` bytes.
    pub(crate) fn program(body: &[u8]) -> Vec<u8> {
        let mut file = vec![0u8; 0x200];
        file[..2].copy_from_slice(b"MZ");
        file[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        file[0x40..0x44].copy_from_slice(b"PE\0\0");
        let coff = 0x44;
        file[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes());
        file[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
        file[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes());
        let optional = coff + 20;
        file[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        file[optional + 60..optional + 64].copy_from_slice(&0x200u32.to_le_bytes());
        file[optional + 108..optional + 112].copy_from_slice(&16u32.to_le_bytes());
        let section = optional + 240;
        file[section + 16..section + 20].copy_from_slice(&(body.len() as u32).to_le_bytes());
        file[section + 20..section + 24].copy_from_slice(&0x200u32.to_le_bytes());
        file.extend_from_slice(body);
        file
    }

    fn app() -> Vec<u8> {
        program(&b"the app ".repeat(40_000))
    }

    #[test]
    fn finds_the_end_of_a_program() {
        let stub = program(b"setup");
        assert_eq!(pe_end(&stub), Some(stub.len() as u64));
        assert_eq!(inspect(&stub), Contents::Stub);
        let mut cut = stub.clone();
        cut.pop();
        assert_eq!(inspect(&cut), Contents::Damaged);
        let mut longer = stub.clone();
        longer.push(0);
        assert_eq!(inspect(&longer), Contents::Damaged);
        assert_eq!(pe_end(b"MZ"), None);
        assert_eq!(inspect(b"not a program"), Contents::Damaged);
    }

    #[test]
    fn counts_a_symbol_table_and_certificate() {
        let mut file = program(b"body");
        let end = file.len() as u32;
        let coff = 0x44;
        file[coff + 8..coff + 12].copy_from_slice(&end.to_le_bytes());
        file[coff + 12..coff + 16].copy_from_slice(&2u32.to_le_bytes());
        file.extend_from_slice(&[0; 36]);
        file.extend_from_slice(&10u32.to_le_bytes());
        file.extend_from_slice(&[0; 6]);
        assert_eq!(inspect(&file), Contents::Stub);

        let certificate = 0x44 + 20 + 112 + 32;
        let at = file.len() as u32;
        file[certificate..certificate + 4].copy_from_slice(&at.to_le_bytes());
        file[certificate + 4..certificate + 8].copy_from_slice(&8u32.to_le_bytes());
        file.extend_from_slice(&[1; 8]);
        assert_eq!(inspect(&file), Contents::Stub);
    }

    #[test]
    fn packs_and_unpacks() {
        let stub = program(b"setup");
        let app = app();
        let file = pack(&stub, &app).unwrap();
        let Contents::Setup(payload) = inspect(&file) else {
            panic!("not a setup file");
        };
        assert_eq!(payload.stub, stub.len());
        assert_eq!(&file[..payload.stub], &stub[..]);
        assert!(payload.packed.len() < app.len() / 10);
        let mut out = Vec::new();
        let mut seen = Vec::new();
        unpack(&file, &payload, &mut out, &mut |written| seen.push(written)).unwrap();
        assert_eq!(out, app);
        assert_eq!(seen.last(), Some(&(app.len() as u64)));
        assert!(seen.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn refuses_bad_inputs() {
        let stub = program(b"setup");
        let packed = pack(&stub, &app()).unwrap();
        assert!(pack(&packed, &app()).is_err());
        assert!(pack(&stub, b"not a program").is_err());
    }

    #[test]
    fn notices_damage() {
        let stub = program(b"setup");
        let file = pack(&stub, &app()).unwrap();
        let Contents::Setup(payload) = inspect(&file) else {
            panic!("not a setup file");
        };
        // The program, the app, each length and the digest itself.
        let trailer = file.len() - TRAILER;
        for at in [
            10,
            payload.packed.start + 100,
            trailer,
            trailer + 8,
            trailer + 30,
        ] {
            let mut bad = file.clone();
            bad[at] ^= 1;
            assert_eq!(inspect(&bad), Contents::Damaged, "byte {at}");
        }
        let mut cut = file.clone();
        cut.remove(payload.packed.start + 5);
        assert_eq!(inspect(&cut), Contents::Damaged);
        assert_eq!(inspect(&file[..file.len() - 1]), Contents::Damaged);
        assert_eq!(inspect(&file[..payload.packed.end]), Contents::Damaged);

        // A trailer that lies about the app is caught while unpacking.
        let wrong = Payload {
            app_len: payload.app_len - 1,
            ..payload.clone()
        };
        assert!(unpack(&file, &wrong, &mut Vec::new(), &mut |_| {}).is_err());
        let wrong = Payload {
            app_hash: [0; 32],
            ..payload
        };
        assert!(unpack(&file, &wrong, &mut Vec::new(), &mut |_| {}).is_err());
    }
}
