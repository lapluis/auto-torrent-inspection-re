//! Audio-related inspection checks: EAC/XLD logs, CUE sheets, and FLAC streams.
use super::{covers::Covers, cue::Sheet, ext, streams};
use crate::{
    config::RuleSet,
    eac_log,
    encoding::{decode_text, text_encoding_info},
    layout::album_directory,
    model::{FileEntry, Issue, Severity},
    naming::{in_area, split},
    xld_log,
};
use regex::Regex;
use std::{collections::BTreeMap, fs, path::Path, sync::LazyLock};

pub(super) fn check_log(p: &Path, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
    let bytes = match fs::read(p) {
        Ok(bytes) => bytes,
        Err(error) => {
            issues.push(Issue::new(
                Severity::Error,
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
        issues.push(Issue::new(
            Severity::Warning,
            "log-unverified",
            rel,
            "无法识别为 EAC 或 XLD 抓碟日志，未验证签名",
        ));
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
        issues.push(Issue::new(
            Severity::Warning,
            "log-unverified",
            rel,
            "EAC 日志无签名，无法校验原始性",
        ));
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
        Verification::Unsigned => {
            entry.details.push("XLD 日志（无签名）".into());
            issues.push(Issue::new(
                Severity::Warning,
                "log-unverified",
                rel,
                "XLD 日志无签名，无法校验原始性",
            ));
        }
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
                Severity::Warning,
                "log-unverified",
                rel,
                "XLD 日志版本过旧，无法核实签名",
            ));
        }
    }
}

#[derive(Default)]
pub(super) struct Albums {
    pub sheets: BTreeMap<String, Sheet>,
    pub uncertain: std::collections::BTreeSet<String>,
    pub covers: Covers,
}

impl Albums {
    pub fn add_cue(
        &mut self,
        path: &Path,
        rel: &str,
        entry: &mut FileEntry,
        issues: &mut Vec<Issue>,
    ) {
        if let Some(sheet) = super::cue::check_cue(path, rel, entry, issues) {
            if self.sheets.insert(sheet.target.clone(), sheet).is_some() {
                issues.push(Issue::new(
                    Severity::Error,
                    "cue-audio-layout",
                    rel,
                    "同一音频被多个 CUE 引用",
                ));
            }
        } else {
            self.uncertain.insert(split(rel).0.to_owned());
        }
    }

    pub fn check_audio(
        &mut self,
        path: &Path,
        rel: &str,
        entry: &mut FileEntry,
        issues: &mut Vec<Issue>,
        rules: &RuleSet,
    ) {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) => {
                issues.push(Issue::new(
                    Severity::Error,
                    "file-read",
                    rel,
                    format!("无法读取音频，未完成检查。{e}"),
                ));
                return;
            }
        };
        let ext = ext(path);
        let parsed = if ext == "flac" {
            streams::flac(file)
        } else {
            streams::other(file, &ext)
        };
        let mut stream = match parsed {
            Ok(s) => s,
            Err(e) => {
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof
                ) {
                    issues.push(Issue::new(
                        Severity::Error,
                        "invalid-signature",
                        rel,
                        format!("无法解析 {ext} 音频。{e}"),
                    ));
                } else {
                    issues.push(Issue::new(
                        Severity::Error,
                        "file-read",
                        rel,
                        format!("读取音频失败。{e}"),
                    ));
                }
                return;
            }
        };
        let rate = stream.info.sample_rate;
        let bits = stream.info.bits_per_sample;
        let mut description = format!("{rate} Hz / {} ch", stream.info.channels);
        if bits != 0 {
            description.push_str(&format!(" / {bits} bit"));
        }
        if let Some(bytes) = stream.flac_bytes
            && stream.samples > 0
        {
            let raw = (stream.info.channels * bits * stream.samples).div_ceil(8);
            let ratio = bytes as f64 / raw as f64;
            description.push_str(&format!(" / {:.2}%", ratio * 100.));
            if ratio > rules.config.limits.flac_compression_warn_ratio {
                issues.push(Issue::new(
                    Severity::Warning,
                    "flac-compression",
                    rel,
                    format!(
                        "音频数据与 PCM 大小比为 {:.2}%，请复核压缩设置，无法据此推断压缩等级",
                        ratio * 100.
                    ),
                ));
            }
        }
        entry.details.push(description);
        let sheet = self.sheets.get(&rel.to_ascii_lowercase());
        if let Some(sheet) = sheet {
            sheet.check_duration(stream.samples, rate, issues);
            stream.info.whole_track = true;
        }
        if in_area(rel, "CDs") {
            if ext == "flac" && bits == 32 {
                issues.push(Issue::new(
                    Severity::Error,
                    "cd-32bit-format",
                    rel,
                    "32 位无损音频应使用 WavPack（.wv）",
                ));
            }
            if matches!(ext.as_str(), "flac" | "wv") {
                let album = album_directory(rel).map(|s| split(s).1).unwrap_or("");
                let hires = bits > 16 || rate > 48000;
                if hires {
                    entry.details.push("Hi-Res".into());
                }
                match parse_hires_album(album) {
                    Some((depth, khz)) if bits != depth || rate != khz * 1000 => {
                        issues.push(Issue::new(
                            Severity::Error,
                            "cd-hires-mismatch",
                            rel,
                            format!(
                                "目录声明 {depth}bit_{khz}kHz，实际为 {bits}bit_{}kHz",
                                rate as f64 / 1000.
                            ),
                        ));
                    }
                    None if hires && !album.contains("bit_") => {
                        issues.push(Issue::new(
                            Severity::Error,
                            "cd-hires-missing",
                            rel,
                            format!(
                                "Hi-Res 目录缺少音质标记，实际为 {bits}bit_{}kHz",
                                rate as f64 / 1000.
                            ),
                        ));
                    }
                    _ => {}
                }
            }
            if sheet.is_some() {
                let mut tags = stream.info.tags.clone();
                if stream.info.has_picture {
                    tags.push("PICTURE".into());
                }
                if !tags.is_empty() {
                    issues.push(Issue::new(
                        Severity::Error,
                        "cd-image-metadata",
                        rel,
                        format!("整轨音频应删除全部标签和图片，发现 {}", tags.join("、")),
                    ));
                }
            } else if !self.uncertain.contains(split(rel).0) {
                check_split(rel, &stream, issues);
                if let Some(data) = &stream.picture {
                    entry.details.push(self.covers.record(data, rel, rules));
                }
            }
        }
        entry.audio = Some(stream.info);
    }
}

fn check_split(rel: &str, stream: &streams::Stream, issues: &mut Vec<Issue>) {
    if stream.count > 1 {
        issues.push(Issue::new(
            Severity::Error,
            "cd-cover-count",
            rel,
            format!("分轨只能嵌入一张封面，实际 {} 张", stream.count),
        ));
    } else if stream.wrong_role {
        issues.push(Issue::new(
            Severity::Error,
            "cd-cover-format",
            rel,
            "嵌入的图片标记为背封或其他用途，缺少正封面",
        ));
    }
    let unexpected = stream
        .info
        .tags
        .iter()
        .filter(|key| {
            matches!(
                key.as_str(),
                "COMMENT"
                    | "DESCRIPTION"
                    | "LYRICS"
                    | "UNSYNCEDLYRICS"
                    | "CUESHEET"
                    | "RIPPER"
                    | "RIPPINGTOOL"
                    | "ACCURATERIPID"
            ) || key.starts_with("REPLAYGAIN_")
                || key.starts_with("MUSICBRAINZ_")
                || key.starts_with("ACCURATERIP_")
        })
        .cloned()
        .collect::<Vec<_>>();
    if !unexpected.is_empty() {
        issues.push(Issue::new(
            Severity::Error,
            "cd-track-metadata",
            rel,
            format!("分轨需移除非固定标签 {}", unexpected.join("、")),
        ));
    }
    let name = split(rel).1;
    if let Some((number, title)) = name.rsplit_once('.').and_then(|p| p.0.split_once(". ")) {
        if let Some(track) = stream.number
            && number.parse::<u32>().ok() != Some(track)
        {
            issues.push(Issue::new(
                Severity::Warning,
                "cd-track-tag",
                rel,
                format!("文件名曲号与 TRACKNUMBER {track} 不一致"),
            ));
        }
        if let Some(tag) = &stream.title
            && !tag.is_empty()
            && tag.trim() != title.trim()
        {
            issues.push(Issue::new(
                Severity::Warning,
                "cd-track-title",
                rel,
                "文件名曲名与 TITLE 不同，请核对官方写法和文件名字符替换",
            ));
        }
    }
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
        let mut picture = [0; 256];
        picture[28..32].copy_from_slice(&224u32.to_be_bytes());
        data.extend(picture);
        data.extend([0x81, 0, 0, 64]);
        data.extend([0; 64]);
        let start = data.len();
        for (bytes, warn) in [(200, false), (380, true)] {
            data.resize(start + bytes, 0);
            data[start..start + 2].copy_from_slice(&[0xff, 0xf8]);
            fs::write(&path, &data).unwrap();
            let mut issues = Vec::new();
            let mut entry = FileEntry::default();
            Albums::default().check_audio(&path, "track.flac", &mut entry, &mut issues, &rules);
            assert_eq!(issues.iter().any(|i| i.code == "flac-compression"), warn);
            assert!(entry.details[0].contains(if warn { "95.00%" } else { "50.00%" }));
        }
        data[start] = 0;
        fs::write(&path, &data).unwrap();
        assert!(streams::flac(fs::File::open(&path).unwrap()).is_err());
        let _ = fs::remove_file(path);
    }
}
