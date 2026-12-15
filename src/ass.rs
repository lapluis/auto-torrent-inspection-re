use crate::model::{AssSummary, Issue, Severity};
use std::{collections::BTreeMap, fs, path::Path};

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
    inspect_bytes(&bytes, rel, out, issues)
}

fn time(value: &str) -> Option<u64> {
    let (h, rest) = value.split_once(':')?;
    let (m, s) = rest.split_once(':')?;
    let (s, cs) = s.split_once('.')?;
    if cs.len() != 2
        || m.len() != 2
        || s.len() != 2
        || ![h, m, s, cs]
            .iter()
            .all(|v| v.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let (m, s) = (m.parse::<u64>().ok()?, s.parse::<u64>().ok()?);
    if m >= 60 || s >= 60 {
        return None;
    }
    h.parse::<u64>()
        .ok()?
        .checked_mul(360000)?
        .checked_add(m * 6000 + s * 100 + cs.parse::<u64>().ok()?)
}

fn record_text(run: &str, font: &str, out: &mut AssSummary) {
    if font.is_empty() {
        return;
    }
    let mut chars = run.chars().peekable();
    if run.is_empty() {
        return;
    }
    let glyphs = out.glyphs.entry(font.to_owned()).or_default();
    while let Some(c) = chars.next() {
        if c == '\\' && matches!(chars.peek(), Some('N' | 'n' | 'h')) {
            chars.next();
            continue;
        }
        if c.is_whitespace()
            || c.is_control()
            || matches!(c,'\u{200b}'..='\u{200f}'|'\u{fe00}'..='\u{fe0f}'|'\u{feff}')
        {
            continue;
        }
        glyphs.insert(c);
    }
}

fn inspect_dialogue(
    fields: &[&str],
    styles: &BTreeMap<&str, &str>,
    line: usize,
    rel: &str,
    out: &mut AssSummary,
    issues: &mut Vec<Issue>,
) {
    let (start, end) = (time(fields[1]), time(fields[2]));
    if start.is_none() || end.is_none() || end <= start {
        issues.push(Issue::new(
            Severity::Error,
            "ass-timing",
            rel,
            format!("第 {line} 行 Dialogue 时间格式无效或结束不晚于开始"),
        ));
    }
    let original = fields[3].trim_start_matches('*');
    let style_font = |name: &str, out: &mut AssSummary, issues: &mut Vec<Issue>| {
        if let Some(&font) = styles.get(name) {
            out.used_styles.insert(name.to_string());
            font
        } else {
            let message = format!("未定义的 Style {name}，行号 {line}");
            out.style_warnings.push(format!("{rel} {message}"));
            issues.push(Issue::new(Severity::Warning, "ass-style", rel, message));
            ""
        }
    };
    let mut base = style_font(original, out, issues);
    let mut font = base;
    let mut drawing = false;
    let mut rest = fields[9];
    let mut plain = String::new();
    while let Some((visible, after)) = rest.split_once('{') {
        let Some((block, tail)) = after.split_once('}') else {
            break;
        };
        if !drawing {
            record_text(visible, font, out);
            plain.push_str(visible);
        }
        for tag in block.split('\\').skip(1) {
            if let Some(cmd) = TAGS.iter().find(|&&cmd| tag.starts_with(cmd)) {
                if !out.unexpected_tags.iter().any(|t| t == cmd) {
                    out.unexpected_tags.push((*cmd).to_owned());
                }
            } else if let Some(name) = tag.strip_prefix("fn") {
                let name = name.trim().trim_start_matches('@');
                font = if name.is_empty() { base } else { name };
            } else if let Some(name) = tag.strip_prefix('r') {
                let name = name.trim();
                base = style_font(if name.is_empty() { original } else { name }, out, issues);
                font = base;
                drawing = false;
            } else if let Some(mode) = tag
                .strip_prefix('p')
                .and_then(|v| v.trim().parse::<u32>().ok())
            {
                drawing = mode > 0;
            }
        }
        rest = tail;
    }
    if !drawing {
        record_text(rest, font, out);
        plain.push_str(rest);
    }
    if ["压制", "壓制", "壓製"].iter().any(|key| {
        plain
            .split_once(key)
            .is_some_and(|(_, after)| after.trim_start().starts_with([':', '：']))
    }) && !plain.to_ascii_lowercase().contains("vcb-studio")
        && !issues
            .iter()
            .any(|i| i.code == "ass-credit" && i.path == rel)
    {
        issues.push(Issue::new(
            Severity::Warning,
            "ass-credit",
            rel,
            format!("第 {line} 行可能含压制署名，请与字幕组确认是否改为 VCB-Studio 或删除"),
        ));
    }
}

pub(crate) fn inspect_bytes(
    bytes: &[u8],
    rel: &str,
    out: &mut AssSummary,
    issues: &mut Vec<Issue>,
) -> Result<(), String> {
    let body = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or_else(|| {
        issues.push(Issue::new(
            Severity::Error,
            "ass-no-bom",
            rel,
            "ASS 字幕必须使用 UTF-8 BOM",
        ));
        bytes
    });
    let text = std::str::from_utf8(body).map_err(|_| "ASS 字幕不是有效的 UTF-8".to_owned())?;
    let canonical = text.replace("\r\n", "\n");
    if canonical.contains('\r')
        || body
            .iter()
            .enumerate()
            .any(|(i, &c)| c == b'\n' && (i == 0 || body[i - 1] != b'\r'))
    {
        issues.push(Issue::new(
            Severity::Error,
            "ass-line-ending",
            rel,
            "ASS 字幕必须统一使用 CRLF 换行",
        ));
    }
    let mut styles = BTreeMap::new();
    let mut events = Vec::new();
    let mut section = "";
    let mut malformed = 0;
    for (idx, line) in canonical.split(['\r', '\n']).enumerate() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line;
            if ["[Aegisub Project Garbage]", "[Aegisub Extradata]"]
                .iter()
                .any(|s| s.eq_ignore_ascii_case(line))
            {
                issues.push(Issue::new(
                    Severity::Error,
                    "ass-private-section",
                    rel,
                    format!("应删除无用段 {line}"),
                ));
            }
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        if key.eq_ignore_ascii_case("Style")
            && (section.is_empty()
                || section.eq_ignore_ascii_case("[V4+ Styles]")
                || section.eq_ignore_ascii_case("[V4 Styles]"))
        {
            let mut parts = rest.split(',').map(str::trim);
            if let (Some(name), Some(font)) = (parts.next(), parts.next())
                && !name.is_empty()
                && !font.is_empty()
            {
                styles.insert(name, font.trim_start_matches('@'));
            } else {
                malformed += 1;
            }
        } else if key.eq_ignore_ascii_case("Dialogue")
            && (section.is_empty() || section.eq_ignore_ascii_case("[Events]"))
        {
            let fields = rest.splitn(10, ',').map(str::trim).collect::<Vec<_>>();
            if fields.len() == 10 {
                events.push((idx + 1, fields));
            } else {
                malformed += 1;
            }
        }
    }
    if malformed > 0 || events.is_empty() {
        issues.push(Issue::new(
            Severity::Error,
            "ass-invalid",
            rel,
            format!(
                "可解析 Dialogue 共 {} 行，格式不完整的样式或事件 {malformed} 行",
                events.len()
            ),
        ));
    }
    for (line, fields) in events {
        inspect_dialogue(&fields, &styles, line, rel, out, issues);
    }
    out.defined_styles
        .extend(styles.keys().map(|s| s.to_string()));
    out.glyphs.retain(|_, set| !set.is_empty());
    out.used_fonts = out.glyphs.keys().cloned().collect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn tracks_resets_and_local_errors_across_files() {
        let path = std::env::temp_dir().join(format!("ati-reset-{}.ass", std::process::id()));
        let mut report = crate::model::Report::default();
        for (rel, text) in [
            ("a.ass", "hello"),
            ("b.ass", r"{\rSong}test{\r}{\rMissing}"),
        ] {
            fs::write(&path,format!("\u{feff}Style: Main,A\r\nStyle: Song,B\r\nStyle: Default,C\r\nStyle: Unused,D\r\nDialogue: 0,0:00:00.00,0:00:01.00,Main,,0,0,0,,{text}\r\n")).unwrap();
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
    fn only_rendered_text_counts_and_comments_are_not_commands() {
        let text = concat!(
            "\u{feff}[V4+ Styles]\r\nStyle: Default,Unused\r\nStyle: Other,A\r\n[Events]\r\n",
            "Dialogue: 0,0:00:00.00,0:00:00.80,Default,,0,0,0,,{\\rOther\\1vc&H0011&}Hi{\\p1\\fnDrawing}m 1 2{\\p0\\fnB}Z\\N\r\n",
            "Comment: {\\jitter}\r\n"
        );
        let mut out = AssSummary::default();
        let mut issues = Vec::new();
        inspect_bytes(text.as_bytes(), "a.ass", &mut out, &mut issues).unwrap();
        assert_eq!(out.used_fonts, ["A", "B"]);
        assert_eq!(out.unexpected_tags, ["1vc"]);
        assert_eq!(out.glyphs["B"], ['Z'].into());
        assert!(issues.is_empty());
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
