//! 对外兼容面：这里断言的是 `cargo-xcheck` 0.1.22 / 0.1.23 当年 re-export 过的符号。
//!
//! 那两个版本对 `xcheck-core` 的依赖写的是 `"0.1"`，未锁定解析会配到最新 core。
//! 所以这些符号一旦收回私有或改了签名，`cargo install cargo-xcheck --version 0.1.23`
//! （默认不带 `--locked`）就会编译失败。本文件的测试从**外部**引用它们——
//! 少一个即编译错误，这就是「0.1.x 只允许兼容性变更」的编译期门。

use std::path::Path;

use xcheck_core::{PARSER, SEP, Scan, Site};

/// 0.1.22 / 0.1.23 的 `cargo-xcheck/src/lib.rs` 的 re-export 列表逐项到位。
#[test]
fn older_cli_reexport_surface_is_still_public() {
    let _: char = SEP;
    let _: &str = PARSER;

    // `scan` 在这两个版本里是按**模块** re-export 的（`pub use xcheck_core::{…, scan, …}`）。
    #[allow(unused_imports)]
    use xcheck_core::scan as _scan_module;

    let _: fn(&[Site]) -> String = xcheck_core::manifest_body;
    let _: fn(&[Site]) -> String = xcheck_core::manifest_text;
    let _: fn(&Path, Option<&Path>) -> bool = xcheck_core::report;
    let _: fn(&Path, Option<&Path>, &[String]) -> bool = xcheck_core::report_excluding;
    let _: fn() -> String = xcheck_core::version;

    let _: Option<Scan> = None;
}

/// 正文与完整文本只差首行：正文是文本的后缀，且首行带同一个正文指纹。
#[test]
fn body_is_the_suffix_of_text() {
    let sites: Vec<Site> = Vec::new();
    let body = xcheck_core::manifest_body(&sites);
    let text = xcheck_core::manifest_text(&sites);

    assert!(body.is_empty(), "空站点时正文为空");
    assert!(text.ends_with(&body), "正文必须是清单文本的后缀");
    let (header, rest) = text.split_once('\n').expect("清单文本必须有首行");
    assert_eq!(rest, body, "首行之后的字节必须正好是正文");
    assert!(header.contains("sha256="), "首行必须带正文指纹：{header}");
}
