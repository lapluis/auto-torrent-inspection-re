//! Pure presentation, formatting, color, and column layout helpers for the desktop UI.
use crate::{
    inspect::{InspectProgress, InspectStage},
    model::{FileEntry, Issue, Report},
};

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

pub(super) fn worst_issue<'a>(report: &'a Report, path: &str) -> Option<&'a Issue> {
    report
        .issues
        .iter()
        .filter(|issue| issue.path == path)
        .max_by_key(|issue| issue.severity)
}

pub(super) fn file_result(report: &Report, file: &FileEntry) -> String {
    let mut parts = file.details.iter().map(String::as_str).collect::<Vec<_>>();
    parts.extend(
        report
            .issues
            .iter()
            .filter(|issue| issue.path == file.path)
            .map(|issue| issue.message.as_str()),
    );
    parts.join("; ")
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

pub(super) fn category_matches(path: &str, category: &str) -> bool {
    category == "全部" || path.split('/').next().unwrap_or("root") == category
}

pub(super) fn categories(report: &Report) -> Vec<String> {
    let mut result = vec!["全部".to_owned()];
    let mut names = report
        .files
        .iter()
        .map(|file| {
            file.path
                .split_once('/')
                .map(|parts| parts.0)
                .unwrap_or("root")
                .to_owned()
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    result.extend(names);
    result
}

fn issue_rgb(issue: Option<&Issue>) -> u32 {
    match issue.map(|issue| issue.code) {
        None => 0x92aaf3,
        Some("empty-file") => 0xcad7ce,
        Some("path-too-long") => 0xff0a32,
        Some("unexpected-character") => 0x2e373b,
        Some("invalid-signature") => 0x009933,
        Some("tampered-log") => 0x8b4513,
        Some("cue-encoding") => 0x51559b,
        Some("cue-no-bom") => 0xfbbc05,
        Some("cue-missing-audio") => 0xff6538,
        Some("flac-compression") => 0xcfd8dc,
        Some("invalid-series-name" | "invalid-season-name") => 0xba55d3,
        Some(_) => 0xfb9966,
    }
}

fn color_ref(rgb: u32) -> u32 {
    ((rgb & 0xff) << 16) | (rgb & 0x00ff00) | ((rgb >> 16) & 0xff)
}

pub(super) fn issue_color(issue: Option<&Issue>) -> (u32, u32) {
    let rgb = issue_rgb(issue);
    let red = (rgb >> 16) & 0xff;
    let green = (rgb >> 8) & 0xff;
    let blue = rgb & 0xff;
    let luminance = red * 299 + green * 587 + blue * 114;
    let foreground = if luminance < 100_000 {
        0xffffff
    } else {
        0x181b20
    };
    (color_ref(rgb), color_ref(foreground))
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
    use super::{format_copy_row, result_column_widths};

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
}
