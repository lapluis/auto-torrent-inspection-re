use ati::{compare_torrents, inspect_path};
use std::{env, path::PathBuf, process::ExitCode};

fn help() {
    println!(
        "ati-cli - Auto Torrent Inspection 的 Rust 复刻\n\n用法:\n  ati-cli [--json] [--fast] <目录|种子.torrent>\n  ati-cli compare <旧种子.torrent> <新种子.torrent>\n  ati-cli --help\n\n选项:\n  --json   输出机器可读 JSON\n  --fast   本地目录仅做轻量检查，不读取文件内容"
    )
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).collect::<Vec<_>>();
    if args.is_empty() || args.iter().any(|x| x == "--help" || x == "-h") {
        help();
        return ExitCode::SUCCESS;
    }
    if args.first().is_some_and(|x| x == "compare") {
        if args.len() != 3 {
            eprintln!("compare 需要两个 torrent 路径");
            return ExitCode::from(2);
        }
        return match compare_torrents(&PathBuf::from(&args[1]), &PathBuf::from(&args[2])) {
            Ok(x) => {
                print!("{x}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("错误: {e}");
                ExitCode::from(2)
            }
        };
    }
    let json = args.iter().any(|x| x == "--json");
    let deep = !args.iter().any(|x| x == "--fast");
    args.retain(|x| x != "--json" && x != "--fast");
    if args.len() != 1 {
        eprintln!("需要且仅需要一个目录或 .torrent 路径\n");
        help();
        return ExitCode::from(2);
    }
    match inspect_path(&PathBuf::from(&args[0]), deep) {
        Ok(report) => {
            if json {
                println!("{}", report.to_json());
            } else {
                print!("{report}");
            }
            if report.error_count() > 0 {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => {
            eprintln!("错误: {error}");
            ExitCode::from(2)
        }
    }
}
