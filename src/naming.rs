//! Release paths always use '/' separators, including when they came from a torrent.
use crate::{
    config::RuleSet,
    model::{Issue, Report, Severity},
};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

pub(crate) fn split(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

pub(crate) fn in_area(rel: &str, area: &str) -> bool {
    split(rel).0.split('/').any(|s| s == area)
}

pub(crate) fn is_video(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("mkv") || ext.eq_ignore_ascii_case("mp4"))
}

pub(crate) fn is_font_package(rel: &str) -> bool {
    let name = split(rel).1.to_ascii_lowercase();
    !in_area(rel, "Scans")
        && !in_area(rel, "CDs")
        && (name.ends_with("[fonts].7z") || name.ends_with("[fonts].zip"))
}

// An ASS belonging to SPs uses the package at the season root, not the next
// season's package. Keep misplaced packages separate from that root.
pub(crate) fn subtitle_scope(rel: &str) -> &str {
    let parent = split(rel).0;
    if parent == "SPs" {
        ""
    } else {
        parent
            .split_once("/SPs")
            .map_or(parent, |(season, _)| season)
    }
}

#[derive(Debug)]
pub(crate) struct Tags<'a> {
    pub label: Option<&'a str>,
    pub profile: &'a str,
    pub av: Option<&'a str>,
}

// Extract the profile independently of title and codec syntax. A bad suffix
// must not suppress a demonstrable disagreement with the season directory.
pub(crate) fn tags<'a>(name: &'a str, rules: &RuleSet) -> Option<Tags<'a>> {
    let (_, rest) = name.split_once(']')?;
    let mut parts = rest
        .split('[')
        .skip(1)
        .filter_map(|part| part.split_once(']').map(|p| p.0));
    let first = parts.next()?;
    let mut parts = parts.peekable();
    let (label, profile) =
        if rules.is_profile(first) && !parts.peek().is_some_and(|s| rules.is_profile(s)) {
            (None, first)
        } else {
            (Some(first), parts.next()?)
        };
    if !rules.is_profile(profile) {
        return None;
    }
    Some(Tags {
        label,
        profile,
        av: parts.next(),
    })
}

pub(crate) fn profile_matches_encoder(profile: &str, encoder: &str) -> bool {
    let prefix = profile.split('_').next().unwrap_or("");
    match prefix {
        "Hi444pp" => encoder == "x264",
        "Hi10p" => matches!(encoder, "x264" | "svtav1"),
        "Ma10p" => matches!(encoder, "x265" | "svtav1"),
        "Pro10p" => encoder == "svtav1",
        "Ma444-10p" | "Ma444-12p" | "Ma12p" => encoder == "x265",
        _ => true,
    }
}

fn is_extra(label: &str) -> bool {
    static EXTRA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:NC(?:OP|ED|-Avant|-APart|-BPart)|CM|PV|MV|IV|Menu|Preview|Web Preview|TV-SPOT|Character PV|Teaser|Trailer)(?:[0-9 _(-].*)?$"
    ).unwrap()
    });
    EXTRA.is_match(label)
}

fn suspect_extra_name(label: &str) -> bool {
    let stem = label
        .split_once('(')
        .map_or(label, |(part, _)| part.trim_end());
    if (stem.contains('_') && !stem.starts_with("Menu") && !stem.starts_with("NC"))
        || stem
            .strip_prefix("SP")
            .is_some_and(|v| v.bytes().all(|c| c.is_ascii_digit()))
    {
        return true;
    }
    let category = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    if category == stem || category.is_empty() || category.contains('_') {
        return false;
    }
    let spaced = category.trim_end().contains(' ');
    spaced != category.ends_with(' ')
}

pub(crate) fn validate_tree(r: &mut Report, root: &str, rules: &RuleSet) {
    let reserved = |s: &str| {
        rules
            .config
            .naming
            .allowed_subdirectories
            .iter()
            .any(|dir| dir == s)
    };
    let mut folders = BTreeSet::new();
    let mut has_main = false;
    for file in &r.files {
        if let Some((folder, _)) = file.path.split_once('/') {
            folders.insert(folder);
        } else if is_video(&file.path) {
            has_main = true;
        }
    }
    let series = folders.iter().any(|dir| rules.season_name().is_match(dir))
        || (!folders.is_empty()
            && !has_main
            && !rules.season_name().is_match(root)
            && !folders.iter().any(|name| reserved(name)));
    if series && !rules.series_name().is_match(root) {
        r.issues.push(Issue::new(
            Severity::Warning,
            "invalid-series-name",
            root,
            "系列目录名不符合组标和系列名要求",
        ));
    }
    let mut seasons: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    if !series {
        seasons.insert(root, Vec::new());
    }
    let mut bad_dirs = BTreeSet::new();
    let mut mixed_root = false;
    for file in &r.files {
        let rel = file.path.as_str();
        let (season, path) = if series {
            match rel.split_once('/') {
                Some((folder, _)) if reserved(folder) => {
                    mixed_root = true;
                    continue;
                }
                Some(pair) => pair,
                None => {
                    mixed_root = true;
                    continue;
                }
            }
        } else {
            (root, rel)
        };
        let videos = seasons.entry(season).or_default();
        let (parent, name) = split(path);
        let first = parent.split('/').next().unwrap_or_default();
        if !parent.is_empty() && !reserved(first) {
            bad_dirs.insert(if series {
                format!("{season}/{first}")
            } else {
                first.to_owned()
            });
        }
        if is_font_package(rel) && !parent.is_empty() {
            r.issues.push(Issue::new(
                Severity::Warning,
                "file-placement",
                rel,
                "[Fonts] 字体包应放在季度主目录",
            ));
        }
        if !is_video(name) || matches!(first, "CDs" | "Scans") {
            continue;
        }
        if parent.is_empty() {
            videos.push(name);
        }
        let Some(t) = tags(name, rules) else { continue };
        if let Some(enc) = t.av.and_then(|v| v.split('_').next())
            && matches!(enc, "x264" | "x265" | "svtav1")
            && !profile_matches_encoder(t.profile, enc)
        {
            r.issues.push(Issue::new(
                Severity::Error,
                "filename-profile",
                rel,
                format!("画质标记 {} 与编码器 {enc} 不相符", t.profile),
            ));
        }
        if let Some(av) = t.av {
            let mut audio = BTreeSet::new();
            if av.split('_').skip(1).any(|part| {
                let codec = part.trim_start_matches(|c: char| c.is_ascii_digit());
                matches!(codec, "flac" | "aac" | "ac3" | "eac3" | "dts") && !audio.insert(codec)
            }) {
                r.issues.push(Issue::new(
                    Severity::Error,
                    "filename-audio-format",
                    rel,
                    "同格式音轨须合并并以前缀数字表示数量，例如 2aac",
                ));
            }
        }
        let Some(label) = t.label else { continue };
        if parent.is_empty() && is_extra(label) {
            r.issues.push(Issue::new(
                Severity::Warning,
                "file-placement",
                rel,
                "特典视频应放在 SPs 目录",
            ));
        }
        if first == "SPs" && suspect_extra_name(label) {
            r.issues.push(Issue::new(
                Severity::Warning,
                "special-name",
                rel,
                format!("请核对特典标号 [{label}] 的类别、数字间距或下划线"),
            ));
        }
    }
    if mixed_root {
        r.issues.push(Issue::new(
            Severity::Warning,
            "file-placement",
            root,
            "系列主目录应按季度分目录存放文件",
        ));
    }
    for dir in bad_dirs {
        r.issues.push(Issue::new(
            Severity::Warning,
            "invalid-directory-name",
            dir,
            "季度下的子目录名不在允许列表中",
        ));
    }
    for (season, videos) in seasons {
        if !rules.season_name().is_match(season) {
            r.issues.push(Issue::new(
                Severity::Warning,
                "invalid-season-name",
                season,
                "季度目录名应包含组标、片名和画质级别",
            ));
        }
        if videos.is_empty() {
            r.issues.push(Issue::new(
                Severity::Warning,
                "missing-main-video",
                season,
                "季度主目录中未找到正片视频，请确认项目范围",
            ));
            continue;
        }
        let expected = season
            .strip_suffix(']')
            .and_then(|s| s.rsplit_once('['))
            .map(|p| p.1)
            .filter(|s| rules.is_profile(s));
        let mut mismatches = BTreeMap::new();
        let mut unnumbered = 0;
        let mut standard = false;
        for &name in &videos {
            let Some(t) = tags(name, rules) else { continue };
            if t.label.is_none() {
                unnumbered += 1;
            }
            let label = t.label.unwrap_or_default();
            if is_extra(label) {
                continue;
            }
            let extra = ["OAD", "OVA", "TVSP"]
                .iter()
                .any(|part| label.contains(part));
            standard |= !extra;
            if expected.is_some_and(|s| s != t.profile) {
                mismatches
                    .entry((t.profile, extra))
                    .or_insert_with(Vec::new)
                    .push(name);
            }
        }
        if unnumbered > 1 {
            r.issues.push(Issue::new(
                Severity::Warning,
                "episode-numbering",
                season,
                format!("{unnumbered} 个正片文件没有集号，请核对是否为多集项目"),
            ));
        }
        if let Some(declared) = expected {
            for ((actual, extra), names) in mismatches {
                let msg = format!(
                    "项目标题标记为 [{declared}]，但 {} 个正片文件名标记为 [{actual}]，例如 {}",
                    names.len(),
                    names[0]
                );
                if extra && standard {
                    r.issues.push(Issue::new(
                        Severity::Warning,
                        "season-profile-review",
                        season,
                        format!("{msg}。请核对并入特别话的独立规格"),
                    ));
                } else {
                    r.issues.push(Issue::new(
                        Severity::Error,
                        "season-profile-mismatch",
                        season,
                        msg,
                    ));
                }
            }
        }
    }
}

pub(crate) fn check_sidecars(r: &mut Report) {
    let mut videos = BTreeSet::new();
    let mut packages = BTreeSet::new();
    let mut scopes = BTreeSet::new();
    let mut subtitles: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    for f in &r.files {
        if is_video(&f.path) {
            videos.insert(f.path.to_ascii_lowercase());
        }
        if is_font_package(&f.path) {
            packages.insert(split(&f.path).0);
        }
    }
    for f in &r.files {
        if in_area(&f.path, "CDs") {
            continue;
        }
        let Some((base, ext)) = f.path.rsplit_once('.') else {
            continue;
        };
        let paired = |stem: &str| {
            ["mkv", "mp4"]
                .iter()
                .any(|ext| videos.contains(&format!("{stem}.{ext}").to_ascii_lowercase()))
        };
        if ext.eq_ignore_ascii_case("mka") {
            if !videos.contains(&format!("{base}.mkv").to_ascii_lowercase()) {
                r.issues.push(Issue::new(
                    Severity::Error,
                    "mka-without-mkv",
                    &f.path,
                    "外挂 MKA 必须与对应 MKV 同目录、同名（仅扩展名不同）",
                ));
            }
        } else if ext.eq_ignore_ascii_case("ass") {
            scopes.insert(subtitle_scope(&f.path));
            let (stem, unmarked) = if paired(base) {
                (base, true)
            } else if let Some((stem, lang)) = base.rsplit_once('.')
                && !lang.contains('/')
                && paired(stem)
            {
                (stem, false)
            } else {
                r.issues.push(Issue::new(
                    Severity::Error,
                    "ass-without-video",
                    &f.path,
                    "未找到同目录且完整基名匹配的 MKV 或 MP4，请核对集号、画质、音轨及语言后缀",
                ));
                continue;
            };
            let group = subtitles.entry(stem.to_ascii_lowercase()).or_default();
            group.0 += 1;
            group.1 |= unmarked;
        }
    }
    for (stem, (count, unmarked)) in subtitles {
        if count > 1 && unmarked {
            let path = r
                .files
                .iter()
                .find(|file| file.path.eq_ignore_ascii_case(&format!("{stem}.ass")))
                .unwrap();
            r.issues.push(Issue::new(
                Severity::Warning,
                "ass-language",
                &path.path,
                "同一视频有多个外挂字幕，请为每个字幕注明语言",
            ));
        }
    }
    for scope in scopes.difference(&packages) {
        let path = if scope.is_empty() { "Fonts" } else { scope };
        r.issues.push(Issue::new(
            Severity::Error,
            "font-package-missing",
            path,
            "本季含 ASS，但季度主目录缺少 [Fonts] 字体包",
        ));
    }
}
