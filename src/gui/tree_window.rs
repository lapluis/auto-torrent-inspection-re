//! Expandable file structure tree window with case-insensitive path filtering.
use crate::{model::FileEntry, util::human_size};
use native_windows_gui as nwg;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_SETREDRAW};

const PLACEHOLDER_PARAM: isize = -1;
const AUTO_EXPAND_LIMIT: usize = 2_000;
const EXPAND_ALL_LIMIT: usize = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum NodeKind {
    Dir {
        children: Vec<usize>,
        file_count: usize,
        dir_count: usize,
    },
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TreeNode {
    name: String,
    full_path: String,
    size: u64,
    kind: NodeKind,
}

impl TreeNode {
    fn label(&self) -> String {
        match &self.kind {
            NodeKind::Dir { file_count, .. } => {
                format!(
                    "{}/  ({file_count} 个文件 · {})",
                    self.name,
                    human_size(self.size)
                )
            }
            NodeKind::File => format!("{}  ({})", self.name, human_size(self.size)),
        }
    }

    fn detail(&self) -> String {
        match &self.kind {
            NodeKind::Dir {
                file_count,
                dir_count,
                ..
            } => format!(
                "{}/  （{dir_count} 个子目录，{file_count} 个文件，{} / {} 字节）",
                self.full_path,
                human_size(self.size),
                self.size
            ),
            NodeKind::File => format!(
                "{}  （{} / {} 字节）",
                self.full_path,
                human_size(self.size),
                self.size
            ),
        }
    }

    fn has_children(&self) -> bool {
        matches!(&self.kind, NodeKind::Dir { children, .. } if !children.is_empty())
    }
}

#[derive(Default)]
struct BuildDir {
    dirs: BTreeMap<String, BuildDir>,
    files: Vec<(String, u64)>,
}

impl BuildDir {
    fn insert(&mut self, parts: &[&str], size: u64) {
        let Some((&first, rest)) = parts.split_first() else {
            return;
        };
        if rest.is_empty() {
            self.files.push((first.to_owned(), size));
        } else {
            self.dirs
                .entry(first.to_owned())
                .or_default()
                .insert(rest, size);
        }
    }

    fn flatten(
        mut self,
        prefix: &str,
        nodes: &mut Vec<TreeNode>,
    ) -> (Vec<usize>, usize, usize, u64) {
        let mut children = Vec::with_capacity(self.dirs.len() + self.files.len());
        let mut total_files = 0usize;
        let mut total_dirs = 0usize;
        let mut total_size = 0u64;

        for (dir_name, child_dir) in self.dirs {
            let full_path = join_path(prefix, &dir_name);
            let node_index = nodes.len();
            nodes.push(TreeNode {
                name: dir_name,
                full_path: full_path.clone(),
                size: 0,
                kind: NodeKind::Dir {
                    children: Vec::new(),
                    file_count: 0,
                    dir_count: 0,
                },
            });
            let (grand_children, sub_files, sub_dirs, sub_size) =
                child_dir.flatten(&full_path, nodes);
            nodes[node_index].size = sub_size;
            nodes[node_index].kind = NodeKind::Dir {
                children: grand_children,
                file_count: sub_files,
                dir_count: sub_dirs,
            };
            children.push(node_index);
            total_files += sub_files;
            total_dirs += 1 + sub_dirs;
            total_size = total_size.saturating_add(sub_size);
        }

        self.files.sort_by(|a, b| a.0.cmp(&b.0));
        for (file_name, size) in self.files {
            let full_path = join_path(prefix, &file_name);
            let node_index = nodes.len();
            nodes.push(TreeNode {
                name: file_name,
                full_path,
                size,
                kind: NodeKind::File,
            });
            children.push(node_index);
            total_files += 1;
            total_size = total_size.saturating_add(size);
        }

        (children, total_files, total_dirs, total_size)
    }
}

fn join_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

struct SourceFile {
    normalized_path: String,
    folded_path: String,
    size: u64,
}

struct FileTree {
    nodes: Vec<TreeNode>,
    roots: Vec<usize>,
    total_files: usize,
    total_dirs: usize,
    total_size: u64,
}

impl FileTree {
    fn from_sources(sources: &[SourceFile], query: &str) -> Self {
        let query = query.trim().to_lowercase();
        let mut root_builder = BuildDir::default();
        for file in sources {
            if !query.is_empty() && !file.folded_path.contains(&query) {
                continue;
            }
            let parts = file
                .normalized_path
                .split('/')
                .filter(|segment| !segment.is_empty())
                .collect::<Vec<_>>();
            if parts.is_empty() {
                continue;
            }
            root_builder.insert(&parts, file.size);
        }
        let mut nodes = Vec::new();
        let (roots, total_files, total_dirs, total_size) = root_builder.flatten("", &mut nodes);
        Self {
            nodes,
            roots,
            total_files,
            total_dirs,
            total_size,
        }
    }
}

struct TreeState {
    sources: Vec<SourceFile>,
    tree: FileTree,
    query: String,
}

impl TreeState {
    fn new(files: &[FileEntry]) -> Self {
        let sources = files
            .iter()
            .map(|file| {
                let normalized_path = file.path.replace('\\', "/");
                let folded_path = normalized_path.to_lowercase();
                SourceFile {
                    normalized_path,
                    folded_path,
                    size: file.size,
                }
            })
            .collect::<Vec<_>>();
        let tree = FileTree::from_sources(&sources, "");
        Self {
            sources,
            tree,
            query: String::new(),
        }
    }

    fn apply_query(&mut self, query: &str) {
        self.query = query.trim().to_owned();
        self.tree = FileTree::from_sources(&self.sources, &self.query);
    }

    fn status_text(&self, auto_expand_capped: bool) -> String {
        if self.sources.is_empty() {
            return "暂无文件".to_owned();
        }
        if self.query.is_empty() {
            return format!(
                "共 {} 个目录 · {} 个文件 · 总大小 {}",
                self.tree.total_dirs,
                self.tree.total_files,
                human_size(self.tree.total_size)
            );
        }
        if self.tree.total_files == 0 {
            return format!("未找到匹配条目（共 {} 个文件）", self.sources.len());
        }
        let suffix = if auto_expand_capped {
            "（匹配较多，已按需折叠）"
        } else {
            ""
        };
        format!(
            "匹配 {} / 共 {} 个文件 · 命中 {} 个目录 · {}{suffix}",
            self.tree.total_files,
            self.sources.len(),
            self.tree.total_dirs,
            human_size(self.tree.total_size)
        )
    }
}

pub(super) struct TreeWindow {
    window: nwg::Window,
    hint: nwg::Label,
    search: nwg::TextInput,
    clear: nwg::Button,
    expand_all: nwg::Button,
    collapse_all: nwg::Button,
    tree: nwg::TreeView,
    detail: nwg::TextInput,
    status: nwg::Label,
    state: RefCell<TreeState>,
    handler: RefCell<Option<nwg::EventHandler>>,
}

impl TreeWindow {
    pub(super) fn build(title: &str, files: &[FileEntry]) -> Result<Rc<Self>, nwg::NwgError> {
        let mut window = nwg::Window::default();
        nwg::Window::builder()
            .title(title)
            .size((920, 640))
            .center(true)
            .build(&mut window)?;

        let mut hint = nwg::Label::default();
        nwg::Label::builder()
            .text(
                "展开目录查看层级结构；支持按路径搜索（忽略大小写），选中节点可在底部复制完整路径",
            )
            .parent(&window)
            .build(&mut hint)?;

        let mut search = nwg::TextInput::default();
        nwg::TextInput::builder()
            .placeholder_text(Some("按路径关键词过滤目录树（忽略大小写）…"))
            .parent(&window)
            .build(&mut search)?;

        let mut clear = nwg::Button::default();
        nwg::Button::builder()
            .text("清空搜索")
            .parent(&window)
            .build(&mut clear)?;

        let mut expand_all = nwg::Button::default();
        nwg::Button::builder()
            .text("全部展开")
            .parent(&window)
            .build(&mut expand_all)?;

        let mut collapse_all = nwg::Button::default();
        nwg::Button::builder()
            .text("全部折叠")
            .parent(&window)
            .build(&mut collapse_all)?;

        let mut tree = nwg::TreeView::default();
        nwg::TreeView::builder()
            .parent(&window)
            .flags(
                nwg::TreeViewFlags::VISIBLE
                    | nwg::TreeViewFlags::TAB_STOP
                    | nwg::TreeViewFlags::ALWAYS_SHOW_SELECTION,
            )
            .build(&mut tree)?;

        let mut detail = nwg::TextInput::default();
        nwg::TextInput::builder()
            .readonly(true)
            .limit(usize::MAX >> 1)
            .parent(&window)
            .build(&mut detail)?;

        let mut status = nwg::Label::default();
        nwg::Label::builder().parent(&window).build(&mut status)?;

        let app = Rc::new(Self {
            window,
            hint,
            search,
            clear,
            expand_all,
            collapse_all,
            tree,
            detail,
            status,
            state: RefCell::new(TreeState::new(files)),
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
                            (540.0 * scale).round() as i32,
                            (380.0 * scale).round() as i32,
                        );
                    }
                    nwg::Event::OnTextInput if handle == app.search.handle => app.apply_filter(),
                    nwg::Event::OnButtonClick if handle == app.clear.handle => {
                        app.search.set_text("")
                    }
                    nwg::Event::OnButtonClick if handle == app.expand_all.handle => {
                        app.expand_all_items()
                    }
                    nwg::Event::OnButtonClick if handle == app.collapse_all.handle => {
                        app.collapse_all_items()
                    }
                    nwg::Event::OnTreeItemExpanded if handle == app.tree.handle => {
                        let (item, _) = data.on_tree_item_update();
                        app.populate_lazy_children(item);
                    }
                    nwg::Event::OnTreeItemSelectionChanged if handle == app.tree.handle => {
                        app.sync_selection();
                    }
                    _ => {}
                }
            });
        *app.handler.borrow_mut() = Some(handler);
        app.layout();
        app.rebuild_tree();
        app.search.set_focus();
        Ok(app)
    }

    fn layout(&self) {
        let (width, height) = self.window.size();
        let width = width.max(460);
        let height = height.max(260);
        self.hint.set_position(12, 10);
        self.hint.set_size(width - 24, 22);

        let btn_w = 82_u32;
        let gap = 8_u32;
        let buttons_total = btn_w * 3 + gap * 2;
        let search_w = width.saturating_sub(24 + buttons_total + gap).max(120);
        self.search.set_position(12, 36);
        self.search.set_size(search_w, 28);

        let mut x = 12 + search_w as i32 + gap as i32;
        self.clear.set_position(x, 36);
        self.clear.set_size(btn_w, 28);
        x += btn_w as i32 + gap as i32;
        self.expand_all.set_position(x, 36);
        self.expand_all.set_size(btn_w, 28);
        x += btn_w as i32 + gap as i32;
        self.collapse_all.set_position(x, 36);
        self.collapse_all.set_size(btn_w, 28);

        self.tree.set_position(12, 74);
        self.tree.set_size(width - 24, height - 156);

        self.detail.set_position(12, height as i32 - 72);
        self.detail.set_size(width - 24, 28);

        self.status.set_position(12, height as i32 - 36);
        self.status.set_size(width - 24, 24);
    }

    fn apply_filter(&self) {
        let query = self.search.text();
        self.state.borrow_mut().apply_query(&query);
        self.rebuild_tree();
    }

    fn rebuild_tree(&self) {
        let state = self.state.borrow();
        let auto_expand = !state.query.is_empty() && state.tree.nodes.len() <= AUTO_EXPAND_LIMIT;
        let auto_expand_capped =
            !state.query.is_empty() && state.tree.nodes.len() > AUTO_EXPAND_LIMIT;

        set_redraw(&self.tree.handle, false);
        self.tree.clear();
        let mut root_items = Vec::with_capacity(state.tree.roots.len());
        for &root_id in &state.tree.roots {
            let item = self.insert_node(&state.tree, root_id, None, auto_expand);
            root_items.push((root_id, item));
        }
        // When browsing without a search query and there is a single top-level directory,
        // expand it once so its contents are immediately visible.
        if !auto_expand
            && root_items.len() == 1
            && let Some((root_id, root_item)) = root_items.first()
            && state.tree.nodes[*root_id].has_children()
        {
            self.populate_lazy_children_with(&state.tree, root_item);
            self.tree
                .set_expand_state(root_item, nwg::ExpandState::Expand);
        }
        set_redraw(&self.tree.handle, true);
        self.tree.invalidate();

        self.detail.set_text("");
        self.status.set_text(&state.status_text(auto_expand_capped));
    }

    fn insert_node(
        &self,
        file_tree: &FileTree,
        node_id: usize,
        parent: Option<&nwg::TreeItem>,
        eager_expand: bool,
    ) -> nwg::TreeItem {
        let node = &file_tree.nodes[node_id];
        let item = self.tree.insert_item_with_param(
            &node.label(),
            parent,
            nwg::TreeInsert::Last,
            node_id as isize,
        );
        if let NodeKind::Dir { children, .. } = &node.kind
            && !children.is_empty()
        {
            if eager_expand {
                for &child_id in children {
                    self.insert_node(file_tree, child_id, Some(&item), true);
                }
                self.tree.set_expand_state(&item, nwg::ExpandState::Expand);
            } else {
                self.tree.insert_item_with_param(
                    "",
                    Some(&item),
                    nwg::TreeInsert::Last,
                    PLACEHOLDER_PARAM,
                );
            }
        }
        item
    }

    fn populate_lazy_children(&self, item: &nwg::TreeItem) {
        let state = self.state.borrow();
        self.populate_lazy_children_with(&state.tree, item);
    }

    fn populate_lazy_children_with(&self, file_tree: &FileTree, item: &nwg::TreeItem) {
        let Some(first_child) = self.tree.first_child(item) else {
            return;
        };
        if self.tree.item_param(&first_child) != Some(PLACEHOLDER_PARAM) {
            return;
        }
        let Some(param) = self.tree.item_param(item) else {
            return;
        };
        let Ok(node_id) = usize::try_from(param) else {
            return;
        };
        let Some(NodeKind::Dir { children, .. }) = file_tree.nodes.get(node_id).map(|n| &n.kind)
        else {
            return;
        };
        // Insert real children before removing the placeholder so Win32 keeps the node expanded.
        for &child_id in children {
            self.insert_node(file_tree, child_id, Some(item), false);
        }
        self.tree.remove_item(&first_child);
    }

    fn expand_all_items(&self) {
        let state = self.state.borrow();
        if state.tree.nodes.is_empty() {
            return;
        }
        if state.tree.nodes.len() > EXPAND_ALL_LIMIT {
            self.status.set_text(&format!(
                "当前视图共 {} 个节点（超过 {EXPAND_ALL_LIMIT} 上限），请先输入关键词缩小范围后再全部展开",
                state.tree.nodes.len()
            ));
            return;
        }
        set_redraw(&self.tree.handle, false);
        let mut current = self.tree.root();
        while let Some(item) = current {
            self.expand_recursive(&state.tree, &item);
            current = self.tree.next_sibling(&item);
        }
        set_redraw(&self.tree.handle, true);
        self.tree.invalidate();
    }

    fn expand_recursive(&self, file_tree: &FileTree, item: &nwg::TreeItem) {
        self.populate_lazy_children_with(file_tree, item);
        let mut child = self.tree.first_child(item);
        let has_children = child.is_some();
        while let Some(node) = child {
            self.expand_recursive(file_tree, &node);
            child = self.tree.next_sibling(&node);
        }
        if has_children {
            self.tree.set_expand_state(item, nwg::ExpandState::Expand);
        }
    }

    fn collapse_all_items(&self) {
        set_redraw(&self.tree.handle, false);
        let mut current = self.tree.root();
        while let Some(item) = current {
            self.collapse_recursive(&item);
            current = self.tree.next_sibling(&item);
        }
        set_redraw(&self.tree.handle, true);
        self.tree.invalidate();
    }

    fn collapse_recursive(&self, item: &nwg::TreeItem) {
        let mut child = self.tree.first_child(item);
        let mut has_real_child = false;
        while let Some(node) = child {
            if self.tree.item_param(&node) != Some(PLACEHOLDER_PARAM) {
                has_real_child = true;
                self.collapse_recursive(&node);
            }
            child = self.tree.next_sibling(&node);
        }
        if has_real_child {
            self.tree.set_expand_state(item, nwg::ExpandState::Collapse);
        }
    }

    fn sync_selection(&self) {
        let Some(selected) = self.tree.selected_item() else {
            return;
        };
        let Some(param) = self.tree.item_param(&selected) else {
            return;
        };
        let Ok(node_id) = usize::try_from(param) else {
            return;
        };
        let state = self.state.borrow();
        if let Some(node) = state.tree.nodes.get(node_id) {
            self.detail.set_text(&node.detail());
        }
    }
}

impl Drop for TreeWindow {
    fn drop(&mut self) {
        if let Some(handler) = self.handler.get_mut().take() {
            nwg::unbind_event_handler(&handler);
        }
    }
}

fn set_redraw(handle: &nwg::ControlHandle, redraw: bool) {
    if let Some(hwnd) = handle.hwnd() {
        unsafe {
            SendMessageW(hwnd as *mut _, WM_SETREDRAW, usize::from(redraw), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, size: u64) -> FileEntry {
        FileEntry {
            path: path.to_owned(),
            size,
            ..Default::default()
        }
    }

    #[test]
    fn builds_sorted_hierarchy_with_directory_aggregates() {
        let files = vec![
            entry("Release/Ep02.mkv", 200),
            entry("Release\\SPs\\NCOP.mkv", 50),
            entry("Release/Ep01.mkv", 100),
            entry("Release/CDs/Disc 1/01.flac", 30),
        ];
        let state = TreeState::new(&files);
        assert_eq!(state.tree.roots.len(), 1);
        assert_eq!(state.tree.total_files, 4);
        assert_eq!(state.tree.total_dirs, 4);
        assert_eq!(state.tree.total_size, 380);

        let root = &state.tree.nodes[state.tree.roots[0]];
        assert_eq!(root.name, "Release");
        assert_eq!(root.full_path, "Release");
        assert_eq!(root.size, 380);
        let NodeKind::Dir {
            children,
            file_count,
            dir_count,
        } = &root.kind
        else {
            panic!("root should be a directory");
        };
        assert_eq!(*file_count, 4);
        assert_eq!(*dir_count, 3);
        let names = children
            .iter()
            .map(|&id| state.tree.nodes[id].name.as_str())
            .collect::<Vec<_>>();
        // Subdirectories appear before files, each sorted alphabetically.
        assert_eq!(names, ["CDs", "SPs", "Ep01.mkv", "Ep02.mkv"]);
    }

    #[test]
    fn filters_tree_case_insensitively_and_restores_full_tree() {
        let files = vec![
            entry("SPs/NCOP.mkv", 50),
            entry("CDs/Cover.jpg", 10),
            entry("Ep01.mkv", 100),
        ];
        let mut state = TreeState::new(&files);
        state.apply_query("sps/ncop");
        assert_eq!(state.tree.total_files, 1);
        assert_eq!(state.tree.total_dirs, 1);
        assert_eq!(state.tree.total_size, 50);
        assert!(state.status_text(false).contains("匹配 1 / 共 3 个文件"));

        state.apply_query("nonexistent");
        assert_eq!(state.tree.total_files, 0);
        assert!(state.tree.roots.is_empty());
        assert!(state.status_text(false).contains("未找到匹配条目"));

        state.apply_query("");
        assert_eq!(state.tree.total_files, 3);
        assert_eq!(state.tree.total_dirs, 2);
        assert!(state.status_text(false).contains("共 2 个目录 · 3 个文件"));
    }
}
