use crate::model::{AssSummary, Issue, Severity};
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

pub fn inspect(
    path: &Path,
    rel: &str,
    out: &mut AssSummary,
    issues: &mut Vec<Issue>,
) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if !bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        issues.push(Issue::new(
            Severity::Error,
            "ass-no-bom",
            rel,
            "ASS 字幕必须使用 UTF-8 BOM",
        ));
    }
    let body = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        &bytes[3..]
    } else {
        &bytes
    };
    let text = std::str::from_utf8(body).map_err(|_| "ASS 字幕不是 UTF-8".to_string())?;
    if text.as_bytes().windows(1).enumerate().any(|(index, byte)| {
        byte[0] == b'\n' && (index == 0 || text.as_bytes()[index - 1] != b'\r')
    }) {
        issues.push(Issue::new(
            Severity::Error,
            "ass-line-ending",
            rel,
            "ASS 字幕必须使用 CRLF 换行",
        ));
    }
    for section in ["[Aegisub Project Garbage]", "[Aegisub Extradata]"] {
        if text.contains(section) {
            issues.push(Issue::new(
                Severity::Error,
                "ass-private-section",
                rel,
                format!("应删除无用字段 {section}"),
            ));
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_bom_lf_and_private_sections() {
        let path = std::env::temp_dir().join(format!("ati-ass-{}.ass", std::process::id()));
        fs::write(
            &path,
            "[Aegisub Project Garbage]\nStyle: Default, Arial,20\nDialogue: 0,0,0,Default,x\n",
        )
        .unwrap();
        let mut summary = AssSummary::default();
        let mut issues = Vec::new();
        inspect(&path, "x.ass", &mut summary, &mut issues).unwrap();
        let codes = issues
            .iter()
            .map(|issue| issue.code)
            .collect::<BTreeSet<_>>();
        assert!(codes.contains("ass-no-bom"));
        assert!(codes.contains("ass-line-ending"));
        assert!(codes.contains("ass-private-section"));
        let _ = fs::remove_file(path);
    }
}
