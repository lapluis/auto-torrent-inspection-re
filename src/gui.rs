//! Native Windows GUI front-end backed by Win32 common controls.
use crate::{
    inspect::{InspectControl, InspectError, InspectProgress},
    model::{FileEntry, Report},
    util::human_size,
};
use native_windows_gui as nwg;
mod file_actions;
mod search_window;
mod tree_window;
mod view_model;
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use view_model::{
    SeverityFilter, SortOrder, build_rows, categories, format_copy_row, progress_text,
    result_column_widths, status_summary,
};
use windows_sys::Win32::UI::{
    HiDpi::{DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, SetProcessDpiAwarenessContext},
    WindowsAndMessaging::{
        GetClientRect, GetWindowRect, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOZORDER,
        SendMessageW, SetWindowPos,
    },
};

const SIDEBAR: i32 = 178;
const MARGIN: i32 = 12;
const PATH_HEIGHT: i32 = 28;
const FILTER_HEIGHT: i32 = 28;
const TOOLBAR_GAP: i32 = 8;
const STATUS_HEIGHT: i32 = 24;
const MIN_WINDOW_WIDTH: i32 = 760;
const MIN_WINDOW_HEIGHT: i32 = 580;
// 12 logical pixels is the 96-DPI pixel height of the standard 9-point Windows UI font.
const UI_FONT_HEIGHT: u32 = 12;

const WM_NOTIFY: u32 = 0x004e;
const NM_CUSTOMDRAW: u32 = (-12_i32) as u32;
const CDDS_PREPAINT: u32 = 1;
const CDDS_ITEMPREPAINT: u32 = 0x0001_0001;
const CDRF_NOTIFYITEMDRAW: isize = 0x20;
const LVM_SETEXTENDEDLISTVIEWSTYLE: u32 = 0x1000 + 54;
const LVS_EX_DOUBLEBUFFER: isize = 0x0001_0000;
const VK_F5: u32 = 0x74;
const VK_ESCAPE: u32 = 0x1B;

#[repr(C)]
struct NmHdr {
    hwnd_from: *mut std::ffi::c_void,
    id_from: usize,
    code: u32,
}

#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct NmCustomDraw {
    header: NmHdr,
    draw_stage: u32,
    hdc: *mut std::ffi::c_void,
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

#[derive(Default)]
struct AppState {
    current_path: Option<PathBuf>,
    report: Option<Report>,
    row_colors: Vec<(u32, u32)>,
    row_paths: Vec<String>,
    row_results: Vec<String>,
    sort: Option<SortOrder>,
    scanning: bool,
}

/// Data exchanged between a background inspection and the UI thread.
#[derive(Default)]
struct ScanShared {
    cancel: AtomicBool,
    progress: Mutex<Option<InspectProgress>>,
    result: Mutex<Option<(PathBuf, Result<Report, InspectError>)>>,
    notice_pending: AtomicBool,
}

struct AtiApp {
    window: nwg::Window,
    load_torrent: nwg::Button,
    load_folder: nwg::Button,
    refresh: nwg::Button,
    info: nwg::Button,
    category: nwg::ComboBox<String>,
    compare: nwg::Button,
    tree: nwg::Button,
    torrent_diff: nwg::Button,
    show_all: nwg::CheckBox,
    fix_cue: nwg::Button,
    open_file: nwg::Button,
    locate_file: nwg::Button,
    file_details: nwg::Button,
    inspection_log: nwg::Button,
    current_path: nwg::TextInput,
    severity_filter: nwg::ComboBox<String>,
    filter_query: nwg::TextInput,
    clear_filter: nwg::Button,
    results: nwg::ListView,
    row_menu: nwg::Menu,
    menu_open: nwg::MenuItem,
    menu_locate: nwg::MenuItem,
    menu_details: nwg::MenuItem,
    _menu_sep: nwg::MenuSeparator,
    menu_copy_path: nwg::MenuItem,
    menu_copy_result: nwg::MenuItem,
    status: nwg::StatusBar,
    notice: nwg::Notice,
    state: RefCell<AppState>,
    scan: RefCell<Option<Arc<ScanShared>>>,
    event_handler: RefCell<Option<nwg::EventHandler>>,
    draw_handler: RefCell<Option<nwg::RawEventHandler>>,
    structure_window: RefCell<Option<Rc<tree_window::TreeWindow>>>,
    diff_window: RefCell<Option<Rc<search_window::SearchWindow>>>,
    details_window: RefCell<Option<Rc<search_window::SearchWindow>>>,
    log_window: RefCell<Option<Rc<search_window::SearchWindow>>>,
}

impl AtiApp {
    fn build(initial_path: Option<PathBuf>) -> Result<Rc<Self>, nwg::NwgError> {
        let mut window = nwg::Window::default();
        nwg::Window::builder()
            .size((980, 700))
            .center(true)
            .title("Auto Torrent Inspection")
            .accept_files(true)
            .build(&mut window)?;

        let mut load_torrent = nwg::Button::default();
        let mut load_folder = nwg::Button::default();
        let mut refresh = nwg::Button::default();
        let mut info = nwg::Button::default();
        let mut category = nwg::ComboBox::default();
        let mut compare = nwg::Button::default();
        let mut tree = nwg::Button::default();
        let mut torrent_diff = nwg::Button::default();
        let mut show_all = nwg::CheckBox::default();
        let mut fix_cue = nwg::Button::default();
        let mut open_file = nwg::Button::default();
        let mut locate_file = nwg::Button::default();
        let mut file_details = nwg::Button::default();
        let mut inspection_log = nwg::Button::default();
        let mut current_path = nwg::TextInput::default();
        let mut severity_filter = nwg::ComboBox::default();
        let mut filter_query = nwg::TextInput::default();
        let mut clear_filter = nwg::Button::default();
        let mut results = nwg::ListView::default();
        let mut status = nwg::StatusBar::default();
        let mut notice = nwg::Notice::default();

        build_button(&mut load_torrent, &window, "载入种子", 12)?;
        build_button(&mut load_folder, &window, "载入目录", 50)?;
        build_button(&mut refresh, &window, "刷新", 88)?;
        build_button(&mut info, &window, "Fonts", 126)?;

        nwg::ComboBox::builder()
            .position((MARGIN, 166))
            .size((SIDEBAR - MARGIN * 2, 120))
            .collection(vec!["全部".to_owned()])
            .selected_index(Some(0))
            .parent(&window)
            .build(&mut category)?;

        build_button(&mut compare, &window, "重复文件", 204)?;
        build_button(&mut tree, &window, "查看结构", 242)?;
        build_button(&mut torrent_diff, &window, "对比种子…", 280)?;
        build_button(&mut open_file, &window, "打开文件", 318)?;
        build_button(&mut locate_file, &window, "定位文件", 356)?;
        build_button(&mut file_details, &window, "编码 / 内容", 394)?;
        build_button(&mut inspection_log, &window, "检查日志", 432)?;
        torrent_diff.set_visible(false);
        compare.set_visible(false);
        tree.set_visible(false);

        nwg::CheckBox::builder()
            .text("显示全部")
            .position((MARGIN, 442))
            .size((SIDEBAR - MARGIN * 2, 25))
            .parent(&window)
            .build(&mut show_all)?;
        nwg::Button::builder()
            .text("修复 CUE…")
            .position((MARGIN, 470))
            .size((SIDEBAR - MARGIN * 2, 25))
            .parent(&window)
            .build(&mut fix_cue)?;

        nwg::TextInput::builder()
            .text("未载入目录或种子")
            .readonly(true)
            .position((SIDEBAR + MARGIN, MARGIN))
            .size((550, PATH_HEIGHT))
            .parent(&window)
            .build(&mut current_path)?;

        nwg::ComboBox::builder()
            .collection(
                SeverityFilter::LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
            )
            .selected_index(Some(0))
            .parent(&window)
            .build(&mut severity_filter)?;
        nwg::TextInput::builder()
            .placeholder_text(Some("按路径、文件名或检查结果筛选…"))
            .parent(&window)
            .build(&mut filter_query)?;
        nwg::Button::builder()
            .text("清空筛选")
            .parent(&window)
            .build(&mut clear_filter)?;

        nwg::ListView::builder()
            .position((SIDEBAR + MARGIN, MARGIN + PATH_HEIGHT))
            .size((550, 450))
            .list_style(nwg::ListViewStyle::Detailed)
            .flags(
                nwg::ListViewFlags::VISIBLE
                    | nwg::ListViewFlags::TAB_STOP
                    | nwg::ListViewFlags::SINGLE_SELECTION
                    | nwg::ListViewFlags::ALWAYS_SHOW_SELECTION,
            )
            .ex_flags(nwg::ListViewExFlags::GRID | nwg::ListViewExFlags::FULL_ROW_SELECT)
            .parent(&window)
            .build(&mut results)?;
        results.insert_column(nwg::InsertListViewColumn {
            index: Some(0),
            width: Some(190),
            text: Some("路径".into()),
            ..Default::default()
        });
        results.insert_column(nwg::InsertListViewColumn {
            index: Some(1),
            width: Some(190),
            text: Some("文件名".into()),
            ..Default::default()
        });
        results.insert_column(nwg::InsertListViewColumn {
            index: Some(2),
            width: Some(260),
            text: Some("检查结果".into()),
            ..Default::default()
        });
        results.insert_column(nwg::InsertListViewColumn {
            index: Some(3),
            fmt: Some(nwg::ListViewColumnFlags::RIGHT),
            width: Some(90),
            text: Some("大小".into()),
        });
        results.set_headers_enabled(true);
        enable_list_double_buffer(&results.handle);

        let mut row_menu = nwg::Menu::default();
        let mut menu_open = nwg::MenuItem::default();
        let mut menu_locate = nwg::MenuItem::default();
        let mut menu_details = nwg::MenuItem::default();
        let mut menu_sep = nwg::MenuSeparator::default();
        let mut menu_copy_path = nwg::MenuItem::default();
        let mut menu_copy_result = nwg::MenuItem::default();
        nwg::Menu::builder()
            .popup(true)
            .parent(&window)
            .build(&mut row_menu)?;
        nwg::MenuItem::builder()
            .text("打开文件")
            .parent(&row_menu)
            .build(&mut menu_open)?;
        nwg::MenuItem::builder()
            .text("在资源管理器中定位")
            .parent(&row_menu)
            .build(&mut menu_locate)?;
        nwg::MenuItem::builder()
            .text("编码 / 内容")
            .parent(&row_menu)
            .build(&mut menu_details)?;
        nwg::MenuSeparator::builder()
            .parent(&row_menu)
            .build(&mut menu_sep)?;
        nwg::MenuItem::builder()
            .text("复制路径")
            .parent(&row_menu)
            .build(&mut menu_copy_path)?;
        nwg::MenuItem::builder()
            .text("复制检查结果")
            .parent(&row_menu)
            .build(&mut menu_copy_result)?;

        nwg::StatusBar::builder()
            .text("等待载入文件或目录")
            .parent(&window)
            .build(&mut status)?;

        nwg::Notice::builder().parent(&window).build(&mut notice)?;

        let app = Rc::new(Self {
            window,
            load_torrent,
            load_folder,
            refresh,
            info,
            category,
            compare,
            tree,
            torrent_diff,
            show_all,
            fix_cue,
            open_file,
            locate_file,
            file_details,
            inspection_log,
            current_path,
            severity_filter,
            filter_query,
            clear_filter,
            results,
            row_menu,
            menu_open,
            menu_locate,
            menu_details,
            _menu_sep: menu_sep,
            menu_copy_path,
            menu_copy_result,
            status,
            notice,
            state: RefCell::new(AppState {
                current_path: initial_path,
                ..Default::default()
            }),
            scan: RefCell::new(None),
            event_handler: RefCell::new(None),
            draw_handler: RefCell::new(None),
            structure_window: RefCell::new(None),
            diff_window: RefCell::new(None),
            details_window: RefCell::new(None),
            log_window: RefCell::new(None),
        });
        app.bind_events()?;
        app.layout();
        let has_initial_path = app.state.borrow().current_path.is_some();
        if has_initial_path {
            app.inspect_current();
        } else {
            app.sync_controls();
        }
        Ok(app)
    }

    fn bind_events(self: &Rc<Self>) -> Result<(), nwg::NwgError> {
        let weak = Rc::downgrade(self);
        let handler =
            nwg::full_bind_event_handler(&self.window.handle, move |event, data, handle| {
                let Some(app) = weak.upgrade() else { return };
                match event {
                    nwg::Event::OnWindowClose => {
                        app.cancel_scan();
                        nwg::stop_thread_dispatch();
                    }
                    nwg::Event::OnNotice => app.on_notice(),
                    nwg::Event::OnResize if handle == app.window.handle => app.layout(),
                    nwg::Event::OnMinMaxInfo if handle == app.window.handle => {
                        let scale = nwg::scale_factor();
                        data.on_min_max().set_min_size(
                            (MIN_WINDOW_WIDTH as f64 * scale).round() as i32,
                            (MIN_WINDOW_HEIGHT as f64 * scale).round() as i32,
                        );
                    }
                    nwg::Event::OnKeyPress => match data.on_key() {
                        VK_F5 => {
                            let state = app.state.borrow();
                            let can_refresh = !state.scanning && state.current_path.is_some();
                            drop(state);
                            if can_refresh {
                                app.inspect_current();
                            }
                        }
                        VK_ESCAPE => {
                            let scanning = app.state.borrow().scanning;
                            if scanning {
                                app.cancel_scan();
                            } else if !app.filter_query.text().is_empty()
                                || app.severity_filter.selection().unwrap_or(0) != 0
                            {
                                app.clear_filters();
                            }
                        }
                        _ => {}
                    },
                    nwg::Event::OnFileDrop if handle == app.window.handle => {
                        if let Some(path) = data.on_file_drop().files().first() {
                            app.load_path(PathBuf::from(path));
                        }
                    }
                    nwg::Event::OnButtonClick if handle == app.load_torrent.handle => {
                        app.choose_torrent()
                    }
                    nwg::Event::OnButtonClick if handle == app.load_folder.handle => {
                        app.choose_folder()
                    }
                    nwg::Event::OnButtonClick if handle == app.refresh.handle => {
                        let scanning = app.state.borrow().scanning;
                        if scanning {
                            app.cancel_scan();
                        } else {
                            app.inspect_current();
                        }
                    }
                    nwg::Event::OnButtonClick if handle == app.info.handle => app.show_info(),
                    nwg::Event::OnButtonClick if handle == app.compare.handle => {
                        app.show_duplicates()
                    }
                    nwg::Event::OnButtonClick if handle == app.tree.handle => app.show_tree(),
                    nwg::Event::OnButtonClick if handle == app.torrent_diff.handle => {
                        app.compare_torrent()
                    }
                    nwg::Event::OnButtonClick if handle == app.fix_cue.handle => app.repair_cue(),
                    nwg::Event::OnButtonClick if handle == app.open_file.handle => {
                        app.open_selected(false)
                    }
                    nwg::Event::OnButtonClick if handle == app.locate_file.handle => {
                        app.open_selected(true)
                    }
                    nwg::Event::OnButtonClick if handle == app.file_details.handle => {
                        app.show_file_details()
                    }
                    nwg::Event::OnButtonClick if handle == app.inspection_log.handle => {
                        app.show_inspection_log()
                    }
                    nwg::Event::OnListViewDoubleClick if handle == app.results.handle => {
                        app.open_selected(false)
                    }
                    nwg::Event::OnListViewRightClick if handle == app.results.handle => {
                        let (row_index, _) = data.on_list_view_item_index();
                        app.show_row_context_menu(row_index);
                    }
                    nwg::Event::OnListViewColumnClick if handle == app.results.handle => {
                        let (_, col_index) = data.on_list_view_item_index();
                        app.toggle_sort(col_index);
                    }
                    nwg::Event::OnListViewItemChanged if handle == app.results.handle => {
                        app.sync_file_actions()
                    }
                    nwg::Event::OnTextInput if handle == app.filter_query.handle => {
                        app.update_rows()
                    }
                    nwg::Event::OnComboxBoxSelection if handle == app.severity_filter.handle => {
                        app.update_rows()
                    }
                    nwg::Event::OnButtonClick if handle == app.clear_filter.handle => {
                        app.clear_filters()
                    }
                    nwg::Event::OnMenuItemSelected if handle == app.menu_open.handle => {
                        app.open_selected(false)
                    }
                    nwg::Event::OnMenuItemSelected if handle == app.menu_locate.handle => {
                        app.open_selected(true)
                    }
                    nwg::Event::OnMenuItemSelected if handle == app.menu_details.handle => {
                        app.show_file_details()
                    }
                    nwg::Event::OnMenuItemSelected if handle == app.menu_copy_path.handle => {
                        app.copy_selected_path()
                    }
                    nwg::Event::OnMenuItemSelected if handle == app.menu_copy_result.handle => {
                        app.copy_selected_result()
                    }
                    nwg::Event::OnButtonClick if handle == app.show_all.handle => app.update_rows(),
                    nwg::Event::OnComboxBoxSelection if handle == app.category.handle => {
                        app.update_rows()
                    }
                    _ => {}
                }
            });
        *self.event_handler.borrow_mut() = Some(handler);

        let weak = Rc::downgrade(self);
        let list_hwnd = self.results.handle.hwnd().unwrap().cast();
        let draw_handler = nwg::bind_raw_event_handler(
            &self.window.handle,
            0x1_0001,
            move |_hwnd, message, _wparam, lparam| {
                if message != WM_NOTIFY || lparam == 0 {
                    return None;
                }
                let draw = unsafe { &mut *(lparam as *mut NmListViewCustomDraw) };
                if draw.custom.header.hwnd_from.cast::<std::ffi::c_void>() != list_hwnd
                    || draw.custom.header.code != NM_CUSTOMDRAW
                {
                    return None;
                }
                match draw.custom.draw_stage {
                    CDDS_PREPAINT => Some(CDRF_NOTIFYITEMDRAW),
                    CDDS_ITEMPREPAINT => {
                        if let Some(app) = Weak::upgrade(&weak)
                            && let Some((background, foreground)) =
                                app.state.borrow().row_colors.get(draw.custom.item_spec)
                        {
                            draw.background_color = *background;
                            draw.text_color = *foreground;
                        }
                        Some(0)
                    }
                    _ => None,
                }
            },
        )?;
        *self.draw_handler.borrow_mut() = Some(draw_handler);
        Ok(())
    }

    fn layout(&self) {
        let (width, height) = self.window.size();
        let width = width as i32;
        let height = height as i32;
        let content_x = SIDEBAR + MARGIN;
        let content_width = (width - content_x - MARGIN).max(240);
        let filter_y = MARGIN + PATH_HEIGHT + TOOLBAR_GAP;
        let list_y = filter_y + FILTER_HEIGHT + TOOLBAR_GAP;
        let list_height = (height - list_y - STATUS_HEIGHT - MARGIN).max(160);

        self.current_path.set_position(content_x, MARGIN);
        self.current_path
            .set_size(content_width as u32, PATH_HEIGHT as u32);

        let sev_w = 104_i32;
        let clear_w = 82_i32;
        let query_w = (content_width - sev_w - clear_w - TOOLBAR_GAP * 2).max(100);
        self.severity_filter.set_position(content_x, filter_y);
        self.severity_filter.set_size(sev_w as u32, 140);
        self.filter_query
            .set_position(content_x + sev_w + TOOLBAR_GAP, filter_y);
        self.filter_query
            .set_size(query_w as u32, FILTER_HEIGHT as u32);
        self.clear_filter.set_position(
            content_x + sev_w + TOOLBAR_GAP + query_w + TOOLBAR_GAP,
            filter_y,
        );
        self.clear_filter
            .set_size(clear_w as u32, FILTER_HEIGHT as u32);

        self.results.set_position(content_x, list_y);
        self.results
            .set_size(content_width as u32, list_height as u32);
        self.align_content_right_edges();
        self.fit_result_columns();
        self.layout_sidebar(height);
    }

    fn layout_sidebar(&self, height: i32) {
        let btn_w = (SIDEBAR - MARGIN * 2) as u32;
        let btn_h = 30_i32;
        let step = 36_i32;
        let section_gap = 10_i32;
        let mut y = MARGIN;

        // Section 1: load & refresh
        for button in [&self.load_torrent, &self.load_folder, &self.refresh] {
            button.set_position(MARGIN, y);
            button.set_size(btn_w, btn_h as u32);
            y += step;
        }

        // Section 2: category & report views
        y += section_gap;
        self.category.set_position(MARGIN, y);
        self.category.set_size(btn_w, 160);
        y += 34;

        for button in [
            &self.info,
            &self.tree,
            &self.compare,
            &self.torrent_diff,
            &self.inspection_log,
        ] {
            if button.visible() {
                button.set_position(MARGIN, y);
                button.set_size(btn_w, btn_h as u32);
                y += step;
            }
        }

        // Section 3: selected file actions
        y += section_gap;
        for button in [&self.open_file, &self.locate_file, &self.file_details] {
            button.set_position(MARGIN, y);
            button.set_size(btn_w, btn_h as u32);
            y += step;
        }

        // Bottom pinned controls
        let bottom = (height - STATUS_HEIGHT - 68).max(y + section_gap);
        self.show_all.set_position(MARGIN, bottom);
        self.show_all.set_size(btn_w, 24);
        self.fix_cue.set_position(MARGIN, bottom + 28);
        self.fix_cue.set_size(btn_w, 28);
    }

    fn align_content_right_edges(&self) {
        let (Some(path_hwnd), Some(list_hwnd)) =
            (self.current_path.handle.hwnd(), self.results.handle.hwnd())
        else {
            return;
        };
        let mut path_rect = windows_sys::Win32::Foundation::RECT::default();
        let mut list_rect = windows_sys::Win32::Foundation::RECT::default();
        unsafe {
            if GetWindowRect(path_hwnd.cast(), &mut path_rect) == 0
                || GetWindowRect(list_hwnd.cast(), &mut list_rect) == 0
            {
                return;
            }
            // ListView::set_size treats its size as a client-area size, while TextInput::set_size
            // treats it as an outer size. Match their physical right edges after both are laid out.
            SetWindowPos(
                path_hwnd.cast(),
                std::ptr::null_mut(),
                0,
                0,
                list_rect.right - path_rect.left,
                path_rect.bottom - path_rect.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn fit_result_columns(&self) {
        let Some(hwnd) = self.results.handle.hwnd() else {
            return;
        };
        let mut client = windows_sys::Win32::Foundation::RECT::default();
        // Column widths are raw ListView pixels, so derive them from its physical client area.
        let client_width = unsafe {
            if GetClientRect(hwnd.cast(), &mut client) == 0 {
                return;
            }
            client.right - client.left
        };
        let widths = result_column_widths(client_width, nwg::scale_factor());
        for (index, width) in widths.into_iter().enumerate() {
            self.results.set_column_width(index, width);
        }
    }

    fn sync_controls(&self) {
        let state = self.state.borrow();
        let scanning = state.scanning;
        let loaded = state.report.is_some();
        let torrent = state
            .report
            .as_ref()
            .is_some_and(|report| report.kind == "torrent");
        let duplicates = state
            .report
            .as_ref()
            .is_some_and(|report| report.duplicate_candidates > 0);
        drop(state);

        self.load_torrent.set_enabled(!scanning);
        self.load_folder.set_enabled(!scanning);
        self.refresh
            .set_text(if scanning { "取消检查" } else { "刷新" });
        self.refresh.set_enabled(scanning || loaded);
        self.info.set_enabled(!scanning && loaded);
        self.category.set_enabled(!scanning && loaded);
        self.severity_filter.set_enabled(!scanning && loaded);
        self.filter_query.set_enabled(!scanning && loaded);
        self.clear_filter.set_enabled(!scanning && loaded);
        self.show_all.set_enabled(!scanning && loaded);
        self.fix_cue.set_enabled(!scanning && loaded && !torrent);
        self.compare.set_enabled(!scanning && loaded);
        self.tree.set_enabled(!scanning && loaded);
        self.torrent_diff
            .set_enabled(!scanning && loaded && torrent);
        self.compare.set_visible(duplicates);
        self.tree.set_visible(loaded);
        self.inspection_log.set_enabled(!scanning && loaded);
        self.sync_file_actions();
        self.torrent_diff.set_visible(torrent);
        self.layout();
    }

    fn choose_torrent(&self) {
        let mut dialog = nwg::FileDialog::default();
        if nwg::FileDialog::builder()
            .title("载入 torrent 文件")
            .action(nwg::FileDialogAction::Open)
            .filters("Torrent 文件(*.torrent)")
            .build(&mut dialog)
            .is_ok()
            && dialog.run(Some(&self.window))
            && let Ok(path) = dialog.get_selected_item()
        {
            self.load_path(PathBuf::from(path));
        }
    }

    fn choose_folder(&self) {
        let mut dialog = nwg::FileDialog::default();
        if nwg::FileDialog::builder()
            .title("载入目录")
            .action(nwg::FileDialogAction::OpenDirectory)
            .build(&mut dialog)
            .is_ok()
            && dialog.run(Some(&self.window))
            && let Ok(path) = dialog.get_selected_item()
        {
            self.load_path(PathBuf::from(path));
        }
    }

    fn load_path(&self, path: PathBuf) {
        self.begin_scan(path);
    }

    fn inspect_current(&self) {
        let path = self.state.borrow().current_path.clone();
        if let Some(path) = path {
            self.begin_scan(path);
        }
    }

    fn begin_scan(&self, path: PathBuf) {
        let shared = Arc::new(ScanShared::default());
        if let Some(previous) = self.scan.borrow_mut().replace(Arc::clone(&shared)) {
            previous.cancel.store(true, Ordering::Relaxed);
        }
        self.state.borrow_mut().scanning = true;
        self.current_path.set_text(&path.display().to_string());
        self.status.set_text(0, "正在检查，请稍候…");
        self.sync_controls();

        let sender = self.notice.sender();
        thread::spawn(move || {
            let progress_shared = Arc::clone(&shared);
            let progress_sender = sender;
            let progress = move |progress: InspectProgress| {
                if let Ok(mut slot) = progress_shared.progress.lock() {
                    *slot = Some(progress);
                }
                if !progress_shared.notice_pending.swap(true, Ordering::AcqRel) {
                    progress_sender.notice();
                }
            };
            let control = InspectControl::new(&shared.cancel, &progress);
            let result = crate::inspect_path_with_control(&path, true, control);
            if let Ok(mut slot) = shared.result.lock() {
                *slot = Some((path, result));
            }
            sender.notice();
        });
    }

    fn cancel_scan(&self) {
        let shared = self.scan.borrow().as_ref().cloned();
        let Some(shared) = shared else {
            return;
        };
        shared.cancel.store(true, Ordering::Relaxed);
        self.status.set_text(0, "正在取消检查…");
        self.refresh.set_enabled(false);
    }

    fn on_notice(&self) {
        let shared = self.scan.borrow().as_ref().cloned();
        let Some(shared) = shared else {
            return;
        };
        let result = shared.result.lock().ok().and_then(|mut slot| slot.take());
        if let Some((path, result)) = result {
            self.finish_scan(path, result);
            return;
        }
        let progress = shared.progress.lock().ok().and_then(|mut slot| slot.take());
        if let Some(progress) = progress {
            shared.notice_pending.store(false, Ordering::Release);
            self.status.set_text(0, &progress_text(progress));
            // Handle a value written between taking it and clearing the flag.
            if let Some(progress) = shared.progress.lock().ok().and_then(|mut slot| slot.take()) {
                self.status.set_text(0, &progress_text(progress));
            }
        }
    }

    fn finish_scan(&self, path: PathBuf, result: Result<Report, InspectError>) {
        self.scan.borrow_mut().take();
        self.state.borrow_mut().scanning = false;
        match result {
            Ok(report) => self.apply_report(path, report),
            Err(InspectError::Cancelled) => {
                self.restore_path_text();
                self.status.set_text(0, "已取消检查");
            }
            Err(InspectError::Failed(error)) => {
                self.restore_path_text();
                nwg::modal_error_message(&self.window, "载入失败", &error);
                self.status.set_text(0, "载入失败");
            }
        }
        self.sync_controls();
    }

    fn apply_report(&self, path: PathBuf, report: Report) {
        let torrent_mode = report.kind == "torrent";
        let title = report
            .torrent
            .as_ref()
            .map(|metadata| metadata.name.clone())
            .unwrap_or_else(|| path.display().to_string());
        self.window
            .set_text(&format!("Auto Torrent Inspection — {title}"));
        self.current_path.set_text(&path.display().to_string());
        self.info
            .set_text(if torrent_mode { "Tracker" } else { "Fonts" });
        self.category.set_collection(categories(&report));
        self.category.set_selection(Some(0));
        {
            let mut state = self.state.borrow_mut();
            state.current_path = Some(path);
            state.report = Some(report);
        }
        self.update_rows();
    }

    fn restore_path_text(&self) {
        let text = self
            .state
            .borrow()
            .current_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "未载入目录或种子".into());
        self.current_path.set_text(&text);
    }

    fn selected_category(&self) -> String {
        self.category
            .selection_string()
            .unwrap_or_else(|| "全部".into())
    }

    fn selected_severity_filter(&self) -> SeverityFilter {
        SeverityFilter::from_index(self.severity_filter.selection().unwrap_or(0))
    }

    fn clear_filters(&self) {
        self.severity_filter.set_selection(Some(0));
        self.filter_query.set_text("");
        self.update_rows();
    }

    fn toggle_sort(&self, column: usize) {
        if column >= 4 {
            return;
        }
        let next = {
            let mut state = self.state.borrow_mut();
            let next = SortOrder::toggle(state.sort, column);
            state.sort = Some(next);
            next
        };
        for idx in 0..4 {
            let arrow = if idx == next.column {
                Some(if next.ascending {
                    nwg::ListViewColumnSortArrow::Up
                } else {
                    nwg::ListViewColumnSortArrow::Down
                })
            } else {
                None
            };
            self.results.set_column_sort_arrow(idx, arrow);
        }
        self.update_rows();
    }

    fn update_rows(&self) {
        let category = self.selected_category();
        let show_all = self.show_all.check_state() == nwg::CheckBoxState::Checked;
        let severity_filter = self.selected_severity_filter();
        let query = self.filter_query.text();
        let filtered = category != "全部"
            || severity_filter != SeverityFilter::All
            || !query.trim().is_empty();

        let (rows, summary) = {
            let state = self.state.borrow();
            let Some(report) = &state.report else { return };
            let rows = build_rows(
                report,
                &category,
                show_all,
                severity_filter,
                &query,
                state.sort,
            );
            let summary = status_summary(report, rows.len(), show_all, filtered);
            (rows, summary)
        };

        self.results.set_redraw(false);
        self.state.borrow_mut().row_paths.clear();
        self.state.borrow_mut().row_results.clear();
        self.results.clear();
        let mut colors = Vec::with_capacity(rows.len());
        let mut paths = Vec::with_capacity(rows.len());
        let mut row_results = Vec::with_capacity(rows.len());
        for (index, row) in rows.into_iter().enumerate() {
            self.results.insert_items_row(
                None,
                &[
                    row.path.as_str(),
                    row.name.as_str(),
                    row.result.as_str(),
                    row.size_text.as_str(),
                ],
            );
            colors.push(row.colors(index));
            paths.push(row.full_path);
            row_results.push(row.result);
        }
        let mut state = self.state.borrow_mut();
        state.row_colors = colors;
        state.row_paths = paths;
        state.row_results = row_results;
        drop(state);
        self.sync_file_actions();
        // A vertical scrollbar can change the ListView client width after rows are inserted.
        self.fit_result_columns();
        self.results.set_redraw(true);
        self.results.invalidate();
        self.status.set_text(0, &summary);
    }

    fn show_info(&self) {
        let state = self.state.borrow();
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
                    "使用字体:\n{}\n\n字体包名称:\n{}\n\n缺失字体:\n{}\n\n未能核实的字体:\n{}\n\nStyle 诊断:\n{}\n\n非标准标签:\n{}",
                    report.ass.used_fonts.join("\n"),
                    report.ass.packaged_fonts.join("\n"),
                    report.ass.missing_fonts.join("\n"),
                    report.ass.unverified_fonts.join("\n"),
                    report.ass.style_warnings.join("\n"),
                    report.ass.unexpected_tags.join("\n")
                ),
            )
        };
        nwg::modal_info_message(&self.window, title, &body);
    }

    fn show_duplicates(&self) {
        let state = self.state.borrow();
        let Some(report) = &state.report else { return };
        if report.crc_failures > 0 {
            nwg::modal_info_message(
                &self.window,
                "重复文件检查未完成",
                &format!(
                    "{} 个文件未能读取 CRC32，无法排除其他重复文件。",
                    report.crc_failures
                ),
            );
            if report.duplicates.is_empty() {
                return;
            }
        }
        if report.duplicates.is_empty() {
            nwg::modal_info_message(
                &self.window,
                "重复文件检查",
                &format!(
                    "发现 {} 组同大小、同扩展名候选。\nCRC32 内容校验后，没有发现实际重复文件。",
                    report.duplicate_candidates
                ),
            );
            return;
        }
        let body = report
            .duplicates
            .iter()
            .map(|group| {
                format!(
                    "{} / {}\n{}",
                    human_size(group.size),
                    group.crc32.map_or(
                        "仅按大小与扩展名预筛，未校验内容".into(),
                        |crc| { format!("CRC32 {crc:08X}") }
                    ),
                    group.files.join("\n")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let summary = if report.duplicates.iter().any(|g| g.crc32.is_none()) {
            format!(
                "未读取文件内容，以下 {} 组仅按大小和扩展名预筛，不能确认内容相同。\n\n{body}",
                report.duplicate_candidates
            )
        } else {
            format!(
                "{} 组候选中发现 {} 组 CRC32 相同。\n\n{body}",
                report.duplicate_candidates,
                report.duplicates.len()
            )
        };
        nwg::modal_info_message(&self.window, "重复文件检查", &summary);
    }

    fn selected_file(&self) -> Option<(PathBuf, FileEntry)> {
        let state = self.state.borrow();
        if state.scanning {
            return None;
        }
        let report = state.report.as_ref()?;
        if report.kind != "directory" {
            return None;
        }
        let relative = state.row_paths.get(self.results.selected_item()?)?;
        let file = report
            .files
            .iter()
            .find(|file| &file.path == relative)?
            .clone();
        Some((PathBuf::from(&report.input), file))
    }

    fn sync_file_actions(&self) {
        let selected = self.selected_file().is_some();
        self.open_file.set_enabled(selected);
        self.locate_file.set_enabled(selected);
        self.file_details.set_enabled(selected);
    }

    fn show_row_context_menu(&self, row_index: usize) {
        let selected = self.results.selected_item().or_else(|| {
            let state = self.state.borrow();
            (row_index < state.row_paths.len()).then_some(row_index)
        });
        let Some(index) = selected else {
            return;
        };
        if self.results.selected_item() != Some(index) {
            self.results.select_item(index, true);
        }
        let has_local_file = self.selected_file().is_some();
        let state = self.state.borrow();
        let has_path = state.row_paths.get(index).is_some_and(|p| !p.is_empty());
        let has_result = state.row_results.get(index).is_some_and(|r| !r.is_empty());
        drop(state);
        self.menu_open.set_enabled(has_local_file);
        self.menu_locate.set_enabled(has_local_file);
        self.menu_details.set_enabled(has_local_file);
        self.menu_copy_path.set_enabled(has_path);
        self.menu_copy_result.set_enabled(has_result || has_path);
        let (x, y) = nwg::GlobalCursor::position();
        self.row_menu.popup(x, y);
    }

    fn copy_selected_path(&self) {
        let Some(index) = self.results.selected_item() else {
            return;
        };
        let path = self.state.borrow().row_paths.get(index).cloned();
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            nwg::Clipboard::set_data_text(&self.window, &path);
        }
    }

    fn copy_selected_result(&self) {
        let Some(index) = self.results.selected_item() else {
            return;
        };
        let state = self.state.borrow();
        let path = state.row_paths.get(index).map(String::as_str).unwrap_or("");
        let result = state
            .row_results
            .get(index)
            .map(String::as_str)
            .unwrap_or("");
        let text = format_copy_row(path, result);
        drop(state);
        if !text.is_empty() {
            nwg::Clipboard::set_data_text(&self.window, &text);
        }
    }

    fn open_selected(&self, locate: bool) {
        let Some((root, file)) = self.selected_file() else {
            return;
        };
        let result = file_actions::resolve(&root, &file.path)
            .and_then(|path| file_actions::launch(&path, locate));
        if let Err(error) = result {
            nwg::modal_error_message(&self.window, "文件操作失败", &error);
        }
    }

    fn show_file_details(&self) {
        use std::io::Read;
        let Some((root, file)) = self.selected_file() else {
            return;
        };
        let mut rows = vec![
            format!("文件：{}", file.path),
            format!("大小：{} 字节", file.size),
        ];
        rows.extend(file.details.clone());
        if let Some(report) = &self.state.borrow().report {
            rows.extend(
                report
                    .issues
                    .iter()
                    .filter(|issue| issue.path == file.path)
                    .map(|issue| {
                        format!(
                            "[{}] {}：{}",
                            issue.severity.as_str(),
                            issue.code,
                            issue.message
                        )
                    }),
            );
        }
        let extension = std::path::Path::new(&file.path)
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if matches!(extension.as_str(), "cue" | "ass" | "log") {
            let result = file_actions::resolve(&root, &file.path).and_then(|path| {
                let source = std::fs::File::open(path).map_err(|error| error.to_string())?;
                let mut bytes = Vec::new();
                source
                    .take(16 * 1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|error| error.to_string())?;
                if bytes.len() > 16 * 1024 * 1024 {
                    return Err("文件超过 16 MiB 的内置预览限制，请使用“打开文件”查看全文".into());
                }
                Ok(bytes)
            });
            match result {
                Ok(bytes) => {
                    rows.push(format!(
                        "当前磁盘内容：{}",
                        crate::util::text_encoding_info(&bytes)
                    ));
                    rows.push("以下正文来自当前磁盘文件；上方检查结果来自上次扫描。".into());
                    rows.extend(
                        crate::util::decode_text(&bytes, None)
                            .lines()
                            .enumerate()
                            .map(|(index, line)| format!("{:06} | {line}", index + 1)),
                    );
                }
                Err(error) => rows.push(format!("无法预览：{error}")),
            }
        } else {
            rows.push("此文件类型不提供文本编码及正文预览。".into());
        }
        self.open_search_window(
            &format!("编码 / 内容 — {}", file.path),
            rows,
            &self.details_window,
        );
    }

    fn show_inspection_log(&self) {
        let state = self.state.borrow();
        let Some(report) = &state.report else { return };
        let mut rows = vec![
            format!("输入：{}", report.input),
            format!(
                "{} 个文件 · {} 个错误 · {} 个警告",
                report.files.len(),
                report.error_count(),
                report.warning_count()
            ),
        ];
        rows.extend(report.issues.iter().map(|issue| {
            format!(
                "[{}] [{}] {}：{}",
                issue.severity.as_str(),
                issue.code,
                issue.path,
                issue.message
            )
        }));
        for file in &report.files {
            rows.extend(
                file.details
                    .iter()
                    .map(|detail| format!("[文件信息] {}：{detail}", file.path)),
            );
        }
        if let Some(meta) = &report.torrent {
            rows.push(format!(
                "种子声明编码：{}；路径 UTF-8：{}",
                meta.encoding, meta.names_utf8
            ));
        }
        self.open_search_window("检查日志（上次完成的扫描）", rows, &self.log_window);
    }

    fn show_tree(&self) {
        let state = self.state.borrow();
        let Some(report) = &state.report else { return };
        let title = format!("文件结构 — {}", report.input);
        match tree_window::TreeWindow::build(&title, &report.files) {
            Ok(window) => *self.structure_window.borrow_mut() = Some(window),
            Err(error) => {
                nwg::modal_error_message(&self.window, "无法打开窗口", &error.to_string());
            }
        }
    }

    fn open_search_window(
        &self,
        title: &str,
        rows: Vec<String>,
        slot: &RefCell<Option<Rc<search_window::SearchWindow>>>,
    ) {
        match search_window::SearchWindow::build(title, rows) {
            Ok(window) => *slot.borrow_mut() = Some(window),
            Err(error) => {
                nwg::modal_error_message(&self.window, "无法打开窗口", &error.to_string());
            }
        }
    }

    fn compare_torrent(&self) {
        let Some(path) = self.state.borrow().current_path.clone() else {
            return;
        };
        let mut dialog = nwg::FileDialog::default();
        if nwg::FileDialog::builder()
            .title("选择新种子（当前打开的是旧种子）")
            .action(nwg::FileDialogAction::Open)
            .filters("Torrent 文件(*.torrent)")
            .build(&mut dialog)
            .is_ok()
            && dialog.run(Some(&self.window))
            && let Ok(other) = dialog.get_selected_item()
        {
            let new = PathBuf::from(other);
            let title = format!("种子差异 · 旧 {} → 新 {}", path.display(), new.display());
            match crate::torrent_diff::compare(&path, &new).and_then(|diff| {
                search_window::SearchWindow::build_diff(&title, diff).map_err(|e| e.to_string())
            }) {
                Ok(window) => *self.diff_window.borrow_mut() = Some(window),
                Err(error) => {
                    nwg::modal_error_message(&self.window, "对比失败", &error);
                }
            };
        }
    }

    fn repair_cue(&self) {
        let mut dialog = nwg::FileDialog::default();
        if nwg::FileDialog::builder()
            .title("选择要修复的 CUE")
            .action(nwg::FileDialogAction::Open)
            .filters("CUE 文件(*.cue)")
            .build(&mut dialog)
            .is_err()
            || !dialog.run(Some(&self.window))
        {
            return;
        }
        let Ok(path) = dialog.get_selected_item() else {
            return;
        };
        let result = crate::cue_repair::plan(&PathBuf::from(path), None).and_then(|plan| {
            if plan.changes.is_empty() {
                nwg::modal_info_message(&self.window, "CUE 修复", "无需修复");
                return Ok(());
            }
            let preview = format!(
                "{}\n\n{}\n\n保存修改并创建 .bak 备份？",
                plan.path.display(),
                plan.changes.join("\n")
            );
            if nwg::modal_message(
                &self.window,
                &nwg::MessageParams {
                    title: "CUE 修复预览",
                    content: &preview,
                    buttons: nwg::MessageButtons::YesNo,
                    icons: nwg::MessageIcons::Question,
                },
            ) == nwg::MessageChoice::Yes
            {
                plan.apply()?;
                self.inspect_current();
            }
            Ok(())
        });
        if let Err(error) = result {
            nwg::modal_error_message(
                &self.window,
                "CUE 修复失败",
                &format!("{error}\n\n旧编码文件可使用 ati-cli fix-cue --encoding 编码名 预览。"),
            );
        }
    }
}

pub(super) fn enable_list_double_buffer(handle: &nwg::ControlHandle) {
    if let Some(hwnd) = handle.hwnd() {
        unsafe {
            SendMessageW(
                hwnd as *mut _,
                LVM_SETEXTENDEDLISTVIEWSTYLE,
                LVS_EX_DOUBLEBUFFER as usize,
                LVS_EX_DOUBLEBUFFER,
            );
        }
    }
}

fn build_button(
    button: &mut nwg::Button,
    parent: &nwg::Window,
    text: &str,
    y: i32,
) -> Result<(), nwg::NwgError> {
    nwg::Button::builder()
        .text(text)
        .position((MARGIN, y))
        .size((SIDEBAR - MARGIN * 2, 30))
        .parent(parent)
        .build(button)
}

pub fn run(initial_path: Option<PathBuf>) -> Result<(), String> {
    // NWG models coordinates using the system DPI. Declaring system awareness prevents Windows
    // from applying a second layer of DPI virtualization to those already-scaled coordinates.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
    }
    nwg::init().map_err(|error| error.to_string())?;
    let mut ui_font = nwg::Font::default();
    nwg::Font::builder()
        .family("Microsoft YaHei UI")
        .size_absolute(UI_FONT_HEIGHT)
        .build(&mut ui_font)
        .map_err(|error| error.to_string())?;
    nwg::Font::set_global_default(Some(ui_font));
    let _app = AtiApp::build(initial_path).map_err(|error| error.to_string())?;
    nwg::dispatch_thread_events();
    Ok(())
}

pub fn show_error(message: &str) {
    nwg::error_message("ATI", message);
}
