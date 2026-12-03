//! `cargo xcheck` 的库本体：扫描 → 去重 → 出清单 → 门禁报告。
//!
//! 三个动词对应三件事：`sites` 看站点分布，`manifest` 刷新清单，
//! `report` 做唯一门禁（非零退出即失败）。全部逻辑不碰数据库、JS 运行时或 Node。

pub mod scan;
mod sha256;

use std::fs;
use std::path::Path;

use js2rust_predicate::ErrorKind;

pub use scan::{Scan, Site};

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
        "cargo-xcheck {} · js2rust-predicate {} · {}",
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
pub fn report(root: &Path, manifest_path: &Path) -> bool {
    println!("       版本 {}", version());
    let scan = scan::scan(root);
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

    let mut refused = Vec::new();
    for site in &unique {
        if let Err(err) = js2rust_predicate::compile(&site.js)
            && err.kind() == ErrorKind::Unsupported
        {
            refused.push((site, err.to_string()));
        }
    }
    ok &= check("编译", refused.is_empty(), || {
        for (site, err) in refused.iter().take(20) {
            eprintln!("  {}  {err}", site.location());
        }
        format!("{}/{} 条编译不通过", refused.len(), unique.len())
    });

    let expected = manifest_text(&unique);
    let actual = fs::read(manifest_path).ok();
    ok &= check(
        "清单",
        actual.as_deref() == Some(expected.as_bytes()),
        || match &actual {
            Some(bytes) => {
                let drift = diff_hint(expected.as_bytes(), bytes);
                format!(
                    "{} 与重新生成的内容不一致（{drift}）",
                    manifest_path.display()
                )
            }
            None => format!(
                "{} 不存在，先跑 `cargo xcheck manifest`",
                manifest_path.display()
            ),
        },
    );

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
        // 同一仓库一起发版，两个版本号必须同步，否则「装的哪一版」又说不清
        assert_eq!(env!("CARGO_PKG_VERSION"), js2rust_predicate::VERSION);
    }

    #[test]
    fn version_reports_tool_and_compiler() {
        let v = version();
        assert!(v.contains(env!("CARGO_PKG_VERSION")), "{v}");
        assert!(v.contains(js2rust_predicate::VERSION), "{v}");
        assert!(v.contains(PARSER), "{v}");
    }
}
