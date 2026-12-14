mod audio;
mod checks;
mod duplicates;

use crate::{
    ass,
    config::RuleSet,
    encoding::text_encoding_info,
    model::{AssSummary, FileEntry, Issue, Report, Severity},
    torrent,
};
use audio::{check_cue, check_flac, check_log};
use checks::{
    base_file_checks, check_ass_summary, check_font_package, check_image, check_signature,
    check_torrent_rules, check_trackers, validate_directory_names, validate_tree_directories,
    validate_virtual,
};
use duplicates::duplicates_by_size;
use std::{
    fmt, fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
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

fn ext(path: &Path) -> String {
    path.extension()
        .map(|x| x.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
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
                entry.details.push(text_encoding_info(&bytes));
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
            check_font_package(
                p,
                rel,
                ass_summary,
                issues,
                rules.config.limits.max_font_mib * 1024 * 1024,
            )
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

pub fn compare_torrents(old: &Path, new: &Path) -> Result<String, String> {
    use std::fmt::Write;
    let diff = crate::torrent_diff::compare(old, new)?;
    let mut out = format!(
        "旧种子 {} → 新种子 {}\n{}\n",
        old.display(),
        new.display(),
        diff.summary()
    );
    if diff.rows.is_empty() {
        out.push_str("两个种子没有差异\n");
    }
    for row in diff.rows {
        writeln!(out, "{}", row.text()).unwrap();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::audio::{flac_tag_keys, has_cue_for_audio, parse_cue_index};
    use super::checks::naming_looks_valid;
    use super::*;
    use crate::model::TorrentMeta;
    use std::collections::BTreeSet;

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
    fn season_profile_groups_video_mismatches_and_ignores_extras() {
        let root = "[VCB-Studio] Show [Ma10p_1080p]";
        let mut report = Report::default();
        for name in [
            "[VCB-Studio] Show [01][Ma444-10p_1080p][x265_flac_aac].mkv",
            "[VCB-Studio] Show [02][Ma444-10p_1080p][x265_flac].mkv",
            "[VCB-Studio] Show [03][Ma10p_1080p][x265_flac].mkv",
            "[VCB-Studio] Show [01][Ma444-10p_1080p][x265_flac_aac].SC.ass",
            "SPs/[VCB-Studio] Show [CM01][720p][x264_aac].mp4",
            "CDs/[VCB-Studio] Show [MV][720p][x264_aac].mkv",
        ] {
            report.files.push(FileEntry {
                path: name.into(),
                ..Default::default()
            });
        }
        validate_tree_directories(&mut report, root, &RuleSet::bundled().unwrap());
        assert_eq!(report.issues.len(), 1);
        let issue = &report.issues[0];
        assert_eq!(issue.code, "season-profile-mismatch");
        assert_eq!(issue.path, root);
        assert!(issue.message.contains("2 个正片"));
        assert!(issue.message.contains("[Ma444-10p_1080p]"));
    }

    #[test]
    fn season_profile_checks_series_separately_and_can_be_disabled() {
        let mut report = Report::default();
        for name in [
            "[VCB-Studio] First [1080p]/[VCB-Studio] First [1080p][x264_aac].mp4",
            "[VCB-Studio] Second [720p]/[VCB-Studio] Second [1080p][x264_aac].mp4",
            "[VCB-Studio] Second [720p]/SPs/[VCB-Studio] Second [PV][1080p][x264_aac].mp4",
        ] {
            report.files.push(FileEntry {
                path: name.into(),
                ..Default::default()
            });
        }
        let rules = RuleSet::from_toml("[rules.season-profile-mismatch]\nenabled = false").unwrap();
        validate_tree_directories(&mut report, "[VCB-Studio] Series", &rules);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].path, "[VCB-Studio] Second [720p]");
        assert!(report.issues[0].message.contains("1 个正片"));
        rules.apply(&mut report);
        assert!(report.issues.is_empty());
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
