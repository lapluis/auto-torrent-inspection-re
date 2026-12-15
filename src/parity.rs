use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;
// Parse the first bracket after the title only. _EP03 refers to the
// source episode, not the ordinal of an NC item. Never expand a range.
static EP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^(?<kind>[^0-9\[\]]*?)(?<num>[0-9]+)(?:-(?<end>[0-9]+))?(?:[vV][0-9]+)?(?:_EP[0-9]+(?:[-&][0-9]+)*|_[0-9]+)?(?: ?\([^)]+\))?$"
).unwrap()
});

pub fn numbering_gaps(paths: &[String]) -> Vec<(String, String)> {
    use crate::naming::{in_area, is_video, split};
    type Group<'a> = (&'a str, &'a str, String);
    let mut groups: BTreeMap<Group<'_>, Vec<(u32, u32, &str)>> = BTreeMap::new();
    // Repeated torrent paths have their own error. A different file with
    // the same episode label is still a numbering problem.
    let mut seen = std::collections::BTreeSet::new();
    for path in paths {
        if !seen.insert(path.as_str()) {
            continue;
        }
        let (parent, name) = split(path);
        if !is_video(name) || in_area(path, "CDs") || in_area(path, "Scans") {
            continue;
        }
        let Some((group, rest)) = name.strip_prefix('[').and_then(|s| s.split_once(']')) else {
            continue;
        };
        if !group.contains("VCB-S") {
            continue;
        }
        let Some((_, tags)) = rest.split_once('[') else {
            continue;
        };
        let Some((label, _)) = tags.split_once(']') else {
            continue;
        };
        let Some(m) = EP_RE.captures(label) else {
            continue;
        };
        let Ok(start) = m["num"].parse::<u32>() else {
            continue;
        };
        let end = m
            .name("end")
            .and_then(|v| v.as_str().parse().ok())
            .unwrap_or(start);
        let kind = m["kind"].trim_end().to_ascii_uppercase();
        let title = name[..name.len() - tags.len() - 1].trim();
        groups
            .entry((parent, title, kind))
            .or_default()
            .push((start, end, label));
    }
    let mut out = Vec::new();
    for ((parent, title, kind), mut entries) in groups {
        entries.sort_unstable();
        let mut problems = Vec::new();
        let (first, _, _) = entries[0];
        if first > 1 {
            problems.push(if first == 2 {
                "缺少 01".to_owned()
            } else {
                format!("缺少 01-{:02}", first - 1)
            });
        }
        let mut previous = None;
        let mut high = first;
        for (start, end, label) in entries {
            if start > high.saturating_add(1) {
                problems.push(if start - high == 2 {
                    format!("缺少 {:02}", high + 1)
                } else {
                    format!("缺少 {:02}-{:02}", high + 1, start - 1)
                });
            }
            if previous == Some((start, end, label)) {
                problems.push(format!("编号 {label} 重复"));
            }
            if end < start {
                problems.push(format!("区间倒置 {label}"));
            }
            previous = Some((start, end, label));
            high = high.max(start).max(end);
            if problems.len() >= 8 {
                problems.push("…".into());
                break;
            }
        }
        if !problems.is_empty() {
            let group = format!("{title} {kind}")
                .trim_end()
                .chars()
                .take(80)
                .collect::<String>();
            let msg = format!("{group} 编号可能不连续，{}", problems.join("，"));
            out.push((
                if parent.is_empty() {
                    ".".to_string()
                } else {
                    parent.to_string()
                },
                msg.chars().take(200).collect(),
            ));
        }
    }
    out
}

pub fn png_ratio(header: &[u8], file_size: u64) -> Result<Option<f64>, String> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if header.len() < 33 {
        return Err("PNG 头部不足 33 字节".into());
    }
    if header[..8] != SIG {
        return Err("PNG 签名无效".into());
    }
    if u32::from_be_bytes(header[8..12].try_into().unwrap()) != 13 {
        return Err("IHDR 长度无效".into());
    }
    if &header[12..16] != b"IHDR" {
        return Err("首个块不是 IHDR".into());
    }
    let d = &header[16..29];
    let w = u32::from_be_bytes(d[0..4].try_into().unwrap()) as u64;
    let h = u32::from_be_bytes(d[4..8].try_into().unwrap()) as u64;
    if w == 0 || h == 0 {
        return Err("图像尺寸为零".into());
    }
    let (depth, color, comp, filt, inter) = (d[8], d[9], d[10], d[11], d[12]);
    let ch: u128 = match color {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err("颜色类型无效".into()),
    };
    let ok = match color {
        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
        2 | 4 | 6 => matches!(depth, 8 | 16),
        3 => matches!(depth, 1 | 2 | 4 | 8),
        _ => false,
    };
    if !ok {
        return Err("位深与颜色类型不匹配".into());
    }
    if comp != 0 || filt != 0 || inter > 1 {
        return Err("压缩/过滤/交错参数无效".into());
    }
    if color == 3 {
        return Ok(None);
    }
    let row_bits = (w as u128) * ch * (depth as u128);
    let raw = row_bits.div_ceil(8) * (h as u128);
    if raw == 0 {
        return Err("图像尺寸无效".into());
    }
    Ok(Some((file_size as f64) * 0.99820 / (raw as f64)))
}
