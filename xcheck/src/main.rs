//! `cargo xcheck` —— GraphQL 源码里 `@filter(js: …)` 内嵌谓词的门禁。
//!
//! ```text
//! cargo xcheck sites    [--root <dir>]                      站点清单
//! cargo xcheck manifest [--root <dir>] [--out <file>]       生成 / 刷新清单
//! cargo xcheck report   --manifest <file> [--root <dir>]     门禁（非零退出即失败）
//! cargo xcheck version                                       工具与编译器版本
//! ```
//!
//! `--root` 缺省为当前目录；`--out` 缺省为 `<root>/filter-manifest.txt`；
//! `report` 不给 `--manifest` 直接报用法错误，不在仓库里猜路径。

use std::path::PathBuf;
use std::process::ExitCode;

use cargo_xcheck::scan::scan;

const DEFAULT_MANIFEST: &str = "filter-manifest.txt";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("xcheck") {
        args.remove(0);
    }
    if matches!(
        args.first().map(String::as_str),
        Some("--version" | "-V" | "version")
    ) {
        println!("{}", cargo_xcheck::version());
        return ExitCode::SUCCESS;
    }
    let Some(command) = args.first().cloned() else {
        usage();
        return ExitCode::from(2);
    };
    let rest = &args[1..];

    let mut root = PathBuf::from(".");
    let mut target: Option<PathBuf> = None;
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        let value = match it.next() {
            Some(v) => PathBuf::from(v),
            None => {
                eprintln!("{flag} 缺少路径");
                return ExitCode::from(2);
            }
        };
        match flag.as_str() {
            "--root" => root = value,
            "--out" | "--manifest" => target = Some(value),
            other => {
                eprintln!("未知参数 {other}");
                usage();
                return ExitCode::from(2);
            }
        }
    }

    match command.as_str() {
        "sites" => sites(&root),
        "manifest" => manifest(&root, target),
        "report" => {
            let Some(manifest) = target else {
                eprintln!("report 需要 --manifest <file>");
                usage();
                return ExitCode::from(2);
            };
            if cargo_xcheck::report(&root, &manifest) {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        other => {
            eprintln!("未知子命令 {other}");
            usage();
            ExitCode::from(2)
        }
    }
}

fn usage() {
    eprintln!(
        "用法：cargo xcheck <sites|manifest|report|version> [--root <dir>] [--out|--manifest <file>]"
    );
}

fn sites(root: &std::path::Path) -> ExitCode {
    let scan = scan(root);
    for site in &scan.sites {
        let flag = match site.dynamic() {
            Some(form) => format!("动态{form}"),
            None => "静态".to_string(),
        };
        println!(
            "{}  {flag}  {} 字符",
            site.location(),
            site.js.chars().count()
        );
    }
    println!(
        "\n合计 {} 站点 / {} 条唯一文本",
        scan.sites.len(),
        scan.unique().len()
    );
    for failure in &scan.failures {
        eprintln!("{}:{} {}", failure.path, failure.line, failure.reason);
    }
    if scan.failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn manifest(root: &std::path::Path, target: Option<PathBuf>) -> ExitCode {
    let scan = scan(root);
    for failure in &scan.failures {
        eprintln!("{}:{} {}", failure.path, failure.line, failure.reason);
    }
    if !scan.failures.is_empty() {
        eprintln!("有站点解析失败，拒绝生成清单");
        return ExitCode::from(1);
    }
    let unique = scan.unique();
    let path = target.unwrap_or_else(|| root.join(DEFAULT_MANIFEST));
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        eprintln!("创建目录 {} 失败：{err}", parent.display());
        return ExitCode::from(1);
    }
    let text = cargo_xcheck::manifest_text(&unique);
    if let Err(err) = std::fs::write(&path, text.as_bytes()) {
        eprintln!("写入 {} 失败：{err}", path.display());
        return ExitCode::from(1);
    }
    println!(
        "写入 {}：{} 站点 / {} 条唯一文本 / {} 字节",
        path.display(),
        scan.sites.len(),
        unique.len(),
        text.len()
    );
    ExitCode::SUCCESS
}
