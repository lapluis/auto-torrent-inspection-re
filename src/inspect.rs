use crate::{
    ass,
    config::RuleSet,
    eac_log, font,
    model::{AssSummary, AudioInfo, DuplicateGroup, FileEntry, Issue, Report, Severity},
    torrent,
    util::{crc32_file_with_cancel, decode_text, human_size},
    xld_log,
};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};
use walkdir::WalkDir;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectError {
    Cancelled,
    Failed(String),
}

impl InspectError {
    pub fn into_message(self) -> String {
        match self {
            Self::Cancelled => "检查已取消".into(),
            Self::Failed(message) => message,
        }
    }
}

impl fmt::Display for InspectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("检查已取消"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for InspectError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectStage {
    Enumerating,
    CheckingFiles,
    CheckingDuplicates,
    Summarizing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectProgress {
    pub stage: InspectStage,
    pub current: usize,
    pub total: Option<usize>,
}

/// Cancellation and progress hooks for an inspection. The default value runs
/// to completion without observing anything.
#[derive(Clone, Copy, Default)]
pub struct InspectControl<'a> {
    cancel: Option<&'a AtomicBool>,
    progress: Option<&'a dyn Fn(InspectProgress)>,
}

impl<'a> InspectControl<'a> {
    pub fn new(cancel: &'a AtomicBool, progress: &'a dyn Fn(InspectProgress)) -> Self {
        Self {
            cancel: Some(cancel),
            progress: Some(progress),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn check(&self) -> Result<(), InspectError> {
        if self.is_cancelled() {
            Err(InspectError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn report(&self, stage: InspectStage, current: usize, total: Option<usize>) {
        if let Some(progress) = self.progress {
            progress(InspectProgress {
                stage,
                current,
                total,
            });
        }
    }
}

pub fn inspect_path(path: &Path, deep: bool) -> Result<Report, String> {
    let rules = RuleSet::runtime_default()?;
    inspect_path_with_rules(path, deep, &rules)
}

/// Inspect with the runtime default rules while reporting progress and
/// honoring cancellation.
pub fn inspect_path_with_control(
    path: &Path,
    deep: bool,
    control: InspectControl<'_>,
) -> Result<Report, InspectError> {
    let rules = RuleSet::runtime_default().map_err(InspectError::Failed)?;
    inspect_path_with_options(path, deep, &rules, control)
}

pub fn inspect_path_with_rules(path: &Path, deep: bool, rules: &RuleSet) -> Result<Report, String> {
    inspect_path_with_options(path, deep, rules, InspectControl::default())
        .map_err(InspectError::into_message)
}

pub fn inspect_path_with_options(
    path: &Path,
    deep: bool,
    rules: &RuleSet,
    control: InspectControl<'_>,
) -> Result<Report, InspectError> {
    let mut report = if path.is_dir() {
        inspect_dir(path, deep, rules, control)?
    } else if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("torrent"))
    {
        inspect_torrent(path, rules, control)?
    } else {
        return Err(InspectError::Failed(
            "输入必须是目录或 .torrent 文件".into(),
        ));
    };
    control.report(InspectStage::Summarizing, 0, None);
    control.check()?;
    rules.apply(&mut report);
    Ok(report)
}

fn inspect_torrent(
    path: &Path,
    rules: &RuleSet,
    control: InspectControl<'_>,
) -> Result<Report, InspectError> {
    control.check()?;
    let t = torrent::load(path).map_err(InspectError::Failed)?;
    let mut r = Report {
        input: path.display().to_string(),
        kind: "torrent".into(),
        torrent: Some(t.meta),
        files: t.files,
        ..Default::default()
    };
    if t.single_file {
        r.issues.push(Issue::new(
            Severity::Warning,
            "single-file",
            r.input.clone(),
            "原版 ATI 不支持单文件模式；Rust 版仍展示其元数据",
        ));
    }
    validate_virtual(&mut r, rules);
    let torrent_name = r.torrent.as_ref().map(|meta| meta.name.clone()).unwrap();
    validate_tree_directories(&mut r, &torrent_name, rules);
    check_torrent_rules(&mut r, path, rules);
    check_trackers(&mut r, rules);
    crate::layout::check(path, &mut r, rules);
    duplicates_by_size(&mut r, false, control)?;
    Ok(r)
}

fn check_torrent_rules(r: &mut Report, path: &Path, rules: &RuleSet) {
    let Some(t) = &r.torrent else { return };
    let mut pending = Vec::new();
    if !rules
        .config
        .torrent
        .allowed_protocols
        .iter()
        .any(|protocol| protocol.eq_ignore_ascii_case(&t.protocol))
    {
        pending.push(Issue::new(
            Severity::Error,
            "torrent-protocol",
            r.input.clone(),
            format!("只允许 BitTorrent V1，检测到 {}", t.protocol),
        ));
    }
    if !t.paths_sorted {
        pending.push(Issue::new(
            Severity::Error,
            "torrent-path-order",
            r.input.clone(),
            "种子文件没有按完整路径排序",
        ));
    }
    if !t.names_utf8 {
        pending.push(Issue::new(
            Severity::Error,
            "torrent-path-encoding",
            r.input.clone(),
            "种子名或路径名不是 UTF-8",
        ));
    }
    if t.private {
        pending.push(Issue::new(
            Severity::Error,
            "private-torrent",
            r.input.clone(),
            "发布种子必须是 public torrent",
        ));
    }
    if !rules
        .config
        .torrent
        .allowed_piece_sizes_mib
        .iter()
        .any(|size| size.saturating_mul(1024 * 1024) == t.piece_length)
    {
        pending.push(Issue::new(
            Severity::Warning,
            "torrent-piece-size",
            r.input.clone(),
            format!(
                "区块大小为 {} KiB；规范通常使用 4/8/16 MiB",
                t.piece_length / 1024
            ),
        ));
    }
    if !t.announce_matches_first_tracker {
        pending.push(Issue::new(
            Severity::Error,
            "torrent-announce",
            r.input.clone(),
            "announce 与 announce-list 的首个 Tracker 不一致",
        ));
    }
    if !t.piece_hashes_valid {
        pending.push(Issue::new(
            Severity::Error,
            "torrent-piece-hashes",
            r.input.clone(),
            "pieces 哈希数量与文件总大小和区块大小不一致",
        ));
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if !rules.torrent_filename().is_match(file_name) {
        pending.push(Issue::new(
            Severity::Error,
            "torrent-file-version",
            file_name,
            "种子文件名末尾必须含版本号，如 .v1.torrent",
        ));
    }
    r.issues.extend(pending);
}

fn check_trackers(r: &mut Report, rules: &RuleSet) {
    let Some(t) = &r.torrent else { return };
    let expected = rules
        .config
        .torrent
        .trackers
        .iter()
        .map(|tracker| vec![tracker.clone()])
        .collect::<Vec<_>>();
    if t.trackers != expected {
        r.issues.push(Issue::new(
            Severity::Error,
            "tracker-list",
            r.input.clone(),
            "Tracker 列表与现行制种规范不一致",
        ));
    }
}

fn enumerate(root: &Path, control: InspectControl<'_>) -> Result<Vec<PathBuf>, InspectError> {
    let mut out = Vec::new();
    for (index, entry) in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .enumerate()
    {
        if index.is_multiple_of(64) {
            control.check()?;
            control.report(InspectStage::Enumerating, index, None);
        }
        match entry {
            Ok(entry) if entry.file_type().is_file() => out.push(entry.into_path()),
            Ok(_) => {}
            Err(error) => {
                return Err(InspectError::Failed(format!(
                    "无法枚举 {}: {error}",
                    root.display()
                )));
            }
        }
    }
    control.check()?;
    out.sort();
    control.report(InspectStage::Enumerating, out.len(), None);
    Ok(out)
}

fn inspect_dir(
    path: &Path,
    deep: bool,
    rules: &RuleSet,
    control: InspectControl<'_>,
) -> Result<Report, InspectError> {
    let paths = enumerate(path, control)?;
    let total = paths.len();
    let mut r = Report {
        input: path.display().to_string(),
        kind: "directory".into(),
        ..Default::default()
    };
    control.report(InspectStage::CheckingFiles, 0, Some(total));
    for (index, p) in paths.into_iter().enumerate() {
        control.check()?;
        let rel = p
            .strip_prefix(path)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let size = p
            .metadata()
            .map_err(|error| InspectError::Failed(error.to_string()))?
            .len();
        let mut entry = FileEntry {
            path: rel.clone(),
            size,
            details: Vec::new(),
            audio: None,
        };
        base_file_checks(&p, &rel, size, &mut r.issues, rules);
        if deep && size > 0 {
            deep_file_checks(&p, &rel, &mut entry, &mut r.issues, &mut r.ass, rules);
        }
        r.files.push(entry);
        control.report(InspectStage::CheckingFiles, index + 1, Some(total));
    }
    control.check()?;
    validate_directory_names(path, &mut r, rules);
    crate::layout::check(path, &mut r, rules);
    check_ass_summary(&mut r);
    duplicates_by_size(&mut r, deep, control)?;
    Ok(r)
}

fn unexpected_char(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            '\u{3099}' | '\u{309a}' | '\u{200b}' | '\u{0300}'..='\u{036f}'
        )
    })
}
fn ext(path: &Path) -> String {
    path.extension()
        .map(|x| x.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}
fn in_area(rel: &str, name: &str) -> bool {
    rel == name || rel.starts_with(&format!("{name}/")) || rel.contains(&format!("/{name}/"))
}
fn naming_looks_valid(rel: &str, rules: &RuleSet) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if name == "readme about WebP.txt" {
        return true;
    }
    let e = Path::new(name)
        .extension()
        .map(|x| x.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if in_area(rel, "CDs") {
        rules
            .config
            .naming
            .cd_extensions
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&e))
    } else if in_area(rel, "Scans") {
        rules
            .config
            .naming
            .scan_extensions
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&e))
    } else if e == "mka" {
        // 外挂音轨沿用对应 MKV 的完整文件名，由布局检查确认二者配对。
        true
    } else {
        rules.normal_file_name().is_match(name) || rules.special_file_name().is_match(name)
    }
}
fn base_file_checks(_p: &Path, rel: &str, size: u64, issues: &mut Vec<Issue>, rules: &RuleSet) {
    if rel.chars().count() > rules.config.limits.max_path_chars {
        issues.push(Issue::new(
            Severity::Error,
            "path-too-long",
            rel,
            format!(
                "路径超过配置限制 {} 字符",
                rules.config.limits.max_path_chars
            ),
        ));
        return;
    }
    if unexpected_char(rel) {
        issues.push(Issue::new(
            Severity::Error,
            "unexpected-character",
            rel,
            "路径含组合字符或零宽字符",
        ));
        return;
    }
    if size == 0 {
        issues.push(Issue::new(Severity::Error, "empty-file", rel, "空文件"));
        return;
    }
    if !naming_looks_valid(rel, rules) {
        issues.push(Issue::new(
            Severity::Warning,
            "invalid-name",
            rel,
            "文件名不符合 VCB-S/原版 ATI 目录规则",
        ));
    }
}
fn validate_virtual(r: &mut Report, rules: &RuleSet) {
    let items = r.files.clone();
    for f in items {
        base_file_checks(Path::new(&f.path), &f.path, f.size, &mut r.issues, rules)
    }
}

fn validate_tree_directories(r: &mut Report, root_name: &str, rules: &RuleSet) {
    let is_series = r.files.iter().all(|file| file.path.contains('/'));
    if is_series && !rules.series_name().is_match(root_name) {
        r.issues.push(Issue::new(
            Severity::Warning,
            "invalid-series-name",
            root_name,
            "系列目录名不符合原版 ATI 规则",
        ));
    }

    let mut seasons = BTreeSet::new();
    let mut subdirectories = BTreeSet::new();
    for file in &r.files {
        let mut parts = file.path.split('/');
        let Some(first) = parts.next() else { continue };
        if is_series {
            seasons.insert(first.to_owned());
            if let Some(second) = parts.next()
                && parts.next().is_some()
            {
                subdirectories.insert((first.to_owned(), second.to_owned()));
            }
        } else if file.path.matches('/').count() >= 1 {
            subdirectories.insert((root_name.to_owned(), first.to_owned()));
        }
    }
    if !is_series {
        seasons.insert(root_name.to_owned());
    }
    for season in seasons {
        if !rules.season_name().is_match(&season) {
            r.issues.push(Issue::new(
                Severity::Warning,
                "invalid-season-name",
                season,
                "季度目录名不符合原版 ATI 规则",
            ));
        }
    }
    for (season, directory) in subdirectories {
        if !rules
            .config
            .naming
            .allowed_subdirectories
            .iter()
            .any(|allowed| allowed == &directory)
        {
            r.issues.push(Issue::new(
                Severity::Warning,
                "invalid-directory-name",
                format!("{season}/{directory}"),
                "子目录名不符合原版 ATI 规则",
            ));
        }
    }
}

fn signatures(e: &str) -> Option<&'static [(&'static [u8], u64)]> {
    match e {
        "mp3" => Some(&[(b"ID3", 0)]),
        "flac" => Some(&[(b"fLaC", 0)]),
        "m4a" => Some(&[(b"ftypM4A ", 4)]),
        "aac" => Some(&[(&[0xff, 0xf1], 0)]),
        "tak" => Some(&[(b"tBaK", 0)]),
        "txt" => Some(&[(&[0xef, 0xbb, 0xbf], 0)]),
        "pdf" => Some(&[(b"%PDF", 0)]),
        "7z" => Some(&[(&[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c], 0)]),
        "zip" => Some(&[(b"PK\x03\x04", 0)]),
        "rar" => Some(&[(b"Rar!\x1a", 0)]),
        "mkv" | "mka" => Some(&[(&[0x1a, 0x45, 0xdf, 0xa3], 0)]),
        "mp4" => Some(&[(b"ftyp", 4)]),
        "webp" => Some(&[(b"RIFF", 0), (b"WEBP", 8)]),
        "png" => Some(&[(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 0)]),
        "jpg" | "jpeg" => Some(&[(&[0xff, 0xd8, 0xff], 0)]),
        "jp2" => Some(&[(&[0, 0, 0, 0x0c, 0x6a, 0x50, 0x20, 0x20], 0)]),
        "j2c" => Some(&[(&[0xff, 0x4f, 0xff, 0x51, 0, 0x2f, 0, 0], 0)]),
        _ => None,
    }
}
fn check_signature(p: &Path) -> Result<bool, String> {
    let e = ext(p);
    let Some(sigs) = signatures(&e) else {
        return Ok(true);
    };
    let mut f = File::open(p).map_err(|e| e.to_string())?;
    for (s, o) in sigs {
        f.seek(SeekFrom::Start(*o)).map_err(|e| e.to_string())?;
        let mut b = vec![0; s.len()];
        if f.read_exact(&mut b).is_err() || b != *s {
            return Ok(false);
        }
    }
    Ok(true)
}

fn deep_file_checks(
    p: &Path,
    rel: &str,
    entry: &mut FileEntry,
    issues: &mut Vec<Issue>,
    ass_summary: &mut AssSummary,
    rules: &RuleSet,
) {
    let e = ext(p);
    match e.as_str() {
        "cue" => check_cue(p, rel, entry, issues),
        "flac" => check_flac(p, rel, entry, issues, rules),
        "png" | "jpg" | "jpeg" | "webp" => check_image(p, entry, issues, rel, rules),
        "log" => check_log(p, rel, entry, issues),
        "ass" => {
            if let Ok(bytes) = fs::read(p) {
                entry.details.push(crate::util::text_encoding_info(&bytes));
            }
            if let Err(err) = ass::inspect(p, rel, ass_summary, issues) {
                issues.push(Issue::new(Severity::Warning, "ass-read", rel, err))
            }
        }
        "7z" | "zip"
            if rel.rsplit('/').next().is_some_and(|name| {
                name.to_ascii_lowercase().contains("[fonts]")
                    || name.to_ascii_lowercase().contains("font")
            }) =>
        {
            check_font_package(p, rel, ass_summary, issues)
        }
        "mkv" | "mka" => match crate::media::inspect(p, rel, rules) {
            Ok((details, media_issues)) => {
                entry.details.extend(details);
                issues.extend(media_issues);
            }
            Err(error) => issues.push(Issue::new(
                Severity::Error,
                "matroska-read",
                rel,
                format!("无法解析 Matroska 元数据: {error}"),
            )),
        },
        _ => match check_signature(p) {
            Ok(false) => issues.push(Issue::new(
                Severity::Error,
                "invalid-signature",
                rel,
                "扩展名与文件签名不匹配",
            )),
            Err(e) => issues.push(Issue::new(Severity::Warning, "file-read", rel, e)),
            _ => {}
        },
    }
}

fn check_font_package(path: &Path, rel: &str, summary: &mut AssSummary, issues: &mut Vec<Issue>) {
    match font::inspect_package(path) {
        Ok(package) => {
            summary.packaged_fonts.extend(package.names);
            if package.files == 0 {
                issues.push(Issue::new(
                    Severity::Error,
                    "font-package-empty",
                    rel,
                    "字体包中没有 TTF/OTF/TTC/OTC 字体",
                ));
            }
            if !package.nested_paths.is_empty() {
                issues.push(Issue::new(
                    Severity::Error,
                    "font-package-directory",
                    rel,
                    "字体打包时不应包含目录",
                ));
            }
            if ext(path) == "zip" {
                issues.push(Issue::new(
                    Severity::Warning,
                    "font-package-format",
                    rel,
                    "现行规范要求字体包使用 7Z",
                ));
            }
        }
        Err(error) => issues.push(Issue::new(Severity::Error, "font-package-read", rel, error)),
    }
}
fn check_log(p: &Path, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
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
    entry.details.push(crate::util::text_encoding_info(&bytes));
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
fn check_cue(p: &Path, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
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
    entry.details.push(crate::util::text_encoding_info(&bytes));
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

fn parse_cue_index(value: &str) -> Option<u64> {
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

fn has_cue_for_audio(audio: &Path) -> bool {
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

fn check_flac(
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
    let raw = channels * bits / 8 * samples;
    let size = data.len() as u64;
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
            break;
        }
    }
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
        let ratio = size as f64 / raw as f64;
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

fn flac_tag_keys(mut block: &[u8]) -> Vec<String> {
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
fn check_image(
    p: &Path,
    entry: &mut FileEntry,
    issues: &mut Vec<Issue>,
    rel: &str,
    rules: &RuleSet,
) {
    match imagesize::size(p) {
        Ok(size) => {
            let bit_depth = if ext(p) == "png" {
                let mut header = [0u8; 25];
                File::open(p)
                    .and_then(|mut file| file.read_exact(&mut header))
                    .ok()
                    .map(|()| format!(" / {} bit", header[24]))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            entry
                .details
                .push(format!("{}x{}{bit_depth}", size.width, size.height));
            if ext(p) == "png" {
                let mut header = [0u8; 33];
                let ratio = File::open(p)
                    .and_then(|mut file| file.read_exact(&mut header))
                    .map_err(|error| error.to_string())
                    .and_then(|()| crate::parity::png_ratio(&header, entry.size));
                match ratio {
                    Ok(Some(ratio)) => {
                        entry
                            .details
                            .push(format!("PNG 压缩率 {:.2}%", ratio * 100.0));
                        if ratio > rules.config.limits.png_compression_warn_ratio {
                            issues.push(Issue::new(
                                Severity::Warning,
                                "png-compression",
                                rel,
                                format!("PNG 压缩率 {:.2}%，可能未充分压缩", ratio * 100.0),
                            ));
                        }
                    }
                    Ok(None) => entry.details.push("索引色 PNG，不估算压缩率".into()),
                    Err(error) => {
                        issues.push(Issue::new(Severity::Error, "invalid-signature", rel, error))
                    }
                }
            }
            let webp_max = rules.config.limits.webp_max_dimension;
            if ext(p) == "webp" && (size.width > webp_max || size.height > webp_max) {
                issues.push(Issue::new(
                    Severity::Error,
                    "webp-dimensions",
                    rel,
                    format!("WEBP 最长边不得超过 {webp_max} 像素"),
                ));
            }
            if rel.ends_with("/Cover.jpg") || rel == "Cover.jpg" {
                let short = size.width.min(size.height);
                if short < rules.config.limits.cover_short_edge_min {
                    issues.push(Issue::new(
                        Severity::Error,
                        "cd-cover-resolution",
                        rel,
                        format!(
                            "封面图短边仅 {short} 像素，不得小于 {}",
                            rules.config.limits.cover_short_edge_min
                        ),
                    ));
                } else if short > rules.config.limits.cover_short_edge_warn_max {
                    issues.push(Issue::new(
                        Severity::Warning,
                        "cd-cover-resolution",
                        rel,
                        format!(
                            "封面图短边为 {short} 像素，一般不应超过 {}",
                            rules.config.limits.cover_short_edge_warn_max
                        ),
                    ));
                }
            }
        }
        Err(_) => issues.push(Issue::new(
            Severity::Error,
            "invalid-signature",
            rel,
            "图片文件头无效或格式不受支持",
        )),
    }
}

fn validate_directory_names(root: &Path, r: &mut Report, rules: &RuleSet) {
    let root_name = root
        .file_name()
        .map(|x| x.to_string_lossy())
        .unwrap_or_default();
    validate_tree_directories(r, &root_name, rules);
}
fn check_ass_summary(r: &mut Report) {
    for w in &r.ass.style_warnings {
        r.issues
            .push(Issue::new(Severity::Warning, "ass-style", "ASS", w));
    }
    for t in &r.ass.unexpected_tags {
        r.issues.push(Issue::new(
            Severity::Warning,
            "ass-mod-tag",
            "ASS",
            format!("发现非标准标签: \\{t}"),
        ));
    }
    if !r.ass.used_fonts.is_empty() {
        let packaged = r
            .ass
            .packaged_fonts
            .iter()
            .map(|name| name.trim().to_lowercase())
            .collect::<BTreeSet<_>>();
        let used = r
            .ass
            .used_fonts
            .iter()
            .map(|name| name.trim().to_lowercase())
            .collect::<BTreeSet<_>>();
        r.ass.missing_fonts = used.difference(&packaged).cloned().collect::<Vec<_>>();
        for name in &r.ass.missing_fonts {
            r.issues.push(Issue::new(
                Severity::Error,
                "font-missing",
                "Fonts",
                format!("字体包缺少字幕实际使用的字体: {name}"),
            ));
        }
    }
}
fn duplicates_by_size(
    r: &mut Report,
    with_crc: bool,
    control: InspectControl<'_>,
) -> Result<(), InspectError> {
    control.check()?;
    let mut groups: BTreeMap<(u64, String), Vec<String>> = BTreeMap::new();
    for f in &r.files {
        let e = Path::new(&f.path)
            .extension()
            .map(|x| x.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        groups.entry((f.size, e)).or_default().push(f.path.clone());
    }
    let verify_contents = with_crc && r.kind == "directory";
    let crc_candidates: usize = if verify_contents {
        groups
            .values()
            .filter(|files| files.len() > 1)
            .map(Vec::len)
            .sum()
    } else {
        0
    };
    if crc_candidates > 0 {
        control.report(InspectStage::CheckingDuplicates, 0, Some(crc_candidates));
    }
    let mut processed = 0usize;
    for ((size, _), files) in groups {
        if files.len() < 2 {
            continue;
        }
        r.duplicate_candidates += 1;
        if verify_contents {
            let mut crc_groups: BTreeMap<u32, Vec<String>> = BTreeMap::new();
            for rel in files {
                control.check()?;
                let p = Path::new(&r.input).join(&rel);
                if let Ok(crc) = crc32_file_with_cancel(&p, control.cancel) {
                    crc_groups.entry(crc).or_default().push(rel)
                }
                control.check()?;
                processed += 1;
                control.report(
                    InspectStage::CheckingDuplicates,
                    processed,
                    Some(crc_candidates),
                );
            }
            for (crc, fs) in crc_groups {
                if fs.len() > 1 {
                    r.duplicates.push(DuplicateGroup {
                        size,
                        crc32: Some(crc),
                        files: fs,
                    })
                }
            }
        } else {
            r.duplicates.push(DuplicateGroup {
                size,
                crc32: None,
                files,
            })
        }
    }
    Ok(())
}

pub fn compare_torrents(a: &Path, b: &Path) -> Result<String, String> {
    let ta = torrent::load(a)?;
    let tb = torrent::load(b)?;
    let sa = ta
        .files
        .iter()
        .map(|f| (f.path.clone(), f.size))
        .collect::<BTreeSet<_>>();
    let sb = tb
        .files
        .iter()
        .map(|f| (f.path.clone(), f.size))
        .collect::<BTreeSet<_>>();
    let mut out = String::new();
    out.push_str(&format!("仅在 {}:\n", a.display()));
    for (p, s) in sa.difference(&sb) {
        out.push_str(&format!("- {p} ({})\n", human_size(*s)));
    }
    out.push_str(&format!("仅在 {}:\n", b.display()));
    for (p, s) in sb.difference(&sa) {
        out.push_str(&format!("+ {p} ({})\n", human_size(*s)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TorrentMeta;

    fn rules() -> RuleSet {
        RuleSet::bundled().unwrap()
    }

    #[test]
    fn vcb_studio_file_names_follow_original_rules() {
        let rules = rules();
        assert!(naming_looks_valid(
            "[VCB-Studio] Saki/[VCB-Studio] Saki [01][Hi10p_1080p][x264_flac].mkv",
            &rules
        ));
        assert!(!naming_looks_valid(
            "[U2-Rip] Saki/[U2-Rip] Saki [01][Hi10p_720p][x264_flac].mkv",
            &rules
        ));
        assert!(naming_looks_valid("由对应 MKV 继承名称.mka", &rules));
    }

    #[test]
    fn configured_path_limit_is_used_by_the_checker() {
        let rules = RuleSet::from_toml(
            r#"
[limits]
max_path_chars = 3
"#,
        )
        .unwrap();
        let mut issues = Vec::new();
        base_file_checks(Path::new("abcd"), "abcd", 1, &mut issues, &rules);
        assert_eq!(issues[0].code, "path-too-long");
        assert!(issues[0].message.contains('3'));
    }

    #[test]
    fn series_tree_checks_each_season_name() {
        let mut report = Report {
            files: vec![
                FileEntry {
                    path: "[VCB-Studio] Good [Hi10p_1080p]/SPs/x.mkv".into(),
                    ..Default::default()
                },
                FileEntry {
                    path: "[U2-Rip] Bad [Hi10p_720p]/SPs/y.mkv".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        validate_tree_directories(&mut report, "[VCB-Studio] Collection", &rules());
        assert_eq!(
            report
                .issues
                .iter()
                .filter(|issue| issue.code == "invalid-season-name")
                .count(),
            1
        );
    }

    fn compliant_torrent_meta(rules: &RuleSet) -> TorrentMeta {
        TorrentMeta {
            protocol: "v1".into(),
            paths_sorted: true,
            names_utf8: true,
            announce_matches_first_tracker: true,
            piece_hashes_valid: true,
            piece_length: 4_194_304,
            trackers: rules
                .config
                .torrent
                .trackers
                .iter()
                .map(|tracker| vec![tracker.clone()])
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn compliant_torrent_hard_rules_are_silent() {
        let rules = rules();
        let mut report = Report {
            input: "release.v1.torrent".into(),
            torrent: Some(compliant_torrent_meta(&rules)),
            ..Default::default()
        };
        check_torrent_rules(&mut report, Path::new("release.v1.torrent"), &rules);
        check_trackers(&mut report, &rules);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn torrent_hard_rules_report_all_violations() {
        let rules = rules();
        let mut meta = compliant_torrent_meta(&rules);
        meta.protocol = "hybrid".into();
        meta.paths_sorted = false;
        meta.names_utf8 = false;
        meta.private = true;
        meta.piece_length = 16_384;
        meta.announce_matches_first_tracker = false;
        meta.piece_hashes_valid = false;
        meta.trackers.clear();
        let mut report = Report {
            input: "release.torrent".into(),
            torrent: Some(meta),
            ..Default::default()
        };
        check_torrent_rules(&mut report, Path::new("release.torrent"), &rules);
        check_trackers(&mut report, &rules);
        let codes = report
            .issues
            .iter()
            .map(|issue| issue.code)
            .collect::<BTreeSet<_>>();
        for code in [
            "torrent-protocol",
            "torrent-path-order",
            "torrent-path-encoding",
            "private-torrent",
            "torrent-piece-size",
            "torrent-announce",
            "torrent-piece-hashes",
            "torrent-file-version",
            "tracker-list",
        ] {
            assert!(codes.contains(code), "missing {code}");
        }
    }

    #[test]
    fn cue_indexes_validate_ranges_and_order_units() {
        assert_eq!(parse_cue_index("01:02:03"), Some(4_653));
        assert_eq!(parse_cue_index("00:60:00"), None);
        assert_eq!(parse_cue_index("00:00:75"), None);
    }

    #[test]
    fn flac_comment_keys_are_extracted_safely() {
        let mut block = Vec::new();
        block.extend_from_slice(&3u32.to_le_bytes());
        block.extend_from_slice(b"ATI");
        block.extend_from_slice(&1u32.to_le_bytes());
        block.extend_from_slice(&10u32.to_le_bytes());
        block.extend_from_slice(b"TITLE=Test");
        assert_eq!(flac_tag_keys(&block), ["TITLE"]);
        assert!(flac_tag_keys(&block[..5]).is_empty());
    }

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("ati-{label}-{nonce}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn progress_reports_enumerated_and_checked_file_counts() {
        let directory = temporary_directory("progress");
        for index in 0..3 {
            fs::write(directory.join(format!("{index}.mkv")), [0u8; 4]).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let events = std::sync::Mutex::new(Vec::new());
        let progress = |event: InspectProgress| events.lock().unwrap().push(event);
        inspect_path_with_options(
            &directory,
            false,
            &rules(),
            InspectControl::new(&cancel, &progress),
        )
        .unwrap();
        let events = events.into_inner().unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.stage == InspectStage::Enumerating && event.current == 3)
        );
        assert!(events.iter().any(|event| {
            event.stage == InspectStage::CheckingFiles
                && event.current == 3
                && event.total == Some(3)
        }));
        assert!(
            events
                .iter()
                .any(|event| event.stage == InspectStage::Summarizing)
        );

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cancellation_stops_a_directory_scan() {
        let directory = temporary_directory("cancel");
        for index in 0..4 {
            fs::write(directory.join(format!("{index}.mkv")), [0u8; 4]).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let progress = |event: InspectProgress| {
            if event.stage == InspectStage::CheckingFiles && event.current >= 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let result = inspect_path_with_options(
            &directory,
            false,
            &rules(),
            InspectControl::new(&cancel, &progress),
        );
        assert!(matches!(result, Err(InspectError::Cancelled)));

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cue_association_uses_the_referenced_audio_not_directory_count() {
        let directory = temporary_directory("cue-association");
        let audio_a = directory.join("Disc A.flac");
        let audio_b = directory.join("Disc B.flac");
        let cue = directory.join("Disc A.cue");
        fs::write(&audio_a, []).unwrap();
        fs::write(&audio_b, []).unwrap();
        fs::write(
            &cue,
            b"\xef\xbb\xbfFILE \"Disc A.flac\" WAVE\r\n  TRACK 01 AUDIO\r\n    INDEX 01 00:00:00\r\n",
        )
        .unwrap();

        assert!(has_cue_for_audio(&audio_a));
        assert!(!has_cue_for_audio(&audio_b));
        let mut entry = FileEntry::default();
        let mut issues = Vec::new();
        check_cue(&cue, "Disc A.cue", &mut entry, &mut issues);
        assert!(issues.iter().all(|issue| issue.code != "cue-audio-layout"));

        fs::remove_dir_all(directory).unwrap();
    }

    fn tagged_flac() -> Vec<u8> {
        let mut data = b"fLaC".to_vec();
        data.extend_from_slice(&[0, 0, 0, 34]);
        let mut stream_info = [0u8; 34];
        let stream_word = (44_100u64 << 44) | (1 << 41) | (15 << 36) | 44_100;
        stream_info[10..18].copy_from_slice(&stream_word.to_be_bytes());
        data.extend_from_slice(&stream_info);

        let mut comment = Vec::new();
        comment.extend_from_slice(&3u32.to_le_bytes());
        comment.extend_from_slice(b"ATI");
        comment.extend_from_slice(&1u32.to_le_bytes());
        comment.extend_from_slice(&10u32.to_le_bytes());
        comment.extend_from_slice(b"TITLE=Test");
        data.push(0x84);
        data.extend_from_slice(&[
            ((comment.len() >> 16) & 0xff) as u8,
            ((comment.len() >> 8) & 0xff) as u8,
            (comment.len() & 0xff) as u8,
        ]);
        data.extend_from_slice(&comment);
        data
    }

    #[test]
    fn flac_metadata_is_a_whole_track_rule_only_when_cue_references_it() {
        let rules = rules();
        let directory = temporary_directory("flac-whole-track");
        let audio = directory.join("Album.flac");
        fs::write(&audio, tagged_flac()).unwrap();

        let mut entry = FileEntry::default();
        let mut issues = Vec::new();
        check_flac(&audio, "CDs/Album.flac", &mut entry, &mut issues, &rules);
        assert!(issues.iter().all(|issue| issue.code != "cd-image-metadata"));
        assert!(!entry.audio.unwrap().whole_track);

        fs::write(
            directory.join("Album.cue"),
            b"\xef\xbb\xbfFILE \"Album.flac\" WAVE\r\n",
        )
        .unwrap();
        let mut entry = FileEntry::default();
        let mut issues = Vec::new();
        check_flac(&audio, "CDs/Album.flac", &mut entry, &mut issues, &rules);
        assert!(issues.iter().any(|issue| issue.code == "cd-image-metadata"));
        assert!(entry.audio.unwrap().whole_track);

        fs::remove_dir_all(directory).unwrap();
    }
}
