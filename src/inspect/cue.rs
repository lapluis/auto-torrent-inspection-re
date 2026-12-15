//! Read each sheet once. Only a real same-directory FILE directive establishes
//! the relationship between a CUE and a disc image.
use crate::{
    encoding::text_encoding_info,
    model::{FileEntry, Issue, Severity},
    naming::split,
};
use std::{fs, path::Path};

pub(super) struct Sheet {
    pub path: String,
    pub target: String,
    last_frame: Option<u64>,
}
impl Sheet {
    pub fn check_duration(&self, samples: u64, rate: u64, issues: &mut Vec<Issue>) {
        if let Some(last) = self.last_frame
            && rate > 0
            && samples > 0
            && u128::from(last) * u128::from(rate) >= u128::from(samples) * 75
        {
            issues.push(Issue::new(
                Severity::Error,
                "cue-index-range",
                &self.path,
                format!(
                    "INDEX 时间 {:.3} 秒已到达或超过音频时长 {:.3} 秒",
                    last as f64 / 75.,
                    samples as f64 / rate as f64
                ),
            ));
        }
    }
}
pub(super) fn parse_cue_index(value: &str) -> Option<u64> {
    let mut fields = value.split(':');
    let mut read = || {
        let field = fields.next()?;
        if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        field.parse::<u64>().ok()
    };
    let (minutes, seconds, frames) = (read()?, read()?, read()?);
    if fields.next().is_some() || seconds >= 60 || frames >= 75 {
        return None;
    }
    minutes
        .checked_mul(60)?
        .checked_add(seconds)?
        .checked_mul(75)?
        .checked_add(frames)
}

fn directive(line: &str) -> (&str, &str) {
    let line = line.trim();
    line.split_once(char::is_whitespace)
        .map_or((line, ""), |(a, b)| (a, b.trim()))
}
fn file_name(value: &str) -> Option<&str> {
    let (name, kind) = if let Some(quoted) = value.strip_prefix('"') {
        let (name, end) = quoted.split_once('"')?;
        if !end.starts_with(char::is_whitespace) {
            return None;
        }
        (name, end.trim())
    } else {
        directive(value)
    };
    if !crate::cue_repair::safe_basename(name)
        || kind.is_empty()
        || kind.contains(char::is_whitespace)
    {
        return None;
    }
    Some(name)
}

#[derive(Default)]
struct Track {
    line: usize,
    title: bool,
    index: bool,
}
impl Track {
    fn finish(&self, errors: &mut Vec<String>) {
        if !self.title || !self.index {
            errors.push(format!(
                "第 {} 行 TRACK 缺少有效 TITLE 或 INDEX 01",
                self.line
            ));
        }
    }
}

pub(super) fn check_cue(
    p: &Path,
    rel: &str,
    entry: &mut FileEntry,
    issues: &mut Vec<Issue>,
) -> Option<Sheet> {
    let bytes = match fs::read(p) {
        Ok(bytes) => bytes,
        Err(err) => {
            issues.push(Issue::new(
                Severity::Error,
                "cue-read",
                rel,
                format!("读取 CUE 失败，无法核实整轨关联。{err}"),
            ));
            return None;
        }
    };
    entry.details.push(text_encoding_info(&bytes));
    let Ok(text) = std::str::from_utf8(&bytes) else {
        issues.push(Issue::new(
            Severity::Error,
            "cue-encoding",
            rel,
            "CUE 不是有效的 UTF-8",
        ));
        return None;
    };
    if !text.starts_with('\u{feff}') {
        issues.push(Issue::new(
            Severity::Error,
            "cue-no-bom",
            rel,
            "CUE 必须使用带 BOM 的 UTF-8",
        ));
    }
    let mut targets = Vec::new();
    let mut track: Option<Track> = None;
    let mut track_count = 0;
    let mut errors = Vec::new();
    let mut comment = false;
    let mut last = None;
    for (idx, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let n = idx + 1;
        let (cmd, rest) = directive(line);
        match cmd.to_ascii_uppercase().as_str() {
            "FILE" => targets.push(file_name(rest)),
            "COMMENT" => comment = true,
            "REM" if directive(rest).0.eq_ignore_ascii_case("COMMENT") => comment = true,
            "TRACK" => {
                if let Some(t) = track.take() {
                    t.finish(&mut errors);
                }
                track_count += 1;
                let (number, format) = directive(rest);
                if targets.is_empty()
                    || !format.eq_ignore_ascii_case("AUDIO")
                    || number.parse::<usize>().ok() != Some(track_count)
                {
                    errors.push(format!(
                        "第 {n} 行 TRACK 缺少 FILE、编号不连续或类型不是 AUDIO"
                    ));
                }
                track = Some(Track {
                    line: n,
                    ..Track::default()
                });
            }
            "TITLE" => {
                if let Some(t) = &mut track {
                    t.title = !rest.trim_matches('"').trim().is_empty();
                }
            }
            "INDEX" => {
                let (number, time) = directive(rest);
                if let Some(t) = &mut track {
                    if number == "01" {
                        if t.index {
                            errors.push(format!("第 {n} 行重复 INDEX 01"));
                        }
                        t.index = true;
                    }
                } else {
                    errors.push(format!("第 {n} 行 INDEX 没有所属 TRACK"));
                }
                match parse_cue_index(time)
                    .filter(|_| number.len() == 2 && number.bytes().all(|c| c.is_ascii_digit()))
                {
                    None => issues.push(Issue::new(
                        Severity::Error,
                        "cue-index-format",
                        rel,
                        format!("第 {n} 行 INDEX 编号或时间无效"),
                    )),
                    Some(at) if last.is_some_and(|prev| at <= prev) => issues.push(Issue::new(
                        Severity::Error,
                        "cue-index-order",
                        rel,
                        format!("第 {n} 行 INDEX 时间点没有严格递增"),
                    )),
                    Some(at) => last = Some(at),
                }
            }
            _ => {}
        }
    }
    if let Some(t) = track {
        t.finish(&mut errors);
    } else {
        errors.push("没有 TRACK 曲目信息".into());
    }
    if !errors.is_empty() {
        issues.push(Issue::new(
            Severity::Error,
            "cue-structure",
            rel,
            errors.join("，"),
        ));
    }
    if comment {
        issues.push(Issue::new(
            Severity::Error,
            "cue-comment",
            rel,
            "CUE 应删除 COMMENT 条目",
        ));
    }
    let [Some(name)] = targets.as_slice() else {
        issues.push(Issue::new(
            Severity::Error,
            "cue-audio-layout",
            rel,
            "整轨 CUE 应只有一行 FILE，指向同目录下的一个音频文件",
        ));
        return None;
    };
    let audio = Path::new(name);
    if !matches!(super::ext(audio).as_str(), "flac" | "wv" | "mp3" | "m4a") {
        issues.push(Issue::new(
            Severity::Error,
            "cue-audio-layout",
            rel,
            "FILE 引用应为 FLAC、WavPack、MP3 或 AAC（M4A）音频",
        ));
        return None;
    }
    let target = p.with_file_name(name);
    if !fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_file()) {
        issues.push(Issue::new(
            Severity::Error,
            "cue-missing-audio",
            rel,
            format!("FILE 引用的同目录音频不存在或不是普通文件。{name}"),
        ));
        return None;
    }
    if !p.file_stem()?.eq_ignore_ascii_case(audio.file_stem()?) {
        issues.push(Issue::new(
            Severity::Error,
            "cue-audio-layout",
            rel,
            format!("CUE 应与指向的整轨音频 {name} 同名"),
        ));
    }
    let (parent, _) = split(rel);
    let target = if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    };
    Some(Sheet {
        path: rel.into(),
        target: target.to_ascii_lowercase(),
        last_frame: last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allows_only_a_single_file_name() {
        assert_eq!(file_name("  Disc.flac WAVE"), Some("Disc.flac"));
        assert_eq!(file_name("\"Disc A.flac\"  WAVE"), Some("Disc A.flac"));
        for invalid in [
            "\"../D.flac\" WAVE",
            "\"D.flac",
            "D.flac",
            "\"C:\\a.flac\" WAVE",
            "\"D.flac\"WAVE",
        ] {
            assert!(file_name(invalid).is_none());
        }
        assert_eq!(parse_cue_index("18446744073709551615:00:00"), None);
    }
}
