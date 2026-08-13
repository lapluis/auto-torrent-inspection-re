//! Slint desktop front-end. Inspection logic remains independent from the UI.
use crate::{
    inspect_path,
    model::{Issue, Report, Severity},
    util::human_size,
};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageLevel};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

slint::include_modules!();

#[derive(Default)]
struct AppState {
    current_path: Option<PathBuf>,
    report: Option<Report>,
}

fn issue_color(issue: Option<&Issue>) -> Color {
    let rgb = match issue.map(|x| x.code) {
        None => 0x92aaf3,
        Some("empty-file") => 0xcad7ce,
        Some("path-too-long") => 0xff0a32,
        Some("unexpected-character") => 0x2e373b,
        Some("invalid-signature") => 0x009933,
        Some("cue-encoding") => 0x51559b,
        Some("cue-no-bom") => 0xfbbc05,
        Some("cue-missing-audio") => 0xff6538,
        Some("flac-compression") => 0xcfd8dc,
        Some("invalid-series-name" | "invalid-season-name") => 0xba55d3,
        Some(_) => 0xfb9966,
    };
    Color::from_rgb_u8(
        ((rgb >> 16) & 0xff) as u8,
        ((rgb >> 8) & 0xff) as u8,
        (rgb & 0xff) as u8,
    )
}

fn foreground(background: Color) -> Color {
    let luminance = background.red() as u32 * 299
        + background.green() as u32 * 587
        + background.blue() as u32 * 114;
    if luminance < 100_000 {
        Color::from_rgb_u8(255, 255, 255)
    } else {
        Color::from_rgb_u8(24, 27, 32)
    }
}

fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or((".", path))
}

fn category_matches(path: &str, category: &str) -> bool {
    category == "全部" || path.split('/').next().unwrap_or("root") == category
}

fn categories(report: &Report) -> Vec<SharedString> {
    let mut result = vec![SharedString::from("全部")];
    let mut names = report
        .files
        .iter()
        .map(|file| {
            file.path
                .split_once('/')
                .map(|x| x.0)
                .unwrap_or("root")
                .to_owned()
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    result.extend(names.into_iter().map(SharedString::from));
    result
}

fn selected_category(ui: &MainWindow) -> String {
    let index = ui.get_category_index().max(0) as usize;
    ui.get_categories()
        .row_data(index)
        .map(|x| x.to_string())
        .unwrap_or_else(|| "全部".to_string())
}

fn update_rows(ui: &MainWindow, state: &AppState) {
    let Some(report) = &state.report else {
        ui.set_rows(ModelRc::new(VecModel::<ResultRow>::default()));
        return;
    };
    let show_all = ui.get_show_all();
    let category = selected_category(ui);
    let mut rows = Vec::new();

    if show_all {
        for file in report
            .files
            .iter()
            .filter(|file| category_matches(&file.path, &category))
        {
            let issue = report.issues.iter().find(|x| x.path == file.path);
            let (path, name) = split_path(&file.path);
            let background = issue_color(issue);
            rows.push(ResultRow {
                path: path.into(),
                name: issue
                    .map(|x| format!("{name}  [{}]", x.message))
                    .unwrap_or_else(|| name.to_owned())
                    .into(),
                size: human_size(file.size).into(),
                background,
                foreground: foreground(background),
            });
        }
    } else {
        for issue in report.issues.iter().filter(|issue| {
            issue.severity != Severity::Info && category_matches(&issue.path, &category)
        }) {
            let file = report.files.iter().find(|x| x.path == issue.path);
            let (path, name, size) = file.map_or_else(
                || ("", issue.path.as_str(), String::new()),
                |file| {
                    let (path, name) = split_path(&file.path);
                    (path, name, human_size(file.size))
                },
            );
            let background = issue_color(Some(issue));
            rows.push(ResultRow {
                path: path.into(),
                name: format!("{name}  [{}]", issue.message).into(),
                size: size.into(),
                background,
                foreground: foreground(background),
            });
        }
    }

    let row_count = rows.len();
    ui.set_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_status_text(
        if row_count == 0 {
            "状态正常, All Green".to_string()
        } else {
            format!(
                "发现 {row_count} 个问题  ·  文件 {}  ·  错误 {}  ·  警告 {}",
                report.files.len(),
                report.error_count(),
                report.warning_count()
            )
        }
        .into(),
    );
}

fn inspect_current(ui: &MainWindow, state: &Rc<RefCell<AppState>>) {
    let Some(path) = state.borrow().current_path.clone() else {
        return;
    };
    ui.set_busy(true);
    ui.set_status_text("正在检查，请稍候…".into());

    match inspect_path(&path, true) {
        Ok(report) => {
            let torrent_mode = report.kind == "torrent";
            let has_duplicates = !report.duplicates.is_empty();
            let title = report
                .torrent
                .as_ref()
                .map(|x| x.name.clone())
                .unwrap_or_else(|| path.display().to_string());
            ui.set_categories(ModelRc::new(VecModel::from(categories(&report))));
            ui.set_category_index(0);
            ui.set_info_label(if torrent_mode { "Tracker" } else { "Fonts" }.into());
            ui.set_torrent_mode(torrent_mode);
            ui.set_has_duplicates(has_duplicates);
            ui.set_loaded(true);
            ui.set_current_path(path.display().to_string().into());
            ui.set_window_title(format!("Auto Torrent Inspection — {title}").into());
            state.borrow_mut().report = Some(report);
            update_rows(ui, &state.borrow());
        }
        Err(error) => {
            MessageDialog::new()
                .set_level(MessageLevel::Error)
                .set_title("载入失败")
                .set_description(error)
                .set_buttons(MessageButtons::Ok)
                .show();
            ui.set_status_text("载入失败".into());
        }
    }
    ui.set_busy(false);
}

fn show_info(state: &AppState) {
    let Some(report) = &state.report else { return };
    let (title, body) = if let Some(meta) = &report.torrent {
        (
            "Tracker",
            format!(
                "{}\n\nMagnet:\n{}",
                meta.trackers
                    .iter()
                    .map(|tier| tier.join("\n"))
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                meta.magnet
            ),
        )
    } else {
        (
            "Fonts / ASS",
            format!(
                "使用字体:\n{}\n\nStyle 警告:\n{}\n\n非标准标签:\n{}",
                report.ass.used_fonts.join("\n"),
                report.ass.style_warnings.join("\n"),
                report.ass.unexpected_tags.join("\n")
            ),
        )
    };
    MessageDialog::new()
        .set_level(MessageLevel::Info)
        .set_title(title)
        .set_description(body)
        .set_buttons(MessageButtons::Ok)
        .show();
}

fn show_duplicates(state: &AppState) {
    let Some(report) = &state.report else { return };
    let body = report
        .duplicates
        .iter()
        .map(|group| {
            format!(
                "{} / {}\n{}",
                human_size(group.size),
                group
                    .crc32c
                    .map_or("CRC 未计算".into(), |crc| format!("CRC32C {crc:08X}")),
                group.files.join("\n")
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    MessageDialog::new()
        .set_level(MessageLevel::Info)
        .set_title("重复文件")
        .set_description(body)
        .set_buttons(MessageButtons::Ok)
        .show();
}

fn show_tree(state: &AppState) {
    let Some(report) = &state.report else { return };
    let mut body = report
        .files
        .iter()
        .map(|file| format!("{}  ({})", file.path, human_size(file.size)))
        .collect::<Vec<_>>()
        .join("\n");
    if body.len() > 30_000 {
        body.truncate(30_000);
        body.push_str("\n…");
    }
    MessageDialog::new()
        .set_level(MessageLevel::Info)
        .set_title("种子结构")
        .set_description(body)
        .set_buttons(MessageButtons::Ok)
        .show();
}

pub fn run(initial_path: Option<PathBuf>) -> Result<(), String> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .select()
        .map_err(|error| error.to_string())?;
    let ui = MainWindow::new().map_err(|error| error.to_string())?;
    let state = Rc::new(RefCell::new(AppState {
        current_path: initial_path,
        report: None,
    }));

    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.window().on_winit_window_event(move |_, event| {
            if let WindowEvent::DroppedFile(path) = event {
                state.borrow_mut().current_path = Some(path.clone());
                if let Some(ui) = weak.upgrade() {
                    inspect_current(&ui, &state);
                }
            }
            EventResult::Propagate
        });
    }

    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_load_file(move || {
            let Some(path) = FileDialog::new()
                .set_title("载入 torrent 文件")
                .add_filter("Torrent 文件", &["torrent"])
                .pick_file()
            else {
                return;
            };
            state.borrow_mut().current_path = Some(path);
            if let Some(ui) = weak.upgrade() {
                inspect_current(&ui, &state);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_load_folder(move || {
            let Some(path) = FileDialog::new().set_title("载入目录").pick_folder() else {
                return;
            };
            state.borrow_mut().current_path = Some(path);
            if let Some(ui) = weak.upgrade() {
                inspect_current(&ui, &state);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_refresh(move || {
            if let Some(ui) = weak.upgrade() {
                inspect_current(&ui, &state);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_filters_changed(move || {
            if let Some(ui) = weak.upgrade() {
                update_rows(&ui, &state.borrow());
            }
        });
    }
    {
        let state = state.clone();
        ui.on_show_info(move || show_info(&state.borrow()));
    }
    {
        let state = state.clone();
        ui.on_show_duplicates(move || show_duplicates(&state.borrow()));
    }
    {
        let state = state.clone();
        ui.on_show_tree(move || show_tree(&state.borrow()));
    }

    if state.borrow().current_path.is_some() {
        inspect_current(&ui, &state);
    }
    ui.run().map_err(|error| error.to_string())
}

pub fn show_error(message: &str) {
    MessageDialog::new()
        .set_level(MessageLevel::Error)
        .set_title("ATI")
        .set_description(message)
        .set_buttons(MessageButtons::Ok)
        .show();
}
