use std::fmt::{self, Write};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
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

#[derive(Clone, Debug)]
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

#[derive(Clone, Debug, Default)]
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
}

#[derive(Clone, Debug, Default)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    pub details: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct DuplicateGroup {
    pub size: u64,
    pub crc32c: Option<u32>,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct AssSummary {
    pub used_fonts: Vec<String>,
    pub style_warnings: Vec<String>,
    pub unexpected_tags: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub input: String,
    pub kind: String,
    pub torrent: Option<TorrentMeta>,
    pub files: Vec<FileEntry>,
    pub issues: Vec<Issue>,
    pub duplicates: Vec<DuplicateGroup>,
    pub ass: AssSummary,
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn json_strings(items: &[String]) -> String {
    format!(
        "[{}]",
        items
            .iter()
            .map(|s| format!("\"{}\"", esc(s)))
            .collect::<Vec<_>>()
            .join(",")
    )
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
        let meta = match &self.torrent {
            None => "null".to_string(),
            Some(t) => {
                let trackers = t
                    .trackers
                    .iter()
                    .map(|x| json_strings(x))
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "{{\"name\":\"{}\",\"created_by\":\"{}\",\"creation_date\":{},\"comment\":\"{}\",\"source\":\"{}\",\"encoding\":\"{}\",\"private\":{},\"piece_length\":{},\"info_hash\":\"{}\",\"magnet\":\"{}\",\"trackers\":[{}]}}",
                    esc(&t.name),
                    esc(&t.created_by),
                    t.creation_date.map_or("null".into(), |x| x.to_string()),
                    esc(&t.comment),
                    esc(&t.source),
                    esc(&t.encoding),
                    t.private,
                    t.piece_length,
                    esc(&t.info_hash),
                    esc(&t.magnet),
                    trackers
                )
            }
        };
        let files = self
            .files
            .iter()
            .map(|f| {
                format!(
                    "{{\"path\":\"{}\",\"size\":{},\"details\":{}}}",
                    esc(&f.path),
                    f.size,
                    json_strings(&f.details)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let issues = self
            .issues
            .iter()
            .map(|i| {
                format!(
                    "{{\"severity\":\"{}\",\"code\":\"{}\",\"path\":\"{}\",\"message\":\"{}\"}}",
                    i.severity.as_str(),
                    i.code,
                    esc(&i.path),
                    esc(&i.message)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let dup = self
            .duplicates
            .iter()
            .map(|d| {
                format!(
                    "{{\"size\":{},\"crc32c\":{},\"files\":{}}}",
                    d.size,
                    d.crc32c.map_or("null".into(), |x| format!("\"{x:08X}\"")),
                    json_strings(&d.files)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"input\":\"{}\",\"kind\":\"{}\",\"summary\":{{\"files\":{},\"errors\":{},\"warnings\":{}}},\"torrent\":{},\"files\":[{}],\"issues\":[{}],\"duplicates\":[{}],\"ass\":{{\"used_fonts\":{},\"style_warnings\":{},\"unexpected_tags\":{}}}}}",
            esc(&self.input),
            esc(&self.kind),
            self.files.len(),
            self.error_count(),
            self.warning_count(),
            meta,
            files,
            issues,
            dup,
            json_strings(&self.ass.used_fonts),
            json_strings(&self.ass.style_warnings),
            json_strings(&self.ass.unexpected_tags)
        )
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
                    d.crc32c
                        .map_or("未计算 CRC".into(), |x| format!("CRC32C {x:08X}")),
                    d.files.join(" | ")
                )?;
            }
        }
        if !self.ass.used_fonts.is_empty() {
            writeln!(f, "\nASS 使用字体: {}", self.ass.used_fonts.join(", "))?;
        }
        Ok(())
    }
}
