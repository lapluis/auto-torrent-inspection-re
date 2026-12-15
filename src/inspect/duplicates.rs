//! Duplicate file detection by size/extension pre-filter and optional CRC32 verification.
use super::{InspectControl, InspectError, InspectStage};
use crate::{
    model::{DuplicateGroup, Issue, Report, Severity},
    util::crc32_file_with_cancel,
};
use std::{collections::BTreeMap, path::Path};

pub(super) fn duplicates_by_size(
    r: &mut Report,
    with_crc: bool,
    control: InspectControl<'_>,
) -> Result<(), InspectError> {
    control.check()?;
    let mut groups: BTreeMap<(u64, String), Vec<String>> = BTreeMap::new();
    for f in &r.files {
        let e = Path::new(&f.path)
            .extension()
            .map(|x| x.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        groups.entry((f.size, e)).or_default().push(f.path.clone());
    }
    let verify_contents = with_crc && r.kind == "directory";
    let crc_candidates: usize = if verify_contents {
        groups
            .values()
            .filter(|files| files.len() > 1)
            .map(Vec::len)
            .sum()
    } else {
        0
    };
    if crc_candidates > 0 {
        control.report(InspectStage::CheckingDuplicates, 0, Some(crc_candidates));
    }
    let mut processed = 0usize;
    for ((size, _), files) in groups {
        if files.len() < 2 {
            continue;
        }
        r.duplicate_candidates += 1;
        if verify_contents {
            let mut crc_groups: BTreeMap<u32, Vec<String>> = BTreeMap::new();
            for rel in files {
                control.check()?;
                let p = Path::new(&r.input).join(&rel);
                match crc32_file_with_cancel(&p, control.cancel) {
                    Ok(crc) => crc_groups.entry(crc).or_default().push(rel),
                    Err(err) => {
                        control.check()?;
                        r.crc_failures += 1;
                        r.issues.push(Issue::new(
                            Severity::Error,
                            "crc-unverified",
                            rel,
                            format!("CRC32 读取失败，重复文件检查未完成。{err}"),
                        ));
                    }
                }
                control.check()?;
                processed += 1;
                control.report(
                    InspectStage::CheckingDuplicates,
                    processed,
                    Some(crc_candidates),
                );
            }
            for (crc, fs) in crc_groups {
                if fs.len() > 1 {
                    r.duplicates.push(DuplicateGroup {
                        size,
                        crc32: Some(crc),
                        files: fs,
                    })
                }
            }
        } else {
            r.duplicates.push(DuplicateGroup {
                size,
                crc32: None,
                files,
            })
        }
    }
    Ok(())
}
