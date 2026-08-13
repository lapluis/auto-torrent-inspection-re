//! Dependency-free Win32 front-end modelled after the original ATI WinForms UI.
use crate::{
    inspect_path,
    model::{Issue, Report, Severity},
    util::human_size,
};
use std::{
    ffi::{OsStr, c_void},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Mutex, OnceLock},
};

type Hwnd = *mut c_void;
type Handle = *mut c_void;
type Wparam = usize;
type Lparam = isize;
type Lresult = isize;

const WM_CREATE: u32 = 0x0001;
const WM_SIZE: u32 = 0x0005;
const WM_COMMAND: u32 = 0x0111;
const WM_NOTIFY: u32 = 0x004e;
const WM_DROPFILES: u32 = 0x0233;
const WM_DESTROY: u32 = 0x0002;
const WM_SETFONT: u32 = 0x0030;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf0000;
const WS_VISIBLE: u32 = 0x10000000;
const WS_CHILD: u32 = 0x40000000;
const WS_BORDER: u32 = 0x00800000;
const WS_VSCROLL: u32 = 0x00200000;
const BS_AUTOCHECKBOX: u32 = 3;
const CBS_DROPDOWNLIST: u32 = 3;
const LVS_REPORT: u32 = 1;
const LVS_SINGLESEL: u32 = 4;
const LVS_SHOWSELALWAYS: u32 = 8;
const CW_USEDEFAULT: i32 = i32::MIN;
const SW_HIDE: i32 = 0;
const SW_SHOW: i32 = 5;
const COLOR_WINDOW: usize = 5;
const IDC_ARROW: usize = 32512;

const ID_LOAD: usize = 1001;
const ID_REFRESH: usize = 1002;
const ID_INFO: usize = 1003;
const ID_CATEGORY: usize = 1004;
const ID_COMPARE: usize = 1005;
const ID_TREE: usize = 1006;
const ID_SHOW_ALL: usize = 1007;
const ID_FIX_CUE: usize = 1008;
const ID_LIST: usize = 1010;
const ID_STATUS: usize = 1011;

const BM_GETCHECK: u32 = 0x00f0;
const BST_CHECKED: isize = 1;
const LVM_FIRST: u32 = 0x1000;
const LVM_DELETEALLITEMS: u32 = LVM_FIRST + 9;
const LVM_INSERTITEMW: u32 = LVM_FIRST + 77;
const LVM_SETITEMTEXTW: u32 = LVM_FIRST + 116;
const LVM_INSERTCOLUMNW: u32 = LVM_FIRST + 97;
const LVM_SETCOLUMNWIDTH: u32 = LVM_FIRST + 30;
const LVM_SETEXTENDEDLISTVIEWSTYLE: u32 = LVM_FIRST + 54;
const LVS_EX_GRIDLINES: usize = 1;
const LVS_EX_FULLROWSELECT: usize = 0x20;
const LVS_EX_DOUBLEBUFFER: usize = 0x10000;
const LVIF_TEXT: u32 = 1;
const LVCF_FMT: u32 = 1;
const LVCF_WIDTH: u32 = 2;
const LVCF_TEXT: u32 = 4;
const NM_CUSTOMDRAW: i32 = -12;
const CDDS_PREPAINT: u32 = 1;
const CDDS_ITEMPREPAINT: u32 = 0x10001;
const CDRF_DODEFAULT: Lresult = 0;
const CDRF_NOTIFYITEMDRAW: Lresult = 0x20;

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct WndClass {
    style: u32,
    wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, Wparam, Lparam) -> Lresult>,
    cls_extra: i32,
    wnd_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu_name: *const u16,
    class_name: *const u16,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: Wparam,
    lparam: Lparam,
    time: u32,
    point: Point,
    private: u32,
}

#[repr(C)]
struct InitCommonControlsEx {
    size: u32,
    classes: u32,
}

#[repr(C)]
struct LvColumn {
    mask: u32,
    fmt: i32,
    width: i32,
    text: *mut u16,
    text_max: i32,
    sub_item: i32,
}

#[repr(C)]
struct LvItem {
    mask: u32,
    item: i32,
    sub_item: i32,
    state: u32,
    state_mask: u32,
    text: *mut u16,
    text_max: i32,
    image: i32,
    data: isize,
}

#[repr(C)]
struct NmHdr {
    hwnd_from: Hwnd,
    id_from: usize,
    code: u32,
}

#[repr(C)]
struct NmCustomDraw {
    header: NmHdr,
    draw_stage: u32,
    hdc: Handle,
    rect: Rect,
    item_spec: usize,
    item_state: u32,
    item_data: isize,
}

#[repr(C)]
struct NmListViewCustomDraw {
    custom: NmCustomDraw,
    text_color: u32,
    background_color: u32,
}

#[repr(C)]
struct OpenFileName {
    size: u32,
    owner: Hwnd,
    instance: Handle,
    filter: *const u16,
    custom_filter: *mut u16,
    max_custom_filter: u32,
    filter_index: u32,
    file: *mut u16,
    max_file: u32,
    file_title: *mut u16,
    max_file_title: u32,
    initial_dir: *const u16,
    title: *const u16,
    flags: u32,
    file_offset: u16,
    file_extension: u16,
    default_extension: *const u16,
    custom_data: isize,
    hook: *mut c_void,
    template_name: *const u16,
    reserved: *mut c_void,
    reserved_u32: u32,
    flags_ex: u32,
}

#[derive(Default)]
struct UiState {
    current_path: Option<PathBuf>,
    report: Option<Report>,
    row_colors: Vec<u32>,
}

static STATE: OnceLock<Mutex<UiState>> = OnceLock::new();
static GUI_FONT: OnceLock<usize> = OnceLock::new();

#[link(name = "user32")]
unsafe extern "system" {}
#[link(name = "shell32")]
unsafe extern "system" {}
#[link(name = "comctl32")]
unsafe extern "system" {}
#[link(name = "comdlg32")]
unsafe extern "system" {}
#[link(name = "gdi32")]
unsafe extern "system" {}

unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn RegisterClassW(class: *const WndClass) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Hwnd,
        menu: Handle,
        instance: Handle,
        param: Handle,
    ) -> Hwnd;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: Wparam, lparam: Lparam) -> Lresult;
    fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
    fn UpdateWindow(hwnd: Hwnd) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> Lresult;
    fn PostQuitMessage(code: i32);
    fn LoadCursorW(instance: Handle, name: *const u16) -> Handle;
    fn MoveWindow(hwnd: Hwnd, x: i32, y: i32, width: i32, height: i32, repaint: i32) -> i32;
    fn GetDlgItem(parent: Hwnd, id: i32) -> Hwnd;
    fn SetWindowTextW(hwnd: Hwnd, text: *const u16) -> i32;
    fn SendMessageW(hwnd: Hwnd, msg: u32, wparam: Wparam, lparam: Lparam) -> Lresult;
    fn MessageBoxW(hwnd: Hwnd, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn DragAcceptFiles(hwnd: Hwnd, accept: i32);
    fn DragQueryFileW(drop: Handle, file: u32, path: *mut u16, capacity: u32) -> u32;
    fn DragFinish(drop: Handle);
    fn EnableWindow(hwnd: Hwnd, enabled: i32) -> i32;
    fn GetStockObject(object: i32) -> Handle;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike_out: u32,
        charset: u32,
        output_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> Handle;
    fn InitCommonControlsEx(init: *const InitCommonControlsEx) -> i32;
    fn GetOpenFileNameW(file_name: *mut OpenFileName) -> i32;
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain(Some(0)).collect()
}

unsafe fn item(parent: Hwnd, id: usize) -> Hwnd {
    unsafe { GetDlgItem(parent, id as i32) }
}

unsafe fn set_text(hwnd: Hwnd, text: &str) {
    unsafe { SetWindowTextW(hwnd, wide(text).as_ptr()) };
}

unsafe fn child(parent: Hwnd, class: &str, title: &str, style: u32, id: usize) -> Hwnd {
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            wide(class).as_ptr(),
            wide(title).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            10,
            10,
            parent,
            id as Handle,
            GetModuleHandleW(null()),
            null_mut(),
        )
    };
    let font = *GUI_FONT.get().unwrap() as Handle;
    unsafe { SendMessageW(hwnd, WM_SETFONT, font as usize, 1) };
    hwnd
}

unsafe fn add_column(list: Hwnd, index: usize, title: &str, width: i32) {
    let mut text = wide(title);
    let mut column = LvColumn {
        mask: LVCF_FMT | LVCF_WIDTH | LVCF_TEXT,
        fmt: 0,
        width,
        text: text.as_mut_ptr(),
        text_max: text.len() as i32,
        sub_item: index as i32,
    };
    unsafe {
        SendMessageW(
            list,
            LVM_INSERTCOLUMNW,
            index,
            &mut column as *mut LvColumn as Lparam,
        )
    };
}

unsafe fn add_row(list: Hwnd, row: usize, columns: [&str; 3]) {
    // A report-mode ListView may fail to materialize an item whose primary
    // subitem is an empty string on older common-controls versions. Insert a
    // single space, which renders identically to the original blank root path.
    let primary = if columns[0].is_empty() {
        " "
    } else {
        columns[0]
    };
    let columns = [primary, columns[1], columns[2]];
    for (column, value) in columns.into_iter().enumerate() {
        let mut text = wide(value);
        let mut entry = LvItem {
            mask: LVIF_TEXT,
            item: row as i32,
            sub_item: column as i32,
            state: 0,
            state_mask: 0,
            text: text.as_mut_ptr(),
            text_max: text.len() as i32,
            image: 0,
            data: 0,
        };
        unsafe {
            SendMessageW(
                list,
                if column == 0 {
                    LVM_INSERTITEMW
                } else {
                    LVM_SETITEMTEXTW
                },
                row,
                &mut entry as *mut LvItem as Lparam,
            )
        };
    }
}

fn color_for(issue: Option<&Issue>) -> u32 {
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
    ((rgb & 0xff) << 16) | (rgb & 0x00ff00) | ((rgb >> 16) & 0xff)
}

fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

unsafe fn populate(hwnd: Hwnd) {
    let show_all =
        unsafe { SendMessageW(item(hwnd, ID_SHOW_ALL), BM_GETCHECK, 0, 0) } == BST_CHECKED;
    let state = STATE.get().unwrap().lock().unwrap();
    let Some(_) = &state.report else {
        return;
    };
    let list = unsafe { item(hwnd, ID_LIST) };
    unsafe { SendMessageW(list, LVM_DELETEALLITEMS, 0, 0) };
    drop(state);

    let mut state = STATE.get().unwrap().lock().unwrap();
    state.row_colors.clear();
    let report = state.report.as_ref().unwrap().clone();
    let mut row = 0;
    if show_all {
        for file in &report.files {
            let issue = report.issues.iter().find(|x| x.path == file.path);
            let (path, name) = split_path(&file.path);
            let shown_name = issue
                .map(|x| format!("{name}  [{}]", x.message))
                .unwrap_or_else(|| name.to_string());
            let size = human_size(file.size);
            unsafe { add_row(list, row, [path, &shown_name, &size]) };
            state.row_colors.push(color_for(issue));
            row += 1;
        }
    } else {
        for issue in report
            .issues
            .iter()
            .filter(|x| x.severity != Severity::Info)
        {
            let file = report.files.iter().find(|x| x.path == issue.path);
            let (path, name, size) = if let Some(file) = file {
                let (path, name) = split_path(&file.path);
                (path, name, human_size(file.size))
            } else {
                ("", issue.path.as_str(), String::new())
            };
            let shown_name = format!("{name}  [{}]", issue.message);
            unsafe { add_row(list, row, [path, &shown_name, &size]) };
            state.row_colors.push(color_for(Some(issue)));
            row += 1;
        }
    }
    let status = if row == 0 {
        "状态正常, All Green".to_string()
    } else {
        format!(
            "发现 {row} 个问题  |  文件 {}  错误 {}  警告 {}",
            report.files.len(),
            report.error_count(),
            report.warning_count()
        )
    };
    unsafe { set_text(item(hwnd, ID_STATUS), &status) };
}

unsafe fn inspect_current(hwnd: Hwnd) {
    let path = STATE.get().unwrap().lock().unwrap().current_path.clone();
    let Some(path) = path else {
        return;
    };
    unsafe { set_text(item(hwnd, ID_STATUS), "正在检查，请稍候…") };
    match inspect_path(&path, true) {
        Ok(report) => {
            let kind = report.kind.clone();
            let has_duplicates = !report.duplicates.is_empty();
            let title = report
                .torrent
                .as_ref()
                .map(|x| x.name.clone())
                .unwrap_or_else(|| path.display().to_string());
            STATE.get().unwrap().lock().unwrap().report = Some(report);
            unsafe {
                EnableWindow(item(hwnd, ID_REFRESH), 1);
                EnableWindow(item(hwnd, ID_INFO), 1);
                set_text(
                    item(hwnd, ID_INFO),
                    if kind == "torrent" {
                        "Tracker"
                    } else {
                        "Fonts"
                    },
                );
                ShowWindow(
                    item(hwnd, ID_COMPARE),
                    if has_duplicates { SW_SHOW } else { SW_HIDE },
                );
                ShowWindow(
                    item(hwnd, ID_TREE),
                    if kind == "torrent" { SW_SHOW } else { SW_HIDE },
                );
                set_text(hwnd, &format!("Auto Torrent Inspection (Rust) - {title}"));
                populate(hwnd);
            }
        }
        Err(error) => unsafe {
            MessageBoxW(hwnd, wide(error).as_ptr(), wide("载入失败").as_ptr(), 0x10);
            set_text(item(hwnd, ID_STATUS), "载入失败");
        },
    }
}

unsafe fn browse(hwnd: Hwnd) {
    let mut file = vec![0u16; 32768];
    let filter = wide("Torrent 文件 (*.torrent)\0*.torrent\0所有文件 (*.*)\0*.*\0");
    let title = wide("载入 torrent 文件（目录也可直接拖入窗口）");
    let mut dialog: OpenFileName = unsafe { std::mem::zeroed() };
    dialog.size = size_of::<OpenFileName>() as u32;
    dialog.owner = hwnd;
    dialog.filter = filter.as_ptr();
    dialog.file = file.as_mut_ptr();
    dialog.max_file = file.len() as u32;
    dialog.title = title.as_ptr();
    dialog.flags = 0x0000_0800 | 0x0000_1000 | 0x0008_0000;
    if unsafe { GetOpenFileNameW(&mut dialog) } != 0 {
        let len = file.iter().position(|x| *x == 0).unwrap_or(file.len());
        STATE.get().unwrap().lock().unwrap().current_path =
            Some(PathBuf::from(String::from_utf16_lossy(&file[..len])));
        unsafe { inspect_current(hwnd) };
    }
}

unsafe fn show_info(hwnd: Hwnd) {
    let state = STATE.get().unwrap().lock().unwrap();
    let Some(report) = &state.report else {
        return;
    };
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
    unsafe { MessageBoxW(hwnd, wide(body).as_ptr(), wide(title).as_ptr(), 0x40) };
}

unsafe fn show_duplicates(hwnd: Hwnd) {
    let state = STATE.get().unwrap().lock().unwrap();
    let Some(report) = &state.report else {
        return;
    };
    let text = report
        .duplicates
        .iter()
        .map(|x| {
            format!(
                "{} / {}\n{}",
                human_size(x.size),
                x.crc32c
                    .map_or("CRC 未计算".into(), |c| format!("CRC32C {c:08X}")),
                x.files.join("\n")
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    unsafe { MessageBoxW(hwnd, wide(text).as_ptr(), wide("重复文件").as_ptr(), 0x40) };
}

unsafe fn show_tree(hwnd: Hwnd) {
    let state = STATE.get().unwrap().lock().unwrap();
    let Some(report) = &state.report else {
        return;
    };
    let mut text = report
        .files
        .iter()
        .map(|x| format!("{}  ({})", x.path, human_size(x.size)))
        .collect::<Vec<_>>()
        .join("\n");
    if text.len() > 30_000 {
        text.truncate(30_000);
        text.push_str("\n…");
    }
    unsafe { MessageBoxW(hwnd, wide(text).as_ptr(), wide("种子结构").as_ptr(), 0x40) };
}

unsafe extern "system" fn wnd_proc(
    hwnd: Hwnd,
    msg: u32,
    wparam: Wparam,
    lparam: Lparam,
) -> Lresult {
    match msg {
        WM_CREATE => {
            unsafe {
                child(hwnd, "BUTTON", "载入", 0, ID_LOAD);
                let refresh = child(hwnd, "BUTTON", "刷新", 0, ID_REFRESH);
                let info = child(hwnd, "BUTTON", "Tracker", 0, ID_INFO);
                child(hwnd, "COMBOBOX", "", CBS_DROPDOWNLIST, ID_CATEGORY);
                child(hwnd, "BUTTON", "对比", 0, ID_COMPARE);
                child(hwnd, "BUTTON", "查看结构", 0, ID_TREE);
                child(hwnd, "BUTTON", "显示全部", BS_AUTOCHECKBOX, ID_SHOW_ALL);
                let cue = child(hwnd, "BUTTON", "修复 CUE", BS_AUTOCHECKBOX, ID_FIX_CUE);
                let list = child(
                    hwnd,
                    "SysListView32",
                    "",
                    WS_BORDER | WS_VSCROLL | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS,
                    ID_LIST,
                );
                child(hwnd, "STATIC", "等待载入文件或目录", WS_BORDER, ID_STATUS);
                EnableWindow(refresh, 0);
                EnableWindow(info, 0);
                EnableWindow(cue, 0);
                ShowWindow(item(hwnd, ID_COMPARE), SW_HIDE);
                ShowWindow(item(hwnd, ID_TREE), SW_HIDE);
                SendMessageW(
                    list,
                    LVM_SETEXTENDEDLISTVIEWSTYLE,
                    0,
                    (LVS_EX_GRIDLINES | LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as Lparam,
                );
                add_column(list, 0, "路径", 200);
                add_column(list, 1, "文件名", 350);
                add_column(list, 2, "大小", 90);
                DragAcceptFiles(hwnd, 1);
            }
            0
        }
        WM_SIZE => {
            let width = (lparam as u32 & 0xffff) as i32;
            let height = ((lparam as u32 >> 16) & 0xffff) as i32;
            let sidebar = 105;
            unsafe {
                MoveWindow(item(hwnd, ID_LOAD), 12, 12, 87, 33, 1);
                MoveWindow(item(hwnd, ID_REFRESH), 12, 53, 87, 33, 1);
                MoveWindow(item(hwnd, ID_INFO), 12, 94, 87, 33, 1);
                MoveWindow(item(hwnd, ID_CATEGORY), 12, 135, 87, 27, 1);
                MoveWindow(item(hwnd, ID_COMPARE), 12, 177, 87, 33, 1);
                MoveWindow(item(hwnd, ID_TREE), 12, (height - 116).max(220), 87, 33, 1);
                MoveWindow(
                    item(hwnd, ID_SHOW_ALL),
                    13,
                    (height - 76).max(260),
                    87,
                    22,
                    1,
                );
                MoveWindow(
                    item(hwnd, ID_FIX_CUE),
                    13,
                    (height - 52).max(284),
                    87,
                    22,
                    1,
                );
                MoveWindow(
                    item(hwnd, ID_LIST),
                    sidebar,
                    13,
                    (width - sidebar - 12).max(260),
                    (height - 49).max(200),
                    1,
                );
                MoveWindow(item(hwnd, ID_STATUS), 0, height - 25, width, 25, 1);
                SendMessageW(
                    item(hwnd, ID_LIST),
                    LVM_SETCOLUMNWIDTH,
                    1,
                    (width - sidebar - 305).max(160) as Lparam,
                );
            }
            0
        }
        WM_COMMAND => {
            match wparam & 0xffff {
                ID_LOAD => unsafe { browse(hwnd) },
                ID_REFRESH => unsafe { inspect_current(hwnd) },
                ID_INFO => unsafe { show_info(hwnd) },
                ID_COMPARE => unsafe { show_duplicates(hwnd) },
                ID_TREE => unsafe { show_tree(hwnd) },
                ID_SHOW_ALL => unsafe { populate(hwnd) },
                _ => {}
            }
            0
        }
        WM_NOTIFY => {
            let header = unsafe { &*(lparam as *const NmHdr) };
            if header.id_from == ID_LIST && header.code as i32 == NM_CUSTOMDRAW {
                let draw = unsafe { &mut *(lparam as *mut NmListViewCustomDraw) };
                if draw.custom.draw_stage == CDDS_PREPAINT {
                    return CDRF_NOTIFYITEMDRAW;
                }
                if draw.custom.draw_stage == CDDS_ITEMPREPAINT {
                    if let Some(color) = STATE
                        .get()
                        .unwrap()
                        .lock()
                        .unwrap()
                        .row_colors
                        .get(draw.custom.item_spec)
                    {
                        draw.background_color = *color;
                        draw.text_color = 0;
                    }
                    return CDRF_DODEFAULT;
                }
            }
            0
        }
        WM_DROPFILES => {
            let drop = wparam as Handle;
            let len = unsafe { DragQueryFileW(drop, 0, null_mut(), 0) };
            let mut buffer = vec![0u16; len as usize + 1];
            unsafe {
                DragQueryFileW(drop, 0, buffer.as_mut_ptr(), buffer.len() as u32);
                DragFinish(drop);
            }
            STATE.get().unwrap().lock().unwrap().current_path = Some(PathBuf::from(
                String::from_utf16_lossy(&buffer[..len as usize]),
            ));
            unsafe { inspect_current(hwnd) };
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn run(initial_path: Option<PathBuf>) -> Result<(), String> {
    let _ = STATE.set(Mutex::new(UiState::default()));
    STATE.get().unwrap().lock().unwrap().current_path = initial_path;
    unsafe {
        let face = wide("Microsoft YaHei UI");
        let font = CreateFontW(-16, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
        let font = if font.is_null() {
            GetStockObject(17)
        } else {
            font
        };
        let _ = GUI_FONT.set(font as usize);
        InitCommonControlsEx(&InitCommonControlsEx {
            size: size_of::<InitCommonControlsEx>() as u32,
            classes: 1,
        });
        let instance = GetModuleHandleW(null());
        let class_name = wide("AtiRustWindow");
        let class = WndClass {
            style: 3,
            wnd_proc: Some(wnd_proc),
            cls_extra: 0,
            wnd_extra: 0,
            instance,
            icon: null_mut(),
            cursor: LoadCursorW(null_mut(), IDC_ARROW as *const u16),
            background: (COLOR_WINDOW + 1) as Handle,
            menu_name: null(),
            class_name: class_name.as_ptr(),
        };
        if RegisterClassW(&class) == 0 {
            return Err("无法注册 Win32 窗口类".into());
        }
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            wide("Auto Torrent Inspection (Rust)").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            700,
            520,
            null_mut(),
            null_mut(),
            instance,
            null_mut(),
        );
        if hwnd.is_null() {
            return Err("无法创建主窗口".into());
        }
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        if STATE.get().unwrap().lock().unwrap().current_path.is_some() {
            inspect_current(hwnd);
        }
        let mut message: Msg = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

pub fn show_error(message: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            wide("ATI Rust").as_ptr(),
            0x10,
        );
    }
}

#[allow(dead_code)]
fn _is_supported_input(path: &Path) -> bool {
    path.is_dir()
        || path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("torrent"))
}
