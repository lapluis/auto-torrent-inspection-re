//! General formatting, hashing, CRC32, and URL encoding utilities.
pub use crate::encoding::{
    DetectedEncoding, EncodingConfidence, decode_text, detect_text_encoding, text_encoding_info,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha1::{Digest, Sha1};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

const MAGNET_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub fn human_size(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    if n == 0 {
        return "0.000B".into();
    }
    let i = ((n as f64).log(1024.0).floor() as usize).min(units.len() - 1);
    format!("{:.3}{}", n as f64 / 1024f64.powi(i as i32), units[i])
}

pub fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn sha1(data: &[u8]) -> [u8; 20] {
    Sha1::digest(data).into()
}

pub fn crc32_file(path: &Path) -> io::Result<u32> {
    crc32_file_with_cancel(path, None)
}

pub fn crc32_file_with_cancel(path: &Path, cancel: Option<&AtomicBool>) -> io::Result<u32> {
    let mut f = File::open(path)?;
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = [0u8; 65536];
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

pub fn url_encode(s: &str) -> String {
    utf8_percent_encode(s, MAGNET_ENCODE_SET).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_vector() {
        assert_eq!(
            hex(&sha1(b"abc")),
            "A9993E364706816ABA3E25717850C26C9CD0D89D"
        );
    }

    #[test]
    fn crc32_vector() {
        assert_eq!(crc32fast::hash(b"123456789"), 0xCBF43926);
    }

    #[test]
    fn url_encoding_preserves_unreserved_characters() {
        assert_eq!(url_encode("A b-._~中"), "A%20b-._~%E4%B8%AD");
    }
}
