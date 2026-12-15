use encoding_rs::Encoding;
use regex::Regex;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
static FILE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^[ \t]*(?i-u:FILE)[ \t]+"([^"]*)"[ \t]+[A-Za-z0-9]+[ \t]*(?:\r?\n)?$"#).unwrap()
});
static FILEHEAD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[ \t]*(?i-u:FILE)(?:[ \t\r\n]|$)").unwrap());
const AUDIO_EXTS: &[&str] = &[
    "flac", "wv", "m4a", "tak", "ape", "tta", "wav", "mp3", "bin", "img",
];
pub struct RepairPlan {
    pub path: PathBuf,
    pub changes: Vec<String>,
    original: Vec<u8>,
    replacement: Vec<u8>,
}
enum Enc {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Other(&'static Encoding),
}
fn enc_name(e: &Enc) -> String {
    match e {
        Enc::Utf8 => "UTF-8".into(),
        Enc::Utf8Bom => "UTF-8 (BOM)".into(),
        Enc::Utf16Le => "UTF-16LE (BOM)".into(),
        Enc::Utf16Be => "UTF-16BE (BOM)".into(),
        Enc::Other(x) => x.name().into(),
    }
}
fn decode(bytes: &[u8], label: Option<&str>) -> Result<(String, Enc), String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let s = std::str::from_utf8(&bytes[3..]).map_err(|_| "UTF-8 BOM 内容无效".to_string())?;
        return Ok((s.to_string(), Enc::Utf8Bom));
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let be = bytes[0] == 0xFE;
        let e = if be {
            encoding_rs::UTF_16BE
        } else {
            encoding_rs::UTF_16LE
        };
        let (s, bad) = e.decode_without_bom_handling(&bytes[2..]);
        if bad {
            return Err("UTF-16 内容无效".into());
        }
        return Ok((s.into_owned(), if be { Enc::Utf16Be } else { Enc::Utf16Le }));
    }
    match label {
        Some(l) => {
            let e = Encoding::for_label(l.trim().as_bytes())
                .ok_or_else(|| format!("未知编码标签: {l}"))?;
            match e.decode_without_bom_handling_and_without_replacement(bytes) {
                Some(c) => Ok((c.into_owned(), Enc::Other(e))),
                None => Err(format!("内容不是有效的 {}", e.name())),
            }
        }
        None => {
            let s = std::str::from_utf8(bytes).map_err(|_| {
                let detected = crate::util::detect_text_encoding(bytes);
                if detected.confidence != crate::util::EncodingConfidence::Low {
                    format!(
                        "文件不是严格 UTF-8（推测可能为 {}，置信度 {} {}%）；如确认请显式指定 --encoding {}",
                        detected.display_name,
                        detected.confidence.label(),
                        detected.score,
                        detected.label
                    )
                } else {
                    "文件不是严格 UTF-8；如为旧编码请显式指定 --encoding".to_string()
                }
            })?;
            Ok((s.to_string(), Enc::Utf8))
        }
    }
}
fn check_path(path: &Path) -> Result<(), String> {
    let md = fs::symlink_metadata(path).map_err(|e| format!("无法读取路径: {e}"))?;
    if md.file_type().is_symlink() {
        return Err("拒绝符号链接".into());
    }
    if !md.is_file() {
        return Err("仅支持普通 .cue 文件".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x400 != 0 {
            return Err("拒绝 Windows 重解析点".into());
        }
    }
    let mut cur = path.parent().map(|p| p.to_path_buf());
    while let Some(p) = cur {
        if p.as_os_str().is_empty() {
            break;
        }
        if let Ok(m) = fs::symlink_metadata(&p) {
            if m.file_type().is_symlink() {
                return Err("路径包含符号链接目录".into());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return Err("路径包含重解析点".into());
                }
            }
        }
        cur = p.parent().map(|q| q.to_path_buf());
    }
    if !path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("cue"))
        .unwrap_or(false)
    {
        return Err("仅支持 .cue 文件".into());
    }
    Ok(())
}
pub(crate) fn safe_basename(name: &str) -> bool {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains(':') {
        return false;
    }
    if name == "." || name == ".." {
        return false;
    }
    Path::new(name)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
}
fn resolve(dir: &Path, name: &str) -> Result<Option<String>, String> {
    let requested = dir.join(name);
    match fs::symlink_metadata(&requested) {
        Ok(metadata) => {
            if !audio_file(&requested, &metadata) {
                return Err(format!("引用不是普通音频文件: {name}"));
            }
            return Ok(None);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if stem.is_empty() {
        return Ok(None);
    }
    let mut found: Option<String> = None;
    for ent in fs::read_dir(dir).map_err(|e| format!("无法读取目录: {e}"))? {
        let ent = ent.map_err(|e| e.to_string())?;
        let fname = ent.file_name();
        let f = match fname.to_str() {
            Some(x) => x.to_string(),
            None => continue,
        };
        let p = Path::new(&f);
        let ext = p
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "cue" || ext == "bak" || !AUDIO_EXTS.contains(&ext.as_str()) {
            continue;
        }
        if p.file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            != stem
        {
            continue;
        }
        let metadata = fs::symlink_metadata(ent.path()).map_err(|e| e.to_string())?;
        if !audio_file(&ent.path(), &metadata) {
            return Err(format!("音频候选不是普通文件: {f}"));
        }
        if found.is_some() {
            return Err(format!("存在多个与 {name} 同名的音频候选文件"));
        }
        found = Some(f);
    }
    found
        .map(Some)
        .ok_or_else(|| format!("没有与 {name} 唯一匹配的音频文件"))
}
fn audio_file(path: &Path, metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    metadata.is_file()
        && !metadata.file_type().is_symlink()
        && path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| AUDIO_EXTS.contains(&value.to_ascii_lowercase().as_str()))
}
pub fn plan(path: &Path, encoding: Option<&str>) -> Result<RepairPlan, String> {
    let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
    let path = absolute.as_path();
    check_path(path)?;
    let bytes = fs::read(path).map_err(|e| format!("读取失败: {e}"))?;
    let (text, enc) = decode(&bytes, encoding)?;

    let dir = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mut changes = Vec::new();
    if !matches!(enc, Enc::Utf8Bom) {
        changes.push(format!("编码: {} -> UTF-8 BOM", enc_name(&enc)));
    }
    let mut parts: Vec<String> = Vec::new();
    for raw in text.split_inclusive('\n') {
        let line = raw.to_string();
        let mut line = line;
        if FILEHEAD_RE.is_match(line.as_str()) {
            let caps = FILE_RE
                .captures(&line)
                .ok_or_else(|| format!("FILE 指令格式错误: {line}"))?;
            let m = caps.get(1).unwrap();
            let (ms, me, name) = (m.start(), m.end(), m.as_str().to_string());
            if !safe_basename(&name) {
                return Err(format!("FILE 引用路径无效: {name}"));
            }
            if let Some(rep) = resolve(&dir, &name)?
                && rep != name
            {
                let mut s = String::with_capacity(line.len() + rep.len());
                s.push_str(&line[..ms]);
                s.push_str(&rep);
                s.push_str(&line[me..]);
                changes.push(format!("FILE \"{name}\" -> \"{rep}\""));
                line = s;
            }
        }
        parts.push(line);
    }
    let mut replacement = vec![0xEF, 0xBB, 0xBF];
    replacement.extend_from_slice(parts.concat().as_bytes());
    if replacement == bytes {
        changes.clear();
    }
    Ok(RepairPlan {
        path: path.to_path_buf(),
        changes,
        original: bytes,
        replacement,
    })
}
impl RepairPlan {
    pub fn apply(&self) -> Result<(), String> {
        if self.replacement == self.original {
            return Ok(());
        }
        check_path(&self.path)?;
        let cur = fs::read(&self.path).map_err(|e| format!("读取失败: {e}"))?;
        if cur != self.original {
            return Err("文件在预览后已被修改，请重新生成修复方案".into());
        }
        let bak = {
            let ext = self
                .path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("cue");
            self.path.with_extension(format!("{ext}.bak"))
        };
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&bak)
            .map_err(|e| format!("无法创建备份 {}（可能已存在）: {e}", bak.display()))?;
        if let Err(e) = f.write_all(&self.original).and_then(|_| f.sync_all()) {
            let _ = fs::remove_file(&bak);
            return Err(format!("备份写入失败: {e}"));
        }
        drop(f);
        let dir = self.path.parent().unwrap_or_else(|| Path::new("."));
        let base = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("out.cue");
        let mut staged: Option<PathBuf> = None;
        for i in 0..32u32 {
            let cand = dir.join(format!(".{base}.{}.{i}.tmp", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&cand) {
                Ok(mut sf) => {
                    if let Err(e) = sf.write_all(&self.replacement).and_then(|_| sf.sync_all()) {
                        drop(sf);
                        let _ = fs::remove_file(&cand);
                        return Err(format!("写入临时文件失败: {e}"));
                    }
                    staged = Some(cand);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("无法创建临时文件: {e}")),
            }
        }
        let staged = staged.ok_or_else(|| "无法创建唯一临时文件".to_string())?;
        if let Err(e) = fs::rename(&staged, &self.path) {
            let _ = fs::remove_file(&staged);
            return Err(format!("替换文件失败: {e}"));
        }
        Ok(())
    }
}
