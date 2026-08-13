use encoding_rs::{BIG5, GBK, SHIFT_JIS};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha1::{Digest, Sha1};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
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

pub fn crc32c_file(path: &Path) -> io::Result<u32> {
    let mut f = File::open(path)?;
    let mut crc = !0u32;
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0x82F63B78u32 & (0u32.wrapping_sub(crc & 1)));
            }
        }
    }
    Ok(!crc)
}

pub fn url_encode(s: &str) -> String {
    utf8_percent_encode(s, MAGNET_ENCODE_SET).to_string()
}

pub fn decode_text(bytes: &[u8], declared: Option<&str>) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return String::from_utf16_lossy(
            &bytes[2..]
                .chunks_exact(2)
                .map(|x| u16::from_le_bytes([x[0], x[1]]))
                .collect::<Vec<_>>(),
        );
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return String::from_utf16_lossy(
            &bytes[2..]
                .chunks_exact(2)
                .map(|x| u16::from_be_bytes([x[0], x[1]]))
                .collect::<Vec<_>>(),
        );
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let encoding = match declared.unwrap_or("").to_ascii_lowercase().as_str() {
        "big5" => BIG5,
        "shift-jis" | "shift_jis" | "sjis" => SHIFT_JIS,
        _ => GBK,
    };
    encoding.decode(bytes).0.into_owned()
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
    fn crc32c_vector() {
        let mut crc = !0u32;
        for b in b"123456789" {
            crc ^= *b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0x82F63B78 & 0u32.wrapping_sub(crc & 1));
            }
        }
        assert_eq!(!crc, 0xE3069283);
    }
    #[test]
    fn url_encoding_preserves_unreserved_characters() {
        assert_eq!(url_encode("A b-._~中"), "A%20b-._~%E4%B8%AD");
    }
    #[test]
    fn decodes_gbk_text() {
        assert_eq!(decode_text(&[0xd6, 0xd0, 0xce, 0xc4], Some("gbk")), "中文");
    }
}
