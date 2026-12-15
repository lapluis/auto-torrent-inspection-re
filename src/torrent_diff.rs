use crate::torrent;
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Added,
    Removed,
    Resized,
}

impl Kind {
    #[cfg(windows)]
    pub const ALL: [Self; 3] = [Self::Added, Self::Removed, Self::Resized];

    pub fn label(self) -> &'static str {
        match self {
            Self::Added => "新增",
            Self::Removed => "移除",
            Self::Resized => "大小变化",
        }
    }
}

enum Change {
    Added(u64),
    Removed(u64),
    Resized(u64, u64),
}

pub(crate) struct Row {
    path: String,
    change: Change,
}

impl Row {
    pub fn kind(&self) -> Kind {
        match self.change {
            Change::Added(_) => Kind::Added,
            Change::Removed(_) => Kind::Removed,
            Change::Resized(..) => Kind::Resized,
        }
    }

    pub fn text(&self) -> String {
        let size = match self.change {
            Change::Added(n) | Change::Removed(n) => format!("{n} B"),
            Change::Resized(old, new) => format!("{old} B → {new} B"),
        };
        format!("[{}] {}  ({size})", self.kind().label(), self.path)
    }
}

pub(crate) struct TorrentDiff {
    pub rows: Vec<Row>,
    unchanged: usize,
    version_warning: Option<String>,
}

impl TorrentDiff {
    pub fn summary(&self) -> String {
        let mut counts = [0; 3];
        for row in &self.rows {
            counts[row.kind() as usize] += 1usize;
        }
        let mut summary = format!(
            "新增 {} · 移除 {} · 大小变化 {} · 一致 {}（仅比较路径和大小，未校验内容）",
            counts[0], counts[1], counts[2], self.unchanged
        );
        if let Some(warning) = &self.version_warning {
            summary.push_str(warning);
        }
        summary
    }
}

fn sizes(path: &Path) -> Result<BTreeMap<String, u64>, String> {
    let torrent = torrent::load(path)?;
    if torrent.meta.protocol == "v2" {
        return Err(format!("无法比较纯 v2 种子的文件列表：{}", path.display()));
    }
    if let Some(error) = torrent.issues.first() {
        return Err(format!(
            "无法可靠比较种子清单，{} 的 {} 存在问题。{}",
            path.display(),
            error.path,
            error.message
        ));
    }
    let mut sizes = BTreeMap::new();
    for file in torrent.files {
        if sizes.contains_key(&file.path) {
            return Err(format!("种子中有重复路径，无法比较：{}", file.path));
        }
        sizes.insert(file.path, file.size);
    }
    Ok(sizes)
}

fn version(path: &Path) -> Option<u64> {
    path.file_name()?
        .to_str()?
        .strip_suffix(".torrent")?
        .rsplit_once(".v")?
        .1
        .parse()
        .ok()
}

pub(crate) fn compare(old: &Path, new: &Path) -> Result<TorrentDiff, String> {
    let version_warning = match (version(old), version(new)) {
        (Some(a), Some(b)) if old != new && a.checked_add(1) != Some(b) => Some(format!(
            " · 若为同一项目连续制种，请核对版本号 v{a} → v{b}（应加一）"
        )),
        _ => None,
    };
    let old = sizes(old)?;
    let mut new = sizes(new)?;
    let mut rows = Vec::new();
    let mut unchanged = 0;
    for (path, before) in old {
        let change = match new.remove(&path) {
            None => Change::Removed(before),
            Some(after) if before != after => Change::Resized(before, after),
            Some(_) => {
                unchanged += 1;
                continue;
            }
        };
        rows.push(Row { path, change });
    }
    rows.extend(new.into_iter().map(|(path, size)| Row {
        path,
        change: Change::Added(size),
    }));
    // Stable sort preserves the maps' path order within each category.
    rows.sort_by_key(Row::kind);
    Ok(TorrentDiff {
        rows,
        unchanged,
        version_warning,
    })
}
