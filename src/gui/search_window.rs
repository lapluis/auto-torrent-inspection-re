//! Search the entire snapshot while bounding the number of native list items.
use crate::torrent_diff::{Kind, TorrentDiff};
use native_windows_gui as nwg;
use std::{cell::RefCell, rc::Rc};

const PAGE_SIZE: usize = 500;

struct SearchRows {
    rows: Vec<String>,
    folded: Vec<String>,
    kinds: Vec<Kind>,
    matches: Vec<usize>,
    page: usize,
}

impl SearchRows {
    fn new(rows: Vec<String>) -> Self {
        Self {
            kinds: Vec::new(),
            folded: rows.iter().map(|row| row.to_lowercase()).collect(),
            matches: (0..rows.len()).collect(),
            rows,
            page: 0,
        }
    }

    fn search(&mut self, query: &str, kind: Option<Kind>) {
        let query = query.trim().to_lowercase();
        self.matches = self
            .folded
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                (row.contains(&query) && kind.is_none_or(|k| self.kinds.get(index) == Some(&k)))
                    .then_some(index)
            })
            .collect();
        self.page = 0;
    }

    fn pages(&self) -> usize {
        self.matches.len().div_ceil(PAGE_SIZE).max(1)
    }

    fn visible(&self) -> &[usize] {
        let start = self.page * PAGE_SIZE;
        &self.matches[start..(start + PAGE_SIZE).min(self.matches.len())]
    }
}

pub(super) struct SearchWindow {
    window: nwg::Window,
    hint: nwg::Label,
    filter: Option<nwg::ComboBox<String>>,
    search: nwg::TextInput,
    clear: nwg::Button,
    list: nwg::ListView,
    detail: nwg::TextInput,
    previous: nwg::Button,
    next: nwg::Button,
    count: nwg::Label,
    rows: RefCell<SearchRows>,
    handler: RefCell<Option<nwg::EventHandler>>,
}

impl SearchWindow {
    pub(super) fn build(title: &str, rows: Vec<String>) -> Result<Rc<Self>, nwg::NwgError> {
        Self::build_window(title, SearchRows::new(rows), None)
    }

    pub(super) fn build_diff(title: &str, diff: TorrentDiff) -> Result<Rc<Self>, nwg::NwgError> {
        let summary = diff.summary();
        let mut rows = SearchRows::new(diff.rows.iter().map(|row| row.text()).collect());
        rows.kinds = diff.rows.iter().map(|row| row.kind()).collect();
        Self::build_window(title, rows, Some(summary))
    }

    fn build_window(
        title: &str,
        rows: SearchRows,
        summary: Option<String>,
    ) -> Result<Rc<Self>, nwg::NwgError> {
        let mut window = nwg::Window::default();
        nwg::Window::builder()
            .title(title)
            .size((920, 640))
            .center(true)
            .build(&mut window)?;
        let filter = if summary.is_some() {
            let mut filter = nwg::ComboBox::default();
            let labels = std::iter::once("全部差异")
                .chain(Kind::ALL.map(Kind::label))
                .map(str::to_owned)
                .collect();
            nwg::ComboBox::builder()
                .parent(&window)
                .collection(labels)
                .selected_index(Some(0))
                .build(&mut filter)?;
            Some(filter)
        } else {
            None
        };
        let mut hint = nwg::Label::default();
        nwg::Label::builder()
            .text(
                summary
                    .as_deref()
                    .unwrap_or("搜索全部条目（忽略大小写）；选中行可在底部复制完整内容"),
            )
            .parent(&window)
            .build(&mut hint)?;
        let mut search = nwg::TextInput::default();
        nwg::TextInput::builder()
            .placeholder_text(Some("输入关键词搜索全部条目（忽略大小写）…"))
            .parent(&window)
            .build(&mut search)?;
        let mut clear = nwg::Button::default();
        nwg::Button::builder()
            .text("清空搜索")
            .parent(&window)
            .build(&mut clear)?;
        let mut list = nwg::ListView::default();
        nwg::ListView::builder()
            .parent(&window)
            .list_style(nwg::ListViewStyle::Detailed)
            .flags(
                nwg::ListViewFlags::VISIBLE
                    | nwg::ListViewFlags::TAB_STOP
                    | nwg::ListViewFlags::SINGLE_SELECTION
                    | nwg::ListViewFlags::ALWAYS_SHOW_SELECTION,
            )
            .ex_flags(nwg::ListViewExFlags::FULL_ROW_SELECT | nwg::ListViewExFlags::GRID)
            .build(&mut list)?;
        list.insert_column(nwg::InsertListViewColumn {
            index: Some(0),
            width: Some(1600),
            text: Some("完整路径 / 内容（可水平滚动）".into()),
            ..Default::default()
        });
        super::enable_list_double_buffer(&list.handle);
        let mut detail = nwg::TextInput::default();
        nwg::TextInput::builder()
            .readonly(true)
            .limit(usize::MAX >> 1)
            .parent(&window)
            .build(&mut detail)?;
        let mut previous = nwg::Button::default();
        nwg::Button::builder()
            .text("上一页")
            .parent(&window)
            .build(&mut previous)?;
        let mut next = nwg::Button::default();
        nwg::Button::builder()
            .text("下一页")
            .parent(&window)
            .build(&mut next)?;
        let mut count = nwg::Label::default();
        nwg::Label::builder().parent(&window).build(&mut count)?;
        let app = Rc::new(Self {
            window,
            hint,
            filter,
            search,
            clear,
            list,
            detail,
            previous,
            next,
            count,
            rows: RefCell::new(rows),
            handler: RefCell::new(None),
        });
        let weak = Rc::downgrade(&app);
        let handler =
            nwg::full_bind_event_handler(&app.window.handle, move |event, data, handle| {
                let Some(app) = weak.upgrade() else { return };
                match event {
                    nwg::Event::OnWindowClose if handle == app.window.handle => {
                        app.window.set_visible(false)
                    }
                    nwg::Event::OnResize if handle == app.window.handle => app.layout(),
                    nwg::Event::OnMinMaxInfo if handle == app.window.handle => {
                        let scale = nwg::scale_factor();
                        data.on_min_max().set_min_size(
                            (520.0 * scale).round() as i32,
                            (360.0 * scale).round() as i32,
                        );
                    }
                    nwg::Event::OnTextInput if handle == app.search.handle => {
                        app.apply_filter();
                    }
                    nwg::Event::OnComboxBoxSelection
                        if app.filter.as_ref().is_some_and(|f| handle == f.handle) =>
                    {
                        app.apply_filter()
                    }
                    nwg::Event::OnButtonClick if handle == app.clear.handle => {
                        app.search.set_text("")
                    }
                    nwg::Event::OnButtonClick if handle == app.previous.handle => {
                        let mut rows = app.rows.borrow_mut();
                        rows.page = rows.page.saturating_sub(1);
                        drop(rows);
                        app.refresh();
                    }
                    nwg::Event::OnButtonClick if handle == app.next.handle => {
                        let mut rows = app.rows.borrow_mut();
                        rows.page = (rows.page + 1).min(rows.pages() - 1);
                        drop(rows);
                        app.refresh();
                    }
                    nwg::Event::OnListViewItemChanged if handle == app.list.handle => {
                        let rows = app.rows.borrow();
                        if let Some(index) = app.list.selected_item()
                            && let Some(source) = rows.visible().get(index)
                        {
                            app.detail.set_text(&rows.rows[*source]);
                        }
                    }
                    _ => {}
                }
            });
        *app.handler.borrow_mut() = Some(handler);
        app.layout();
        app.refresh();
        app.search.set_focus();
        Ok(app)
    }

    fn apply_filter(&self) {
        let kind = self
            .filter
            .as_ref()
            .and_then(|f| f.selection())
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| Kind::ALL.get(i))
            .copied();
        self.rows.borrow_mut().search(&self.search.text(), kind);
        self.refresh();
    }

    fn layout(&self) {
        let (width, height) = self.window.size();
        let width = width.max(300);
        let height = height.max(220);
        self.hint.set_position(12, 10);
        self.hint.set_size(width - 24, 24);
        let offset = if let Some(filter) = &self.filter {
            filter.set_position(12, 36);
            filter.set_size(112, 150);
            122
        } else {
            0
        };
        self.search.set_position(12 + offset as i32, 36);
        self.search.set_size(width - 124 - offset, 28);
        self.clear.set_position(width as i32 - 102, 36);
        self.clear.set_size(90, 28);
        self.list.set_position(12, 74);
        self.list.set_size(width - 24, height - 166);
        self.detail.set_position(12, height as i32 - 82);
        self.detail.set_size(width - 24, 28);
        self.previous.set_position(12, height as i32 - 42);
        self.previous.set_size(76, 28);
        self.next.set_position(96, height as i32 - 42);
        self.next.set_size(76, 28);
        self.count.set_position(184, height as i32 - 38);
        self.count.set_size(width - 196, 28);
    }

    fn refresh(&self) {
        // List notifications during clear/insert only borrow this snapshot immutably.
        let rows = self.rows.borrow();
        self.list.set_redraw(false);
        self.list.clear();
        for &index in rows.visible() {
            self.list
                .insert_items_row(None, &[rows.rows[index].as_str()]);
        }
        self.detail.set_text("");
        self.previous.set_enabled(rows.page > 0);
        self.next.set_enabled(rows.page + 1 < rows.pages());
        let count = if self.filter.is_some() && rows.rows.is_empty() {
            "两个种子没有差异".to_owned()
        } else if self.filter.is_some() && rows.matches.is_empty() {
            "当前筛选无匹配".to_owned()
        } else {
            format!(
                "匹配 {} / 共 {} 条 · 第 {} / {} 页",
                rows.matches.len(),
                rows.rows.len(),
                rows.page + 1,
                rows.pages()
            )
        };
        self.count.set_text(&count);
        self.list.set_redraw(true);
        self.list.invalidate();
    }
}

impl Drop for SearchWindow {
    fn drop(&mut self) {
        if let Some(handler) = self.handler.get_mut().take() {
            nwg::unbind_event_handler(&handler);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_beyond_old_truncation_and_page_boundaries() {
        let entries = (0..10_001)
            .map(|i| format!("目录/Video-{i:05}.mkv (1 GiB)"))
            .collect();
        let mut rows = SearchRows::new(entries);
        assert!(rows.rows.iter().map(String::len).sum::<usize>() > 30_000);
        assert_eq!(rows.pages(), 21);
        rows.page = 20;
        assert_eq!(rows.visible(), &[10_000]);
        rows.search("目录/VIDEO-10000", None);
        assert_eq!(rows.page, 0);
        assert_eq!(rows.visible(), &[10_000]);
        rows.search("不存在", None);
        assert!(rows.visible().is_empty());
        assert_eq!(rows.pages(), 1);
        rows.search("", None);
        assert_eq!(rows.matches.len(), 10_001);
    }
}
