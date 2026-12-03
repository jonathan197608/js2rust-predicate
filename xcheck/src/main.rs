//! `cargo xcheck` —— znpt_graphql `@filter(js:)` 站点的统一门禁。
//!
//! ```text
//! cargo xcheck sites    [--root <repo>]                 站点清单
//! cargo xcheck manifest [--root <repo>] [--out <file>]  生成 / 刷新清单
//! cargo xcheck report   [--root <repo>] [--manifest <file>]  门禁（非零退出即失败）
//! ```
//!
//! 默认 `--root .`、`--manifest` 指向 `pgorm/src/models/js_filter/filter_manifest.txt`，
//! 都相对 `--root`；两个路径都能显式覆盖，按相对当前目录解释。

use std::path::PathBuf;
use std::process::ExitCode;

use cargo_xcheck::scan::scan;

const DEFAULT_MANIFEST: &str = "pgorm/src/models/js_filter/filter_manifest.txt";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("xcheck") {
        args.remove(0);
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
            let manifest = target.unwrap_or_else(|| root.join(DEFAULT_MANIFEST));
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
        "用法：cargo xcheck <sites|manifest|report> [--root <dir>] [--out|--manifest <file>]"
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
