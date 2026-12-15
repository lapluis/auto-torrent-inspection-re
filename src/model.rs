use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Issue {
    pub severity: Severity,
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

impl Issue {
    pub fn new(
        severity: Severity,
        code: &'static str,
        path: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            code,
            path: path.into(),
            message: message.into(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct TorrentMeta {
    pub name: String,
    pub created_by: String,
    pub creation_date: Option<i64>,
    pub comment: String,
    pub source: String,
    pub encoding: String,
    pub private: bool,
    pub piece_length: u64,
    pub info_hash: String,
    pub magnet: String,
    pub trackers: Vec<Vec<String>>,
    pub protocol: String,
    pub paths_sorted: bool,
    pub names_utf8: bool,
    #[serde(skip)]
    pub(crate) announce: String,
    pub announce_matches_first_tracker: bool,
    pub piece_hashes_valid: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct AudioInfo {
    pub sample_rate: u64,
    pub bits_per_sample: u64,
    pub channels: u64,
    pub has_picture: bool,
    pub whole_track: bool,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    pub details: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioInfo>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DuplicateGroup {
    pub size: u64,
    #[serde(serialize_with = "serialize_crc32")]
    pub crc32: Option<u32>,
    pub files: Vec<String>,
}

fn serialize_crc32<S>(value: &Option<u32>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    match value {
        Some(value) => serializer.serialize_str(&format!("{value:08X}")),
        None => serializer.serialize_none(),
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct AssSummary {
    pub used_fonts: Vec<String>,
    pub style_warnings: Vec<String>,
    pub unexpected_tags: Vec<String>,
    pub packaged_fonts: Vec<String>,
    pub missing_fonts: Vec<String>,
    pub unverified_fonts: Vec<String>,
    #[serde(skip)]
    pub(crate) defined_styles: std::collections::BTreeSet<String>,
    #[serde(skip)]
    pub(crate) used_styles: std::collections::BTreeSet<String>,
    pub unused_fonts: Vec<String>,
    #[serde(skip)]
    pub(crate) glyphs: std::collections::BTreeMap<String, std::collections::BTreeSet<char>>,
    #[serde(skip)]
    pub(crate) font_files: Vec<crate::font::FontMember>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub input: String,
    pub kind: String,
    pub torrent: Option<TorrentMeta>,
    pub files: Vec<FileEntry>,
    pub issues: Vec<Issue>,
    pub duplicate_candidates: usize,
    pub crc_failures: usize,
    pub duplicates: Vec<DuplicateGroup>,
    pub ass: AssSummary,
}

impl Report {
    pub fn error_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .count()
    }
    pub fn warning_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .count()
    }
    pub fn to_json(&self) -> String {
        #[derive(Serialize)]
        struct Summary {
            files: usize,
            errors: usize,
            warnings: usize,
        }
        #[derive(Serialize)]
        struct JsonReport<'a> {
            input: &'a str,
            kind: &'a str,
            summary: Summary,
            torrent: &'a Option<TorrentMeta>,
            files: &'a [FileEntry],
            issues: &'a [Issue],
            duplicate_candidates: usize,
            crc_failures: usize,
            duplicates: &'a [DuplicateGroup],
            ass: &'a AssSummary,
        }
        let value = JsonReport {
            input: &self.input,
            kind: &self.kind,
            summary: Summary {
                files: self.files.len(),
                errors: self.error_count(),
                warnings: self.warning_count(),
            },
            torrent: &self.torrent,
            files: &self.files,
            issues: &self.issues,
            duplicate_candidates: self.duplicate_candidates,
            crc_failures: self.crc_failures,
            duplicates: &self.duplicates,
            ass: &self.ass,
        };
        serde_json::to_string(&value).expect("serializing Report cannot fail")
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Auto Torrent Inspection")?;
        writeln!(f, "输入: {}", self.input)?;
        writeln!(
            f,
            "类型: {}  文件: {}  错误: {}  警告: {}",
            self.kind,
            self.files.len(),
            self.error_count(),
            self.warning_count()
        )?;
        if let Some(t) = &self.torrent {
            writeln!(f, "名称: {}", t.name)?;
            writeln!(
                f,
                "创建者: {}  私有: {}  分片: {} KiB",
                if t.created_by.is_empty() {
                    "-"
                } else {
                    &t.created_by
                },
                t.private,
                t.piece_length / 1024
            )?;
            writeln!(f, "Info Hash: {}", t.info_hash)?;
            writeln!(f, "Magnet: {}", t.magnet)?;
            if !t.comment.is_empty() || !t.source.is_empty() {
                writeln!(f, "Comment: {}\nSource: {}", t.comment, t.source)?;
            }
        }
        if self.issues.is_empty() {
            writeln!(f, "\n状态正常, All Green")?;
        } else {
            writeln!(f, "\n检查结果:")?;
            for i in &self.issues {
                writeln!(
                    f,
                    "[{:<7}] {:<24} {} — {}",
                    i.severity.as_str(),
                    i.code,
                    i.path,
                    i.message
                )?;
            }
        }
        if !self.duplicates.is_empty() {
            writeln!(f, "\n可能重复的文件:")?;
            for d in &self.duplicates {
                writeln!(
                    f,
                    "  {} bytes / {}: {}",
                    d.size,
                    d.crc32
                        .map_or("仅按大小预筛".into(), |x| format!("CRC32 {x:08X}")),
                    d.files.join(" | ")
                )?;
            }
        }
        if self.crc_failures > 0 {
            writeln!(
                f,
                "重复文件检查未完成，{} 个文件未能读取 CRC32",
                self.crc_failures
            )?;
        } else if self.duplicate_candidates > 0 && self.duplicates.is_empty() {
            writeln!(
                f,
                "\n重复文件检查: {} 组候选经 CRC32 校验后均不重复",
                self.duplicate_candidates
            )?;
        }
        if !self.ass.used_fonts.is_empty() {
            writeln!(f, "\nASS 使用字体: {}", self.ass.used_fonts.join(", "))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_uses_standard_escaping_and_crc_format() {
        let report = Report {
            input: "a\"b\n中".into(),
            duplicates: vec![DuplicateGroup {
                size: 1,
                crc32: Some(0xabcd),
                files: vec!["x\\y".into()],
            }],
            ..Default::default()
        };
        let value: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(value["input"], "a\"b\n中");
        assert_eq!(value["duplicates"][0]["crc32"], "0000ABCD");
        assert_eq!(value["duplicates"][0]["files"][0], "x\\y");
    }
}
