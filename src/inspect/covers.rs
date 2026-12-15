//! Only inspect JPEG marker segments, never search compressed image data
//! for EXIF strings. A shared picture is one finding per affected album.
use crate::{
    RuleSet,
    layout::album_directory,
    model::{Issue, Severity},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
};

fn jpeg_metadata(mut input: impl Read) -> io::Result<Vec<&'static str>> {
    let mut header = [0; 2];
    input.read_exact(&mut header)?;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "无效的 JPEG 段");
    if header != [0xff, 0xd8] {
        return Err(invalid());
    }
    let mut names = BTreeSet::new();
    loop {
        input.read_exact(&mut header)?;
        if header[0] != 0xff {
            return Err(invalid());
        }
        while header[1] == 0xff {
            input.read_exact(&mut header[1..])?;
        }
        let marker = header[1];
        match marker {
            0xda | 0xd9 => break,
            0x01 | 0xd0..=0xd7 => continue,
            _ => {}
        }
        input.read_exact(&mut header)?;
        let len = u16::from_be_bytes(header)
            .checked_sub(2)
            .ok_or_else(invalid)?;
        let mut prefix = [0u8; 64];
        let prefix_len = prefix.len().min(usize::from(len));
        input.read_exact(&mut prefix[..prefix_len])?;
        let data = &prefix[..prefix_len];
        match marker {
            0xe1 if data.starts_with(b"Exif\0\0") => {
                names.insert("EXIF");
            }
            0xe1 if data.starts_with(b"http://ns.adobe.com/xap/")
                || data.starts_with(b"http://ns.adobe.com/xmp/") =>
            {
                names.insert("XMP");
            }
            0xed if data.starts_with(b"Photoshop 3.0\0") => {
                names.insert("Photoshop/IPTC");
            }
            0xfe if len > 0 => {
                names.insert("JPEG 注释");
            }
            _ => {} // In particular JFIF and ICC colour profiles are not personal metadata.
        }
        let rest = u64::from(len) - prefix_len as u64;
        if io::copy(&mut input.by_ref().take(rest), &mut io::sink())? != rest {
            return Err(invalid());
        }
    }
    Ok(names.into_iter().collect())
}

fn inspect_jpeg(
    reader: impl Read,
    width: usize,
    height: usize,
    path: &str,
    issues: &mut Vec<Issue>,
    rules: &RuleSet,
) {
    let short = width.min(height);
    let limits = &rules.config.limits;
    if short < limits.cover_short_edge_min {
        issues.push(Issue::new(
            Severity::Error,
            "cd-cover-resolution",
            path,
            format!(
                "封面短边仅 {short} 像素，不得小于 {}",
                limits.cover_short_edge_min
            ),
        ));
    } else if short > limits.cover_short_edge_warn_max {
        issues.push(Issue::new(
            Severity::Warning,
            "cd-cover-large",
            path,
            format!(
                "封面为 {width}×{height}，短边一般不超过 {} 像素，请复核",
                limits.cover_short_edge_warn_max
            ),
        ));
    }
    match jpeg_metadata(reader) {
        Ok(names) if !names.is_empty() => issues.push(Issue::new(
            Severity::Error,
            "cd-cover-metadata",
            path,
            format!("封面应移除图片元数据，发现 {}", names.join("、")),
        )),
        Err(e) => issues.push(Issue::new(
            Severity::Error,
            "cd-cover-format",
            path,
            format!("封面 JPEG 标记读取失败。{e}"),
        )),
        _ => {}
    }
}

pub(super) fn external(
    path: &std::path::Path,
    rel: &str,
    width: usize,
    height: usize,
    issues: &mut Vec<Issue>,
    rules: &RuleSet,
) {
    match std::fs::File::open(path) {
        Ok(file) => inspect_jpeg(io::BufReader::new(file), width, height, rel, issues, rules),
        Err(e) => issues.push(Issue::new(Severity::Error, "file-read", rel, e.to_string())),
    }
}

struct Group {
    issues: Vec<Issue>,
    first: String,
    count: usize,
    description: String,
}
#[derive(Default)]
pub(super) struct Covers {
    groups: BTreeMap<(String, [u8; 32]), Group>,
}

impl Covers {
    pub fn record(&mut self, data: &[u8], rel: &str, rules: &RuleSet) -> String {
        let album = album_directory(rel).unwrap_or(rel);
        let hash: [u8; 32] = Sha256::digest(data).into();
        let group = self.groups.entry((album.into(), hash)).or_insert_with(|| {
            let mut issues = Vec::new();
            let mut description = "内嵌封面无法识别".to_string();
            if let Ok(size) = imagesize::blob_size(data) {
                description = format!("内嵌封面 {}×{}", size.width, size.height);
                if data.starts_with(&[0xff, 0xd8, 0xff]) {
                    inspect_jpeg(data, size.width, size.height, rel, &mut issues, rules);
                } else {
                    issues.push(Issue::new(
                        Severity::Error,
                        "cd-cover-format",
                        rel,
                        "内嵌封面必须是 JPG 图片",
                    ));
                    if size.width.min(size.height) < rules.config.limits.cover_short_edge_min {
                        issues.push(Issue::new(
                            Severity::Error,
                            "cd-cover-resolution",
                            rel,
                            format!(
                                "封面为 {}×{}，短边不得小于 {} 像素",
                                size.width, size.height, rules.config.limits.cover_short_edge_min
                            ),
                        ));
                    }
                }
            } else {
                issues.push(Issue::new(
                    Severity::Error,
                    "cd-cover-format",
                    rel,
                    "无法读取内嵌图片的实际格式和尺寸",
                ));
            }
            Group {
                issues,
                first: rel.into(),
                count: 0,
                description,
            }
        });
        group.count += 1;
        format!(
            "{} / SHA-256 {}",
            group.description,
            crate::util::hex(&hash[..8])
        )
    }
    pub fn finish(self, issues: &mut Vec<Issue>) {
        for ((album, hash), group) in self.groups {
            for mut issue in group.issues {
                if group.count > 1 {
                    issue.path = album.clone();
                    issue.message.push_str(&format!(
                        "（{} 首共用，SHA-256 前缀 {}，例如 {}）",
                        group.count,
                        crate::util::hex(&hash[..8]),
                        crate::naming::split(&group.first).1
                    ));
                }
                issues.push(issue);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_markers_but_ignores_icc_and_entropy_data() {
        let mut jpeg = vec![255, 216];
        for (id, payload) in [
            (0xe2, &b"ICC_PROFILE\0"[..]),
            (0xe1, b"Exif\0\0data"),
            (0xe1, b"http://ns.adobe.com/xap/1.0/\0"),
        ] {
            jpeg.extend([0xff, id]);
            jpeg.extend(((payload.len() + 2) as u16).to_be_bytes());
            jpeg.extend(payload);
        }
        jpeg.extend([255, 218, 255, 254, 0, 4, 1, 2, 255, 217]);
        assert_eq!(jpeg_metadata(&jpeg[..]).unwrap(), ["EXIF", "XMP"]);
        assert!(jpeg_metadata(&jpeg[..7]).is_err());
    }
    #[test]
    fn upper_limit_is_advisory_and_lower_limit_is_required() {
        let rules = RuleSet::bundled().unwrap();
        for (side, level) in [
            (749, Some(Severity::Error)),
            (750, None),
            (2000, None),
            (2001, Some(Severity::Warning)),
        ] {
            let mut r = crate::Report::default();
            inspect_jpeg(
                &[255, 216, 255, 217][..],
                side,
                3000,
                "Cover.jpg",
                &mut r.issues,
                &rules,
            );
            rules.apply(&mut r);
            assert_eq!(r.issues.first().map(|i| i.severity), level);
        }
    }

    #[test]
    fn identical_artwork_is_reported_once_in_each_album() {
        let mut covers = Covers::default();
        let rules = RuleSet::bundled().unwrap();
        for name in ["A/01", "A/02", "B/01"] {
            covers.record(b"broken artwork", &format!("CDs/{name}.flac"), &rules);
        }
        let mut issues = Vec::new();
        covers.finish(&mut issues);
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].path, "CDs/A");
        assert!(issues[0].message.contains("2 首共用"));
        assert_eq!(issues[1].path, "CDs/B/01.flac");
    }
}
