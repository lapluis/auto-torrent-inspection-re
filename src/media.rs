use crate::{
    config::RuleSet,
    model::{Issue, Severity},
};
use matroska::{Language, Matroska, Settings};
use regex::Regex;
use std::{collections::BTreeSet, fs::File, path::Path, sync::LazyLock, time::Duration};

#[derive(Clone, Debug, Eq, PartialEq)]
enum TrackKind {
    Video,
    Audio,
    Subtitle,
    Other,
}

#[derive(Clone, Debug)]
struct TrackFact {
    kind: TrackKind,
    codec: String,
    language: Option<String>,
    default: bool,
    interlaced: Option<bool>,
    dimensions: Option<(u64, u64)>,
    audio: Option<(u64, u64, Option<u64>)>,
}

#[derive(Clone, Debug)]
struct ChapterFact {
    start: Duration,
    displays: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default)]
struct MediaFacts {
    tracks: Vec<TrackFact>,
    chapters: Vec<ChapterFact>,
}

fn language(value: &Language) -> String {
    match value {
        Language::ISO639(value) | Language::IETF(value) => value.to_ascii_lowercase(),
    }
}

fn facts(media: &Matroska) -> MediaFacts {
    let tracks = media
        .tracks
        .iter()
        .map(|track| {
            let kind = if track.is_video() {
                TrackKind::Video
            } else if track.is_audio() {
                TrackKind::Audio
            } else if track.is_subtitle() {
                TrackKind::Subtitle
            } else {
                TrackKind::Other
            };
            let (interlaced, dimensions, audio) = match &track.settings {
                Settings::Video(video) => (
                    video.interlaced,
                    Some((video.pixel_width, video.pixel_height)),
                    None,
                ),
                Settings::Audio(audio) => (
                    None,
                    None,
                    Some((
                        audio.sample_rate.round() as u64,
                        audio.channels,
                        audio.bit_depth,
                    )),
                ),
                Settings::None => (None, None, None),
            };
            TrackFact {
                kind,
                codec: track.codec_id.clone(),
                language: track.language.as_ref().map(language),
                default: track.default,
                interlaced,
                dimensions,
                audio,
            }
        })
        .collect();
    let chapters = media
        .chapters
        .iter()
        .flat_map(|edition| &edition.chapters)
        .map(|chapter| ChapterFact {
            start: chapter.time_start,
            displays: chapter
                .display
                .iter()
                .map(|display| (display.string.clone(), language(&display.language)))
                .collect(),
        })
        .collect();
    MediaFacts { tracks, chapters }
}

fn is_undefined(language: Option<&str>) -> bool {
    language.is_none_or(|value| matches!(value, "" | "und"))
}

fn valid_spoken_language(language: Option<&str>, rules: &RuleSet) -> bool {
    language.is_some_and(|value| {
        rules
            .config
            .media
            .spoken_languages
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(value))
    })
}

fn validate(path: &str, extension: &str, facts: &MediaFacts, rules: &RuleSet) -> Vec<Issue> {
    let mut issues = Vec::new();
    let videos = facts
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Video)
        .collect::<Vec<_>>();
    let audios = facts
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .collect::<Vec<_>>();
    let subtitles = facts
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Subtitle)
        .collect::<Vec<_>>();
    if extension == "mkv" {
        if videos.is_empty() {
            issues.push(Issue::new(
                Severity::Error,
                "mkv-video-missing",
                path,
                "MKV 视频文件中没有视频轨",
            ));
        }
        for track in &videos {
            if !is_undefined(track.language.as_deref()) {
                issues.push(Issue::new(
                    Severity::Error,
                    "video-language",
                    path,
                    "视频轨语言必须为 und/不标注",
                ));
            }
            if !track.default {
                issues.push(Issue::new(
                    Severity::Error,
                    "video-default",
                    path,
                    "视频轨必须标记为 Default=yes",
                ));
            }
            if track.interlaced == Some(true) {
                issues.push(Issue::new(
                    Severity::Error,
                    "video-interlaced",
                    path,
                    "成品视频必须是逐行扫描",
                ));
            }
        }
    }
    for track in &audios {
        if !valid_spoken_language(track.language.as_deref(), rules) {
            issues.push(Issue::new(
                Severity::Error,
                "audio-language",
                path,
                "音频轨必须正确标注 ja/en/zh 语言",
            ));
        }
    }
    let default_audio = audios.iter().filter(|track| track.default).count();
    if extension == "mka" && default_audio > 0 {
        issues.push(Issue::new(
            Severity::Error,
            "mka-audio-default",
            path,
            "外挂 MKA 中所有音频轨必须为 Default=no",
        ));
    } else if extension == "mkv" && !audios.is_empty() && default_audio != 1 {
        issues.push(Issue::new(
            Severity::Error,
            "audio-default-count",
            path,
            format!("MKV 应有且仅有一条默认音频轨，实际为 {default_audio}"),
        ));
    }
    for track in subtitles {
        if !valid_spoken_language(track.language.as_deref(), rules) {
            issues.push(Issue::new(
                Severity::Error,
                "subtitle-language",
                path,
                "字幕轨必须正确标注 ja/en/zh 语言",
            ));
        }
        if track.default {
            issues.push(Issue::new(
                Severity::Error,
                "subtitle-default",
                path,
                "字幕轨必须为 Default=no",
            ));
        }
    }
    check_chapters(path, facts, &mut issues, rules);
    if extension == "mkv" {
        check_filename_codecs(path, facts, &mut issues);
    }
    issues
}

fn check_chapters(path: &str, facts: &MediaFacts, issues: &mut Vec<Issue>, rules: &RuleSet) {
    if facts.chapters.is_empty() {
        return;
    }
    if facts.chapters[0].start != Duration::ZERO {
        issues.push(Issue::new(
            Severity::Error,
            "chapter-first-time",
            path,
            "第一个章节点必须从 00:00:00.000 开始",
        ));
    }
    if facts.chapters.len() == 1 {
        issues.push(Issue::new(
            Severity::Warning,
            "chapter-redundant",
            path,
            "章节只剩开头一个章节点，应删除章节",
        ));
    }
    let languages = facts
        .chapters
        .iter()
        .flat_map(|chapter| chapter.displays.iter().map(|display| display.1.as_str()))
        .collect::<BTreeSet<_>>();
    if languages.len() > 1 {
        issues.push(Issue::new(
            Severity::Error,
            "chapter-language-mixed",
            path,
            "整组章节必须使用相同语言",
        ));
    }
    let default_names = facts
        .chapters
        .iter()
        .filter_map(|chapter| chapter.displays.first())
        .map(|display| {
            rules
                .default_chapter()
                .captures(&display.0)
                .map(|capture| (&display.1, capture))
        })
        .collect::<Option<Vec<_>>>();
    if let Some(names) = default_names {
        for (index, (language, capture)) in names.iter().enumerate() {
            let number = capture["number"].parse::<usize>().unwrap_or(0);
            if number != index + 1
                || !rules
                    .config
                    .media
                    .default_chapter_languages
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(language))
            {
                issues.push(Issue::new(
                    Severity::Error,
                    "chapter-default-name",
                    path,
                    "默认章节名必须从 Chapter 01 连续编号且语言为 en",
                ));
                break;
            }
        }
    }
}

fn check_filename_codecs(path: &str, facts: &MediaFacts, issues: &mut Vec<Issue>) {
    let lower = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let codecs = lower
        .split('[')
        .filter_map(|s| s.split_once(']'))
        .map(|(group, _)| group)
        .find(|group| matches!(group.split('_').next(), Some("x264" | "x265" | "svtav1")))
        .unwrap_or_default();
    for label in ["flac", "aac", "eac3", "ac3", "dts"] {
        let declared = codecs
            .split('_')
            .skip(1)
            .filter_map(|token| {
                let prefix = token.strip_suffix(label)?;
                if prefix.is_empty() {
                    Some(1)
                } else {
                    prefix.parse::<usize>().ok()
                }
            })
            .fold(0usize, usize::saturating_add);
        let actual = facts
            .tracks
            .iter()
            .filter(|track| codec_label(&track.codec) == Some(label))
            .count();
        if declared != actual {
            issues.push(Issue::new(
                Severity::Error,
                "filename-audio-count",
                path,
                format!("文件名声明 {declared} 条 {label}，实际为 {actual} 条"),
            ));
        }
    }
    let video = facts
        .tracks
        .iter()
        .find(|track| track.kind == TrackKind::Video);
    if let Some(track) = video {
        let expected_codec = codecs.split('_').next().filter(|s| !s.is_empty());
        let actual_codec = video_codec_label(&track.codec);
        if expected_codec.is_some() && expected_codec != actual_codec {
            issues.push(Issue::new(
                Severity::Error,
                "filename-video-codec",
                path,
                format!(
                    "文件名声明 {}，实际视频 CodecID 为 {}",
                    expected_codec.unwrap_or_default(),
                    track.codec
                ),
            ));
        }
        if let Some((width, height)) = track.dimensions
            && let Some(captures) = RESOLUTION.captures(&lower)
        {
            let declared = &captures["resolution"];
            let actual = resolution_label(width, height);
            if declared != actual && declared != format!("{height}p") {
                issues.push(Issue::new(
                    Severity::Error,
                    "filename-resolution",
                    path,
                    format!(
                        "文件名声明 {declared}，实际尺寸为 {width}×{height}（建议标记 {actual}）"
                    ),
                ));
            }
        }
    }
}

static RESOLUTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[(?:(?:hi10p|hi444pp|ma1[02]p|ma444-1[02]p|pro10p)_)?(?<resolution>[0-9]{3,4}p|4k)(?:_[^\]]+)?\]")
        .unwrap()
});

fn codec_label(codec_id: &str) -> Option<&'static str> {
    let codec_id = codec_id.to_ascii_uppercase();
    match codec_id.as_str() {
        "A_FLAC" => Some("flac"),
        value if value.starts_with("A_AAC") => Some("aac"),
        "A_EAC3" => Some("eac3"),
        "A_AC3" => Some("ac3"),
        value if value.starts_with("A_DTS") => Some("dts"),
        _ => None,
    }
}

fn video_codec_label(codec_id: &str) -> Option<&'static str> {
    match codec_id.to_ascii_uppercase().as_str() {
        "V_MPEG4/ISO/AVC" => Some("x264"),
        "V_MPEGH/ISO/HEVC" => Some("x265"),
        "V_AV1" => Some("svtav1"),
        _ => None,
    }
}

fn resolution_label(width: u64, height: u64) -> String {
    // Full-width scope crops up to 2.5:1 can retain the source label.
    match (width, height) {
        (3840, 1536..=2160) => return "4k".into(),
        (1920, 768..=1080) => return "1080p".into(),
        (1280, 512..=720) => return "720p".into(),
        _ => {}
    }
    match height {
        2000..=2160 => "4k".into(),
        1000..=1080 => "1080p".into(),
        700..=720 => "720p".into(),
        560..=576 => "576p".into(),
        460..=480 => "480p".into(),
        value => format!("{value}p"),
    }
}

pub fn inspect(
    path: &Path,
    rel: &str,
    rules: &RuleSet,
) -> Result<(Vec<String>, Vec<Issue>), String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let media = Matroska::open(file).map_err(|error| error.to_string())?;
    let facts = facts(&media);
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mut details = Vec::new();
    for track in &facts.tracks {
        let mut value = format!("{:?}: {}", track.kind, track.codec);
        if let Some(language) = &track.language {
            value.push_str(&format!(" / {language}"));
        }
        if let Some((width, height)) = track.dimensions {
            value.push_str(&format!(" / {width}x{height}"));
        }
        if let Some((rate, channels, bits)) = track.audio {
            value.push_str(&format!(" / {rate}Hz {channels}ch"));
            if let Some(bits) = bits {
                value.push_str(&format!(" {bits}bit"));
            }
        }
        details.push(value);
    }
    Ok((details, validate(rel, &extension, &facts, rules)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> RuleSet {
        RuleSet::bundled().unwrap()
    }

    fn track(kind: TrackKind, language: Option<&str>, default: bool) -> TrackFact {
        TrackFact {
            kind,
            codec: "A_FLAC".into(),
            language: language.map(str::to_string),
            default,
            interlaced: None,
            dimensions: None,
            audio: None,
        }
    }

    #[test]
    fn validates_track_languages_and_defaults() {
        let facts = MediaFacts {
            tracks: vec![
                track(TrackKind::Video, Some("eng"), false),
                track(TrackKind::Audio, Some("und"), false),
                track(TrackKind::Subtitle, Some("zho"), true),
            ],
            ..Default::default()
        };
        let codes = validate("x.mkv", "mkv", &facts, &rules())
            .into_iter()
            .map(|issue| issue.code)
            .collect::<BTreeSet<_>>();
        for code in [
            "video-language",
            "video-default",
            "audio-language",
            "audio-default-count",
            "subtitle-default",
        ] {
            assert!(codes.contains(code), "missing {code}");
        }
    }

    #[test]
    fn validates_chapter_start_sequence_and_language() {
        let facts = MediaFacts {
            chapters: vec![
                ChapterFact {
                    start: Duration::from_secs(1),
                    displays: vec![("Chapter 02".into(), "eng".into())],
                },
                ChapterFact {
                    start: Duration::from_secs(2),
                    displays: vec![("Chapter 03".into(), "jpn".into())],
                },
            ],
            ..Default::default()
        };
        let codes = validate("x.mkv", "mkv", &facts, &rules())
            .into_iter()
            .map(|issue| issue.code)
            .collect::<BTreeSet<_>>();
        assert!(codes.contains("chapter-first-time"));
        assert!(codes.contains("chapter-language-mixed"));
        assert!(codes.contains("chapter-default-name"));
    }

    #[test]
    fn eac3_is_not_miscounted_as_ac3() {
        assert_eq!(codec_label("A_EAC3"), Some("eac3"));
        assert_ne!(codec_label("A_EAC3"), Some("ac3"));
    }

    #[test]
    fn cropped_heights_keep_standard_resolution_labels() {
        assert_eq!(resolution_label(1920, 1072), "1080p");
        assert_eq!(resolution_label(1920, 816), "1080p");
        assert_eq!(resolution_label(1920, 768), "1080p");
        assert_eq!(resolution_label(1280, 544), "720p");
        assert_eq!(resolution_label(3840, 1608), "4k");
        assert_eq!(resolution_label(1366, 768), "768p");
        assert_eq!(resolution_label(1920, 720), "720p");
    }

    #[test]
    fn adjacent_codecs_and_counts_are_checked_independently() {
        let flac = track(TrackKind::Audio, Some("jpn"), true);
        let mut aac = flac.clone();
        aac.codec = "A_AAC".into();
        let mut facts = MediaFacts {
            tracks: vec![flac.clone(), aac],
            ..Default::default()
        };
        let mut issues = Vec::new();
        check_filename_codecs("[x265_flac_aac].mkv", &facts, &mut issues);
        facts.tracks.push(flac);
        check_filename_codecs("[x265_2flac_aac].mkv", &facts, &mut issues);
        assert!(issues.is_empty());
        check_filename_codecs("[x265_2flac].mkv", &facts, &mut issues);
        assert_eq!(issues.len(), 1);
        assert!(issues[0].message.contains("aac"));
    }

    #[test]
    fn mka_does_not_repeat_mkv_filename_codec_checks() {
        let facts = MediaFacts {
            tracks: vec![track(TrackKind::Audio, Some("jpn"), false)],
            ..Default::default()
        };
        let issues = validate("name inherited from mkv.mka", "mka", &facts, &rules());
        assert!(
            issues
                .iter()
                .all(|issue| !issue.code.starts_with("filename-"))
        );
    }

    #[test]
    fn configured_media_languages_are_used() {
        let rules = RuleSet::from_toml(
            r#"
[media]
spoken_languages = ["deu"]
"#,
        )
        .unwrap();
        let facts = MediaFacts {
            tracks: vec![track(TrackKind::Audio, Some("deu"), true)],
            ..Default::default()
        };
        let issues = validate("x.mkv", "mkv", &facts, &rules);
        assert!(issues.iter().all(|issue| issue.code != "audio-language"));
    }
}
