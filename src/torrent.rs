use crate::{
    bencode::{self, Value},
    model::{FileEntry, Issue, Severity, TorrentMeta},
    util::{decode_text, hex, sha1, url_encode},
};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Clone, Debug)]
pub struct Torrent {
    pub meta: TorrentMeta,
    pub files: Vec<FileEntry>,
    pub single_file: bool,
    pub issues: Vec<Issue>,
}

// TorrentUtilsR compares individual components in case-insensitive natural order.
fn natural_path_order(a: &[u8], b: &[u8]) -> bool {
    let (Ok(a), Ok(b)) = (std::str::from_utf8(a), std::str::from_utf8(b)) else {
        return false;
    };
    for (left, right) in a.split('/').zip(b.split('/')) {
        let order = natord::compare_ignore_case(left, right);
        if !order.is_eq() {
            return order.is_lt();
        }
    }
    a.split('/').count() <= b.split('/').count()
}

fn paths_in_order(paths: &[Vec<u8>]) -> bool {
    paths.is_sorted()
        || paths
            .windows(2)
            .all(|pair| natural_path_order(&pair[0], &pair[1]))
}

fn get<'a>(d: &'a BTreeMap<Vec<u8>, Value>, key: &[u8]) -> Option<&'a Value> {
    d.get(key)
}
fn text(v: Option<&Value>, declared: Option<&str>) -> String {
    v.and_then(Value::bytes)
        .map(|x| decode_text(x, declared))
        .unwrap_or_default()
}
fn preferred_text(d: &BTreeMap<Vec<u8>, Value>, key: &[u8], declared: Option<&str>) -> String {
    let mut utf = key.to_vec();
    utf.extend_from_slice(b".utf-8");
    let s = text(get(d, &utf), Some("utf-8"));
    if s.is_empty() {
        text(get(d, key), declared)
    } else {
        s
    }
}

fn component(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && !matches!(bytes, b"." | b"..")
        && !bytes.iter().any(|byte| matches!(byte, 0 | b'/' | b'\\'))
}

fn path_parts(value: &Value) -> Option<Vec<&[u8]>> {
    let parts = value.list()?;
    if parts.is_empty() {
        return None;
    }
    parts
        .iter()
        .map(|v| v.bytes().filter(|bytes| component(bytes)))
        .collect()
}

#[derive(Default)]
struct FileList {
    entries: Vec<FileEntry>,
    raw: Vec<Vec<u8>>,
    seen: std::collections::BTreeSet<String>,
    issues: Vec<Issue>,
    invalid_encoding: bool,
    size: u64,
}

impl FileList {
    fn invalid(&mut self, index: usize, message: &str) {
        let subject = if index == 0 {
            "info".to_owned()
        } else {
            format!("info.files[{index}]")
        };
        self.issues.push(Issue::new(
            Severity::Error,
            "torrent-entry",
            subject,
            message,
        ));
    }

    fn validate_name(&mut self, info: &BTreeMap<Vec<u8>, Value>) {
        let name = get(info, b"name").and_then(Value::bytes);
        let alias = get(info, b"name.utf-8").and_then(Value::bytes);
        if name.is_none_or(|s| !component(s))
            || (get(info, b"name.utf-8").is_some() && alias.is_none_or(|s| !component(s)))
        {
            self.invalid(0, "缺少种子名或名称字段类型、内容无效");
        }
        self.invalid_encoding = name
            .into_iter()
            .chain(alias)
            .any(|v| std::str::from_utf8(v).is_err());
        if !self.invalid_encoding && name.is_some() && alias.is_some() && name != alias {
            self.issues.push(Issue::new(
                Severity::Error,
                "torrent-name-conflict",
                "info",
                "name 与 name.utf-8 不一致",
            ));
        }
    }
    fn push(&mut self, index: usize, file: &Value, declared: Option<&str>) {
        let Some(fd) = file.dict() else {
            self.invalid(index, "文件条目不是字典");
            return;
        };
        let size = get(fd, b"length")
            .and_then(Value::int)
            .and_then(|n| u64::try_from(n).ok());
        if size.is_none() {
            self.invalid(index, "缺少有效文件长度");
        }
        let size = size.unwrap_or_default();
        // Padding and malformed path entries still occupy bytes in the piece stream.
        if let Some(sum) = self.size.checked_add(size) {
            self.size = sum;
        } else {
            self.invalid(index, "文件总长度溢出");
        }
        let primary = get(fd, b"path").and_then(path_parts);
        let alias = get(fd, b"path.utf-8").and_then(path_parts);
        if primary.is_none() || get(fd, b"path.utf-8").is_some() && alias.is_none() {
            self.invalid(index, "路径字段缺失或含无效的路径分量");
        }
        let valid_utf8 = primary
            .iter()
            .chain(&alias)
            .flatten()
            .all(|part| std::str::from_utf8(part).is_ok());
        self.invalid_encoding |= !valid_utf8;
        if valid_utf8 && primary.is_some() && alias.is_some() && primary != alias {
            self.issues.push(Issue::new(
                Severity::Error,
                "torrent-name-conflict",
                format!("info.files[{index}]"),
                "path 与 path.utf-8 不一致",
            ));
        }
        let Some(parts) = alias.as_ref().or(primary.as_ref()) else {
            return;
        };
        let path = parts
            .iter()
            .map(|v| decode_text(v, declared))
            .collect::<Vec<_>>()
            .join("/");
        if !self.seen.insert(path.to_lowercase()) {
            self.issues.push(Issue::new(
                Severity::Error,
                "torrent-duplicate-path",
                &path,
                "种子文件清单中有重复路径（忽略大小写）",
            ));
        }
        self.raw.push(primary.as_ref().unwrap_or(parts).join(&b'/'));
        if path
            .rsplit('/')
            .next()
            .unwrap_or("")
            .starts_with("_____padding_file")
        {
            return;
        }
        self.entries.push(FileEntry {
            path,
            size,
            ..Default::default()
        });
    }
}

pub fn load(path: &Path) -> Result<Torrent, String> {
    let data = fs::read(path).map_err(|e| format!("无法读取 {}: {e}", path.display()))?;
    let parsed = bencode::parse(&data).map_err(|e| e.to_string())?;
    let root = parsed.value.dict().ok_or("torrent 顶层不是字典")?;
    let declared = text(get(root, b"encoding"), Some("utf-8"));
    let declared_opt = (!declared.is_empty()).then_some(declared.as_str());
    let info = get(root, b"info")
        .and_then(Value::dict)
        .ok_or("torrent 缺少 info 字典")?;
    let name = preferred_text(info, b"name", declared_opt);
    let mut trackers = Vec::new();
    if let Some(tiers) = get(root, b"announce-list").and_then(Value::list) {
        for tier in tiers {
            if let Some(xs) = tier.list() {
                let urls = xs
                    .iter()
                    .map(|x| text(Some(x), Some("utf-8")))
                    .filter(|x| !x.is_empty())
                    .collect();
                trackers.push(urls);
            }
        }
    }
    let announce = text(get(root, b"announce"), Some("utf-8"));
    if trackers.is_empty() && !announce.is_empty() {
        trackers.push(vec![announce.clone()]);
    }
    let source = text(get(info, b"source"), declared_opt);
    let publisher = text(get(info, b"publisher"), declared_opt);
    let hash = sha1(
        &data[parsed.info_range.ok_or("无法定位原始 info 字典")?.0..parsed.info_range.unwrap().1],
    );
    let info_hash = hex(&hash).to_ascii_lowercase();
    let mut magnet = format!("magnet:?xt=urn:btih:{info_hash}&dn={}", url_encode(&name));
    for tier in &trackers {
        for tr in tier {
            magnet.push_str("&tr=");
            magnet.push_str(&url_encode(tr));
        }
    }
    let mut list = FileList::default();
    list.validate_name(info);
    let single_file = get(info, b"files").is_none();
    if let Some(files) = get(info, b"files") {
        if get(info, b"length").is_some() {
            list.invalid(0, "同时包含 files 和单文件 length 字段");
        }
        if let Some(values) = files.list().filter(|xs| !xs.is_empty()) {
            for (i, file) in values.iter().enumerate() {
                list.push(i + 1, file, declared_opt);
            }
        } else {
            list.invalid(0, "files 必须是非空文件列表");
        }
    } else {
        let length = get(info, b"length")
            .and_then(Value::int)
            .and_then(|n| u64::try_from(n).ok());
        if length.is_none() {
            list.invalid(0, "单文件种子缺少有效文件长度");
        }
        list.size = length.unwrap_or_default();
        list.entries.push(FileEntry {
            path: name.clone(),
            size: list.size,
            ..Default::default()
        });
    }
    let total_size = list.size;
    let paths_sorted = paths_in_order(&list.raw);
    let names_utf8 = !list.invalid_encoding;
    let has_v1_pieces = get(info, b"pieces").and_then(Value::bytes).is_some();
    let has_v2 = get(info, b"meta version").and_then(Value::int) == Some(2);
    let protocol = match (has_v1_pieces, has_v2) {
        (true, false) => "v1",
        (false, true) => "v2",
        (true, true) => "hybrid",
        (false, false) => "unknown",
    };
    let announce_matches_first_tracker = trackers
        .first()
        .and_then(|tier| tier.first())
        .is_none_or(|tracker| announce == *tracker);
    let piece_length = get(info, b"piece length")
        .and_then(Value::int)
        .unwrap_or(0)
        .max(0) as u64;
    let piece_hashes_valid = get(info, b"pieces")
        .and_then(Value::bytes)
        .is_some_and(|pieces| {
            piece_length > 0
                && pieces.len() % 20 == 0
                && pieces.len() / 20
                    == total_size
                        .div_ceil(piece_length)
                        .try_into()
                        .unwrap_or(usize::MAX)
        });
    Ok(Torrent {
        meta: TorrentMeta {
            name,
            created_by: text(get(root, b"created by"), declared_opt),
            creation_date: get(root, b"creation date").and_then(Value::int),
            comment: preferred_text(root, b"comment", declared_opt),
            source: if source.is_empty() { publisher } else { source },
            encoding: declared,
            private: get(info, b"private").and_then(Value::int) == Some(1),
            piece_length,
            info_hash,
            magnet,
            trackers,
            protocol: protocol.into(),
            paths_sorted,
            names_utf8,
            announce,
            announce_matches_first_tracker,
            piece_hashes_valid,
        },
        files: list.entries,
        issues: list.issues,
        single_file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sorting_requires_one_consistent_order() {
        let sorted = |names: &[&str]| {
            paths_in_order(
                &names
                    .iter()
                    .map(|s| s.as_bytes().to_vec())
                    .collect::<Vec<_>>(),
            )
        };
        assert!(sorted(&["[Fonts]", "CDs/2", "CDs/10", "Scans/a", "SPs/a"]));
        assert!(sorted(&["CDs/10", "CDs/2", "SPs/a", "Scans/a", "[Fonts]"]));
        assert!(!sorted(&["[Fonts]", "CDs/10", "CDs/2"]));
        assert!(!sorted(&["b", "a"]));
    }

    #[test]
    fn parses_minimal_torrent() {
        let dir = std::env::temp_dir();
        let p = dir.join("ati-minimal.torrent");
        fs::write(&p,b"d8:announce14:http://tracker4:infod6:lengthi3e4:name3:foo12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee").unwrap();
        let t = load(&p).unwrap();
        assert_eq!(t.meta.name, "foo");
        assert_eq!(t.files[0].size, 3);
        assert_eq!(t.meta.info_hash.len(), 40);
        assert_eq!(t.meta.protocol, "v1");
        assert!(t.meta.names_utf8);
        let _ = fs::remove_file(p);
    }

    #[test]
    fn utf8_alias_cannot_hide_invalid_primary_or_conflicting_names() {
        let mut files = FileList::default();
        files.validate_name(&BTreeMap::from([
            (b"name".to_vec(), Value::Bytes(vec![0xff])),
            (b"name.utf-8".to_vec(), Value::Bytes(b"Test".to_vec())),
        ]));
        assert!(files.invalid_encoding);

        let mut files = FileList::default();
        for (index, original) in [&[0xff][..], &b"Alt"[..]].into_iter().enumerate() {
            files.push(
                index + 1,
                &Value::Dict(BTreeMap::from([
                    (b"length".to_vec(), Value::Int(123)),
                    (
                        b"path".to_vec(),
                        Value::List(vec![Value::Bytes(original.to_vec())]),
                    ),
                    (
                        b"path.utf-8".to_vec(),
                        Value::List(vec![Value::Bytes(b"File.mkv".to_vec())]),
                    ),
                ])),
                None,
            );
        }
        assert!(files.invalid_encoding);
        assert_eq!(files.entries.len(), 2);
        assert!(
            files
                .issues
                .iter()
                .any(|i| i.code == "torrent-name-conflict")
        );
        assert!(
            files
                .issues
                .iter()
                .any(|i| i.code == "torrent-duplicate-path")
        );
        files.push(
            3,
            &Value::Dict(BTreeMap::from([(b"length".to_vec(), Value::Int(10))])),
            None,
        );
        assert_eq!(files.issues.last().unwrap().code, "torrent-entry");
        assert_eq!(files.size, 256);
        assert_eq!(files.entries.len(), 2);
    }
}
