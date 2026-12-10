//! M5 审计闭环：业务样本提取 / 派生行生成 / 与 rquickjs 对拍。
//!
//! 三个子命令：
//!
//! ```text
//! cargo run -p audit --release -- extract --repo <源码仓库> --out audit/corpus
//! cargo run -p audit --release -- compare --repo <源码仓库>
//! cargo run -p audit --release -- nullish      # `??` 语法差分（不依赖仓库）
//! cargo run -p audit --release -- strings      # `.startsWith`/`.endsWith` 差分
//! TZ=Asia/Shanghai cargo run -p audit --release -- dates   # Date 差分（要求 +08:00）
//! ```
//!
//! 样本与报告都不入库（`audit/corpus/`、`audit/reports/` 已 gitignore）。

mod adapt;
mod branches;
mod broad;
mod compare;
mod dates;
mod extract;
mod fuzz;
mod legacy;
mod lenient;
mod nullish;
mod rows;
mod strings;

use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("compare");
    let repo = arg_value(&args, "--repo")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let out = arg_value(&args, "--out").unwrap_or_else(|| "audit/corpus".into());

    match cmd {
        "extract" => {
            let entries = extract::scan(&repo);
            extract::dump(&entries, PathBuf::from(&out).as_path());
            println!("提取完成：{} 条，写入 {}", entries.len(), out);
        }
        "nullish" => {
            std::process::exit(nullish::run());
        }
        "strings" => {
            std::process::exit(strings::run());
        }
        "dates" => {
            std::process::exit(dates::run());
        }
        "branches" => {
            std::process::exit(branches::run());
        }
        "broad" => {
            std::process::exit(broad::run());
        }
        "fuzz" => {
            std::process::exit(fuzz::run());
        }
        "compare" => {
            let r = compare::run(&repo);
            std::process::exit(r);
        }
        other => {
            eprintln!("未知子命令：{other}（可用：extract / compare / nullish / strings / dates）");
            std::process::exit(2);
        }
    }
}

fn arg_value(args: &[String], key: &str) -> Option<String> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .cloned()
}
