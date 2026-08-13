#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    let initial_path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    if let Err(error) = ati::gui::run(initial_path) {
        ati::gui::show_error(&error);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("ati 桌面程序仅支持 Windows；请使用 ati-cli。");
}
