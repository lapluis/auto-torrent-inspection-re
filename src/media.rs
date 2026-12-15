mod probe;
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
    /// Empty = unprefixed 8-bit profile. None = not reliably identifiable.
    profile: Option<&'static str>,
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
    editions: Vec<Vec<ChapterFact>>,
    duration: Option<Duration>,
}

fn language(value: &Language) -> String {
    match value {
        Language::ISO639(value) | Language::IETF(value) => value.to_ascii_lowercase(),
    }
}

fn hevc_profile(chroma: u8, depth: u8) -> Option<&'static str> {
    match (chroma, depth) {
        (1, 8) => Some(""),
        (1, 10) => Some("Ma10p"),
        (1, 12) => Some("Ma12p"),
        (3, 10) => Some("Ma444-10p"),
        (3, 12) => Some("Ma444-12p"),
        _ => None,
    }
}

// Matroska stores the codec configuration record (hvcC / avcC / av1C)
// in CodecPrivate. Only use values that map unambiguously to release labels.
fn video_profile(codec: &str, private: &[u8]) -> Option<&'static str> {
    match codec {
        "V_MPEGH/ISO/HEVC" if private.len() >= 23 && private[0] == 1 => {
            let depth = private[17] & 7;
            if depth != private[18] & 7 {
                return None;
            }
            hevc_profile(private[16] & 3, depth + 8)
        }
        "V_MPEG4/ISO/AVC" if private.len() >= 7 && private[0] == 1 => match private[1] {
            66 | 77 | 88 | 100 => Some(""),
            110 => Some("Hi10p"),
            244 => Some("Hi444pp"),
            _ => None,
        },
        "V_AV1" if private.len() >= 4 && private[0] == 0x81 => {
            match (private[1] >> 5, private[2] & 0x60) {
                (_, 0) => Some(""),
                (0, 0x40) => Some("Ma10p"),
                (1, 0x40) => Some("Hi10p"),
                (2, 0x40) => Some("Pro10p"),
                _ => None,
            }
        }
        _ => None,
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
                profile: track
                    .codec_private
                    .as_deref()
                    .and_then(|data| video_profile(&track.codec_id, data)),
                language: track.language.as_ref().map(language),
                default: track.default,
                interlaced,
                dimensions,
                audio,
            }
        })
        .collect();
    let editions = media
        .chapters
        .iter()
        .map(|edition| {
            edition
                .chapters
                .iter()
                .map(|chapter| ChapterFact {
                    start: chapter.time_start,
                    displays: chapter
                        .display
                        .iter()
                        .map(|display| (display.string.clone(), language(&display.language)))
                        .collect(),
                })
                .collect()
        })
        .collect();
    MediaFacts {
        tracks,
        editions,
        duration: media.info.duration,
    }
}

fn is_undefined(language: Option<&str>) -> bool {
    language.is_none_or(|value| matches!(value, "" | "und"))
}

fn valid_spoken_language(language: Option<&str>, rules: &RuleSet) -> bool {
    language.is_some_and(|value| {
        rules.config.media.spoken_languages.iter().any(|allowed| {
            allowed.eq_ignore_ascii_case(value)
                || value
                    .split_once('-')
                    .is_some_and(|(base, _)| allowed.eq_ignore_ascii_case(base))
        })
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
    if extension == "mka" && (audios.is_empty() || !videos.is_empty() || !subtitles.is_empty()) {
        issues.push(Issue::new(
            Severity::Error,
            "mka-tracks",
            path,
            "外挂 MKA 应只封装音轨，且至少包含一条音轨",
        ));
    }
    if matches!(extension, "mkv" | "mp4") {
        if videos.is_empty() {
            if extension == "mkv" {
                issues.push(Issue::new(
                    Severity::Error,
                    "mkv-video-missing",
                    path,
                    "MKV 视频文件中没有视频轨",
                ));
            } else {
                issues.push(Issue::new(
                    Severity::Error,
                    "mp4-video-missing",
                    path,
                    "MP4 视频文件中没有视频轨",
                ));
            }
        } else if audios.is_empty()
            && !crate::naming::in_area(path, "SPs")
            && !crate::naming::in_area(path, "CDs")
        {
            issues.push(Issue::new(
                Severity::Warning,
                "video-audio-missing",
                path,
                "正片没有内封音轨，请核实片源是否有声",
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
        if is_undefined(track.language.as_deref()) {
            issues.push(Issue::new(
                Severity::Error,
                "audio-language",
                path,
                "音频轨必须标注实际语言，当前未标注",
            ));
        } else if !valid_spoken_language(track.language.as_deref(), rules) {
            issues.push(Issue::new(
                Severity::Warning,
                "audio-language-review",
                path,
                format!(
                    "音轨语言 {} 不在常用语言表中，请复核",
                    track.language.as_deref().unwrap_or("")
                ),
            ));
        }
        if codec_label(&track.codec).is_none() {
            issues.push(Issue::new(
                Severity::Warning,
                "media-codec",
                path,
                format!("音轨 {} 不在常用音频标记中，请核对编码及命名", track.codec),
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
    } else if matches!(extension, "mkv" | "mp4") && !audios.is_empty() && default_audio != 1 {
        issues.push(Issue::new(
            Severity::Error,
            "audio-default-count",
            path,
            format!("应有且仅有一条默认音频轨，实际为 {default_audio}"),
        ));
    }
    if extension == "mp4" && !subtitles.is_empty() {
        issues.push(Issue::new(
            Severity::Warning,
            "mp4-subtitle",
            path,
            "移动版 MP4 不应带有内封字幕，请核对项目版本",
        ));
    }
    let is_menu =
        crate::naming::split(path).1.contains("[Menu") && crate::naming::in_area(path, "SPs");
    if is_menu && subtitles.iter().any(|t| t.codec == "S_HDMV/PGS") {
        issues.push(Issue::new(
            Severity::Info,
            "menu-pgs-review",
            path,
            "菜单 PGS 可能用于还原按钮，请区分普通字幕后复核",
        ));
    }
    for track in subtitles {
        if is_menu && track.codec == "S_HDMV/PGS" {
            continue;
        }
        if is_undefined(track.language.as_deref()) {
            issues.push(Issue::new(
                Severity::Error,
                "subtitle-language",
                path,
                "字幕轨必须标注实际语言，当前未标注",
            ));
        } else if !valid_spoken_language(track.language.as_deref(), rules) {
            issues.push(Issue::new(
                Severity::Warning,
                "subtitle-language-review",
                path,
                format!(
                    "字幕语言 {} 不在常用语言表中，请复核",
                    track.language.as_deref().unwrap_or("")
                ),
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
    check_chapters(path, extension, facts, &mut issues, rules);
    if matches!(extension, "mkv" | "mp4") {
        check_filename_codecs(path, facts, &mut issues);
    }
    issues
}

fn check_chapters(
    path: &str,
    extension: &str,
    facts: &MediaFacts,
    issues: &mut Vec<Issue>,
    rules: &RuleSet,
) {
    let file = crate::naming::split(path).1;
    if facts.editions.iter().all(Vec::is_empty)
        && (file.contains("[CM Collection") || file.contains("[PV Collection"))
    {
        issues.push(Issue::new(
            Severity::Warning,
            "chapter-collection",
            path,
            "合集无章节，若包含多段独立内容则需要分章",
        ));
    }
    for (n, chapters) in facts.editions.iter().enumerate() {
        let Some(first) = chapters.first() else {
            continue;
        };
        let which = if facts.editions.len() > 1 {
            format!("第 {} 组章节，", n + 1)
        } else {
            String::new()
        };
        if first.start != Duration::ZERO {
            issues.push(Issue::new(
                Severity::Error,
                "chapter-first-time",
                path,
                format!("{which}第一个章节点必须从 00:00:00.000 开始"),
            ));
        }
        if chapters.len() == 1 {
            issues.push(Issue::new(
                Severity::Warning,
                "chapter-redundant",
                path,
                format!("{which}仅有一个章节点，请核对是否应删除"),
            ));
        }
        if chapters.windows(2).any(|p| p[0].start >= p[1].start) {
            issues.push(Issue::new(
                Severity::Error,
                "chapter-order",
                path,
                format!("{which}章节点时间未严格递增"),
            ));
        }
        if let (Some(last), Some(duration)) = (chapters.last(), facts.duration) {
            if last.start >= duration {
                issues.push(Issue::new(
                    Severity::Error,
                    "chapter-end",
                    path,
                    format!("{which}末章起点到达或超过视频结尾"),
                ));
            } else if duration > Duration::from_secs(5)
                && duration - last.start <= Duration::from_secs(2)
            {
                issues.push(Issue::new(
                    Severity::Warning,
                    "chapter-end-review",
                    path,
                    format!("{which}末章距片尾不超过 2 秒，请检查是否为空白章"),
                ));
            }
        }
        let displays = chapters.iter().flat_map(|c| &c.displays);
        let languages = displays
            .clone()
            .map(|(_, lang)| lang.as_str())
            .collect::<BTreeSet<_>>();
        if extension != "mp4" && languages.len() > 1 {
            issues.push(Issue::new(
                Severity::Error,
                "chapter-language-mixed",
                path,
                format!("{which}整组章节必须使用相同语言"),
            ));
        }
        let mut default = 0;
        let mut bad_default = false;
        let mut malformed = false;
        let mut no_language = false;
        for (idx, c) in chapters.iter().enumerate() {
            let Some((title, lang)) = c.displays.first() else {
                malformed = true;
                continue;
            };
            if let Some(cap) = rules.default_chapter().captures(title) {
                default += 1;
                let num = cap
                    .name("number")
                    .and_then(|v| v.as_str().parse::<usize>().ok());
                if num != Some(idx + 1)
                    || (extension != "mp4"
                        && !rules
                            .config
                            .media
                            .default_chapter_languages
                            .iter()
                            .any(|s| s.eq_ignore_ascii_case(lang)))
                {
                    bad_default = true;
                }
            } else {
                if title.trim().is_empty()
                    || title
                        .strip_prefix("Chapter ")
                        .is_some_and(|s| s.bytes().all(|c| c.is_ascii_digit()))
                {
                    malformed = true;
                } else if extension != "mp4" && is_undefined(Some(lang)) {
                    no_language = true;
                }
            }
        }
        if bad_default || malformed {
            issues.push(Issue::new(
                Severity::Error,
                "chapter-default-name",
                path,
                format!("{which}请核对章名，默认章节应从 Chapter 01 连续编号，MKV 标注英语"),
            ));
        } else if default > 0 && default < chapters.len() {
            issues.push(Issue::new(
                Severity::Warning,
                "chapter-naming",
                path,
                format!("{which}默认编号与自定义标题混用，请复核"),
            ));
        }
        if no_language {
            issues.push(Issue::new(
                Severity::Error,
                "chapter-language",
                path,
                format!("{which}自定义章节需标注具体语言"),
            ));
        }
    }
}

fn check_filename_codecs(path: &str, facts: &MediaFacts, issues: &mut Vec<Issue>) {
    let file = crate::naming::split(path).1;
    // CD bonus videos named after the catalogue number have no codec
    // declaration. Missing labels are handled by the naming check.
    let Some((prefix, codecs)) = file.rmatch_indices('[').find_map(|(offset, _)| {
        let (token, _) = file[offset + 1..].split_once(']')?;
        matches!(token.split('_').next(), Some("x264" | "x265" | "svtav1"))
            .then_some((&file[..offset], token))
    }) else {
        return;
    };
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
        let Some(group) = prefix
            .strip_suffix(']')
            .and_then(|s| s.rsplit_once('['))
            .map(|p| p.1)
        else {
            return;
        };
        let lower = group.to_ascii_lowercase();
        let Some(captures) = RESOLUTION.captures(&lower) else {
            return;
        };
        let declared = &captures["resolution"];
        let profile = group[..captures.name("resolution").unwrap().start()].trim_end_matches('_');
        if let Some(actual) = track.profile
            && expected_codec == actual_codec
            && crate::naming::profile_matches_encoder(group, expected_codec.unwrap_or_default())
            && !profile.eq_ignore_ascii_case(actual)
        {
            let label = if actual.is_empty() {
                declared.to_owned()
            } else {
                format!("{actual}_{declared}")
            };
            issues.push(Issue::new(
                Severity::Error,
                "video-profile-mismatch",
                path,
                format!("文件名画质为 [{group}]，视频流的编码级别、位深或色度采样对应 [{label}]"),
            ));
        }
        if let Some((width, height)) = track.dimensions {
            let actual = resolution_label(width, height);
            let source = match width {
                3840 if height <= 2160 => Some((2160, "4k")),
                1920 if height <= 1080 => Some((1080, "1080p")),
                1280 if height <= 720 => Some((720, "720p")),
                _ => None,
            };
            if let Some((original, label)) = source
                && declared == format!("{height}p")
                && height < original
                && original - height <= 32
            {
                issues.push(Issue::new(
                    Severity::Warning,
                    "filename-crop",
                    path,
                    format!("实际尺寸为 {width}×{height}，若为裁切黑边应按原片标记 {label}"),
                ));
            } else if declared != actual
                && declared != format!("{height}p")
                && source.is_none_or(|(_, label)| declared != label)
            {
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
    Regex::new(r"^(?:(?:hi10p|hi444pp|ma1[02]p|ma444-1[02]p|pro10p)_)?(?<resolution>[0-9]{3,4}p|4k)(?:_[^\]]+)?$")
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

/// Inspect one file. Directory scans reuse an inspector to summarize
/// optional probe availability only once per release.
pub fn inspect(
    path: &Path,
    rel: &str,
    rules: &RuleSet,
) -> Result<(Vec<String>, Vec<Issue>), String> {
    let mut inspector = Inspector::new(rules);
    let (details, mut issues) = inspector.inspect(path, rel, rules)?;
    inspector.finish(rel, &mut issues, rules);
    Ok((details, issues))
}

pub(crate) struct Inspector {
    program: Option<std::path::PathBuf>,
    skipped: usize,
    skipped_mp4: usize,
}

impl Inspector {
    pub(crate) fn new(rules: &RuleSet) -> Self {
        Self {
            program: rules
                .config
                .media
                .use_ffprobe
                .then(probe::executable)
                .flatten(),
            skipped: 0,
            skipped_mp4: 0,
        }
    }

    pub(crate) fn finish(self, root: &str, issues: &mut Vec<Issue>, rules: &RuleSet) {
        if self.skipped == 0 {
            return;
        }
        let why = if rules.config.media.use_ffprobe {
            "未在 PATH 找到 ffprobe"
        } else {
            "配置已关闭 ffprobe"
        };
        issues.push(Issue::new(
            Severity::Warning,
            "media-unverified",
            root,
            format!(
                "{why}，{} 个视频未核对色彩、帧率和音画时差，其中 {} 个 MP4 未核对轨道信息",
                self.skipped, self.skipped_mp4
            ),
        ));
    }

    pub(crate) fn inspect(
        &mut self,
        path: &Path,
        rel: &str,
        rules: &RuleSet,
    ) -> Result<(Vec<String>, Vec<Issue>), String> {
        let extension = path
            .extension()
            .map(|value| value.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let mp4 = extension == "mp4";
        let mut facts = if mp4 {
            MediaFacts::default()
        } else {
            let file = File::open(path).map_err(|error| error.to_string())?;
            facts(&Matroska::open(file).map_err(|error| error.to_string())?)
        };
        let mut issues = Vec::new();
        let mut details = Vec::new();
        if mp4 || (extension == "mkv" && facts.tracks.iter().any(|t| t.kind == TrackKind::Video)) {
            if let Some(program) = &self.program {
                match probe::read(program, path, mp4) {
                    Ok(probe) => {
                        if mp4 {
                            facts = probe.mp4();
                        }
                        probe.supplement(&mut facts, rel, &mut details, &mut issues);
                    }
                    Err(failure) => {
                        let err = match failure {
                            probe::Failure::Unreadable if mp4 => {
                                return Err("ffprobe 无法解析媒体流".into());
                            }
                            probe::Failure::Unreadable => "ffprobe 无法解析媒体流".into(),
                            probe::Failure::Unavailable(reason) => reason,
                        };
                        issues.push(Issue::new(
                            Severity::Warning,
                            "media-unverified",
                            rel,
                            format!("视频流附加检查未完成，{err}"),
                        ));
                        if mp4 {
                            return Ok((details, issues));
                        }
                    }
                }
            } else if rules.config.media.use_ffprobe || mp4 {
                self.skipped += 1;
                self.skipped_mp4 += usize::from(mp4);
                details.push("未进行 ffprobe 附加检查".into());
                if mp4 {
                    return Ok((details, issues));
                }
            }
        }
        for track in &facts.tracks {
            let mut value = format!("{:?}: {}", track.kind, track.codec);
            if let Some(language) = &track.language {
                value.push_str(&format!(" / {language}"));
            }
            if let Some((width, height)) = track.dimensions {
                value.push_str(&format!(" / {width}x{height}"));
                if let Some(profile) = track.profile.filter(|v| !v.is_empty()) {
                    value.push_str(&format!(" / {profile}"));
                }
            }
            if let Some((rate, channels, bits)) = track.audio {
                value.push_str(&format!(" / {rate}Hz {channels}ch"));
                if let Some(bits) = bits {
                    value.push_str(&format!(" {bits}bit"));
                }
            }
            details.push(value);
        }
        issues.extend(validate(rel, &extension, &facts, rules));
        Ok((details, issues))
    }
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
            profile: None,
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
            editions: vec![vec![
                ChapterFact {
                    start: Duration::from_secs(1),
                    displays: vec![("Chapter 02".into(), "eng".into())],
                },
                ChapterFact {
                    start: Duration::from_secs(2),
                    displays: vec![("Chapter 03".into(), "jpn".into())],
                },
            ]],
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

    #[test]
    fn native_codec_private_distinguishes_bit_depth_and_chroma() {
        let mut hvcc = [0; 23];
        hvcc[0] = 1;
        for (chroma, depth, expected) in [
            (1, 8, Some("")),
            (1, 10, Some("Ma10p")),
            (3, 10, Some("Ma444-10p")),
            (2, 10, None),
        ] {
            hvcc[16] = 0xfc | chroma;
            hvcc[17] = 0xf8 | (depth - 8);
            hvcc[18] = hvcc[17];
            assert_eq!(video_profile("V_MPEGH/ISO/HEVC", &hvcc), expected);
        }
        assert!(video_profile("V_MPEGH/ISO/HEVC", &hvcc[..18]).is_none());
        assert_eq!(
            video_profile("V_MPEG4/ISO/AVC", &[1, 110, 0, 0, 0, 0, 0]),
            Some("Hi10p")
        );
        assert_eq!(
            video_profile("V_AV1", &[0x81, 0b01000000, 0x40, 0]),
            Some("Pro10p")
        );
    }

    #[test]
    fn real_profile_is_checked_even_if_names_agree_and_only_against_technical_tags() {
        let mut video = track(TrackKind::Video, Some("und"), true);
        video.codec = "V_MPEGH/ISO/HEVC".into();
        video.profile = Some("Ma444-10p");
        video.dimensions = Some((1920, 752));
        let facts = MediaFacts {
            tracks: vec![video, track(TrackKind::Audio, Some("jpn"), true)],
            ..Default::default()
        };
        let valid = "[VCB-Studio] Show [720p][Ma444-10p_1080p][x265_flac].mkv";
        let mut issues = Vec::new();
        for path in [valid, "CDs/Album/ABC-001.mkv"] {
            check_filename_codecs(path, &facts, &mut issues);
        }
        assert!(issues.is_empty(), "{issues:?}");
        check_filename_codecs(&valid.replace("Ma444-10p", "Ma10p"), &facts, &mut issues);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "video-profile-mismatch");
    }

    #[test]
    fn chapter_numbering_restarts_per_edition_and_end_uses_track_duration() {
        let chapter = |ms, title: &str| ChapterFact {
            start: Duration::from_millis(ms),
            displays: vec![(title.into(), "eng".into())],
        };
        let edition = vec![chapter(0, "Chapter 01"), chapter(500, "Chapter 02")];
        let mut facts = MediaFacts {
            editions: vec![edition.clone(), edition],
            duration: Some(Duration::from_secs(1)),
            ..Default::default()
        };
        let mut issues = Vec::new();
        let rules = rules();
        check_chapters("x.mkv", "mkv", &facts, &mut issues, &rules);
        assert!(issues.is_empty(), "{issues:?}");
        facts.editions[1][1] = chapter(1000, "Chapter 3");
        check_chapters("x.mkv", "mkv", &facts, &mut issues, &rules);
        assert_eq!(
            issues.iter().map(|i| i.code).collect::<Vec<_>>(),
            ["chapter-end", "chapter-default-name"]
        );
        assert!(issues.iter().all(|i| i.message.contains("第 2 组")));
    }

    #[test]
    fn menu_pgs_exception_is_local_to_buttons_and_not_every_subtitle() {
        let mut sub = track(TrackKind::Subtitle, Some("und"), true);
        sub.codec = "S_HDMV/PGS".into();
        let mut video = track(TrackKind::Video, Some("und"), true);
        video.codec = "V_MPEGH/ISO/HEVC".into();
        let mut facts = MediaFacts {
            tracks: vec![video, sub.clone(), sub],
            ..Default::default()
        };
        let menu = "SPs/Show [Menu 01].mkv";
        let r = rules();
        let issues = validate(menu, "mkv", &facts, &r);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "menu-pgs-review");
        facts.tracks[2].codec = "S_TEXT/ASS".into();
        assert!(
            validate(menu, "mkv", &facts, &r)
                .iter()
                .any(|i| i.code == "subtitle-default")
        );
        assert!(
            validate("SPs/Show [CM01].mkv", "mkv", &facts, &r)
                .iter()
                .all(|i| i.code != "menu-pgs-review")
        );
    }
}
