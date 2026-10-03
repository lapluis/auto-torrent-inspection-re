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

static CD_FORMATS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r" \((?<formats>[a-z0-9+\-]+)\)$").expect("static CD format regex")
});
static GENERIC_SCAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:scan|img|image|dsc|picture)[ _-]?(?<number>[0-9]+)$")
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

pub fn check(_root: &Path, report: &mut Report, rules: &RuleSet) {
    let paths = report
        .files
        .iter()
        .map(|file| file.path.clone())
        .collect::<Vec<_>>();
    for (path, message) in crate::parity::numbering_gaps(&paths) {
        report.issues.push(Issue::new(
            Severity::Warning,
            "episode-numbering",
            path,
            message,
        ));
    }
    check_mka_pairs(report);
    check_cd_declared_formats(report);
    check_cover_layout(report);
    check_scan_names(report);
    check_forbidden_cd_files(report, rules);
}

fn check_mka_pairs(report: &mut Report) {
    let paths = report
        .files
        .iter()
        .map(|file| file.path.to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    for file in &report.files {
        if extension(&file.path) != "mka" || file.path.split('/').any(|part| part == "CDs") {
            continue;
        }
        let mut mkv = Path::new(&file.path).to_path_buf();
        mkv.set_extension("mkv");
        let mkv = mkv
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        if !paths.contains(&mkv) {
            report.issues.push(Issue::new(
                Severity::Error,
                "mka-without-mkv",
                &file.path,
                "外挂 MKA 必须与对应 MKV 同目录、同名（仅扩展名不同）",
            ));
        }
    }
}

fn album_directory(path: &str) -> Option<String> {
    let parts = path.split('/').collect::<Vec<_>>();
    let cds = parts.iter().position(|part| *part == "CDs")?;
    parts
        .get(cds + 1..parts.len().saturating_sub(1))?
        .iter()
        .find(|part| CD_FORMATS.is_match(part))
        .map(|value| (*value).to_string())
}

fn check_cd_declared_formats(report: &mut Report) {
    let mut albums: BTreeMap<String, Vec<&crate::model::FileEntry>> = BTreeMap::new();
    for file in &report.files {
        if let Some(album) = album_directory(&file.path) {
            albums.entry(album).or_default().push(file);
        }
    }
    for (album, files) in albums {
        let Some(captures) = CD_FORMATS.captures(&album) else {
            continue;
        };
        let declared = captures["formats"].split('+').collect::<Vec<_>>();
        let mut actual = files
            .iter()
            .filter(|file| !file.path.ends_with("/Cover.jpg"))
            .filter_map(|file| declared_format(&extension(&file.path)))
            .collect::<Vec<_>>();
        actual.sort_unstable();
        actual.dedup();
        let mut expected = declared;
        expected.sort_unstable();
        expected.dedup();
        if actual != expected {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-format-mismatch",
                album.clone(),
                format!(
                    "目录声明格式 [{}]，实际核心文件格式 [{}]",
                    expected.join("+"),
                    actual.join("+")
                ),
            ));
        }
    }
}

fn check_cover_layout(report: &mut Report) {
    let mut covers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let paths = report
        .files
        .iter()
        .map(|file| file.path.to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    let mut split_audio: BTreeMap<String, Vec<&crate::model::FileEntry>> = BTreeMap::new();
    for file in &report.files {
        if !file.path.split('/').any(|part| part == "CDs") {
            continue;
        }
        let parent = Path::new(&file.path)
            .parent()
            .map(|value| value.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let name = Path::new(&file.path)
            .file_name()
            .map(|value| value.to_string_lossy())
            .unwrap_or_default();
        let ext = extension(&file.path);
        if matches!(ext.as_str(), "flac" | "wv" | "m4a" | "mp3") {
            let mut cue = Path::new(&file.path).to_path_buf();
            cue.set_extension("cue");
            let cue = cue
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase();
            let whole_track = file
                .audio
                .as_ref()
                .map(|audio| audio.whole_track)
                .unwrap_or_else(|| paths.contains(&cue));
            if !whole_track {
                split_audio.entry(parent.clone()).or_default().push(file);
            }
        }
        if ext == "jpg" && name.to_ascii_lowercase().contains("cover") {
            covers
                .entry(parent.clone())
                .or_default()
                .push(name.into_owned());
        }
    }
    for (parent, names) in covers {
        if names.len() > 1 {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-cover-count",
                &parent,
                "每张碟最多保留一个外置封面图",
            ));
        }
        if names.iter().any(|name| name != "Cover.jpg") {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-cover-name",
                &parent,
                "外置封面图必须命名为 Cover.jpg",
            ));
        }
        if split_audio
            .get(&parent)
            .is_some_and(|files| !files.is_empty())
        {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-split-cover",
                &parent,
                "未配对同名 CUE 的音频按分轨处理，封面必须嵌入音频而不能外置",
            ));
        }
    }
    for files in split_audio.values() {
        for file in files {
            if extension(&file.path) == "flac"
                && file.audio.as_ref().is_some_and(|audio| !audio.has_picture)
            {
                report.issues.push(Issue::new(
                    Severity::Error,
                    "cd-split-cover-embedded",
                    &file.path,
                    "未配对同名 CUE 的 FLAC 按分轨处理，必须嵌入封面",
                ));
            }
        }
    }
}

fn check_scan_names(report: &mut Report) {
    let mut directories: BTreeMap<String, Vec<(usize, usize, String)>> = BTreeMap::new();
    for file in &report.files {
        if !file.path.split('/').any(|part| part == "Scans") {
            continue;
        }
        if extension(&file.path) == "jpeg" {
            report.issues.push(Issue::new(
                Severity::Error,
                "scan-jpeg-extension",
                &file.path,
                "JPG 格式扫图的扩展名必须改为 .jpg",
            ));
        }
        let path = Path::new(&file.path);
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        let normalized = stem.to_ascii_lowercase();
        let Some(capture) = GENERIC_SCAN.captures(&normalized) else {
            continue;
        };
        let digits = &capture["number"];
        let number = digits.parse::<usize>().unwrap_or(0);
        let parent = path
            .parent()
            .map(|value| value.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        directories
            .entry(parent)
            .or_default()
            .push((number, digits.len(), file.path.clone()));
    }
    for (directory, mut files) in directories {
        files.sort_by_key(|item| item.0);
        let expected_width = if files.len() <= 100 {
            2
        } else {
            files.len().to_string().len()
        };
        let numbers = files.iter().map(|item| item.0).collect::<Vec<_>>();
        let start = numbers.first().copied().unwrap_or(0);
        let continuous = numbers
            .iter()
            .copied()
            .eq(start..start.saturating_add(numbers.len()));
        if start > 1 || !continuous || files.iter().any(|item| item.1 != expected_width) {
            report.issues.push(Issue::new(
                Severity::Warning,
                "scan-numbering",
                directory,
                format!("无意义扫图名应从头连续使用 {expected_width} 位数字重新编号"),
            ));
        }
    }
}

fn check_forbidden_cd_files(report: &mut Report, rules: &RuleSet) {
    for file in &report.files {
        if !file.path.split('/').any(|part| part == "CDs") {
            continue;
        }
        let ext = extension(&file.path);
        if rules
            .config
            .album
            .forbidden_extensions
            .iter()
            .any(|forbidden| forbidden.eq_ignore_ascii_case(&ext))
        {
            report.issues.push(Issue::new(
                Severity::Error,
                "cd-forbidden-file",
                &file.path,
                "专辑禁止携带校验信息、播放列表或抓碟软件杂项",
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
        check_mka_pairs(&mut report);
        assert!(report.issues.is_empty());

        report.files.remove(0);
        check_mka_pairs(&mut report);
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
        check_cover_layout(&mut report);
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
        check_cover_layout(&mut report);
        let codes = report
            .issues
            .iter()
            .map(|issue| issue.code)
            .collect::<BTreeSet<_>>();
        assert!(codes.contains("cd-split-cover"));
        assert!(codes.contains("cd-split-cover-embedded"));
    }
}
