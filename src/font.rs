use sevenz_rust::{Password, SevenZReader};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};
use ttf_parser::{Face, name_id};
use zip::ZipArchive;

pub(crate) type Glyphs = BTreeMap<String, BTreeSet<char>>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct FontMember {
    pub name: String,
    pub hash: [u8; 32],
    pub aliases: BTreeSet<String>,
    pub covered: Glyphs,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FontPackage {
    pub names: BTreeSet<String>,
    pub files: usize,
    pub errors: Vec<String>,
    pub nested_paths: Vec<String>,
    pub extra_files: Vec<String>,
    pub stored: bool,
    pub(crate) members: Vec<FontMember>,
}

fn read_font(
    reader: &mut dyn Read,
    name: &str,
    size: u64,
    limit: u64,
    out: &mut FontPackage,
    used: &Glyphs,
) -> std::io::Result<()> {
    let mut data = Vec::new();
    if size <= limit {
        reader.take(limit + 1).read_to_end(&mut data)?;
    }
    if size > limit || data.len() as u64 > limit {
        out.errors
            .push(format!("字体条目超过 {limit} 字节限制: {name}"));
    } else if let Err(error) = add_font(&data, name, out, used) {
        out.errors.push(format!("{name}: {error}"));
    }
    Ok(())
}

fn is_font(name: &str) -> bool {
    matches!(
        Path::new(name)
            .extension()
            .map(|value| value.to_string_lossy().to_ascii_lowercase())
            .as_deref(),
        Some("ttf" | "otf" | "ttc" | "otc")
    )
}

fn add_font(data: &[u8], file: &str, out: &mut FontPackage, used: &Glyphs) -> Result<(), String> {
    let mut member = FontMember {
        name: file.to_owned(),
        hash: Sha256::digest(data).into(),
        ..Default::default()
    };
    let faces = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    for index in 0..faces {
        let face = Face::parse(data, index).map_err(|error| format!("无法解析字体: {error:?}"))?;
        let mut aliases = BTreeSet::new();
        for name in face.names() {
            if matches!(
                name.name_id,
                name_id::FAMILY
                    | name_id::FULL_NAME
                    | name_id::POST_SCRIPT_NAME
                    | name_id::TYPOGRAPHIC_FAMILY
                    | name_id::WWS_FAMILY
            ) && let Some(value) = name.to_string()
            {
                let value = value.trim().trim_start_matches('@');
                if !value.is_empty() {
                    out.names.insert(value.to_owned());
                    aliases.insert(value.to_lowercase());
                }
            }
        }
        for (font, chars) in used {
            if aliases.contains(&font.to_lowercase()) {
                let covered = member.covered.entry(font.to_owned()).or_default();
                covered.extend(
                    chars
                        .iter()
                        .copied()
                        .filter(|c| face.glyph_index(*c).is_some()),
                );
            }
        }
        member.aliases.extend(aliases);
    }
    if member.aliases.is_empty() {
        return Err("字体没有可识别的名称".into());
    }
    out.members.push(member);
    out.files += 1;
    Ok(())
}

fn check_path(name: &str, out: &mut FontPackage) {
    if name.contains('/') || name.contains('\\') {
        out.nested_paths.push(name.to_string());
    }
}

fn inspect_zip(path: &Path, limit: u64, used: &Glyphs) -> Result<FontPackage, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut zip = ZipArchive::new(file).map_err(|error| error.to_string())?;
    let mut out = FontPackage::default();
    for index in 0..zip.len() {
        let mut entry = match zip.by_index(index) {
            Ok(entry) => entry,
            Err(error) => {
                out.errors.push(format!("条目 {index}: {error}"));
                continue;
            }
        };
        let name = entry.name().to_string();
        if entry.is_dir() {
            out.nested_paths.push(name);
            continue;
        }
        check_path(&name, &mut out);
        if is_font(&name) {
            let size = entry.size();
            if let Err(error) = read_font(&mut entry, &name, size, limit, &mut out, used) {
                out.errors.push(format!("{name}: {error}"));
            }
        } else {
            out.extra_files.push(name);
        }
    }
    Ok(out)
}

fn stored(folder: &sevenz_rust::Archive) -> bool {
    !folder.folders.is_empty()
        && folder.folders.iter().all(|f| {
            f.coders
                .iter()
                .all(|c| c.decompression_method_id() == sevenz_rust::SevenZMethod::ID_COPY)
        })
}

pub(crate) fn inspect_artbook(path: &Path) -> Result<Vec<&'static str>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let reader = SevenZReader::new(file, len, Password::empty()).map_err(|e| e.to_string())?;
    let archive = reader.archive();
    let mut problems = Vec::new();
    if archive.files.iter().all(|e| e.is_directory()) {
        problems.push("没有图册文件");
    }
    if archive
        .files
        .iter()
        .any(|e| e.is_directory() || e.name().contains(['/', '\\']))
    {
        problems.push("应直接打包图片，不应套目录");
    }
    if !archive.folders.is_empty() && !stored(archive) {
        problems.push("应使用仅存储模式");
    }
    Ok(problems)
}

fn inspect_7z(path: &Path, limit: u64, used: &Glyphs) -> Result<FontPackage, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let len = file.metadata().map_err(|error| error.to_string())?.len();
    let mut archive =
        SevenZReader::new(file, len, Password::empty()).map_err(|error| error.to_string())?;
    let mut out = FontPackage {
        stored: stored(archive.archive()),
        nested_paths: archive
            .archive()
            .files
            .iter()
            .filter(|e| e.is_directory())
            .map(|e| e.name().to_owned())
            .collect(),
        ..Default::default()
    };
    if let Err(error) = archive.for_each_entries(|entry, reader| {
        if entry.is_directory() {
            return Ok(true);
        }
        let name = entry.name();
        check_path(name, &mut out);
        if is_font(name) {
            read_font(reader, name, entry.size(), limit, &mut out, used)
                .map_err(sevenz_rust::Error::io)?;
        } else {
            out.extra_files.push(name.to_owned());
        }
        // Bound the work needed to skip an entry in a solid archive.
        if entry.size() > 512 * 1024 * 1024 {
            return Err(sevenz_rust::Error::other(format!(
                "无法跳过超大 7Z 条目: {name}"
            )));
        }
        // Solid archives share a decoder, including skipped non-font entries.
        std::io::copy(reader, &mut std::io::sink()).map_err(sevenz_rust::Error::io)?;
        Ok(true)
    }) {
        out.errors.push(error.to_string());
    }
    Ok(out)
}

pub fn inspect_package(path: &Path) -> Result<FontPackage, String> {
    inspect_with_limit(path, 128 * 1024 * 1024, &Glyphs::new())
}

pub(crate) fn inspect_with_limit(
    path: &Path,
    limit: u64,
    used: &Glyphs,
) -> Result<FontPackage, String> {
    match path
        .extension()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("7z") => inspect_7z(path, limit, used),
        Some("zip") => inspect_zip(path, limit, used),
        _ => Err("字体包必须是 7Z 或 ZIP".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_supported_font_extensions() {
        assert!(is_font("a.TTF"));
        assert!(is_font("a.otc"));
        assert!(!is_font("a.txt"));
    }

    #[test]
    fn nested_paths_are_detected() {
        let mut package = FontPackage::default();
        check_path("fonts/a.ttf", &mut package);
        check_path("b.otf", &mut package);
        assert_eq!(package.nested_paths, ["fonts/a.ttf"]);
    }

    #[test]
    fn oversized_and_invalid_entries_keep_previous_results() {
        let mut out = FontPackage::default();
        out.names.insert("Existing".into());
        read_font(
            &mut &b"long"[..],
            "large.ttf",
            4,
            3,
            &mut out,
            &Glyphs::new(),
        )
        .unwrap();
        read_font(&mut &b"bad"[..], "bad.ttf", 3, 3, &mut out, &Glyphs::new()).unwrap();
        assert_eq!(out.errors.len(), 2);
        assert!(out.names.contains("Existing"));
    }

    #[test]
    fn invalid_font_is_rejected() {
        assert!(
            add_font(
                &[0; 8],
                "bad.ttf",
                &mut FontPackage::default(),
                &Glyphs::new()
            )
            .is_err()
        );
    }
}
