//! Audio-related inspection checks: EAC/XLD logs, CUE sheets, and FLAC streams.
use super::ext;
use crate::{
    config::RuleSet,
    eac_log,
    encoding::{decode_text, text_encoding_info},
    model::{AudioInfo, FileEntry, Issue, Severity},
    xld_log,
};
use regex::Regex;
use std::{collections::BTreeSet, fs, path::Path, sync::LazyLock};

pub(super) fn check_log(p: &Path, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
    let bytes = match fs::read(p) {
        Ok(bytes) => bytes,
        Err(error) => {
            issues.push(Issue::new(
                Severity::Warning,
                "log-read",
                rel,
                format!("读取失败：{error}"),
            ));
            return;
        }
    };
    entry.details.push(text_encoding_info(&bytes));
    let text = decode_text(&bytes, None);
    if xld_log::is_xld(&text) {
        check_xld_log(&text, rel, entry, issues);
    } else if eac_log::is_eac(&text) {
        check_eac_log(&text, rel, entry, issues);
    } else {
        entry.details.push("未知日志格式".into());
    }
}

fn check_eac_log(text: &str, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
    let results = eac_log::verify(text);
    let signed = results
        .iter()
        .filter(|result| result.stored.is_some())
        .count();
    if signed == 0 {
        entry.details.push("EAC 日志（无签名）".into());
        return;
    }
    let invalid = results
        .iter()
        .filter(|result| result.stored.is_some() && !result.is_valid())
        .count();
    entry.details.push(format!("EAC 签名 {signed} 项"));
    if invalid > 0 {
        issues.push(Issue::new(
            Severity::Error,
            "tampered-log",
            rel,
            format!("EAC 日志签名校验失败（{invalid}/{signed}）"),
        ));
    }
}

fn check_xld_log(text: &str, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
    use xld_log::Verification;

    match xld_log::verify(text) {
        Verification::Valid => entry.details.push("XLD 签名有效".into()),
        Verification::Unsigned => entry.details.push("XLD 日志（无签名）".into()),
        Verification::Invalid => {
            entry.details.push("XLD 签名无效".into());
            issues.push(Issue::new(
                Severity::Error,
                "tampered-log",
                rel,
                "XLD 日志签名校验失败",
            ));
        }
        Verification::UnsupportedVersion => {
            entry.details.push("XLD 签名版本不可信".into());
            issues.push(Issue::new(
                Severity::Error,
                "tampered-log",
                rel,
                "XLD 日志版本过旧，签名不可信",
            ));
        }
    }
}

pub(super) fn check_cue(p: &Path, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
    let bytes = match fs::read(p) {
        Ok(bytes) => bytes,
        Err(error) => {
            issues.push(Issue::new(
                Severity::Warning,
                "cue-read",
                rel,
                format!("读取失败：{error}"),
            ));
            return;
        }
    };
    entry.details.push(text_encoding_info(&bytes));
    let has_bom = bytes.starts_with(&[0xef, 0xbb, 0xbf]);
    let utf8 = std::str::from_utf8(if has_bom { &bytes[3..] } else { &bytes }).is_ok();
    if !utf8 {
        issues.push(Issue::new(
            Severity::Error,
            "cue-encoding",
            rel,
            "CUE 不是 UTF-8",
        ));
        return;
    }
    if !has_bom {
        issues.push(Issue::new(
            Severity::Warning,
            "cue-no-bom",
            rel,
            "CUE 是 UTF-8，但没有 BOM",
        ));
    }
    entry
        .details
        .push(if has_bom { "UTF-8 BOM" } else { "UTF-8" }.into());
    let text = decode_text(&bytes, None);
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.to_ascii_uppercase().starts_with("REM COMMENT")
            || trimmed.to_ascii_uppercase().starts_with("COMMENT ")
        {
            issues.push(Issue::new(
                Severity::Error,
                "cue-comment",
                rel,
                "CUE 应删除 comment 和可能透露放流者信息的条目",
            ));
            break;
        }
    }
    let mut last_index = None;
    for line in text.lines() {
        let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
        if fields.len() >= 3 && fields[0].eq_ignore_ascii_case("INDEX") {
            match parse_cue_index(fields[2]) {
                Some(index) if last_index.is_none_or(|last| index > last) => {
                    last_index = Some(index)
                }
                Some(_) => issues.push(Issue::new(
                    Severity::Error,
                    "cue-index-order",
                    rel,
                    "CUE 的 INDEX 时间点没有严格递增",
                )),
                None => issues.push(Issue::new(
                    Severity::Error,
                    "cue-index-format",
                    rel,
                    format!("无效的 CUE INDEX 时间点: {}", fields[2]),
                )),
            }
        }
    }
    let mut referenced_audio = BTreeSet::new();
    for line in text.lines() {
        let upper = line.to_ascii_uppercase();
        if let Some(pos) = upper.find("FILE \"") {
            let rest = &line[pos + 6..];
            if let Some(end) = rest.find('"') {
                let reference = &rest[..end];
                let target = p.parent().unwrap_or(Path::new("")).join(reference);
                if matches!(ext(&target).as_str(), "flac" | "wv") {
                    referenced_audio.insert(reference.to_ascii_lowercase());
                }
                if !target.exists() {
                    issues.push(Issue::new(
                        Severity::Error,
                        "cue-missing-audio",
                        rel,
                        format!("CUE 引用的文件不存在: {}", &rest[..end]),
                    ));
                }
            }
        }
    }
    if referenced_audio.len() != 1 {
        issues.push(Issue::new(
            Severity::Error,
            "cue-audio-layout",
            rel,
            format!(
                "整轨 CUE 应引用且仅引用一个 FLAC/WavPack 文件，实际为 {} 个",
                referenced_audio.len()
            ),
        ));
    }
}

pub(super) fn parse_cue_index(value: &str) -> Option<u64> {
    let mut fields = value.split(':');
    let minutes = fields.next()?.parse::<u64>().ok()?;
    let seconds = fields.next()?.parse::<u64>().ok()?;
    let frames = fields.next()?.parse::<u64>().ok()?;
    if fields.next().is_some() || seconds >= 60 || frames >= 75 {
        return None;
    }
    Some((minutes * 60 + seconds) * 75 + frames)
}

fn cue_references_audio(cue: &Path, audio_name: &str) -> bool {
    let Ok(bytes) = fs::read(cue) else {
        return false;
    };
    let text = decode_text(&bytes, None);
    text.lines().any(|line| {
        let upper = line.to_ascii_uppercase();
        let Some(pos) = upper.find("FILE \"") else {
            return false;
        };
        let rest = &line[pos + 6..];
        let Some(end) = rest.find('"') else {
            return false;
        };
        Path::new(&rest[..end])
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(audio_name))
    })
}

pub(super) fn has_cue_for_audio(audio: &Path) -> bool {
    let Some(parent) = audio.parent() else {
        return false;
    };
    let Some(audio_name) = audio.file_name().map(|name| name.to_string_lossy()) else {
        return false;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return false;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| ext(path) == "cue")
        .any(|cue| cue_references_audio(&cue, &audio_name))
}

pub(super) fn check_flac(
    p: &Path,
    rel: &str,
    entry: &mut FileEntry,
    issues: &mut Vec<Issue>,
    rules: &RuleSet,
) {
    let Ok(data) = fs::read(p) else { return };
    if data.len() < 42 || &data[..4] != b"fLaC" {
        issues.push(Issue::new(
            Severity::Error,
            "invalid-signature",
            rel,
            "FLAC 文件头无效",
        ));
        return;
    }
    if data[4] & 0x7f != 0 || u32::from_be_bytes([0, data[5], data[6], data[7]]) != 34 {
        return;
    }
    let x = u64::from_be_bytes(data[18..26].try_into().unwrap());
    let rate = (x >> 44) & 0xfffff;
    let channels = ((x >> 41) & 7) + 1;
    let bits = ((x >> 36) & 31) + 1;
    let samples = x & 0xfffffffff;
    let raw = (channels * bits * samples).div_ceil(8);
    let mut audio_size = None;
    let mut at = 4usize;
    let mut has_picture = false;
    let mut tags = Vec::new();
    while at + 4 <= data.len() {
        let header = data[at];
        let kind = header & 0x7f;
        let length = ((data[at + 1] as usize) << 16)
            | ((data[at + 2] as usize) << 8)
            | data[at + 3] as usize;
        at += 4;
        let Some(block) = data.get(at..at.saturating_add(length)) else {
            break;
        };
        if kind == 6 {
            has_picture = true;
        } else if kind == 4 {
            tags.extend(flac_tag_keys(block));
        }
        at += length;
        if header & 0x80 != 0 {
            audio_size = Some(data.len() - at);
            break;
        }
    }
    let Some(audio_size) = audio_size else {
        issues.push(Issue::new(
            Severity::Error,
            "invalid-signature",
            rel,
            "FLAC 元数据块不完整",
        ));
        return;
    };
    let whole_track = has_cue_for_audio(p);
    entry.audio = Some(AudioInfo {
        sample_rate: rate,
        bits_per_sample: bits,
        channels,
        has_picture,
        whole_track,
        tags: tags.clone(),
    });
    if rel.split('/').any(|part| part == "CDs") {
        let album = rel
            .split('/')
            .find(|part| part.contains("bit_") && part.contains("kHz"));
        if let Some(album) = album
            && let Some((declared_bits, declared_rate)) = parse_hires_album(album)
            && (bits != declared_bits || rate != declared_rate * 1000)
        {
            issues.push(Issue::new(
                Severity::Error,
                "cd-hires-mismatch",
                rel,
                format!(
                    "目录声明 {declared_bits}bit_{declared_rate}kHz，实际为 {bits}bit_{}kHz",
                    rate / 1000
                ),
            ));
        }
        if whole_track && !tags.is_empty() {
            issues.push(Issue::new(
                Severity::Error,
                "cd-image-metadata",
                rel,
                format!("整轨音频必须删除所有 metadata，发现: {}", tags.join(", ")),
            ));
        }
    }
    if raw > 0 {
        let ratio = audio_size as f64 / raw as f64;
        entry.details.push(format!(
            "{} Hz / {} bit / {:.2}%",
            rate,
            bits,
            ratio * 100.0
        ));
        if ratio > rules.config.limits.flac_compression_warn_ratio {
            issues.push(Issue::new(
                Severity::Warning,
                "flac-compression",
                rel,
                format!("压缩率 {:.2}% 偏高，可能未压缩", ratio * 100.0),
            ));
        }
    }
    if rate > 48000 || bits > 16 {
        entry.details.push("Hi-Res".into());
    }
}

fn le_u32(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (head, tail) = bytes.split_at_checked(4)?;
    Some((u32::from_le_bytes(head.try_into().ok()?), tail))
}

pub(super) fn flac_tag_keys(mut block: &[u8]) -> Vec<String> {
    let Some((vendor_len, rest)) = le_u32(block) else {
        return Vec::new();
    };
    block = rest.get(vendor_len as usize..).unwrap_or_default();
    let Some((count, mut rest)) = le_u32(block) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for _ in 0..count {
        let Some((length, tail)) = le_u32(rest) else {
            break;
        };
        let Some((value, tail)) = tail.split_at_checked(length as usize) else {
            break;
        };
        rest = tail;
        if let Some(equal) = value.iter().position(|byte| *byte == b'=') {
            keys.push(String::from_utf8_lossy(&value[..equal]).to_string());
        }
    }
    keys
}

fn parse_hires_album(album: &str) -> Option<(u64, u64)> {
    static HIRES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\[(?<bits>16|24|32)bit_(?<rate>48|96|192|384)kHz\]").unwrap()
    });
    let captures = HIRES.captures(album)?;
    Some((
        captures["bits"].parse().ok()?,
        captures["rate"].parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_excludes_picture_and_padding_but_checks_audio() {
        let path = std::env::temp_dir().join(format!("ati-ratio-{}.flac", std::process::id()));
        let rules = RuleSet::bundled().unwrap();
        let mut data = b"fLaC".to_vec();
        data.extend([0, 0, 0, 34]);
        data.resize(42, 0);
        // 100 stereo samples at 16 bits = 400 bytes of PCM.
        let stream = (44100u64 << 44) | (1 << 41) | (15 << 36) | 100;
        data[18..26].copy_from_slice(&stream.to_be_bytes());
        data.extend([6, 0, 1, 0]);
        data.extend([0; 256]);
        data.extend([0x81, 0, 0, 64]);
        data.extend([0; 64]);
        let start = data.len();
        for (bytes, warn) in [(200, false), (380, true)] {
            data.resize(start + bytes, 0);
            fs::write(&path, &data).unwrap();
            let mut issues = Vec::new();
            let mut entry = FileEntry::default();
            check_flac(&path, "track.flac", &mut entry, &mut issues, &rules);
            assert_eq!(issues.iter().any(|i| i.code == "flac-compression"), warn);
            assert!(entry.details[0].contains(if warn { "95.00%" } else { "50.00%" }));
        }
        let _ = fs::remove_file(path);
    }
}
