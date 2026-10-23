use encoding_rs::{BIG5, GBK, SHIFT_JIS};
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

pub fn decode_text(bytes: &[u8], declared: Option<&str>) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return String::from_utf16_lossy(
            &bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|chunk| u16::from_le_bytes(*chunk))
                .collect::<Vec<_>>(),
        );
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return String::from_utf16_lossy(
            &bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|chunk| u16::from_be_bytes(*chunk))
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

/// Describe evidence and the decoder's fallback, without inventing detection confidence.
pub fn text_encoding_info(bytes: &[u8]) -> String {
    let (name, body, encoding) = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        ("UTF-8（有 BOM）", &bytes[3..], encoding_rs::UTF_8)
    } else if bytes.starts_with(&[0xff, 0xfe]) {
        ("UTF-16 LE（有 BOM）", &bytes[2..], encoding_rs::UTF_16LE)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        ("UTF-16 BE（有 BOM）", &bytes[2..], encoding_rs::UTF_16BE)
    } else if std::str::from_utf8(bytes).is_ok() {
        ("UTF-8 兼容（无 BOM）", bytes, encoding_rs::UTF_8)
    } else {
        (
            "未知旧编码（无 BOM，按 GBK 回退解码；非自动识别结论）",
            bytes,
            GBK,
        )
    };
    let (_, errors) = encoding.decode_without_bom_handling(body);
    let text = decode_text(bytes, None);
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let cr = text.matches('\r').count() - crlf;
    format!(
        "编码：{name}；解码{}；换行 CRLF {crlf} / LF {lf} / CR {cr}",
        if errors {
            "存在无效字节，显示可能含替代字符"
        } else {
            "无替代错误"
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encoding_evidence_and_line_endings() {
        assert!(text_encoding_info(b"\xef\xbb\xbfa\r\nb\nc\r").contains("CRLF 1 / LF 1 / CR 1"));
        assert!(text_encoding_info(b"\xef\xbb\xbf\xff").contains("无效字节"));
        assert!(text_encoding_info(&[0xff, 0xfe, 65]).contains("无效字节"));
        assert!(text_encoding_info(&[0xd6, 0xd0]).contains("非自动识别结论"));
        assert!(text_encoding_info(b"ASCII").contains("UTF-8 兼容"));
    }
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
    #[test]
    fn decodes_gbk_text() {
        assert_eq!(decode_text(&[0xd6, 0xd0, 0xce, 0xc4], Some("gbk")), "中文");
    }
}
