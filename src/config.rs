use crate::model::{Report, Severity};
use regex::Regex;
use serde::Deserialize;
use std::{collections::BTreeMap, env, fs, path::Path};

pub const DEFAULT_RULES_TOML: &str = include_str!("../ati-rules.toml");

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectionConfig {
    pub schema_version: u32,
    pub limits: LimitsConfig,
    pub torrent: TorrentConfig,
    pub naming: NamingConfig,
    pub media: MediaConfig,
    pub album: AlbumConfig,
    pub rules: BTreeMap<String, RulePolicy>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitsConfig {
    pub max_path_chars: usize,
    pub max_font_mib: u64,
    pub webp_max_dimension: usize,
    pub cover_short_edge_min: usize,
    pub cover_short_edge_warn_max: usize,
    pub flac_compression_warn_ratio: f64,
    pub png_compression_warn_ratio: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TorrentConfig {
    pub allowed_protocols: Vec<String>,
    pub allowed_piece_sizes_mib: Vec<u64>,
    pub versioned_filename_pattern: String,
    pub trackers: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamingConfig {
    pub group_pattern: String,
    pub title_pattern: String,
    pub profile_pattern: String,
    pub av_format_pattern: String,
    pub cd_extensions: Vec<String>,
    pub scan_extensions: Vec<String>,
    pub allowed_subdirectories: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaConfig {
    pub use_ffprobe: bool,
    pub spoken_languages: Vec<String>,
    pub default_chapter_languages: Vec<String>,
    pub default_chapter_pattern: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlbumConfig {
    pub forbidden_extensions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RulePolicy {
    pub enabled: bool,
    pub severity: Severity,
}

#[derive(Clone, Debug)]
pub struct RuleSet {
    pub(crate) config: InspectionConfig,
    series_name: Regex,
    season_name: Regex,
    profile: Regex,
    normal_file_name: Regex,
    special_file_name: Regex,
    torrent_filename: Regex,
    default_chapter: Regex,
}

impl RuleSet {
    pub fn bundled() -> Result<Self, String> {
        Self::parse(DEFAULT_RULES_TOML)
    }

    pub fn runtime_default() -> Result<Self, String> {
        if let Some(path) = env::var_os("ATI_RULES_CONFIG") {
            return Self::from_file(Path::new(&path));
        }
        if let Ok(executable) = env::current_exe()
            && let Some(directory) = executable.parent()
        {
            let adjacent = directory.join("ati-rules.toml");
            if adjacent.is_file() {
                return Self::from_file(&adjacent);
            }
        }
        Self::bundled()
    }

    pub fn from_toml(override_text: &str) -> Result<Self, String> {
        let mut base = toml::from_str::<toml::Value>(DEFAULT_RULES_TOML)
            .map_err(|error| format!("内置规则配置无效: {error}"))?;
        let overlay = toml::from_str::<toml::Value>(override_text)
            .map_err(|error| format!("TOML 规则配置无效: {error}"))?;
        // The bundled table is the registry. Reject misspelled overrides before
        // merging, including complete tables with both enabled and severity.
        if let Some(overrides) = overlay.get("rules").and_then(toml::Value::as_table) {
            for code in overrides.keys() {
                if base["rules"].get(code).is_none() {
                    return Err(format!("未知规则代码: {code}"));
                }
            }
        }
        merge(&mut base, overlay);
        let merged = toml::to_string(&base).map_err(|error| error.to_string())?;
        Self::parse(&merged)
    }

    pub fn from_file(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|error| format!("无法读取规则配置 {}: {error}", path.display()))?;
        Self::from_toml(&text)
    }

    pub fn config(&self) -> &InspectionConfig {
        &self.config
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config = toml::from_str::<InspectionConfig>(text)
            .map_err(|error| format!("TOML 规则配置无效: {error}"))?;
        validate(&config)?;
        let group = &config.naming.group_pattern;
        let title = &config.naming.title_pattern;
        let profile = &config.naming.profile_pattern;
        let av_format = &config.naming.av_format_pattern;
        Ok(Self {
            series_name: compile(
                "naming.group_pattern/title_pattern",
                &format!(r"^\[{group}\] {title}$"),
            )?,
            profile: compile("naming.profile_pattern", &format!(r"^(?:{profile})$"))?,
            season_name: compile(
                "naming.profile_pattern",
                &format!(r"^\[{group}\] {title} \[(?<ati_profile>{profile})\]$"),
            )?,
            normal_file_name: compile(
                "naming.av_format_pattern",
                &format!(
                    r"^\[{group}\] {title} (?:\[{title}\])?\[(?<ati_profile>{profile})\]\[{av_format}\](?:(?:\.[A-Za-z0-9_&-]+)?\.ass|(?:\[[A-Za-z0-9_&-]+\])?\.(?:mkv|mp4))$"
                ),
            )?,
            special_file_name: compile(
                "naming special filename",
                &format!(
                    r"^\[{group}\] {title} \[{title}\]\.(?:png|7z|zip|flac|m4a|eac3|ac3|dts)$"
                ),
            )?,
            torrent_filename: compile(
                "torrent.versioned_filename_pattern",
                &config.torrent.versioned_filename_pattern,
            )?,
            default_chapter: compile(
                "media.default_chapter_pattern",
                &config.media.default_chapter_pattern,
            )?,
            config,
        })
    }

    pub fn series_name(&self) -> &Regex {
        &self.series_name
    }

    pub fn season_name(&self) -> &Regex {
        &self.season_name
    }

    pub(crate) fn is_profile(&self, token: &str) -> bool {
        self.profile.is_match(token)
    }

    pub fn normal_file_name(&self) -> &Regex {
        &self.normal_file_name
    }

    pub fn special_file_name(&self) -> &Regex {
        &self.special_file_name
    }

    pub fn torrent_filename(&self) -> &Regex {
        &self.torrent_filename
    }

    pub fn default_chapter(&self) -> &Regex {
        &self.default_chapter
    }

    pub fn apply(&self, report: &mut Report) {
        report.issues.retain_mut(|issue| {
            let Some(policy) = self.config.rules.get(issue.code) else {
                return true;
            };
            issue.severity = policy.severity;
            policy.enabled
        });
    }
}

fn compile(name: &str, pattern: &str) -> Result<Regex, String> {
    Regex::new(pattern).map_err(|error| format!("规则 {name} 的正则表达式无效: {error}"))
}

fn merge(base: &mut toml::Value, overlay: toml::Value) {
    match (base, overlay) {
        (toml::Value::Table(base), toml::Value::Table(overlay)) => {
            for (key, value) in overlay {
                if let Some(existing) = base.get_mut(&key) {
                    merge(existing, value);
                } else {
                    base.insert(key, value);
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}

fn validate(config: &InspectionConfig) -> Result<(), String> {
    if config.schema_version != 1 {
        return Err(format!(
            "不支持规则配置 schema_version={}，当前仅支持 1",
            config.schema_version
        ));
    }
    if !(1..=512).contains(&config.limits.max_font_mib)
        || config.limits.max_path_chars == 0
        || config.limits.webp_max_dimension == 0
        || config.limits.cover_short_edge_min == 0
        || config.limits.cover_short_edge_warn_max < config.limits.cover_short_edge_min
        || !(0.0..=1.0).contains(&config.limits.flac_compression_warn_ratio)
        || !(0.0..=1.0).contains(&config.limits.png_compression_warn_ratio)
    {
        return Err("limits 中存在无效阈值".into());
    }
    if config.torrent.allowed_protocols.is_empty()
        || config.torrent.allowed_piece_sizes_mib.is_empty()
        || config.media.spoken_languages.is_empty()
        || config.media.default_chapter_languages.is_empty()
    {
        return Err("协议、区块大小和媒体语言允许列表不得为空".into());
    }
    if !compile(
        "media.default_chapter_pattern",
        &config.media.default_chapter_pattern,
    )?
    .capture_names()
    .flatten()
    .any(|n| n == "number")
    {
        return Err("media.default_chapter_pattern 必须包含 number 捕获组".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Issue, Report};

    #[test]
    fn bundled_configuration_is_valid_and_complete() {
        let rules = RuleSet::bundled().unwrap();
        let re = Regex::new(r#"(?-u)Issue::new\(\s*Severity::(\w+),\s*"([a-z0-9-]+)""#).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for entry in walkdir::WalkDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
            .into_iter()
            .map(Result::unwrap)
        {
            if entry.path().extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(entry.path()).unwrap();
            for found in re.captures_iter(source.split("#[cfg(test)]").next().unwrap()) {
                let code = &found[2];
                let Some(policy) = rules.config.rules.get(code) else {
                    panic!("missing {code} in {}", entry.path().display());
                };
                assert_eq!(
                    policy.severity.as_str(),
                    found[1].to_ascii_lowercase(),
                    "{code} default severity"
                );
                seen.insert(code.to_owned());
            }
        }
        for code in rules.config.rules.keys() {
            assert!(seen.contains(code), "unused rule {code}");
        }
    }

    #[test]
    fn partial_toml_overrides_defaults_recursively() {
        let rules = RuleSet::from_toml(
            r#"
[limits]
max_path_chars = 120

[rules.invalid-name]
enabled = false
severity = "info"
"#,
        )
        .unwrap();
        assert_eq!(rules.config.limits.max_path_chars, 120);
        assert_eq!(rules.config.torrent.allowed_piece_sizes_mib, [4, 8, 16]);

        let mut report = Report {
            issues: vec![Issue::new(Severity::Warning, "invalid-name", "x", "x")],
            ..Default::default()
        };
        rules.apply(&mut report);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn parity_rules_are_configurable() {
        assert!(RuleSet::from_toml("[limits]\npng_compression_warn_ratio = 1.1").is_err());
        let rules = RuleSet::from_toml("[rules.episode-numbering]\nenabled = false\n[rules.png-compression]\nseverity = 'info'").unwrap();
        let mut report = Report {
            issues: vec![
                Issue::new(Severity::Warning, "episode-numbering", "x", "gap"),
                Issue::new(Severity::Warning, "png-compression", "x", "ratio"),
            ],
            ..Default::default()
        };
        rules.apply(&mut report);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].severity, Severity::Info);
    }

    #[test]
    fn rejects_unknown_keys_and_rule_codes() {
        assert!(RuleSet::from_toml("unknown = true").is_err());
        assert!(
            RuleSet::from_toml(
                r#"
[torrent]
versioned_filename_pattern = "("
"#
            )
            .is_err()
        );
        assert!(
            RuleSet::from_toml(
                r#"
[rules.typo-rule]
enabled = true
severity = "warning"
"#
            )
            .is_err()
        );
    }

    #[test]
    fn naming_patterns_are_compiled_from_configuration() {
        let rules = RuleSet::from_toml(
            r#"
[naming]
group_pattern = "U2-Rip"
"#,
        )
        .unwrap();
        assert!(rules.series_name().is_match("[U2-Rip] Example"));
        assert!(!rules.series_name().is_match("[VCB-Studio] Example"));
    }
}
