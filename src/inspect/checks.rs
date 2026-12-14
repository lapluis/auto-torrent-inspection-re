//! Torrent, naming, directory structure, file header signature, font, ASS, and image checks.
use super::ext;
use crate::{
    config::RuleSet,
    font,
    model::{AssSummary, FileEntry, Issue, Report, Severity},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub(super) fn check_torrent_rules(r: &mut Report, path: &Path, rules: &RuleSet) {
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

pub(super) fn check_trackers(r: &mut Report, rules: &RuleSet) {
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

fn unexpected_char(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            '\u{3099}' | '\u{309a}' | '\u{200b}' | '\u{0300}'..='\u{036f}'
        )
    })
}

fn in_area(rel: &str, name: &str) -> bool {
    rel == name || rel.starts_with(&format!("{name}/")) || rel.contains(&format!("/{name}/"))
}

pub(super) fn naming_looks_valid(rel: &str, rules: &RuleSet) -> bool {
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

pub(super) fn base_file_checks(
    _p: &Path,
    rel: &str,
    size: u64,
    issues: &mut Vec<Issue>,
    rules: &RuleSet,
) {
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

pub(super) fn validate_virtual(r: &mut Report, rules: &RuleSet) {
    let items = r.files.clone();
    for f in items {
        base_file_checks(Path::new(&f.path), &f.path, f.size, &mut r.issues, rules)
    }
}

pub(super) fn validate_tree_directories(r: &mut Report, root_name: &str, rules: &RuleSet) {
    let is_series = r.files.iter().all(|file| file.path.contains('/'));
    if is_series && !rules.series_name().is_match(root_name) {
        r.issues.push(Issue::new(
            Severity::Warning,
            "invalid-series-name",
            root_name,
            "系列目录名不符合原版 ATI 规则",
        ));
    }

    check_season_profiles(r, root_name, is_series, rules);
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

// Compare only direct children of each season. Extras and album videos have
// independent profiles, and sidecars repeat the video name.
fn check_season_profiles(r: &mut Report, root: &str, is_series: bool, rules: &RuleSet) {
    let mut mismatches = BTreeMap::new();
    for file in &r.files {
        let (season, name) = match (is_series, file.path.split_once('/')) {
            (false, None) => (root, file.path.as_str()),
            (true, Some((season, name))) if !name.contains('/') => (season, name),
            _ => continue,
        };
        if !name.ends_with(".mkv") && !name.ends_with(".mp4") {
            continue;
        }
        let Some(declared) = rules
            .season_name()
            .captures(season)
            .and_then(|c| c.name("ati_profile"))
        else {
            continue;
        };
        let Some(actual) = rules
            .normal_file_name()
            .captures(name)
            .and_then(|c| c.name("ati_profile"))
        else {
            continue;
        };
        if declared.as_str() != actual.as_str() {
            let key = (season, declared.as_str(), actual.as_str());
            let (count, _) = mismatches.entry(key).or_insert((0usize, name));
            *count += 1;
        }
    }
    for ((season, declared, actual), (count, example)) in mismatches {
        r.issues.push(Issue::new(
            Severity::Error, "season-profile-mismatch", season,
            format!("项目标题标记为 [{declared}]，但 {count} 个正片文件名标记为 [{actual}]，例如 {example}"),
        ));
    }
}

pub(super) fn validate_directory_names(root: &Path, r: &mut Report, rules: &RuleSet) {
    let root_name = root
        .file_name()
        .map(|x| x.to_string_lossy())
        .unwrap_or_default();
    validate_tree_directories(r, &root_name, rules);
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

pub(super) fn check_signature(p: &Path) -> Result<bool, String> {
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

pub(super) fn check_font_package(
    path: &Path,
    rel: &str,
    summary: &mut AssSummary,
    issues: &mut Vec<Issue>,
    limit: u64,
) {
    match font::inspect_with_limit(path, limit) {
        Ok(package) => {
            summary.packaged_fonts.extend(package.names);
            if !package.errors.is_empty() {
                issues.push(Issue::new(
                    Severity::Error,
                    "font-package-read",
                    rel,
                    package.errors.join("；"),
                ));
            } else if package.files == 0 {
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

pub(super) fn check_image(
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

pub(super) fn check_ass_summary(r: &mut Report) {
    for style in r.ass.defined_styles.difference(&r.ass.used_styles) {
        if style.eq_ignore_ascii_case("Default") {
            continue;
        }
        let message = format!("全项目未使用的Style: {style}");
        r.ass.style_warnings.push(message.clone());
        r.issues.push(Issue::new(
            Severity::Info,
            "ass-unused-style",
            "ASS",
            message,
        ));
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
        let unmatched = used.difference(&packaged).cloned().collect::<Vec<_>>();
        if r.issues
            .iter()
            .any(|issue| issue.code == "font-package-read")
        {
            r.ass.unverified_fonts = unmatched;
            return;
        }
        r.ass.missing_fonts = unmatched;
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

#[cfg(test)]
mod summary_tests {
    use super::*;
    #[test]
    fn incomplete_package_does_not_prove_fonts_missing() {
        let mut report = Report::default();
        report.ass.used_fonts = vec!["A".into(), "B".into()];
        report.ass.packaged_fonts = vec!["a".into()];
        report.issues.push(Issue::new(
            Severity::Error,
            "font-package-read",
            "Fonts.7z",
            "bad",
        ));
        check_ass_summary(&mut report);
        assert_eq!(report.ass.unverified_fonts, ["b"]);
        assert!(report.ass.missing_fonts.is_empty());
        assert_eq!(report.issues.len(), 1);
    }

    #[test]
    fn project_unused_styles_ignore_default_and_shared_styles() {
        let mut report = Report::default();
        report.ass.defined_styles = ["Default", "OP", "Other"].map(String::from).into();
        report.ass.used_styles.insert("OP".into());
        check_ass_summary(&mut report);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].severity, Severity::Info);
        assert!(report.issues[0].message.contains("Other"));
    }
}
