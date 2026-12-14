use crate::{
    bencode::{self, Value},
    model::{FileEntry, TorrentMeta},
    util::{decode_text, hex, sha1, url_encode},
};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Clone, Debug)]
pub struct Torrent {
    pub meta: TorrentMeta,
    pub files: Vec<FileEntry>,
    pub single_file: bool,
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

fn preferred_bytes<'a>(d: &'a BTreeMap<Vec<u8>, Value>, key: &[u8]) -> Option<&'a [u8]> {
    let mut utf = key.to_vec();
    utf.extend_from_slice(b".utf-8");
    get(d, &utf)
        .and_then(Value::bytes)
        .or_else(|| get(d, key).and_then(Value::bytes))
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
    let mut files = Vec::new();
    let mut total_size = 0u64;
    let single_file = get(info, b"files").is_none();
    let mut names_utf8 =
        preferred_bytes(info, b"name").is_some_and(|x| std::str::from_utf8(x).is_ok());
    let mut raw_paths = Vec::<Vec<u8>>::new();
    if let Some(xs) = get(info, b"files").and_then(Value::list) {
        for x in xs {
            let Some(fd) = x.dict() else { continue };
            let file_size = get(fd, b"length").and_then(Value::int).unwrap_or(0).max(0) as u64;
            total_size = total_size.saturating_add(file_size);
            let Some(parts) = get(fd, b"path.utf-8")
                .or_else(|| get(fd, b"path"))
                .and_then(Value::list)
            else {
                continue;
            };
            let components = parts
                .iter()
                .map(|v| text(Some(v), declared_opt))
                .collect::<Vec<_>>();
            let raw_components = parts
                .iter()
                .map(|value| value.bytes().unwrap_or_default().to_vec())
                .collect::<Vec<_>>();
            names_utf8 &= raw_components
                .iter()
                .all(|component| std::str::from_utf8(component).is_ok());
            raw_paths.push(raw_components.iter().enumerate().fold(
                Vec::new(),
                |mut path, (index, component)| {
                    if index > 0 {
                        path.push(b'/');
                    }
                    path.extend_from_slice(component);
                    path
                },
            ));
            if components
                .last()
                .is_some_and(|s| s.starts_with("_____padding_file"))
            {
                continue;
            }
            files.push(FileEntry {
                path: components.join("/"),
                size: file_size,
                details: Vec::new(),
                audio: None,
            });
        }
    } else {
        total_size = get(info, b"length")
            .and_then(Value::int)
            .unwrap_or(0)
            .max(0) as u64;
        files.push(FileEntry {
            path: name.clone(),
            size: total_size,
            details: Vec::new(),
            audio: None,
        });
    }
    let paths_sorted = paths_in_order(&raw_paths);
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
            announce_matches_first_tracker,
            piece_hashes_valid,
        },
        files,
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
}
