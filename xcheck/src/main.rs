//! `cargo xcheck` —— GraphQL 源码里 `@filter(js: …)` 内嵌谓词的门禁。
//!
//! ```text
//! cargo xcheck sites    [--root <dir>] [--exclude <dir>]...   站点清单
//! cargo xcheck manifest [--root <dir>] [--out <file>]         生成 / 刷新清单
//! cargo xcheck report   [--manifest <file>] [--root <dir>]     门禁（非零退出即失败）
//! cargo xcheck version                                        工具与编译器版本
//! ```
//!
//! `--root` 缺省为当前目录；`--out` 缺省为 `<root>/target/filter_manifest.txt`
//! （不再是仓库根的 `filter-manifest.txt`：清单是生成物，别往源码树里写）。
//! `report` 不给 `--manifest` 时跳过「清单」项——清单改由消费方 `build.rs`
//! 生成到 `OUT_DIR`，仓库里不再有可比基线。

use std::path::PathBuf;
use std::process::ExitCode;

use cargo_xcheck::scan::scan_excluding;

const DEFAULT_MANIFEST: &str = "target/filter_manifest.txt";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("xcheck") {
        args.remove(0);
    }
    match &args[..] {
        [] => {
            usage();
            return ExitCode::from(2);
        }
        [first, ..] if matches!(first.as_str(), "--help" | "-h" | "help") => {
            usage();
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    if matches!(
        args.first().map(String::as_str),
        Some("--version" | "-V" | "version")
    ) {
        if let Some(extra) = args.get(1) {
            // 版本查询不该悄悄吃掉后面写错的参数：那样「--root 打错」会被当成成功
            eprintln!("version 不接受参数，多出 {extra}");
            return ExitCode::from(2);
        }
        println!("{}", cargo_xcheck::version());
        return ExitCode::SUCCESS;
    }
    let command = args.first().cloned().unwrap_or_default();
    let rest = &args[1..];

    // 每个子命令只认文档里写的那几个选项：此前 `--out` / `--manifest` 对所有子命令
    // 都收，`sites --out x` 静默丢掉（不写文件、退出码 0），`report --out x` 则被当成
    // 「基线清单路径」——名字写着 out、行为是 in，打错的人看不出问题。
    let allowed: &[&str] = match command.as_str() {
        "sites" => &["--root", "--exclude"],
        "manifest" => &["--root", "--out", "--exclude"],
        "report" => &["--root", "--manifest", "--exclude"],
        other => {
            eprintln!("未知子命令 {other}");
            usage();
            return ExitCode::from(2);
        }
    };

    let mut root = PathBuf::from(".");
    let mut target: Option<PathBuf> = None;
    let mut excludes: Vec<String> = Vec::new();
    let mut it = rest.iter();
    while let Some(token) = it.next() {
        // `--root <dir>` 与 `--root=<dir>` 都收；后者此前会报「缺少取值」，把「写法不支持」
        // 说成「你没给值」，照着改也改不对
        let (flag, value) = match token.split_once('=') {
            Some((flag, value)) => (flag.to_string(), value.to_string()),
            None => match it.next() {
                Some(value) => (token.clone(), value.clone()),
                None => {
                    eprintln!("{token} 缺少取值");
                    return ExitCode::from(2);
                }
            },
        };
        if !allowed.contains(&flag.as_str()) {
            eprintln!("{command} 不接受 {flag}（可用：{}）", allowed.join(" "));
            usage();
            return ExitCode::from(2);
        }
        match flag.as_str() {
            "--root" => root = PathBuf::from(value),
            "--out" | "--manifest" => target = Some(PathBuf::from(value)),
            _ => excludes.push(value),
        }
    }

    match command.as_str() {
        "sites" => sites(&root, &excludes),
        "manifest" => manifest(&root, target, &excludes),
        _ => {
            if cargo_xcheck::report_excluding(&root, target.as_deref(), &excludes) {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
    }
}

fn usage() {
    eprintln!(
        "用法：cargo xcheck <子命令> [选项]\n\
         \x20 sites    [--root <dir>] [--exclude <dir>]...                        站点清单\n\
         \x20 manifest [--root <dir>] [--out <file>] [--exclude <dir>]...         生成清单\n\
         \x20 report   [--root <dir>] [--manifest <file>] [--exclude <dir>]...    门禁\n\
         \x20 version                                                            版本\n\
         选项写成 `--root <dir>` 或 `--root=<dir>` 均可。"
    );
}

fn sites(root: &std::path::Path, excludes: &[String]) -> ExitCode {
    if let Some(problem) = cargo_xcheck::root_problem(root) {
        eprintln!("根目录：{problem}");
        return ExitCode::from(1);
    }
    let scan = scan_excluding(root, excludes);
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

fn manifest(root: &std::path::Path, target: Option<PathBuf>, excludes: &[String]) -> ExitCode {
    // 路径打错时扫出 0 站点，`gate` 会是绿的——那会写出一份没有任何谓词的清单，
    // 消费方 inlined 后所有谓词变成「未登记」。先判根目录。
    if let Some(problem) = cargo_xcheck::root_problem(root) {
        eprintln!("根目录：{problem}");
        return ExitCode::from(1);
    }
    let scan = scan_excluding(root, excludes);
    let path = target.unwrap_or_else(|| root.join(DEFAULT_MANIFEST));
    // 与 `report`、`build.rs` 同一道门：解析失败 / 动态文本 / 编译不通过一律拒写。
    // 这条路径此前只查解析失败，于是 `cargo xcheck manifest` 会把一条运行期永远拼不
    // 出来的谓词写进清单，`report` 判红、`build.rs` 拒写，唯独造产物的这处在放行。
    let unique = match cargo_xcheck::gate(&scan, true) {
        Ok(unique) => unique,
        Err(err) => {
            eprintln!("{err}");
            eprintln!("拒绝生成清单 {}", path.display());
            return ExitCode::from(1);
        }
    };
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
