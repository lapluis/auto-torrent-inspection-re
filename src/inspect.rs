use crate::{
    ass, eac_log,
    model::{AssSummary, DuplicateGroup, FileEntry, Issue, Report, Severity},
    torrent,
    util::{crc32_file, decode_text, human_size},
    xld_log,
};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::LazyLock,
};
use walkdir::WalkDir;

const DEFAULT_TRACKERS: &[&str] = &[
    "http://open.acgtracker.com:1096/announce",
    "http://nyaa.tracker.wf:7777/announce",
    "http://sukebei.tracker.wf:8888/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "http://t.acg.rip:6699/announce",
    "http://share.hkg-fansub.info:80/announce.php",
    "http://tracker.sbsub.com:2710/announce",
];

pub fn inspect_path(path: &Path, deep: bool) -> Result<Report, String> {
    if path.is_dir() {
        inspect_dir(path, deep)
    } else if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("torrent"))
    {
        inspect_torrent(path)
    } else {
        Err("输入必须是目录或 .torrent 文件".into())
    }
}

fn inspect_torrent(path: &Path) -> Result<Report, String> {
    let t = torrent::load(path)?;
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
    validate_virtual(&mut r);
    let torrent_name = r.torrent.as_ref().map(|meta| meta.name.clone()).unwrap();
    validate_tree_directories(&mut r, &torrent_name);
    check_trackers(&mut r);
    duplicates_by_size(&mut r, false);
    Ok(r)
}

fn check_trackers(r: &mut Report) {
    let Some(t) = &r.torrent else { return };
    let actual = t
        .trackers
        .iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if actual != DEFAULT_TRACKERS {
        r.issues.push(Issue::new(
            Severity::Warning,
            "tracker-list",
            r.input.clone(),
            "Tracker 列表与原版 config.json 默认列表不同",
        ));
    }
    if t.private {
        r.issues.push(Issue::new(
            Severity::Info,
            "private-torrent",
            r.input.clone(),
            "这是私有种子",
        ));
    }
}

fn enumerate(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(|entry| match entry {
            Ok(entry) if entry.file_type().is_file() => Some(Ok(entry.into_path())),
            Ok(_) => None,
            Err(error) => Some(Err(format!("无法枚举 {}: {error}", root.display()))),
        })
        .collect::<Result<Vec<_>, _>>()?;
    out.sort();
    Ok(out)
}

fn inspect_dir(path: &Path, deep: bool) -> Result<Report, String> {
    let paths = enumerate(path)?;
    let mut r = Report {
        input: path.display().to_string(),
        kind: "directory".into(),
        ..Default::default()
    };
    for p in paths {
        let rel = p
            .strip_prefix(path)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let size = p.metadata().map_err(|e| e.to_string())?.len();
        let mut entry = FileEntry {
            path: rel.clone(),
            size,
            details: Vec::new(),
        };
        base_file_checks(&p, &rel, size, &mut r.issues);
        if deep && size > 0 {
            deep_file_checks(&p, &rel, &mut entry, &mut r.issues, &mut r.ass);
        }
        r.files.push(entry);
    }
    validate_directory_names(path, &mut r);
    check_ass_summary(&mut r);
    duplicates_by_size(&mut r, deep);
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
const GROUP: &str = r"[^\[\]]*VCB-S(?:tudio)?[^\[\]]*";
const TITLE: &str = r"(?:[^\[\] ]+[^\[\]]*[^\[\] ]+|[^\[\] ]+)";
const PROFILE: &str = r"(?:(?:Hi10p|Hi444pp|Ma1(?:0|2)p|Ma444-1(?:0|2)p)_)?(?:[1-9][0-9]{2,3}p|4K)(?:_(?:HDR10?|SDR|DoVi(?:_P[0-9.]+)?))?";
const AV_FORMAT: &str = r"(?:x264|x265|svtav1)(?:_[0-9]?flac)?(?:_[0-9]?aac)?(?:_[0-9]?eac3)?(?:_[0-9]?ac3)?(?:_[0-9]?dts)?";

static SERIES_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^\[{GROUP}\] {TITLE}$")).unwrap());
static SEASON_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^\[{GROUP}\] {TITLE} \[{PROFILE}\]$")).unwrap());
static NORMAL_FILE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^\[{GROUP}\] {TITLE} (?:\[{TITLE}\])?\[{PROFILE}\]\[{AV_FORMAT}\](?:(?:\.[A-Za-z0-9_&-]+)?\.ass|(?:\[[A-Za-z0-9_&-]+\])?\.(?:mkv|mka|mp4))$"
    ))
    .unwrap()
});
static SPECIAL_FILE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^\[{GROUP}\] {TITLE} \[{TITLE}\]\.(?:png|7z|zip|flac|m4a|eac3|ac3|dts)$"
    ))
    .unwrap()
});

fn naming_looks_valid(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if name == "readme about WebP.txt" {
        return true;
    }
    let e = Path::new(name)
        .extension()
        .map(|x| x.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if in_area(rel, "CDs") {
        matches!(
            e.as_str(),
            "mkv" | "mp4" | "flac" | "wv" | "m4a" | "mp3" | "cue" | "log" | "jpg" | "webp"
        )
    } else if in_area(rel, "Scans") {
        matches!(e.as_str(), "jpg" | "webp" | "7z" | "zip")
    } else {
        NORMAL_FILE_NAME.is_match(name) || SPECIAL_FILE_NAME.is_match(name)
    }
}
fn base_file_checks(_p: &Path, rel: &str, size: u64, issues: &mut Vec<Issue>) {
    if rel.chars().count() > 240 {
        issues.push(Issue::new(
            Severity::Error,
            "path-too-long",
            rel,
            "路径超过原版限制 240 字符",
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
    if !naming_looks_valid(rel) {
        issues.push(Issue::new(
            Severity::Warning,
            "invalid-name",
            rel,
            "文件名不符合 VCB-S/原版 ATI 目录规则",
        ));
    }
}
fn validate_virtual(r: &mut Report) {
    let items = r.files.clone();
    for f in items {
        base_file_checks(Path::new(&f.path), &f.path, f.size, &mut r.issues)
    }
}

fn validate_tree_directories(r: &mut Report, root_name: &str) {
    let is_series = r.files.iter().all(|file| file.path.contains('/'));
    if is_series && !SERIES_NAME.is_match(root_name) {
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
        if !SEASON_NAME.is_match(&season) {
            r.issues.push(Issue::new(
                Severity::Warning,
                "invalid-season-name",
                season,
                "季度目录名不符合原版 ATI 规则",
            ));
        }
    }
    for (season, directory) in subdirectories {
        if !matches!(directory.as_str(), "CDs" | "Scans" | "SPs") {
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
) {
    let e = ext(p);
    match e.as_str() {
        "cue" => check_cue(p, rel, entry, issues),
        "flac" => check_flac(p, rel, entry, issues),
        "png" => check_png(p, entry, issues, rel),
        "log" => check_log(p, rel, entry, issues),
        "ass" => {
            if let Err(err) = ass::inspect(p, ass_summary) {
                issues.push(Issue::new(Severity::Warning, "ass-read", rel, err))
            }
        }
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
fn check_log(p: &Path, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
    let Ok(bytes) = fs::read(p) else { return };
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
    let Ok(bytes) = fs::read(p) else { return };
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
        let upper = line.to_ascii_uppercase();
        if let Some(pos) = upper.find("FILE \"") {
            let rest = &line[pos + 6..];
            if let Some(end) = rest.find('"') {
                let target = p.parent().unwrap_or(Path::new("")).join(&rest[..end]);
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
}
fn check_flac(p: &Path, rel: &str, entry: &mut FileEntry, issues: &mut Vec<Issue>) {
    let Ok(mut f) = File::open(p) else { return };
    let mut head = [0u8; 42];
    if f.read_exact(&mut head).is_err() || &head[..4] != b"fLaC" {
        issues.push(Issue::new(
            Severity::Error,
            "invalid-signature",
            rel,
            "FLAC 文件头无效",
        ));
        return;
    }
    if head[4] & 0x7f != 0 || u32::from_be_bytes([0, head[5], head[6], head[7]]) != 34 {
        return;
    }
    let x = u64::from_be_bytes(head[18..26].try_into().unwrap());
    let rate = (x >> 44) & 0xfffff;
    let channels = ((x >> 41) & 7) + 1;
    let bits = ((x >> 36) & 31) + 1;
    let samples = x & 0xfffffffff;
    let raw = channels * bits / 8 * samples;
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    if raw > 0 {
        let ratio = size as f64 / raw as f64;
        entry.details.push(format!(
            "{} Hz / {} bit / {:.2}%",
            rate,
            bits,
            ratio * 100.0
        ));
        if ratio > 0.9 {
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
fn check_png(p: &Path, entry: &mut FileEntry, issues: &mut Vec<Issue>, rel: &str) {
    match imagesize::size(p) {
        Ok(size) => {
            let mut header = [0u8; 25];
            let bit_depth = File::open(p)
                .and_then(|mut file| file.read_exact(&mut header))
                .ok()
                .map(|()| header[24])
                .map(|depth| format!(" / {depth} bit"))
                .unwrap_or_default();
            entry
                .details
                .push(format!("{}x{}{bit_depth}", size.width, size.height));
        }
        Err(_) => issues.push(Issue::new(
            Severity::Error,
            "invalid-signature",
            rel,
            "PNG 文件头无效",
        )),
    }
}

fn validate_directory_names(root: &Path, r: &mut Report) {
    let root_name = root
        .file_name()
        .map(|x| x.to_string_lossy())
        .unwrap_or_default();
    validate_tree_directories(r, &root_name);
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
}
fn duplicates_by_size(r: &mut Report, with_crc: bool) {
    let mut groups: BTreeMap<(u64, String), Vec<String>> = BTreeMap::new();
    for f in &r.files {
        let e = Path::new(&f.path)
            .extension()
            .map(|x| x.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        groups.entry((f.size, e)).or_default().push(f.path.clone());
    }
    for ((size, _), files) in groups {
        if files.len() < 2 {
            continue;
        }
        r.duplicate_candidates += 1;
        if with_crc && r.kind == "directory" {
            let mut crc_groups: BTreeMap<u32, Vec<String>> = BTreeMap::new();
            for rel in files {
                let p = Path::new(&r.input).join(&rel);
                if let Ok(crc) = crc32_file(&p) {
                    crc_groups.entry(crc).or_default().push(rel)
                }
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

    #[test]
    fn vcb_studio_file_names_follow_original_rules() {
        assert!(naming_looks_valid(
            "[VCB-Studio] Saki/[VCB-Studio] Saki [01][Hi10p_1080p][x264_flac].mkv"
        ));
        assert!(!naming_looks_valid(
            "[U2-Rip] Saki/[U2-Rip] Saki [01][Hi10p_720p][x264_flac].mkv"
        ));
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
        validate_tree_directories(&mut report, "[VCB-Studio] Collection");
        assert_eq!(
            report
                .issues
                .iter()
                .filter(|issue| issue.code == "invalid-season-name")
                .count(),
            1
        );
    }
}
