//! `xcheck` 的库本体：扫描 → 去重 → 出清单 → 门禁。
//!
//! 两个使用面共用同一份实现，不允许出现第二份：
//!
//! - **CLI**：`xcheck/`（包名 `cargo-xcheck`）提供 `cargo xcheck sites|manifest|report`；
//! - **build.rs**：[`build::emit`] 一句话把清单生成到 `$OUT_DIR`，消费方 `include_str!` 内联。
//!
//! 全部逻辑不碰数据库、JS 运行时或 Node；解码只走 `async-graphql-parser`，
//! 与消费方运行期同一条路径。

pub mod build;
pub mod scan;
mod sha256;

use std::fs;
use std::path::Path;

use js2rust_predicate::ErrorKind;

pub use scan::{Failure, Scan, Site};

/// 清单里的记录分隔符（`\u{1e}`，按字节切分，禁 trim）。
pub const SEP: char = '\u{1e}';

/// 解码所用的 GraphQL 解析器版本；必须与消费方运行期一致，否则文本会差字节。
pub const PARSER: &str = "async-graphql-parser-7.2.1";

/// 清单正文（不含首行元数据）：`<js>␞<site>␞<sha>␞` 三元组，末尾带分隔符。
pub fn manifest_body(unique: &[Site]) -> String {
    let mut body = String::new();
    for site in unique {
        body.push_str(&site.js);
        body.push(SEP);
        body.push_str(&site.location());
        body.push(SEP);
        body.push_str(&site.sha);
        body.push(SEP);
    }
    body
}

/// 工具与所链接编译器的版本：确认装的是哪一版，避免拿旧二进制判新源码。
pub fn version() -> String {
    format!(
        "xcheck-core {} · js2rust-predicate {} · {}",
        env!("CARGO_PKG_VERSION"),
        js2rust_predicate::VERSION,
        PARSER
    )
}

/// 完整清单文本：首行记 crate/parser/正文指纹，之后是正文。
pub fn manifest_text(unique: &[Site]) -> String {
    let body = manifest_body(unique);
    format!(
        "# filter-manifest v1 crate={} parser={} sha256={}\n{body}",
        js2rust_predicate::VERSION,
        PARSER,
        sha256::hex(body.as_bytes())
    )
}

/// 门禁：任一检查不通过返回 `false`（调用方据此设置退出码）。
///
/// `manifest` 为 `None` 时跳过「清单」项并打 `[SKIP]`：清单改由 build.rs 生成后，
/// 仓库里不再有可比的基线文件，这一项只在显式给了文件时才有意义。
pub fn report(root: &Path, manifest: Option<&Path>) -> bool {
    report_excluding(root, manifest, &[])
}

/// 同 [`report`]，额外的目录排除项（如 vendored 工具目录）。
pub fn report_excluding(root: &Path, manifest: Option<&Path>, excludes: &[String]) -> bool {
    println!("       版本 {}", version());
    let scan = scan::scan_excluding(root, excludes);
    let unique = scan.unique();
    let mut ok = true;

    ok &= check("解析", scan.failures.is_empty(), || {
        for failure in &scan.failures {
            eprintln!("  {}:{} {}", failure.path, failure.line, failure.reason);
        }
        format!("{} 个站点解析失败", scan.failures.len())
    });

    let dynamic: Vec<&Site> = scan
        .sites
        .iter()
        .filter(|s| s.dynamic().is_some())
        .collect();
    ok &= check("动态文本", dynamic.is_empty(), || {
        for site in dynamic.iter().take(10) {
            let form = site.dynamic().unwrap_or("?");
            eprintln!("  {} 含 {form}", site.location());
        }
        format!("{} 个站点仍是动态文本", dynamic.len())
    });

    println!(
        "       站点 {} / 唯一文本 {}",
        scan.sites.len(),
        unique.len()
    );

    // 两类错误的处置不同，但**都必须失败**：`Unsupported` 是契约外的语法（这条 js 要么
    // 改写成受支持的写法，要么等上游扩容后升级版本），`Syntax`/`Limit`/`Type` 是
    // `@filter` 里的 js 自己写错。只拦前者等于放一条运行期必然编不过、永远求不出值的
    // 文本进清单——门禁盖章通过，影子列恒为「不可用」。
    let mut refused: Vec<(&Site, String)> = Vec::new();
    for site in &unique {
        if let Err(err) = js2rust_predicate::compile(&site.js) {
            let hint = if err.kind() == ErrorKind::Unsupported {
                "契约外语法"
            } else {
                "源码写错"
            };
            refused.push((site, format!("[{hint}] {err}")));
        }
    }
    ok &= check("编译", refused.is_empty(), || {
        for (site, err) in refused.iter().take(20) {
            eprintln!("  {}  {err}", site.location());
        }
        format!("{}/{} 条编译不通过", refused.len(), unique.len())
    });

    let expected = manifest_text(&unique);
    match manifest {
        Some(path) => {
            let actual = fs::read(path).ok();
            ok &= check(
                "清单",
                actual.as_deref() == Some(expected.as_bytes()),
                || match &actual {
                    Some(bytes) => {
                        let drift = diff_hint(expected.as_bytes(), bytes);
                        format!("{} 与重新生成的内容不一致（{drift}）", path.display())
                    }
                    None => format!("{} 不存在，先跑 `cargo xcheck manifest`", path.display()),
                },
            );
        }
        None => println!("[SKIP] 清单（未给 --manifest；清单现在由 build.rs 生成到 OUT_DIR）"),
    }

    ok
}

/// 失败时才求值细节，成功行不带噪声。
fn check(name: &str, passed: bool, detail: impl FnOnce() -> String) -> bool {
    if passed {
        println!("[OK]   {name}");
    } else {
        println!("[FAIL] {name}：{}", detail());
    }
    passed
}

/// 首个不同字节的位置，便于定位漂移。
fn diff_hint(expected: &[u8], actual: &[u8]) -> String {
    let common = expected.len().min(actual.len());
    for i in 0..common {
        if expected[i] != actual[i] {
            return format!(
                "首个差异在字节 {i}，期望 {} 实得 {}",
                expected[i], actual[i]
            );
        }
    }
    match expected.len().cmp(&actual.len()) {
        std::cmp::Ordering::Equal => "长度相同但内容不同".to_string(),
        std::cmp::Ordering::Less => format!("清单多处 {} 字节", actual.len() - expected.len()),
        std::cmp::Ordering::Greater => format!("清单少 {} 字节", expected.len() - actual.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_version_tracks_compiler_version() {
        // 同一仓库一起发版，版本号必须同步，否则「装的哪一版」又说不清
        assert_eq!(env!("CARGO_PKG_VERSION"), js2rust_predicate::VERSION);
    }

    #[test]
    fn version_reports_tool_and_compiler() {
        let v = version();
        assert!(v.contains(env!("CARGO_PKG_VERSION")), "{v}");
        assert!(v.contains(js2rust_predicate::VERSION), "{v}");
        assert!(v.contains(PARSER), "{v}");
    }

    #[test]
    fn manifest_header_is_stable() {
        let text = manifest_text(&[]);
        let head = text.lines().next().unwrap_or_default();
        assert!(head.starts_with("# filter-manifest v1 crate="), "{head}");
        assert!(head.contains(PARSER), "{head}");
        // 空清单：头行 + 正文空，sha256 是空字节的摘要
        assert!(
            head.ends_with(&sha256::hex(b"")),
            "空正文摘要应为空串 sha：{head}"
        );
    }
}
