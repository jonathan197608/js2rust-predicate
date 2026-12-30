//! `cargo xcheck` 的命令行外形：解析参数、设退出码。
//!
//! 扫描、渲染、门禁逻辑全在 `xcheck-core`，与消费方 `build.rs` 共用同一份实现。
//! 本 crate 里不出现第二份扫描代码。

pub use xcheck_core::{
    PARSER, Refusal, SEP, Scan, Site, compile_refusals, dynamic_sites, gate, manifest_text, report,
    report_excluding, root_problem, scan, version,
};
