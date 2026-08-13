use crate::model::AssSummary;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const TAGS: &[&str] = &[
    "1img", "2img", "3img", "4img", "1vc", "2vc", "3vc", "4vc", "1va", "2va", "3va", "4va",
    "distort", "frs", "fsvp", "jitter", "mover", "moves3", "moves4", "movevc", "rndx", "rndy",
    "rndz", "rnds", "rnd", "z",
];

pub fn inspect(path: &Path, out: &mut AssSummary) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut styles = BTreeMap::new();
    let mut used = BTreeSet::new();
    let mut fonts: BTreeSet<String> = out.used_fonts.iter().cloned().collect();
    let mut warns: BTreeSet<String> = out.style_warnings.iter().cloned().collect();
    let mut tags: BTreeSet<String> = out.unexpected_tags.iter().cloned().collect();
    for (line_no, line) in text.lines().enumerate() {
        if let Some(rest) = line.strip_prefix("Style:") {
            let fields = rest.split(',').map(str::trim).collect::<Vec<_>>();
            if fields.len() > 1 {
                styles.insert(
                    fields[0].to_string(),
                    fields[1].trim_start_matches('@').to_string(),
                );
            }
        }
        if let Some(rest) = line.strip_prefix("Dialogue:") {
            let fields = rest.splitn(10, ',').map(str::trim).collect::<Vec<_>>();
            if fields.len() > 3 {
                let style = fields[3].trim_start_matches('*');
                if let Some(font) = styles.get(style) {
                    used.insert(style.to_string());
                    fonts.insert(font.clone());
                } else {
                    warns.insert(format!("未定义的Style: {style}, 行号: {}", line_no + 1));
                }
            }
            let mut at = 0;
            while let Some(pos) = line[at..].find("\\fn") {
                let start = at + pos + 3;
                let end = line[start..]
                    .find(['\\', '}'])
                    .map_or(line.len(), |x| start + x);
                let font = line[start..end].trim().trim_start_matches('@');
                if !font.is_empty() {
                    fonts.insert(font.to_string());
                }
                at = end;
                if at >= line.len() {
                    break;
                }
            }
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 1;
                let start = i;
                while i < bytes.len()
                    && bytes[i] != b'\\'
                    && bytes[i] != b'('
                    && bytes[i] != b'}'
                    && !bytes[i].is_ascii_digit()
                {
                    i += 1;
                }
                let cmd = &line[start..i];
                for tag in TAGS {
                    if cmd.starts_with(tag) {
                        tags.insert((*tag).into());
                        break;
                    }
                }
            } else {
                i += 1;
            }
        }
    }
    for style in styles.keys() {
        if !used.contains(style) {
            warns.insert(format!("未使用的Style: {style}"));
        }
    }
    out.used_fonts = fonts.into_iter().collect();
    out.style_warnings = warns.into_iter().collect();
    out.unexpected_tags = tags.into_iter().collect();
    Ok(())
}
