//! Pure presentation, filtering, sorting, color, and column layout helpers for the desktop UI.
use crate::{
    inspect::{InspectProgress, InspectStage},
    model::{Issue, Report, Severity},
    util::human_size,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SeverityFilter {
    #[default]
    All,
    ErrorsOnly,
    WarningsOnly,
}

impl SeverityFilter {
    pub const LABELS: [&'static str; 3] = ["全部级别", "仅错误", "仅警告"];

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::ErrorsOnly,
            2 => Self::WarningsOnly,
            _ => Self::All,
        }
    }

    pub fn matches(self, severity: Option<Severity>) -> bool {
        match self {
            Self::All => true,
            Self::ErrorsOnly => severity == Some(Severity::Error),
            Self::WarningsOnly => severity == Some(Severity::Warning),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SortOrder {
    pub column: usize,
    pub ascending: bool,
}

impl SortOrder {
    pub fn toggle(current: Option<Self>, column: usize) -> Self {
        match current {
            Some(order) if order.column == column => Self {
                column,
                ascending: !order.ascending,
            },
            _ => Self {
                column,
                ascending: true,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RowItem {
    pub path: String,
    pub name: String,
    pub result: String,
    pub size_text: String,
    pub size_bytes: u64,
    pub full_path: String,
    pub severity: Option<Severity>,
    pub issue_code: Option<&'static str>,
}

impl RowItem {
    pub fn colors(&self, row_index: usize) -> (u32, u32) {
        semantic_row_color(self.severity, self.issue_code, row_index)
    }
}

pub(super) fn build_rows(
    report: &Report,
    category: &str,
    show_all: bool,
    severity_filter: SeverityFilter,
    query: &str,
    sort: Option<SortOrder>,
) -> Vec<RowItem> {
    let folded_query = query.trim().to_lowercase();
    let mut rows = Vec::new();

    let files = report
        .files
        .iter()
        .map(|f| (f.path.as_str(), f))
        .collect::<BTreeMap<_, _>>();
    let dirs = top_directories(report);
    let matches_category = |path: &str| category == "全部" || category_for(path, &dirs) == category;
    let mut issues_by_file: BTreeMap<&str, Vec<&Issue>> = BTreeMap::new();
    for issue in &report.issues {
        if (!show_all && issue.severity == Severity::Info)
            || !severity_filter.matches(Some(issue.severity))
            || !matches_category(&issue.path)
        {
            continue;
        }
        let file = files.get(issue.path.as_str());
        if show_all && file.is_some() {
            issues_by_file.entry(&issue.path).or_default().push(issue);
            continue;
        }
        // A folder, a collection of files, or the torrent itself can be the
        // subject of a diagnostic. Preserve those rows in both display modes.
        if !row_matches_query(&folded_query, &issue.path, &issue.message) {
            continue;
        }
        let (path, name) = split_path(&issue.path);
        rows.push(RowItem {
            path: path.to_owned(),
            name: name.to_owned(),
            result: issue.message.clone(),
            size_text: file.map(|f| human_size(f.size)).unwrap_or_default(),
            size_bytes: file.map_or(0, |f| f.size),
            full_path: issue.path.clone(),
            severity: Some(issue.severity),
            issue_code: Some(issue.code),
        });
    }
    if show_all {
        for file in report.files.iter().filter(|f| matches_category(&f.path)) {
            let issues = issues_by_file
                .get(file.path.as_str())
                .map_or(&[][..], Vec::as_slice);
            let issue = issues.iter().max_by_key(|i| i.severity);
            let severity = issue.map(|i| i.severity);
            if !severity_filter.matches(severity) {
                continue;
            }
            let result = file
                .details
                .iter()
                .map(String::as_str)
                .chain(issues.iter().map(|i| i.message.as_str()))
                .collect::<Vec<_>>()
                .join("；");
            if !row_matches_query(&folded_query, &file.path, &result) {
                continue;
            }
            let (path, name) = split_path(&file.path);
            rows.push(RowItem {
                path: path.to_owned(),
                name: name.to_owned(),
                result,
                size_text: human_size(file.size),
                size_bytes: file.size,
                full_path: file.path.clone(),
                severity,
                issue_code: issue.map(|i| i.code),
            });
        }
    }

    if let Some(order) = sort {
        rows.sort_by(|a, b| {
            let cmp = match order.column {
                0 => a
                    .path
                    .to_lowercase()
                    .cmp(&b.path.to_lowercase())
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
                1 => a
                    .name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase())),
                2 => a
                    .result
                    .to_lowercase()
                    .cmp(&b.result.to_lowercase())
                    .then_with(|| a.full_path.to_lowercase().cmp(&b.full_path.to_lowercase())),
                3 => a
                    .size_bytes
                    .cmp(&b.size_bytes)
                    .then_with(|| a.full_path.to_lowercase().cmp(&b.full_path.to_lowercase())),
                _ => std::cmp::Ordering::Equal,
            };
            if order.ascending { cmp } else { cmp.reverse() }
        });
    }

    rows
}

fn row_matches_query(folded_query: &str, full_path: &str, result: &str) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    full_path.to_lowercase().contains(folded_query) || result.to_lowercase().contains(folded_query)
}

pub(super) fn status_summary(
    report: &Report,
    visible_rows: usize,
    show_all: bool,
    filtered: bool,
) -> String {
    let errors = report.error_count();
    let warnings = report.warning_count();
    let files = report.files.len();
    let has_scope_issues = show_all && {
        let paths = report
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<BTreeSet<_>>();
        report
            .issues
            .iter()
            .any(|i| !paths.contains(i.path.as_str()))
    };
    if has_scope_issues {
        format!(
            "显示 {visible_rows} 行（含汇总）  ·  共 {files} 个文件  ·  错误 {errors}  ·  警告 {warnings}"
        )
    } else if errors == 0 && warnings == 0 {
        if filtered {
            format!("状态正常 (All Green)  ·  当前筛选显示 {visible_rows} / 共 {files} 个文件")
        } else if show_all {
            format!("状态正常 (All Green)  ·  共 {files} 个文件")
        } else {
            format!("状态正常 (All Green)  ·  共 {files} 个文件，无问题")
        }
    } else if show_all {
        format!("显示 {visible_rows} / {files} 个文件  ·  错误 {errors}  ·  警告 {warnings}")
    } else if filtered {
        format!(
            "筛选命中 {visible_rows} 条  ·  文件 {files}  ·  总错误 {errors}  ·  总警告 {warnings}"
        )
    } else {
        format!("发现 {visible_rows} 个问题  ·  文件 {files}  ·  错误 {errors}  ·  警告 {warnings}")
    }
}

pub(super) fn result_column_widths(client_width: i32, scale_factor: f64) -> [isize; 4] {
    let available = client_width.max(4);
    let path = (available * 20 / 100).max(1);
    let name = (available * 26 / 100).max(1);
    let desired_size = (92.0 * scale_factor).round() as i32;
    let remaining = (available - path - name).max(2);
    let size = desired_size.clamp(1, remaining - 1);
    let result = (available - path - name - size).max(1);
    [path as isize, name as isize, result as isize, size as isize]
}

pub(super) fn progress_text(progress: InspectProgress) -> String {
    match progress.stage {
        InspectStage::Enumerating => format!("正在枚举文件… 已发现 {}", progress.current),
        InspectStage::CheckingFiles => match progress.total {
            Some(total) if total > 0 => {
                format!("正在检查文件 {}/{}…", progress.current, total)
            }
            _ => "正在检查文件…".to_owned(),
        },
        InspectStage::CheckingDuplicates => match progress.total {
            Some(total) if total > 0 => {
                format!("正在校验重复文件 {}/{}…", progress.current, total)
            }
            _ => "正在校验重复文件…".to_owned(),
        },
        InspectStage::Summarizing => "正在汇总检查结果…".to_owned(),
    }
}

pub(super) fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or((".", path))
}

fn top_directories(report: &Report) -> BTreeSet<&str> {
    report
        .files
        .iter()
        .filter_map(|f| f.path.split_once('/').map(|p| p.0))
        .collect()
}
fn category_for<'a>(path: &'a str, dirs: &BTreeSet<&str>) -> &'a str {
    let first = path.split('/').next().unwrap_or_default();
    if dirs.contains(first) { first } else { "root" }
}

pub(super) fn categories(report: &Report) -> Vec<String> {
    let dirs = top_directories(report);
    let names = report
        .files
        .iter()
        .map(|f| f.path.as_str())
        .chain(report.issues.iter().map(|i| i.path.as_str()))
        .map(|path| category_for(path, &dirs))
        .collect::<BTreeSet<_>>();
    std::iter::once("全部")
        .chain(names)
        .map(str::to_owned)
        .collect()
}

fn color_ref(rgb: u32) -> u32 {
    ((rgb & 0xff) << 16) | (rgb & 0x00ff00) | ((rgb >> 16) & 0xff)
}

/// High-contrast semantic palette with subtle zebra striping for clean rows.
fn semantic_row_color(
    severity: Option<Severity>,
    issue_code: Option<&str>,
    row_index: usize,
) -> (u32, u32) {
    let (bg_rgb, fg_rgb) = match severity {
        None => {
            let bg = if row_index.is_multiple_of(2) {
                0xffffff
            } else {
                0xf6f8fb
            };
            (bg, 0x1f2937)
        }
        Some(Severity::Error) => {
            let bg = match issue_code {
                Some("tampered-log" | "invalid-signature" | "path-too-long") => 0xf9d6d6,
                _ => 0xfde8e8,
            };
            (bg, 0x7f1d1d)
        }
        Some(Severity::Warning) => (0xfef3c7, 0x78350f),
        Some(Severity::Info) => (0xe0f2fe, 0x0c4a6e),
    };
    (color_ref(bg_rgb), color_ref(fg_rgb))
}

pub(super) fn format_copy_row(path: &str, result: &str) -> String {
    match (path.is_empty(), result.is_empty()) {
        (true, true) => String::new(),
        (false, true) => path.to_owned(),
        (true, false) => result.to_owned(),
        (false, false) => format!("{path}\t{result}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileEntry;

    #[test]
    fn root_and_album_diagnostics_survive_filters_and_show_all() {
        let mut r = sample_report();
        r.issues.push(Issue::new(
            Severity::Error,
            "cd-format-mismatch",
            "CDs/Album",
            "album",
        ));
        r.issues.push(Issue::new(
            Severity::Error,
            "video-language",
            "Ep01.mkv",
            "video",
        ));
        r.issues.push(Issue::new(
            Severity::Warning,
            "episode-numbering",
            "SPs",
            "missing",
        ));
        for show in [false, true] {
            let rows = |cat| build_rows(&r, cat, show, SeverityFilter::All, "", None);
            assert_eq!(rows("root")[0].full_path, "Ep01.mkv");
            assert_eq!(rows("CDs").len(), 2);
            assert_eq!(rows("SPs").len(), 2);
            assert_eq!(rows("全部").len(), 5);
        }
    }

    fn sample_report() -> Report {
        Report {
            input: "demo".into(),
            kind: "directory".into(),
            files: vec![
                FileEntry {
                    path: "CDs/Disc.cue".into(),
                    size: 512,
                    ..Default::default()
                },
                FileEntry {
                    path: "Ep01.mkv".into(),
                    size: 2048,
                    ..Default::default()
                },
                FileEntry {
                    path: "SPs/NCOP.mkv".into(),
                    size: 1024,
                    ..Default::default()
                },
            ],
            issues: vec![
                Issue::new(
                    Severity::Error,
                    "cue-encoding",
                    "CDs/Disc.cue",
                    "CUE 不是 UTF-8",
                ),
                Issue::new(
                    Severity::Warning,
                    "invalid-name",
                    "SPs/NCOP.mkv",
                    "命名警告",
                ),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn result_columns_fill_client_width_at_scaled_dpi() {
        let widths = result_column_widths(843, 1.5);
        assert_eq!(widths, [168, 219, 318, 138]);
        assert_eq!(widths.iter().sum::<isize>(), 843);
    }

    #[test]
    fn result_columns_keep_each_column_visible_on_a_tiny_client() {
        let widths = result_column_widths(3, 1.5);
        assert_eq!(widths, [1, 1, 1, 1]);
    }

    #[test]
    fn formats_context_menu_copy_row() {
        assert_eq!(
            format_copy_row("CDs/Disc.cue", "CUE 缺少 UTF-8 BOM"),
            "CDs/Disc.cue\tCUE 缺少 UTF-8 BOM"
        );
        assert_eq!(format_copy_row("CDs/Disc.cue", ""), "CDs/Disc.cue");
        assert_eq!(format_copy_row("", "全局警告"), "全局警告");
        assert_eq!(format_copy_row("", ""), "");
    }

    #[test]
    fn filters_by_severity_and_query_and_sorts_by_size() {
        let report = sample_report();
        let errors = build_rows(&report, "全部", false, SeverityFilter::ErrorsOnly, "", None);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].full_path, "CDs/Disc.cue");

        let queried = build_rows(&report, "全部", true, SeverityFilter::All, "ncop", None);
        assert_eq!(queried.len(), 1);
        assert_eq!(queried[0].full_path, "SPs/NCOP.mkv");

        let by_size_desc = build_rows(
            &report,
            "全部",
            true,
            SeverityFilter::All,
            "",
            Some(SortOrder {
                column: 3,
                ascending: false,
            }),
        );
        let sizes = by_size_desc
            .iter()
            .map(|r| r.size_bytes)
            .collect::<Vec<_>>();
        assert_eq!(sizes, [2048, 1024, 512]);
    }

    #[test]
    fn status_summary_distinguishes_all_green_and_show_all() {
        let mut clean = sample_report();
        clean.issues.clear();
        assert!(status_summary(&clean, 3, true, false).contains("状态正常 (All Green)"));
        assert!(status_summary(&clean, 3, true, false).contains("共 3 个文件"));

        let dirty = sample_report();
        assert!(status_summary(&dirty, 3, true, false).contains("显示 3 / 3 个文件"));
        assert!(status_summary(&dirty, 1, false, true).contains("筛选命中 1 条"));
    }
}
