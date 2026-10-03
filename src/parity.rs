use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;
static EP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?P<pre>[^0-9\[\]]*)?(?P<num>[0-9]+)(?:[vV][0-9]+)?$").unwrap());
static TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]").unwrap());
static EXT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)\.(mkv|mp4)$").unwrap());
struct Entry {
    parent: String,
    group: String,
    title: String,
    kind: String,
    num: u32,
}
fn parse(p: &str) -> Option<Entry> {
    let path = std::path::Path::new(p);
    let file = path.file_name()?.to_str()?;
    let cap = EXT_RE.find(file)?;
    let stem = &file[..cap.start()];
    let toks: Vec<regex::Captures<'_>> = TOKEN_RE.captures_iter(stem).collect();
    if toks.len() < 2 {
        return None;
    }
    let group = toks[0].get(1)?.as_str();
    if !file.starts_with('[') || !group.contains("VCB-S") {
        return None;
    }
    let idx = 1;
    let tag = toks[idx].get(1)?.as_str();
    let m = EP_RE.captures(tag)?;
    let kind = m
        .name("pre")
        .map(|x| x.as_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    let num: u32 = m.name("num")?.as_str().parse().ok()?;
    let title = stem[toks[0].get(0)?.end()..toks[idx].get(0)?.start()]
        .trim()
        .to_string();
    let parent = path
        .parent()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(Entry {
        parent,
        group: group.to_string(),
        title,
        kind,
        num,
    })
}
pub fn numbering_gaps(paths: &[String]) -> Vec<(String, String)> {
    type Group = (String, String, String, String);
    let mut groups: BTreeMap<Group, BTreeMap<u32, ()>> = BTreeMap::new();
    for p in paths {
        if let Some(e) = parse(p) {
            groups
                .entry((e.parent, e.group, e.title, e.kind))
                .or_default()
                .insert(e.num, ());
        }
    }
    let mut out = Vec::new();
    for ((parent, group, title, kind), nums) in groups {
        let v: Vec<u32> = nums.keys().copied().collect();

        let mut parts: Vec<String> = Vec::new();
        if v[0] > 1 {
            parts.push("缺少开篇编号".to_string());
        }
        let mut ranges: Vec<String> = Vec::new();
        let mut prev = v[0];
        for &n in &v[1..] {
            if n > prev.saturating_add(1) {
                if ranges.len() < 8 {
                    ranges.push(format!("{:02}-{:02}", prev + 1, n - 1));
                } else if ranges.len() == 8 {
                    ranges.push("…".to_string());
                }
            }
            prev = n;
        }
        if !ranges.is_empty() {
            parts.push(format!("缺少 {}", ranges.join("、")));
        }
        if parts.is_empty() {
            continue;
        }
        let label = format!("[{group}] {title} {kind}")
            .chars()
            .take(80)
            .collect::<String>();
        let mut msg = format!("{label} 编号可能不连续：{}", parts.join("；"));
        if msg.chars().count() > 200 {
            msg = msg.chars().take(199).collect::<String>() + "…";
        }
        out.push((parent, msg));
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
