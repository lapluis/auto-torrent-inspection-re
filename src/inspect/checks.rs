//! Torrent, naming, directory structure, file header signature, font, ASS, and image checks.
use super::ext;
use crate::{
    config::RuleSet,
    font,
    model::{AssSummary, FileEntry, Issue, Report, Severity},
};
use std::{
    collections::BTreeSet,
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
    if !t.announce.is_empty() && !rules.config.torrent.trackers.contains(&t.announce) {
        pending.push(Issue::new(
            Severity::Error,
            "torrent-announce-extra",
            r.input.clone(),
            "announce 含有制种模板以外的 Tracker 地址",
        ));
    } else if !t.announce_matches_first_tracker {
        pending.push(Issue::new(
            Severity::Warning,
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
        let mut actual = t.trackers.iter().flatten().collect::<Vec<_>>();
        let mut configured = expected.iter().flatten().collect::<Vec<_>>();
        actual.sort_unstable();
        configured.sort_unstable();
        if actual == configured {
            r.issues.push(Issue::new(
                Severity::Warning,
                "tracker-order",
                r.input.clone(),
                "Tracker 地址齐全，顺序或分层与制种模板不同，请复核",
            ));
        } else {
            r.issues.push(Issue::new(
                Severity::Error,
                "tracker-list",
                r.input.clone(),
                "Tracker 地址存在缺项、多项或重复项",
            ));
        }
    }
}

fn unexpected_char(s: &str) -> bool {
    s.chars().any(|c| {
        c.is_control()
            || matches!(c,
        '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{3099}' | '\u{309a}' |
        '\u{200b}'..='\u{200f}'|'\u{feff}'|'\u{0300}'..='\u{036f}')
    })
}

use crate::naming::{in_area, validate_tree as validate_tree_directories};

pub(super) fn naming_looks_valid(rel: &str, rules: &RuleSet) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if name == "readme about WebP.txt" && !in_area(rel, "CDs") {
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
    root_name: &str,
    rel: &str,
    size: u64,
    issues: &mut Vec<Issue>,
    rules: &RuleSet,
) {
    // The ATI guide measures from a drive root even for a torrent, not from
    // the user's arbitrary download directory. Windows counts UTF-16 units.
    let length = 3
        + rel.encode_utf16().count()
        + if root_name.is_empty() {
            0
        } else {
            root_name.encode_utf16().count() + 1
        };
    if length > rules.config.limits.max_path_chars {
        issues.push(Issue::new(
            Severity::Error,
            "path-too-long",
            rel,
            format!(
                "从盘根计算的路径长 {length} 个 UTF-16 单元，超过限制 {}",
                rules.config.limits.max_path_chars
            ),
        ));
    }
    if unexpected_char(rel) {
        issues.push(Issue::new(
            Severity::Error,
            "unexpected-character",
            rel,
            "路径含组合字符、零宽字符或 Windows 不支持的字符",
        ));
    }
    if size == 0 {
        issues.push(Issue::new(Severity::Error, "empty-file", rel, "空文件"));
    }
    let has_specific_rule = crate::layout::forbidden_cd_file(rel, rules)
        || (in_area(rel, "CDs") && rel.to_ascii_lowercase().ends_with(".txt"))
        || (in_area(rel, "Scans") && rel.to_ascii_lowercase().ends_with(".jpeg"));
    if !has_specific_rule && !naming_looks_valid(rel, rules) {
        issues.push(Issue::new(
            Severity::Warning,
            "invalid-name",
            rel,
            "文件名不符合 VCB-S/原版 ATI 目录规则",
        ));
    }
}

pub(super) fn validate_paths(r: &mut Report, root: &str, rules: &RuleSet) {
    if unexpected_char(root) {
        r.issues.push(Issue::new(
            Severity::Error,
            "unexpected-character",
            root,
            "项目目录名含组合字符、零宽字符或 Windows 不支持的字符",
        ));
    }
    for f in &r.files {
        base_file_checks(root, &f.path, f.size, &mut r.issues, rules);
    }
    if !root.is_empty() {
        validate_tree_directories(r, root, rules);
    }
}

fn signatures(e: &str) -> Option<&'static [(&'static [u8], u64)]> {
    match e {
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
    match font::inspect_with_limit(path, limit, &summary.glyphs) {
        Ok(package) => {
            summary.packaged_fonts.extend(package.names);
            summary.font_files.extend(package.members);
            if package.stored {
                issues.push(Issue::new(
                    Severity::Warning,
                    "font-compression",
                    rel,
                    "字体包使用了仅存储模式，规范要求至少使用标准压缩",
                ));
            }
            if !package.extra_files.is_empty() {
                issues.push(Issue::new(
                    Severity::Warning,
                    "font-package-extra",
                    rel,
                    format!(
                        "字体包含 {} 项非字体文件，例如 {}",
                        package.extra_files.len(),
                        package.extra_files[0]
                    ),
                ));
            }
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
    let extension = ext(p);
    match check_signature(p) {
        Ok(true) => {}
        Ok(false) => {
            issues.push(Issue::new(
                Severity::Error,
                "invalid-signature",
                rel,
                "实际图片格式与扩展名不一致",
            ));
            return;
        }
        Err(e) => {
            issues.push(Issue::new(Severity::Error, "file-read", rel, e));
            return;
        }
    }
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
            if crate::layout::is_cover(rel) && matches!(extension.as_str(), "jpg" | "jpeg") {
                super::covers::external(p, rel, size.width, size.height, issues, rules);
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
        let message = format!("本季度未使用的 Style {style}");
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
        check_font_members(r, &used);
        let unmatched = used.difference(&packaged).cloned().collect::<Vec<_>>();
        if r.issues
            .iter()
            .any(|issue| issue.code == "font-package-read")
        {
            r.ass.unverified_fonts = unmatched;
            return;
        }
        r.ass.missing_fonts = unmatched;
        if packaged.is_empty() {
            return;
        } // An empty or absent package has its own finding.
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

fn check_font_members(r: &mut Report, used: &BTreeSet<String>) {
    let incomplete = r.issues.iter().any(|i| {
        matches!(
            i.code,
            "font-package-read" | "ass-read" | "ass-invalid" | "ass-style"
        )
    });
    let mut seen = std::collections::BTreeMap::new();
    let mut missing = r.ass.glyphs.clone();
    for file in &r.ass.font_files {
        if let Some(first) = seen.insert(file.hash, &file.name) {
            r.issues.push(Issue::new(
                Severity::Warning,
                "font-duplicate",
                "Fonts",
                format!("字体文件 {} 与 {first} 内容相同", file.name),
            ));
            continue;
        }
        if !incomplete && used.is_disjoint(&file.aliases) {
            r.ass.unused_fonts.push(file.name.clone());
            r.issues.push(Issue::new(
                Severity::Warning,
                "font-unused",
                "Fonts",
                format!("未发现有效字幕文字使用字体文件 {}，请复核", file.name),
            ));
        }
        for (name, glyphs) in &file.covered {
            if let Some(needed) = missing.get_mut(name) {
                needed.retain(|c| !glyphs.contains(c));
            }
        }
    }
    if !incomplete {
        for (name, chars) in missing {
            if !chars.is_empty()
                && r.ass
                    .font_files
                    .iter()
                    .any(|m| m.covered.contains_key(&name))
            {
                let examples = chars
                    .iter()
                    .take(8)
                    .map(|c| format!("U+{:04X}", *c as u32))
                    .collect::<Vec<_>>()
                    .join("、");
                r.issues.push(Issue::new(Severity::Warning,"font-glyph-review","Fonts",
                    format!("字体 {name} 的 Unicode 字符表未覆盖 {} 个所用字符，例如 {examples}，请复核渲染",chars.len())));
            }
        }
    }
}

pub(super) fn merge_subtitles(report: &mut Report, scope: &str, mut part: Report) {
    check_ass_summary(&mut part);
    for mut issue in part.issues {
        if matches!(issue.path.as_str(), "ASS" | "Fonts") && !scope.is_empty() {
            issue.path = scope.into();
        }
        report.issues.push(issue);
    }
    let dest = &mut report.ass;
    let src = part.ass;
    fn merge(dest: &mut Vec<String>, items: Vec<String>) {
        dest.extend(items);
        dest.sort();
        dest.dedup();
    }
    merge(&mut dest.used_fonts, src.used_fonts);
    merge(&mut dest.packaged_fonts, src.packaged_fonts);
    merge(&mut dest.missing_fonts, src.missing_fonts);
    merge(&mut dest.unverified_fonts, src.unverified_fonts);
    merge(&mut dest.unused_fonts, src.unused_fonts);
    merge(&mut dest.style_warnings, src.style_warnings);
    merge(&mut dest.unexpected_tags, src.unexpected_tags);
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
