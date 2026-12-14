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
    let mut fonts: BTreeSet<String> = out.used_fonts.iter().cloned().collect();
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
            if let Some(style) = fields.get(3) {
                let mut use_style = |name: &str| {
                    if let Some(font) = styles.get(name) {
                        out.used_styles.insert(name.to_string());
                        fonts.insert(font.clone());
                    } else {
                        let message = format!("未定义的Style: {name}, 行号: {}", line_no + 1);
                        out.style_warnings.push(format!("{rel}: {message}"));
                        issues.push(Issue::new(Severity::Warning, "ass-style", rel, message));
                    }
                };
                use_style(style.trim_start_matches('*'));
                let text = fields.get(9).copied().unwrap_or_default();
                let overrides = text
                    .split('{')
                    .skip(1)
                    .filter_map(|block| block.split_once('}'))
                    .flat_map(|(block, _)| block.split('\\').skip(1));
                for tag in overrides.clone() {
                    if let Some(reset) = tag.strip_prefix('r').map(str::trim)
                        && !reset.is_empty()
                        && !tag.starts_with("rnd")
                    {
                        use_style(reset);
                    }
                }
                for tag in overrides {
                    if let Some(font) = tag
                        .strip_prefix("fn")
                        .map(|s| s.trim_end_matches(')').trim().trim_start_matches('@'))
                        && !font.is_empty()
                    {
                        fonts.insert(font.to_string());
                    }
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
    out.defined_styles.extend(styles.into_keys());
    out.used_fonts = fonts.into_iter().collect();
    out.unexpected_tags = tags.into_iter().collect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_resets_and_local_errors_across_files() {
        let path = std::env::temp_dir().join(format!("ati-reset-{}.ass", std::process::id()));
        let mut report = crate::model::Report::default();
        for (rel, text) in [
            ("a.ass", "hello"),
            ("b.ass", r"{\rSong}test{\r}{\rMissing}"),
        ] {
            fs::write(&path,format!("\u{feff}Style: Main,A\r\nStyle: Song,B\r\nStyle: Default,C\r\nStyle: Unused,D\r\nDialogue: 0,0,0,Main,,0,0,0,,{text}\r\n")).unwrap();
            inspect(&path, rel, &mut report.ass, &mut report.issues).unwrap();
        }
        let _ = fs::remove_file(path);
        assert_eq!(report.ass.used_fonts, ["A", "B"]);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].path, "b.ass");
        assert!(report.issues[0].message.contains("Missing"));
        assert!(report.ass.used_styles.contains("Song"));
    }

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
