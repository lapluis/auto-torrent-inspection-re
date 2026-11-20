use encoding_rs::{
    BIG5, EUC_JP, Encoding, GBK, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodingConfidence {
    Certain,
    High,
    Medium,
    Low,
}

impl EncodingConfidence {
    pub fn label(self) -> &'static str {
        match self {
            Self::Certain => "确定",
            Self::High => "高",
            Self::Medium => "中",
            Self::Low => "低",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedEncoding {
    pub label: &'static str,
    pub display_name: &'static str,
    pub encoding: &'static Encoding,
    pub has_bom: bool,
    pub confidence: EncodingConfidence,
    pub score: u8,
    pub had_errors: bool,
    pub sample_chars: usize,
    pub alternatives: Vec<&'static str>,
}

const LEGACY_CANDIDATES: [(&str, &str, &Encoding); 5] = [
    ("shift_jis", "Shift_JIS", SHIFT_JIS),
    ("gbk", "GBK", GBK),
    ("big5", "Big5", BIG5),
    ("euc-jp", "EUC-JP", EUC_JP),
    ("windows-1252", "Windows-1252", WINDOWS_1252),
];

fn detect_bomless_utf16(bytes: &[u8]) -> Option<(&'static str, &'static str, &'static Encoding)> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let pairs = bytes.len() / 2;
    let mut even_zero = 0usize;
    let mut odd_zero = 0usize;
    for chunk in bytes.as_chunks::<2>().0 {
        if chunk[0] == 0 && chunk[1] != 0 {
            even_zero += 1;
        } else if chunk[1] == 0 && chunk[0] != 0 {
            odd_zero += 1;
        }
    }
    if odd_zero * 100 >= pairs * 35
        && even_zero == 0
        && UTF_16LE
            .decode_without_bom_handling_and_without_replacement(bytes)
            .is_some()
    {
        return Some(("utf-16le", "UTF-16 LE", UTF_16LE));
    }
    if even_zero * 100 >= pairs * 35
        && odd_zero == 0
        && UTF_16BE
            .decode_without_bom_handling_and_without_replacement(bytes)
            .is_some()
    {
        return Some(("utf-16be", "UTF-16 BE", UTF_16BE));
    }
    None
}

fn score_legacy_candidate(
    label: &'static str,
    encoding: &'static Encoding,
    bytes: &[u8],
) -> (f64, bool, usize) {
    let (decoded, had_errors) = encoding.decode_without_bom_handling(bytes);
    let mut score = 0.0f64;
    let mut non_ascii = 0usize;
    let mut kana_count = 0usize;

    for ch in decoded.chars() {
        if ch.is_ascii() {
            if ch.is_ascii_control() && !matches!(ch, '\t' | '\r' | '\n') {
                score -= 4.0;
            }
            continue;
        }
        non_ascii += 1;
        if ch == '\u{FFFD}' || ch.is_control() {
            score -= 8.0;
            continue;
        }
        match ch {
            '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' => {
                kana_count += 1;
                // Hiragana & Katakana strongly indicate Japanese encodings.
                score += match label {
                    "shift_jis" | "euc-jp" => 4.5,
                    "gbk" | "big5" => 0.4,
                    _ => -2.0,
                };
            }
            '\u{FF61}'..='\u{FF9F}' => {
                kana_count += 1;
                // Halfwidth katakana is characteristic of Shift_JIS.
                score += if label == "shift_jis" { 2.5 } else { -1.5 };
            }
            '\u{3000}'..='\u{303F}' | '\u{FF01}'..='\u{FF5E}' => {
                // CJK punctuation & fullwidth ASCII.
                score += if label == "windows-1252" { -2.0 } else { 2.5 };
            }
            '\u{4E00}'..='\u{9FFF}' => {
                score += match label {
                    "gbk" | "big5" | "shift_jis" | "euc-jp" => 1.8,
                    _ => -2.0,
                };
            }
            '\u{00C0}'..='\u{00FF}' if !matches!(ch, '\u{00D7}' | '\u{00F7}') => {
                // Latin accented letters (é, ü, ñ, etc.)
                score += if label == "windows-1252" { 2.2 } else { -0.5 };
            }
            '\u{00A0}'..='\u{00BF}' | '\u{2010}'..='\u{203A}' | '\u{20AC}' => {
                // In Windows-1252, CJK byte sequences often turn into dense symbol/punctuation noise.
                score += if label == "windows-1252" { -1.2 } else { 0.8 };
            }
            _ => {
                // Rare scripts, CJK extensions, private-use areas, etc.
                score -= 1.5;
            }
        }
    }

    // Structural byte-range bonuses for common level-1 character planes.
    score += byte_plane_bonus(label, bytes);

    // Real Japanese EUC-JP text almost always contains Hiragana/Katakana; pure CJK bytes
    // in 0xA1..=0xFE are much more likely to be GB2312/GBK.
    if label == "euc-jp" && non_ascii >= 4 && kana_count == 0 {
        score -= (non_ascii as f64) * 0.9;
    }

    if had_errors {
        score -= 10.0;
    } else if non_ascii > 0 {
        score += 1.5;
    }

    (score, had_errors, non_ascii)
}

fn byte_plane_bonus(label: &str, bytes: &[u8]) -> f64 {
    let mut bonus = 0.0f64;
    let mut i = 0usize;
    let mut big5_low_trail = 0usize;
    let mut big5_pairs = 0usize;
    while i < bytes.len() {
        let b1 = bytes[i];
        if b1 < 0x80 {
            i += 1;
            continue;
        }
        match label {
            "gbk" => {
                if let Some(&b2) = bytes.get(i + 1) {
                    if (0xB0..=0xD7).contains(&b1) && (0xA1..=0xFE).contains(&b2) {
                        // GB2312 level-1 Simplified Hanzi (most frequent 3,755 chars).
                        bonus += 1.4;
                    } else if (0x81..=0xA0).contains(&b1)
                        || ((0xA8..=0xFE).contains(&b1) && (0x40..=0xA0).contains(&b2))
                    {
                        // GBK/3 and GBK/4 extension ranges: much rarer than GB2312 level-1.
                        bonus -= 0.6;
                    }
                    i += 2;
                } else {
                    bonus -= 2.0;
                    i += 1;
                }
            }
            "big5" => {
                if let Some(&b2) = bytes.get(i + 1) {
                    let low_trail = (0x40..=0x7E).contains(&b2);
                    let valid_trail = low_trail || (0xA1..=0xFE).contains(&b2);
                    if valid_trail {
                        big5_pairs += 1;
                        if low_trail {
                            big5_low_trail += 1;
                        }
                    }
                    if (0xA4..=0xC6).contains(&b1) && valid_trail {
                        // Big5 level-1 Traditional Hanzi.
                        bonus += if low_trail { 1.4 } else { 0.8 };
                    } else if (0xC9..=0xF9).contains(&b1) && valid_trail {
                        // Big5 level-2 rarer Hanzi.
                        bonus -= 0.4;
                    }
                    i += 2;
                } else {
                    bonus -= 2.0;
                    i += 1;
                }
            }
            "shift_jis" => {
                if (0xA1..=0xDF).contains(&b1) {
                    // Halfwidth katakana single-byte range.
                    bonus += 0.4;
                    i += 1;
                } else if let Some(&b2) = bytes.get(i + 1) {
                    let valid_trail = (0x40..=0x7E).contains(&b2) || (0x80..=0xFC).contains(&b2);
                    if (0x82..=0x83).contains(&b1) && valid_trail {
                        // Shift_JIS Kana plane.
                        bonus += 1.5;
                    } else if (0x88..=0x9F).contains(&b1) && valid_trail {
                        // JIS X 0208 level-1 Kanji.
                        bonus += 1.0;
                    } else if (0xE0..=0xEF).contains(&b1) && valid_trail {
                        // JIS X 0208 level-2 Kanji.
                        bonus -= 0.2;
                    }
                    i += 2;
                } else {
                    bonus -= 2.0;
                    i += 1;
                }
            }
            "euc-jp" => {
                if let Some(&b2) = bytes.get(i + 1) {
                    if matches!(b1, 0xA4 | 0xA5) && (0xA1..=0xFE).contains(&b2) {
                        // EUC-JP Hiragana / Katakana.
                        bonus += 1.5;
                    } else if (0xB0..=0xCF).contains(&b1) && (0xA1..=0xFE).contains(&b2) {
                        // EUC-JP level-1 Kanji.
                        bonus += 0.8;
                    }
                    i += 2;
                } else {
                    bonus -= 2.0;
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    if label == "big5" && big5_pairs >= 6 && big5_low_trail == 0 {
        bonus -= (big5_pairs as f64) * 0.5;
    }
    bonus
}

/// Detect text encoding and estimate confidence for BOM-less legacy files.
pub fn detect_text_encoding(bytes: &[u8]) -> DetectedEncoding {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (_, had_errors) = UTF_8.decode_without_bom_handling(&bytes[3..]);
        return DetectedEncoding {
            label: "utf-8",
            display_name: "UTF-8",
            encoding: UTF_8,
            has_bom: true,
            confidence: EncodingConfidence::Certain,
            score: 100,
            had_errors,
            sample_chars: 0,
            alternatives: Vec::new(),
        };
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (_, had_errors) = UTF_16LE.decode_without_bom_handling(&bytes[2..]);
        return DetectedEncoding {
            label: "utf-16le",
            display_name: "UTF-16 LE",
            encoding: UTF_16LE,
            has_bom: true,
            confidence: EncodingConfidence::Certain,
            score: 100,
            had_errors,
            sample_chars: 0,
            alternatives: Vec::new(),
        };
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (_, had_errors) = UTF_16BE.decode_without_bom_handling(&bytes[2..]);
        return DetectedEncoding {
            label: "utf-16be",
            display_name: "UTF-16 BE",
            encoding: UTF_16BE,
            has_bom: true,
            confidence: EncodingConfidence::Certain,
            score: 100,
            had_errors,
            sample_chars: 0,
            alternatives: Vec::new(),
        };
    }
    if let Some((label, display_name, encoding)) = detect_bomless_utf16(bytes) {
        return DetectedEncoding {
            label,
            display_name,
            encoding,
            has_bom: false,
            confidence: EncodingConfidence::High,
            score: 90,
            had_errors: false,
            sample_chars: bytes.len() / 2,
            alternatives: Vec::new(),
        };
    }
    if std::str::from_utf8(bytes).is_ok() {
        return DetectedEncoding {
            label: "utf-8",
            display_name: "UTF-8",
            encoding: UTF_8,
            has_bom: false,
            confidence: EncodingConfidence::Certain,
            score: 100,
            had_errors: false,
            sample_chars: 0,
            alternatives: Vec::new(),
        };
    }

    let mut ranked = LEGACY_CANDIDATES
        .iter()
        .map(|&(label, display_name, encoding)| {
            let (raw_score, had_errors, non_ascii) = score_legacy_candidate(label, encoding, bytes);
            (
                label,
                display_name,
                encoding,
                raw_score,
                had_errors,
                non_ascii,
            )
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|a, b| {
        a.4.cmp(&b.4)
            .then_with(|| b.3.total_cmp(&a.3))
            .then_with(|| (a.0 != "gbk").cmp(&(b.0 != "gbk")))
    });

    let (best_label, best_name, best_enc, best_score, best_errors, sample_chars) = ranked[0];
    let second_score = ranked.get(1).map_or(0.0, |c| c.3);
    let margin = (best_score - second_score).max(0.0);
    let per_char = if sample_chars > 0 {
        best_score / sample_chars as f64
    } else {
        0.0
    };

    let (confidence, score) = if best_errors || sample_chars == 0 {
        (EncodingConfidence::Low, 25)
    } else if sample_chars <= 2 {
        // Too few non-ASCII characters to reliably separate overlapping legacy codepages.
        let pct = (35.0 + (margin * 4.0).min(15.0)).round() as u8;
        (EncodingConfidence::Low, pct)
    } else {
        let relative_margin = margin / (sample_chars as f64).max(1.0);
        if relative_margin >= 1.2 && per_char >= 2.2 {
            let pct = (80.0 + (relative_margin * 5.0).min(16.0)).round() as u8;
            (EncodingConfidence::High, pct.min(96))
        } else if relative_margin >= 0.45 && per_char >= 1.2 {
            let pct = (58.0 + (relative_margin * 18.0).min(20.0)).round() as u8;
            (EncodingConfidence::Medium, pct.min(79))
        } else {
            let pct = (38.0 + (relative_margin * 28.0).min(16.0)).round() as u8;
            (EncodingConfidence::Low, pct.min(54))
        }
    };

    let alternatives = ranked
        .iter()
        .skip(1)
        .filter(|c| !c.4 && (best_score - c.3) <= (sample_chars.max(2) as f64) * 1.5)
        .take(2)
        .map(|c| c.1)
        .collect::<Vec<_>>();

    DetectedEncoding {
        label: best_label,
        display_name: best_name,
        encoding: best_enc,
        has_bom: false,
        confidence,
        score,
        had_errors: best_errors,
        sample_chars,
        alternatives,
    }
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
    if let Some((_, _, encoding)) = detect_bomless_utf16(bytes) {
        return encoding.decode_without_bom_handling(bytes).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    if let Some(declared) = declared {
        let encoding = match declared.to_ascii_lowercase().as_str() {
            "big5" => BIG5,
            "shift-jis" | "shift_jis" | "sjis" => SHIFT_JIS,
            "euc-jp" | "euc_jp" => EUC_JP,
            "windows-1252" | "cp1252" | "latin1" | "iso-8859-1" => WINDOWS_1252,
            _ => GBK,
        };
        return encoding.decode(bytes).0.into_owned();
    }
    let detected = detect_text_encoding(bytes);
    let encoding = if detected.confidence == EncodingConfidence::Low
        && GBK
            .decode_without_bom_handling_and_without_replacement(bytes)
            .is_some()
    {
        GBK
    } else {
        detected.encoding
    };
    encoding.decode_without_bom_handling(bytes).0.into_owned()
}

/// Describe text encoding evidence, legacy detection confidence, decode errors, and line endings.
pub fn text_encoding_info(bytes: &[u8]) -> String {
    let detected = detect_text_encoding(bytes);
    let description = if detected.has_bom {
        format!("{}（有 BOM）", detected.display_name)
    } else if detected.confidence == EncodingConfidence::Certain {
        "UTF-8 兼容（无 BOM）".to_owned()
    } else {
        let mut extra = Vec::new();
        if detected.confidence == EncodingConfidence::Low && detected.sample_chars <= 2 {
            extra.push("样本较短，仅供参考".to_owned());
        }
        if !detected.alternatives.is_empty() && detected.confidence != EncodingConfidence::High {
            extra.push(format!("备选：{}", detected.alternatives.join(" / ")));
        }
        let suffix = if extra.is_empty() {
            String::new()
        } else {
            format!("，{}", extra.join("；"))
        };
        format!(
            "疑似 {}（无 BOM，置信度 {} {}%{suffix}）",
            detected.display_name,
            detected.confidence.label(),
            detected.score
        )
    };
    let text = decode_text(bytes, None);
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let cr = text.matches('\r').count() - crlf;
    format!(
        "编码：{description}；解码{}；换行 CRLF {crlf} / LF {lf} / CR {cr}",
        if detected.had_errors {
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
        let short_legacy = text_encoding_info(&[0xd6, 0xd0]);
        assert!(short_legacy.contains("置信度 低"), "{short_legacy}");
        assert!(short_legacy.contains("样本较短"), "{short_legacy}");
        assert!(text_encoding_info(b"ASCII").contains("UTF-8 兼容"));
    }

    #[test]
    fn detects_legacy_encodings_with_confidence() {
        let (sjis, _, failed) =
            SHIFT_JIS.encode("TITLE \"アニメ オリジナル・サウンドトラック\"\r\n");
        assert!(!failed);
        let detected = detect_text_encoding(&sjis);
        assert_eq!(detected.label, "shift_jis");
        assert_eq!(detected.confidence, EncodingConfidence::High);
        assert!(detected.score >= 80);
        assert!(decode_text(&sjis, None).contains("オリジナル・サウンドトラック"));

        let (gbk, _, failed) = GBK.encode("TITLE \"简体中文原声大碟第一卷无损音频\"\r\n");
        assert!(!failed);
        let detected = detect_text_encoding(&gbk);
        assert_eq!(detected.label, "gbk");
        assert!(matches!(
            detected.confidence,
            EncodingConfidence::High | EncodingConfidence::Medium
        ));

        let (big5, _, failed) = BIG5.encode("TITLE \"繁體中文電影原聲帶精選輯\"\r\n");
        assert!(!failed);
        let detected = detect_text_encoding(&big5);
        assert_eq!(detected.label, "big5");
        assert!(matches!(
            detected.confidence,
            EncodingConfidence::High | EncodingConfidence::Medium
        ));

        let (euc_jp, _, failed) =
            EUC_JP.encode("TITLE \"アニメ オリジナル・サウンドトラック\"\r\n");
        assert!(!failed);
        let detected = detect_text_encoding(&euc_jp);
        assert_eq!(detected.label, "euc-jp");
        assert_eq!(detected.confidence, EncodingConfidence::High);

        let (cp1252, _, failed) = WINDOWS_1252.encode("TITLE \"Café Résumé Über François\"\r\n");
        assert!(!failed);
        let detected = detect_text_encoding(&cp1252);
        assert_eq!(detected.label, "windows-1252");
        assert!(matches!(
            detected.confidence,
            EncodingConfidence::High | EncodingConfidence::Medium
        ));

        // BOM-less UTF-16LE
        let utf16le: Vec<u8> = "TITLE \"Disc 1\"\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let detected = detect_text_encoding(&utf16le);
        assert_eq!(detected.label, "utf-16le");
        assert_eq!(detected.confidence, EncodingConfidence::High);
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
