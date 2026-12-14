use sevenz_rust::{Password, SevenZReader};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};
use ttf_parser::{Face, name_id};
use zip::ZipArchive;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FontPackage {
    pub names: BTreeSet<String>,
    pub files: usize,
    pub errors: Vec<String>,
    pub nested_paths: Vec<String>,
}

fn read_font(
    reader: &mut dyn Read,
    name: &str,
    size: u64,
    limit: u64,
    out: &mut FontPackage,
) -> std::io::Result<()> {
    let mut data = Vec::new();
    if size <= limit {
        reader.take(limit + 1).read_to_end(&mut data)?;
    }
    if size > limit || data.len() as u64 > limit {
        out.errors
            .push(format!("字体条目超过 {limit} 字节限制: {name}"));
    } else if let Err(error) = add_font(&data, out) {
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

fn add_font(data: &[u8], out: &mut FontPackage) -> Result<(), String> {
    let faces = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    for index in 0..faces {
        let face = Face::parse(data, index).map_err(|error| format!("无法解析字体: {error:?}"))?;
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
                    out.names.insert(value.to_string());
                }
            }
        }
    }
    out.files += 1;
    Ok(())
}

fn check_path(name: &str, out: &mut FontPackage) {
    if name.contains('/') || name.contains('\\') {
        out.nested_paths.push(name.to_string());
    }
}

fn inspect_zip(path: &Path, limit: u64) -> Result<FontPackage, String> {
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
            continue;
        }
        check_path(&name, &mut out);
        if is_font(&name) {
            let size = entry.size();
            if let Err(error) = read_font(&mut entry, &name, size, limit, &mut out) {
                out.errors.push(format!("{name}: {error}"));
            }
        }
    }
    Ok(out)
}

fn inspect_7z(path: &Path, limit: u64) -> Result<FontPackage, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let len = file.metadata().map_err(|error| error.to_string())?.len();
    let mut archive =
        SevenZReader::new(file, len, Password::empty()).map_err(|error| error.to_string())?;
    let mut out = FontPackage::default();
    if let Err(error) = archive.for_each_entries(|entry, reader| {
        if entry.is_directory() {
            return Ok(true);
        }
        let name = entry.name().to_string();
        check_path(&name, &mut out);
        if is_font(&name) {
            read_font(reader, &name, entry.size(), limit, &mut out)
                .map_err(sevenz_rust::Error::io)?;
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
    inspect_with_limit(path, 128 * 1024 * 1024)
}

pub(crate) fn inspect_with_limit(path: &Path, limit: u64) -> Result<FontPackage, String> {
    match path
        .extension()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("7z") => inspect_7z(path, limit),
        Some("zip") => inspect_zip(path, limit),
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
        read_font(&mut &b"long"[..], "large.ttf", 4, 3, &mut out).unwrap();
        read_font(&mut &b"bad"[..], "bad.ttf", 3, 3, &mut out).unwrap();
        assert_eq!(out.errors.len(), 2);
        assert!(out.names.contains("Existing"));
    }

    #[test]
    fn invalid_font_is_rejected() {
        assert!(add_font(&[0; 8], &mut FontPackage::default()).is_err());
    }
}
