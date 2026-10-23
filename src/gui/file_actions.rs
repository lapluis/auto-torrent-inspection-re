use std::{
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::{
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
    UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteW},
};

pub(super) fn resolve(root: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.is_empty()
        || Path::new(relative)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("此行不是可操作的本地文件".into());
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|error| format!("文件已移动、删除或无法访问：{error}"))?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err("目标不是检查目录内的文件".into());
    }
    Ok(path)
}

pub(super) fn launch(path: &Path, locate: bool) -> Result<(), String> {
    // canonicalize returns verbatim paths (\\?\), which Shell APIs and file
    // associations do not consistently accept. Keep canonical validation, but
    // pass normal DOS/UNC syntax to the Shell.
    let path = shell_path(path);
    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    unsafe {
        if !locate {
            let verb = "open\0".encode_utf16().collect::<Vec<_>>();
            let result = ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            ) as isize;
            return if result > 32 {
                Ok(())
            } else {
                Err(format!(
                    "系统无法打开文件（错误 {result}），请检查文件关联和访问权限"
                ))
            };
        }
        let initialized = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        if initialized < 0 {
            return Err(format!("无法初始化文件定位：0x{:08X}", initialized as u32));
        }
        let mut pidl = std::ptr::null_mut();
        let parsed = SHParseDisplayName(
            wide.as_ptr(),
            std::ptr::null_mut(),
            &mut pidl,
            0,
            std::ptr::null_mut(),
        );
        let result = if parsed >= 0 {
            SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0)
        } else {
            parsed
        };
        CoTaskMemFree(pidl.cast());
        CoUninitialize();
        if result < 0 {
            Err(format!("无法定位文件：0x{:08X}", result as u32))
        } else {
            Ok(())
        }
    }
}

fn shell_path(path: &Path) -> PathBuf {
    let wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    let prefix = "\\\\?\\".encode_utf16().collect::<Vec<_>>();
    let unc = "\\\\?\\UNC\\".encode_utf16().collect::<Vec<_>>();
    let normalized = if wide.starts_with(&unc) {
        [vec![b'\\' as u16, b'\\' as u16], wide[unc.len()..].to_vec()].concat()
    } else if wide.starts_with(&prefix) {
        wide[prefix.len()..].to_vec()
    } else {
        wide
    };
    std::ffi::OsString::from_wide(&normalized).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_receives_normal_dos_and_unc_paths() {
        assert_eq!(
            shell_path(Path::new(r"\\?\D:\子目录\含 空格.txt")),
            PathBuf::from(r"D:\子目录\含 空格.txt")
        );
        assert_eq!(
            shell_path(Path::new(r"\\?\UNC\server\share\文件.log")),
            PathBuf::from(r"\\server\share\文件.log")
        );
        assert_eq!(
            shell_path(Path::new(r"D:\file.txt")),
            PathBuf::from(r"D:\file.txt")
        );
    }
    #[test]
    fn resolves_unicode_file_and_reports_deleted_file() {
        let root = std::env::temp_dir().join(format!("ati-file-actions-{}", std::process::id()));
        std::fs::create_dir_all(root.join("子目录")).unwrap();
        let file = root.join("子目录/含 空格.log");
        std::fs::write(&file, b"test").unwrap();
        assert_eq!(
            resolve(&root, "子目录/含 空格.log").unwrap(),
            file.canonicalize().unwrap()
        );
        assert!(resolve(&root, "子目录").is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(resolve(&root, "子目录/含 空格.log").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn rejects_non_file_rows_and_path_escape() {
        for path in [
            "",
            "../outside",
            "C:\\outside",
            "\\\\server\\share",
            "folder/../../outside",
        ] {
            assert!(resolve(Path::new("."), path).is_err());
        }
    }
}
