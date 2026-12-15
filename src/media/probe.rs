//! Optional cross-check for information not exposed by the Matroska reader.
//! Force a local demuxer, pass a literal path and limit time and output.
use super::{ChapterFact, MediaFacts, TrackFact, TrackKind};
use crate::model::{Issue, Severity};
use serde::Deserialize;
use std::{
    env,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Deserialize, Default)]
#[serde(default)]
struct Disposition {
    default: u8,
    attached_pic: u8,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Tags {
    language: Option<String>,
    #[serde(rename = "DURATION")]
    duration: Option<String>,
    title: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Stream {
    codec_type: String,
    codec_name: String,
    profile: String,
    pix_fmt: String,
    width: u64,
    height: u64,
    color_range: String,
    color_space: String,
    field_order: String,
    r_frame_rate: String,
    avg_frame_rate: String,
    start_time: Option<String>,
    duration: Option<String>,
    sample_rate: String,
    channels: u64,
    disposition: Disposition,
    tags: Tags,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Chapter {
    start_time: String,
    tags: Tags,
}
#[derive(Deserialize)]
pub(super) struct Probe {
    streams: Vec<Stream>,
    #[serde(default)]
    chapters: Vec<Chapter>,
}

pub(super) fn executable() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };
    // Do not search the input directory or rely on Windows' current-directory lookup.
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

pub(super) enum Failure {
    Unreadable,
    Unavailable(String),
}

pub(super) fn read(program: &Path, path: &Path, mp4: bool) -> Result<Probe, Failure> {
    let (ok, bytes) = output(program, path, mp4).map_err(Failure::Unavailable)?;
    if !ok {
        return Err(Failure::Unreadable);
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| Failure::Unavailable(format!("ffprobe 数据不完整。{e}")))
}

fn output(program: &Path, path: &Path, mp4: bool) -> Result<(bool, Vec<u8>), String> {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let entries = concat!(
        "stream=codec_name,codec_type,profile,pix_fmt,width,height,color_range,color_space,field_order,",
        "avg_frame_rate,r_frame_rate,start_time,duration,sample_rate,channels:",
        "stream_disposition=default,attached_pic:stream_tags=language,DURATION:",
        "chapter=start_time:chapter_tags=title"
    );
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-f",
            if mp4 { "mov" } else { "matroska" },
            "-show_entries",
            entries,
            "-of",
            "json",
            "-i",
        ])
        .arg(path)
        .spawn()
        .map_err(|e| format!("无法运行 ffprobe。{e}"))?;
    let pipe = child.stdout.take().unwrap();
    const MAX: u64 = 4 * 1024 * 1024;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(MAX + 1).read_to_end(&mut bytes).map(|_| bytes)
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if start.elapsed() < Duration::from_secs(20) => {
                std::thread::sleep(Duration::from_millis(10))
            }
            other => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(other
                    .err()
                    .map_or_else(|| "ffprobe 超时".into(), |e| e.to_string()));
            }
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| "ffprobe 输出读取失败")?
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX {
        return Err("ffprobe 输出过大".into());
    }
    Ok((status?.success(), bytes))
}

fn seconds(s: &str) -> Option<f64> {
    let mut n = 0.;
    for field in s.split(':') {
        n = 60. * n + field.parse::<f64>().ok()?;
    }
    (n.is_finite() && n.abs() < 1e10).then_some(n)
}

fn fps(rate: &str) -> Option<f64> {
    let (a, b) = rate.split_once('/')?;
    let v = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
    (v > 0. && v.is_finite()).then_some(v)
}

impl Stream {
    fn video(&self) -> bool {
        self.codec_type == "video" && self.disposition.attached_pic == 0
    }
    fn start(&self) -> Option<f64> {
        self.start_time.as_deref().and_then(seconds)
    }
    fn length(&self) -> Option<f64> {
        self.duration.as_deref().and_then(seconds).or_else(|| {
            Some(seconds(self.tags.duration.as_deref()?)? - self.start().unwrap_or_default())
        })
    }
    fn profile_label(&self) -> Option<&'static str> {
        let pix = self.pix_fmt.as_str();
        let high = pix.contains("10") || pix.contains("12");
        if pix.is_empty() {
            return None;
        }
        match self.codec_name.as_str() {
            "hevc" => super::hevc_profile(
                if pix.contains("444") {
                    3
                } else if pix.contains("420") {
                    1
                } else {
                    return None;
                },
                if pix.contains("12") {
                    12
                } else if high {
                    10
                } else {
                    8
                },
            ),
            "h264" if self.profile.contains("4:4:4") => Some("Hi444pp"),
            "h264" if high || self.profile.contains("10") => Some("Hi10p"),
            "h264" => Some(""),
            "av1" if !high => Some(""),
            "av1" if pix.contains("12") => None,
            "av1" if self.profile == "Professional" => Some("Pro10p"),
            "av1" if self.profile == "High" => Some("Hi10p"),
            "av1" if self.profile == "Main" => Some("Ma10p"),
            _ => None,
        }
    }
}

impl Probe {
    pub(super) fn mp4(&self) -> MediaFacts {
        let mut facts = MediaFacts::default();
        for s in &self.streams {
            let kind = match s.codec_type.as_str() {
                "video" if s.video() => TrackKind::Video,
                "audio" => TrackKind::Audio,
                "subtitle" => TrackKind::Subtitle,
                _ => continue,
            };
            let codec = match s.codec_name.as_str() {
                "hevc" => "V_MPEGH/ISO/HEVC",
                "h264" => "V_MPEG4/ISO/AVC",
                "av1" => "V_AV1",
                "aac" => "A_AAC",
                "flac" => "A_FLAC",
                "ac3" => "A_AC3",
                "eac3" => "A_EAC3",
                "dts" => "A_DTS",
                other => other,
            };
            facts.tracks.push(TrackFact {
                kind,
                codec: codec.to_string(),
                default: s.disposition.default != 0,
                language: s.tags.language.clone(),
                interlaced: None,
                dimensions: s.video().then_some((s.width, s.height)),
                profile: s.profile_label(),
                audio: s.sample_rate.parse().ok().map(|r| (r, s.channels, None)),
            });
        }
        if !self.chapters.is_empty() {
            facts.editions.push(
                self.chapters
                    .iter()
                    .filter_map(|chapter| {
                        Some(ChapterFact {
                            start: Duration::try_from_secs_f64(seconds(&chapter.start_time)?)
                                .ok()?,
                            displays: vec![(
                                chapter.tags.title.clone().unwrap_or_default(),
                                String::new(),
                            )],
                        })
                    })
                    .collect(),
            );
        }
        facts
    }

    pub(super) fn supplement(
        &self,
        facts: &mut MediaFacts,
        rel: &str,
        details: &mut Vec<String>,
        issues: &mut Vec<Issue>,
    ) {
        let Some(video) = self.streams.iter().find(|s| s.video()) else {
            return;
        };
        if let Some(track) = facts.tracks.iter_mut().find(|t| t.kind == TrackKind::Video) {
            if let Some(p) = video.profile_label() {
                track.profile = Some(p);
            }
            if matches!(video.field_order.as_str(), "tt" | "bb" | "tb" | "bt") {
                track.interlaced = Some(true);
            }
        }
        details.push(format!(
            "{} / {} / {} / {} / {} fps",
            video.profile,
            video.pix_fmt,
            video.color_range,
            video.color_space,
            video.avg_frame_rate
        ));
        let missing = |v: &str| matches!(v, "" | "unknown" | "unspecified" | "reserved");
        if missing(&video.color_space) || missing(&video.color_range) {
            issues.push(Issue::new(
                Severity::Error,
                "media-color",
                rel,
                format!(
                    "视频至少应标注色彩范围和矩阵系数，读取到 range={} matrix={}",
                    if missing(&video.color_range) {
                        "未标注"
                    } else {
                        &video.color_range
                    },
                    if missing(&video.color_space) {
                        "未标注"
                    } else {
                        &video.color_space
                    }
                ),
            ));
        }
        if let Some(avg) = fps(&video.avg_frame_rate) {
            let variable = fps(&video.r_frame_rate).is_some_and(|fps| (avg - fps).abs() > 0.1);
            if variable
                || ![23.976, 24., 25., 29.97, 30., 50., 59.94, 60.]
                    .iter()
                    .any(|n| (avg - n).abs() < 0.01)
            {
                issues.push(Issue::new(
                    Severity::Warning,
                    "media-framerate",
                    rel,
                    format!(
                        "帧率 {avg:.3} fps，基准 {}，请复核是否符合片源及帧率模式",
                        video.r_frame_rate
                    ),
                ));
            }
        }
        if let Some(len) = video
            .length()
            .and_then(|d| Duration::try_from_secs_f64(d).ok())
        {
            facts.duration = Some(len);
        }
        for (index, s) in self
            .streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.codec_type == "audio")
        {
            if let (Some(v), Some(a)) = (video.start(), s.start())
                && (v - a).abs() > 0.005
            {
                issues.push(Issue::new(
                    Severity::Warning,
                    "media-delay",
                    rel,
                    format!(
                        "音轨 #{index} 起点相对视频偏移 {:+.1} ms，请复核同步及编码器延迟",
                        (a - v) * 1000.
                    ),
                ));
            }
            if let (Some(v), Some(a)) = (video.length(), s.length()) {
                let diff = (v - a).abs();
                if diff >= 1.0 {
                    issues.push(Issue::new(
                        Severity::Error,
                        "media-duration",
                        rel,
                        format!(
                            "音轨 #{index} 时长 {a:.3} 秒，视频时长 {v:.3} 秒，相差 {diff:.3} 秒"
                        ),
                    ));
                } else if diff > 0.1 {
                    issues.push(Issue::new(
                        Severity::Warning,
                        "media-duration-review",
                        rel,
                        format!(
                            "音轨 #{index} 与视频标注时长相差 {:.1} ms，请复核",
                            diff * 1000.
                        ),
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mp4_picture_is_not_a_video_and_times_are_relative() {
        let probe:Probe=serde_json::from_str(r#"{
           "streams":[
             {"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}},
             {"codec_type":"video","codec_name":"hevc","pix_fmt":"yuv444p10le","width":1920,"height":1080,
              "avg_frame_rate":"24000/1001","r_frame_rate":"24000/1001","color_range":"tv","color_space":"bt709",
              "start_time":"0","duration":"1.0","disposition":{"default":1}},
             {"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2,
              "start_time":"0.200","tags":{"language":"jpn","DURATION":"00:00:01.200"},"disposition":{"default":1}}
           ],
           "chapters":[{"start_time":"0","tags":{"title":"Chapter 01"}},{"start_time":"0.5","tags":{"title":"Chapter 02"}}]
        }"#).unwrap();
        let mut facts = probe.mp4();
        assert_eq!(facts.tracks.len(), 2);
        assert_eq!(facts.tracks[0].profile, Some("Ma444-10p"));
        let mut issues = Vec::new();
        probe.supplement(&mut facts, "show.mp4", &mut Vec::new(), &mut issues);
        assert_eq!(
            issues.iter().map(|i| i.code).collect::<Vec<_>>(),
            ["media-delay"]
        );
        assert!(
            super::super::validate(
                "Show [Ma444-10p_1080p][x265_aac][SC].mp4",
                "mp4",
                &facts,
                &crate::RuleSet::bundled().unwrap()
            )
            .is_empty()
        );
    }

    #[test]
    fn color_duration_and_unknown_time_fields_are_independent() {
        let probe: Probe = serde_json::from_str(
            r#"{"streams":[
              {"codec_type":"video","duration":"1.0","avg_frame_rate":"0/0"},
              {"codec_type":"audio","duration":"3.0","start_time":"N/A"}]}"#,
        )
        .unwrap();
        let mut issues = Vec::new();
        probe.supplement(
            &mut MediaFacts::default(),
            "show.mkv",
            &mut Vec::new(),
            &mut issues,
        );
        assert_eq!(
            issues.iter().map(|i| i.code).collect::<Vec<_>>(),
            ["media-color", "media-duration"]
        );
        assert!(fps("1/0").is_none());
        assert!(seconds("NaN").is_none());
    }
}
