use ati::{RuleSet, compare_torrents, config::DEFAULT_RULES_TOML, inspect_path_with_rules};
use std::{env, ffi::OsString, path::PathBuf, process::ExitCode};

fn help() {
    println!(
        "ati-cli - Auto Torrent Inspection 的 Rust 复刻\n\n用法:\n  ati-cli [--json] [--fast] [--config <规则.toml>] <目录|种子.torrent>\n  ati-cli compare <旧种子.torrent> <新种子.torrent>\n  ati-cli fix-cue [--encoding 编码] [--apply] <文件.cue>\n  ati-cli check-config <规则.toml>\n  ati-cli print-config\n  ati-cli --help\n\n选项:\n  --json           输出机器可读 JSON\n  --fast           本地目录仅做轻量检查，不读取文件内容\n  --config <路径>  加载 TOML 覆盖内置规则"
    )
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|x| x == "fix-cue") {
        return fix_cue(&args[1..]);
    }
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
    if args.first().is_some_and(|x| x == "print-config") {
        if args.len() != 1 {
            eprintln!("print-config 不接受其他参数");
            return ExitCode::from(2);
        }
        print!("{DEFAULT_RULES_TOML}");
        return ExitCode::SUCCESS;
    }
    if args.first().is_some_and(|x| x == "check-config") {
        if args.len() != 2 {
            eprintln!("check-config 需要一个 TOML 路径");
            return ExitCode::from(2);
        }
        return match RuleSet::from_file(&PathBuf::from(&args[1])) {
            Ok(_) => {
                println!("规则配置有效");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("错误: {error}");
                ExitCode::from(2)
            }
        };
    }
    let json = args.iter().any(|x| x == "--json");
    let deep = !args.iter().any(|x| x == "--fast");
    args.retain(|x| x != "--json" && x != "--fast");
    let config_path = match take_option(&mut args, "--config") {
        Ok(path) => path,
        Err(error) => {
            eprintln!("错误: {error}");
            return ExitCode::from(2);
        }
    };
    if args.len() != 1 {
        eprintln!("需要且仅需要一个目录或 .torrent 路径\n");
        help();
        return ExitCode::from(2);
    }
    let rules = match config_path {
        Some(path) => RuleSet::from_file(&PathBuf::from(path)),
        None => RuleSet::bundled(),
    };
    let rules = match rules {
        Ok(rules) => rules,
        Err(error) => {
            eprintln!("错误: {error}");
            return ExitCode::from(2);
        }
    };
    match inspect_path_with_rules(&PathBuf::from(&args[0]), deep, &rules) {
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

fn fix_cue(args: &[OsString]) -> ExitCode {
    let mut apply = false;
    let mut encoding = None;
    let mut path = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--apply" && !apply {
            apply = true;
        } else if arg == "--encoding" && encoding.is_none() {
            let Some(value) = args.next().and_then(|value| value.to_str()) else {
                eprintln!("--encoding 需要编码名称");
                return ExitCode::from(2);
            };
            encoding = Some(value);
        } else if arg.to_string_lossy().starts_with('-') || path.is_some() {
            eprintln!("用法: ati-cli fix-cue [--encoding 编码] [--apply] <文件.cue>");
            return ExitCode::from(2);
        } else {
            path = Some(PathBuf::from(arg));
        }
    }
    let Some(path) = path else {
        eprintln!("fix-cue 需要一个 CUE 文件路径；默认仅预览，--apply 保存并备份");
        return ExitCode::from(2);
    };
    let result = ati::cue_repair::plan(&path, encoding).and_then(|plan| {
        if plan.changes.is_empty() {
            println!("无需修复");
        } else {
            for change in &plan.changes {
                println!("{change}");
            }
            if apply {
                plan.apply()?;
                println!("已修复；原文件备份为 {}.bak", path.display());
            } else {
                println!("仅预览；加 --apply 才会写入文件并创建 .bak 备份");
            }
        }
        Ok(())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("错误: {error}");
            ExitCode::from(2)
        }
    }
}

fn take_option(args: &mut Vec<OsString>, name: &str) -> Result<Option<OsString>, String> {
    let Some(index) = args.iter().position(|arg| arg == name) else {
        return Ok(None);
    };
    if index + 1 >= args.len() {
        return Err(format!("{name} 缺少路径参数"));
    }
    args.remove(index);
    Ok(Some(args.remove(index)))
}
