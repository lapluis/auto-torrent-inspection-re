use crate::naming::{in_area, split};
use crate::{
    config::RuleSet,
    model::{Issue, Report, Severity},
};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::LazyLock,
};

static CD_FORMATS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" \((?<formats>[a-z0-9+\-]+)\)$").unwrap());
static ALBUM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^\[(?<date>[0-9]{6})\] (?<description>[^\[\]]+?)(?: \[(?:16|24|32)bit_(?:48|96|192|384)kHz\])? \([a-z0-9+]+\)$"
).unwrap()
});
static TRACK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([0-9]{2,})\. ([^ ].*)$").unwrap());
static GENERIC_SCAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:scan|img|image|dsc|picture)[ _-]?)?(?<number>[0-9]+)$")
        .expect("static scan regex")
});

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn declared_format(ext: &str) -> Option<&'static str> {
    match ext {
        "flac" => Some("flac"),
        "wv" => Some("wavpack"),
        "m4a" => Some("aac"),
        "mp3" => Some("mp3"),
        "webp" => Some("webp"),
        "jpg" | "jpeg" => Some("jpg"),
        "mkv" => Some("mkv"),
        "mp4" => Some("mp4"),
        _ => None,
    }
}

// Fast checks have only the file list. In deep mode the CUE parser
// provides the actual FILE associations, even for a misnamed sheet.
pub fn check(_root: &Path, report: &mut Report, rules: &RuleSet) {
    let index = DiscIndex::from_names(report);
    check_with_index(report, rules, &index);
}

pub(crate) fn check_with_index(report: &mut Report, rules: &RuleSet, index: &DiscIndex) {
    let paths = report
        .files
        .iter()
        .map(|f| f.path.clone())
        .collect::<Vec<_>>();
    for (path, message) in crate::parity::numbering_gaps(&paths) {
        report.issues.push(Issue::new(
            Severity::Warning,
            "episode-numbering",
            path,
            message,
        ));
    }
    crate::naming::check_sidecars(report);
    check_cd_declared_formats(report);
    check_cover_layout(report, index);
    check_discs(report, index);
    check_scan_names(report);
    check_forbidden_cd_files(report, rules);
}

// Return the *entire* path, including season and optional CD category.
// Even a malformed album name must still participate in checks.
pub(crate) fn album_directory(path: &str) -> Option<&str> {
    let tail = path
        .strip_prefix("CDs/")
        .or_else(|| path.split_once("/CDs/").map(|p| p.1))?;
    let (first, rest) = tail.split_once('/')?;
    let mut end = path.len() - rest.len() - 1;
    if !first.starts_with('[')
        && !CD_FORMATS.is_match(first)
        && let Some((second, _)) = rest.split_once('/')
        && (second.starts_with('[') || CD_FORMATS.is_match(second))
    {
        end += second.len() + 1;
    }
    Some(&path[..end])
}

pub(crate) fn is_cover(path: &str) -> bool {
    in_area(path, "CDs")
        && !in_area(path, "Scans")
        && matches!(extension(path).as_str(), "jpeg" | "jpg" | "png" | "webp")
}

fn is_audio(path: &str) -> bool {
    matches!(extension(path).as_str(), "flac" | "wv" | "mp3" | "m4a")
}

fn spcd(path: &str) -> bool {
    album_directory(path).is_some_and(|album| split(album).1.contains("] SPCD"))
}

fn valid_album(name: &str) -> bool {
    let Some(tokens) = ALBUM.captures(name) else {
        return false;
    };
    let date = &tokens["date"];
    let year = date[..2].parse::<u32>().unwrap();
    let month = date[2..4].parse::<u32>().unwrap();
    let day = date[4..].parse::<u32>().unwrap();
    let max = match month {
        2 if year.is_multiple_of(4) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    let title = &tokens["description"];
    if title.trim() != title
        || title.starts_with('／')
        || title.ends_with('／')
        || title.contains(" ／")
        || title.contains("／ ")
    {
        return false;
    }
    if let Some(rest) = title.strip_prefix("SPCD") {
        if !rest.is_empty() && !rest.starts_with([' ', '／']) {
            return false;
        }
        let vol = rest
            .trim_start()
            .split([' ', '／'])
            .next()
            .unwrap_or_default();
        if vol.starts_with("Vol.") || (vol.len() == 1 && vol.as_bytes()[0].is_ascii_digit()) {
            return false;
        }
    }
    (1..=max).contains(&day)
}

fn format_class(format: &str) -> u8 {
    match format {
        "flac" | "wavpack" | "mp3" | "aac" => 0,
        "webp" | "jpg" => 1,
        "mkv" | "mp4" => 2,
        _ => 3,
    }
}

fn check_cd_declared_formats(report: &mut Report) {
    let mut albums: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for f in &report.files {
        if !in_area(&f.path, "CDs") {
            continue;
        }
        let Some(album) = album_directory(&f.path) else {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-album-name",
                &f.path,
                "CDs 下应先建立带日期和格式的专辑目录",
            ));
            continue;
        };
        let formats = albums.entry(album).or_default();
        if !is_cover(&f.path)
            && let Some(fmt) = declared_format(&extension(&f.path))
        {
            formats.insert(fmt);
        }
    }
    for (album, actual) in albums {
        let name = split(album).1;
        if !valid_album(name) {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-album-name",
                album,
                "请核对专辑目录的有效日期、描述、SPCD 卷号、可选音质标记与格式列表",
            ));
        }
        let Some(c) = CD_FORMATS.captures(name) else {
            continue;
        };
        let declared = c["formats"].split('+').collect::<Vec<_>>();
        let unique = declared.iter().copied().collect::<BTreeSet<_>>();
        let classes = declared.iter().map(|s| format_class(s));
        if unique != actual || unique.len() != declared.len() || !classes.is_sorted() {
            let mut ordered = actual.into_iter().collect::<Vec<_>>();
            ordered.sort_by_key(|s| format_class(s));
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-format-mismatch",
                album,
                format!(
                    "目录声明 [{}]，实际格式 [{}]。应按音频、扫图、视频的顺序标记且不重复",
                    &c["formats"],
                    ordered.join("+")
                ),
            ));
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Role {
    Whole,
    Split,
    Unverified,
}
#[derive(Default)]
pub(crate) struct DiscIndex {
    pub whole: BTreeSet<String>,
    pub uncertain: BTreeSet<String>,
}
impl DiscIndex {
    fn from_names(report: &mut Report) -> Self {
        let mut index = Self::default();
        let mut audio = BTreeMap::<String, Vec<String>>::new();
        for f in &report.files {
            if is_audio(&f.path) {
                audio
                    .entry(f.path.rsplit_once('.').unwrap().0.to_ascii_lowercase())
                    .or_default()
                    .push(f.path.to_ascii_lowercase());
            }
        }
        for f in &report.files {
            if extension(&f.path) != "cue" || !in_area(&f.path, "CDs") {
                continue;
            }
            let parent = split(&f.path).0;
            let key = f.path.rsplit_once('.').unwrap().0.to_ascii_lowercase();
            match audio.get(&key).map(Vec::as_slice) {
                Some([target]) => {
                    index.whole.insert(target.clone());
                }
                Some(_) => {
                    index.uncertain.insert(parent.to_owned());
                    report.issues.push(Issue::new(
                        Severity::Warning,
                        "cd-disc-review",
                        &f.path,
                        "同名音频不止一个，需要读取 CUE 的 FILE 行核对整轨关联",
                    ));
                }
                None => {
                    index.uncertain.insert(parent.to_owned());
                    report.issues.push(Issue::new(
                        Severity::Error,
                        "cue-audio-layout",
                        &f.path,
                        "同目录未找到与 CUE 同名的音频，请核实整轨文件和命名",
                    ));
                }
            }
        }
        index
    }
    fn role(&self, file: &crate::model::FileEntry) -> Role {
        if file.audio.as_ref().is_some_and(|a| a.whole_track)
            || self.whole.contains(&file.path.to_ascii_lowercase())
        {
            Role::Whole
        } else if self.uncertain.contains(split(&file.path).0) {
            Role::Unverified
        } else {
            Role::Split
        }
    }
}

fn check_cover_layout(report: &mut Report, index: &DiscIndex) {
    let mut covers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut discs: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for file in &report.files {
        let path = &file.path;
        if !in_area(path, "CDs") || in_area(path, "Scans") {
            continue;
        }
        let (parent, name) = split(path);
        if is_audio(path) {
            discs.entry(parent).or_default().push(file);
        } else if is_cover(path) {
            covers.entry(parent).or_default().push(name);
        }
    }
    for (&parent, names) in &covers {
        if names.len() > 1 {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-cover-count",
                parent,
                "每张碟最多保留一张外置封面图",
            ));
        }
        if names.iter().any(|&name| name != "Cover.jpg") {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-cover-name",
                parent,
                "外置封面图必须命名为 Cover.jpg，普通扫图应放入 Scans",
            ));
        }
        if !discs.contains_key(parent) && !index.uncertain.contains(parent) {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-split-cover",
                parent,
                "只有整轨碟片目录可放外置封面，普通扫图应放入 Scans",
            ));
        }
    }
    for (parent, files) in discs {
        let has_cover = covers.contains_key(parent);
        let optional = spcd(&files[0].path);
        let mut whole = 0;
        let mut split_count = 0;
        let mut missing = false;
        for file in &files {
            match index.role(file) {
                Role::Whole => whole += 1,
                Role::Split => {
                    split_count += 1;
                    if file.audio.as_ref().is_some_and(|a| !a.has_picture) {
                        missing = true;
                        if !optional {
                            report.issues.push(Issue::new(
                                Severity::Error,
                                "cd-split-cover-embedded",
                                &file.path,
                                "分轨音频必须嵌入一张 JPG 正封面",
                            ));
                        }
                    }
                }
                Role::Unverified => {}
            }
        }
        if split_count > 0 && has_cover {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-split-cover",
                parent,
                "分轨封面须嵌入音频，不能外置",
            ));
        }
        if whole > 0 && !has_cover && !optional {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-cover-missing",
                parent,
                "整轨专辑未找到外置 Cover.jpg",
            ));
        }
        if optional && (missing || whole > 0 && !has_cover) {
            report.issues.push(Issue::new(
                Severity::Warning,
                "cd-cover-unverified",
                parent,
                "特典 CD 缺少封面，若找不到合适封面可按例外保留",
            ));
        }
        if split_count > 0 && whole > 0 {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-disc-layout",
                parent,
                "分轨碟与整轨碟需要分别放入各自子目录",
            ));
        }
    }
}

fn check_discs(report: &mut Report, index: &DiscIndex) {
    let mut discs: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut numbers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut whole = BTreeMap::<&str, BTreeSet<String>>::new();
    for f in &report.files {
        let Some(album) = album_directory(&f.path) else {
            continue;
        };
        if !is_audio(&f.path) {
            continue;
        }
        let (parent, name) = split(&f.path);
        if in_area(&f.path, "Scans") || parent[album.len()..].matches('/').count() > 1 {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-disc-layout",
                &f.path,
                "音频应直接放在专辑目录或碟片子目录中",
            ));
        }
        discs.entry(album).or_default().insert(parent);
        match index.role(f) {
            Role::Whole => {
                whole
                    .entry(parent)
                    .or_default()
                    .insert(name.rsplit_once('.').unwrap().0.to_ascii_lowercase());
                continue;
            }
            Role::Unverified => continue,
            Role::Split => {}
        }
        let stem = name.rsplit_once('.').unwrap().0;
        if let Some(t) = TRACK.captures(stem) {
            numbers
                .entry(parent)
                .or_default()
                .push(t[1].parse().unwrap_or(usize::MAX));
        } else {
            report.issues.push(Issue::new(
                Severity::Warning,
                "cd-track-name",
                &f.path,
                "分轨文件应按「01. 曲名」命名，请核对曲号和标题",
            ));
        }
    }
    for (disc, mut seq) in numbers {
        seq.sort_unstable();
        if !seq.iter().copied().eq(1..=seq.len()) {
            report.issues.push(Issue::new(
                Severity::Warning,
                "cd-track-number",
                disc,
                "分轨曲号未从 01 连续排列，请检查缺号、重复或官方特殊编号",
            ));
        }
    }
    for (album, folders) in &discs {
        if folders.len() > 1 && folders.contains(album) {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-disc-layout",
                *album,
                "多碟专辑的音频混放在专辑根目录和碟片子目录",
            ));
        }
    }
    for f in &report.files {
        let Some(album) = album_directory(&f.path) else {
            continue;
        };
        if extension(&f.path) != "log" {
            continue;
        }
        let (parent, name) = split(&f.path);
        let folders = discs.get(album);
        let stem = name.rsplit_once('.').unwrap().0.to_ascii_lowercase();
        let misplaced = folders.is_none_or(|folders| !folders.contains(parent));
        let wrong_name = if let Some(images) = whole.get(parent) {
            !images.contains(&stem)
        } else {
            !index.uncertain.contains(parent)
                && folders.is_some_and(|dirs| dirs.len() > 1)
                && parent != album
                && !stem.eq_ignore_ascii_case(split(parent).1)
        };
        if misplaced || wrong_name {
            report.issues.push(Issue::new(
                Severity::Warning,
                "cd-log-layout",
                &f.path,
                "LOG 应与对应碟片同目录，多碟分轨按碟目录命名，整轨按音频基名命名",
            ));
        }
    }
}

fn check_scan_names(report: &mut Report) {
    let mut directories: BTreeMap<&str, Vec<(usize, usize, bool)>> = BTreeMap::new();
    let mut loose = BTreeSet::new();
    let mut volumes: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for file in &report.files {
        let rel = &file.path;
        if !in_area(rel, "Scans") {
            continue;
        }
        let ext = extension(rel);
        if ext == "jpeg" {
            report.issues.push(Issue::new(
                Severity::Error,
                "scan-jpeg-extension",
                rel,
                "JPG 格式扫图的扩展名必须改为 .jpg",
            ));
        }
        if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
            continue;
        }
        let (dir, name) = split(rel);
        if let Some((prefix, inside)) = rel.split_once("Scans/") {
            let root = &rel[..prefix.len() + 5];
            if let Some((volume, _)) = inside.split_once('/') {
                if volume.starts_with("Vol.") || volume.starts_with("Disc ") {
                    volumes.entry(root).or_default().insert(volume);
                }
            } else {
                loose.insert(root);
            }
        }
        let stem = name.rsplit_once('.').unwrap().0.to_ascii_lowercase();
        if let Some(capture) = GENERIC_SCAN.captures(&stem) {
            let digits = &capture["number"];
            directories.entry(dir).or_default().push((
                digits.parse().unwrap_or(usize::MAX),
                digits.len(),
                stem != digits,
            ));
        }
    }
    for dir in loose {
        if volumes.get(dir).is_some_and(|children| children.len() > 1) {
            report.issues.push(Issue::new(
                Severity::Warning,
                "scan-layout",
                dir,
                "多卷扫图与未分卷图片混放，请确认散图归属",
            ));
        }
    }
    for (directory, mut files) in directories {
        files.sort_unstable();
        let count = files.len();
        let start = files[0].0;
        let width = count.saturating_sub(1).to_string().len().max(2);
        let mut reasons = Vec::new();
        if files.iter().any(|v| v.2) {
            reasons.push("扫描仪模板名应重新编号".into());
        }
        if start > 1 {
            reasons.push(format!("编号从 {start} 开始"));
        }
        if let Some(pair) = files
            .windows(2)
            .find(|w| w[0].0.checked_add(1) != Some(w[1].0))
        {
            let (a, b) = (pair[0].0, pair[1].0);
            reasons.push(if a == b {
                format!("编号 {a:0width$} 重复")
            } else {
                format!("编号 {a:0width$} 与 {b:0width$} 之间存在缺号")
            });
        }
        // Both 00..99 and 01..100 occur in hundred-page volumes.
        let width_ok = |w: usize| {
            files
                .iter()
                .all(|&(number, len, _)| len == w.max(number.to_string().len()))
        };
        if !(width_ok(width)
            || (start == 1 && count.to_string().len() > width && width_ok(width + 1)))
        {
            reasons.push(format!("请按 {width} 位宽度统一编号"));
        }
        if !reasons.is_empty() {
            report.issues.push(Issue::new(
                Severity::Warning,
                "scan-numbering",
                directory,
                reasons.join("，"),
            ));
        }
    }
}

pub(crate) fn forbidden_cd_file(path: &str, rules: &RuleSet) -> bool {
    if !in_area(path, "CDs") {
        return false;
    }
    let ext = extension(path);
    (ext == "txt" && !split(path).1.to_ascii_uppercase().contains("TSDM"))
        || rules
            .config
            .album
            .forbidden_extensions
            .iter()
            .any(|f| f.eq_ignore_ascii_case(&ext))
}

fn check_forbidden_cd_files(report: &mut Report, rules: &RuleSet) {
    for file in &report.files {
        if forbidden_cd_file(&file.path, rules) {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-forbidden-file",
                &file.path,
                "专辑禁止携带校验信息、歌词、专辑信息文本、播放列表或抓碟软件杂项",
            ));
        } else if in_area(&file.path, "CDs") && extension(&file.path) == "txt" {
            report.issues.push(Issue::new(
                Severity::Warning,
                "cd-repost-review",
                &file.path,
                "新作不允许携带转载声明，仅 RS 项目可保留原有的 TSDM 声明，请确认项目类型",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AudioInfo, FileEntry};

    fn file(path: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            ..Default::default()
        }
    }

    #[test]
    fn cd_directory_formats_must_match_contents() {
        let mut report = Report {
            files: vec![file("CDs/[240101] OST (flac+webp)/disc.flac")],
            ..Default::default()
        };
        check_cd_declared_formats(&mut report);
        assert_eq!(report.issues[0].code, "cd-format-mismatch");
    }

    #[test]
    fn cover_does_not_count_as_declared_jpg() {
        let mut report = Report {
            files: vec![
                file("CDs/[240101] OST (flac)/disc.flac"),
                file("CDs/[240101] OST (flac)/Cover.jpg"),
            ],
            ..Default::default()
        };
        check_cd_declared_formats(&mut report);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn generic_scan_numbers_must_be_continuous_and_padded() {
        let mut report = Report {
            files: vec![file("Scans/Vol.1/IMG_1.jpg"), file("Scans/Vol.1/IMG_3.jpg")],
            ..Default::default()
        };
        check_scan_names(&mut report);
        assert_eq!(report.issues[0].code, "scan-numbering");
    }

    #[test]
    fn mka_inherits_the_name_of_its_paired_mkv() {
        let base = "[VCB-Studio] Saki [01][Hi10p_1080p][x264_flac]";
        let mut report = Report {
            files: vec![file(&format!("{base}.mkv")), file(&format!("{base}.mka"))],
            ..Default::default()
        };
        crate::naming::check_sidecars(&mut report);
        assert!(report.issues.is_empty());

        report.files.remove(0);
        crate::naming::check_sidecars(&mut report);
        assert_eq!(report.issues[0].code, "mka-without-mkv");
    }

    #[test]
    fn multiple_whole_disc_images_do_not_look_like_split_tracks() {
        let mut report = Report {
            files: vec![
                file("CDs/Album (flac)/Disc 1.flac"),
                file("CDs/Album (flac)/Disc 1.cue"),
                file("CDs/Album (flac)/Disc 2.flac"),
                file("CDs/Album (flac)/Disc 2.cue"),
                file("CDs/Album (flac)/Cover.jpg"),
            ],
            ..Default::default()
        };
        let index = DiscIndex::from_names(&mut report);
        check_cover_layout(&mut report, &index);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn flac_without_cue_is_checked_as_split_audio() {
        let mut split = file("CDs/Album (flac)/01. Track.flac");
        split.audio = Some(AudioInfo {
            has_picture: false,
            ..Default::default()
        });
        let mut report = Report {
            files: vec![split, file("CDs/Album (flac)/Cover.jpg")],
            ..Default::default()
        };
        let index = DiscIndex::from_names(&mut report);
        check_cover_layout(&mut report, &index);
        let codes = report
            .issues
            .iter()
            .map(|issue| issue.code)
            .collect::<BTreeSet<_>>();
        assert!(codes.contains("cd-split-cover"));
        assert!(codes.contains("cd-split-cover-embedded"));
    }
}
