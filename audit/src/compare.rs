//! 对拍：同一批派生行上，旧实现（rquickjs）与新实现（crate）逐行比结果。
//!
//! 判定：
//!
//! - 两边都是布尔且相同 → 通过
//! - 两边都报错 → 通过（错误文案不同不追，类别一致即可）
//! - 旧实现能跑、crate 报错 → **硬差异**
//! - 旧实现报错、crate 返回布尔 → **放宽**（旧实现本来就用不了这类表达式）
//! - 两边布尔不同 → **硬差异**，除非该差异由已知宽容日期（`new Date("1")` 等）
//!   造成——这类软差异单列计数并写进 TSV，不静默吞掉。

use std::fs;
use std::path::{Path, PathBuf};

use js2rust_predicate::compile;

use crate::adapt::Json;
use crate::legacy::{Legacy, Outcome};
use crate::lenient::contains_lenient;
use crate::rows;

#[derive(Default)]
struct Stats {
    exprs: usize,
    compiled: usize,
    unsupported: usize,
    cases: usize,
    pass: usize,
    widened: usize,
    soft_dates: usize,
    diff: usize,
}

/// 返回进程退出码：0 = 零差异。
pub fn run(repo: &Path) -> i32 {
    let entries = crate::extract::scan(repo);
    let legacy = Legacy::new();
    let mut st = Stats::default();
    let mut lines = String::from("idx\torigin\tkind\trows\tparams\tdetail\n");
    let mut unsupported = String::new();

    for e in &entries {
        st.exprs += 1;
        let Ok(prog) = compile(&e.expr) else {
            st.unsupported += 1;
            unsupported.push_str(&format!("{}\t{}\n", e.idx, e.origin));
            continue;
        };
        st.compiled += 1;

        let rows = rows::rows(&e.expr);
        let params_list = rows::params(&e.expr);
        // 软差异只在表达式确实构造 Date 时才可能由宽容日期造成；
        // 纯字符串比较即使行里出现 `"1"` 也不能借这条通道豁免。
        let uses_date = e.expr.contains("new Date(");
        for p in &params_list {
            let pstr = p.as_ref().map(|v| serde_json::to_string(v).unwrap());
            let old = legacy.run(&e.expr, pstr.as_deref(), &rows);
            let adapted = p.as_ref().map(Json);
            for (row, o) in rows.iter().zip(old.iter()) {
                st.cases += 1;
                let new = prog.eval(Json(row), adapted);
                let (ok, mut kind) = match (o, &new) {
                    (Outcome::Bool(a), Ok(b)) if a == b => (true, "pass"),
                    (Outcome::Error, Err(_)) => (true, "pass"),
                    (Outcome::Bool(a), Ok(b)) => {
                        let _ = a;
                        let _ = b;
                        (false, "diff:bool")
                    }
                    (Outcome::Bool(_), Err(_)) => (false, "diff:crate-err"),
                    (Outcome::Error, Ok(_)) => (false, "widen"),
                };
                if ok {
                    st.pass += 1;
                    continue;
                }
                // 已知宽容日期：两边布尔不同，但成因是 quickjs 把 `"1"` 等串
                // 解析成日期而 crate 按契约取 NaN。单列软计数，仍写 TSV。
                if uses_date
                    && kind.starts_with("diff:")
                    && (contains_lenient(row) || p.as_ref().is_some_and(|v| contains_lenient(v)))
                {
                    kind = "soft:date-legacy";
                }
                let printed = match kind {
                    "widen" => {
                        st.widened += 1;
                        st.widened <= 12
                    }
                    "soft:date-legacy" => {
                        st.soft_dates += 1;
                        true // 软差异全部写 TSV，便于人工复核没有掩盖真偏差
                    }
                    _ => {
                        st.diff += 1;
                        st.diff <= 40
                    }
                };
                if printed {
                    let detail = format!(
                        "old={:?} new={:?} row={}",
                        o,
                        new.as_ref().map_err(|err| format!("{:?}", err.kind())),
                        serde_json::to_string(row).unwrap_or_default()
                    );
                    lines.push_str(&format!(
                        "{}\t{}\t{}\t{}\t{}\t{}\n",
                        e.idx,
                        e.origin,
                        kind,
                        rows.len(),
                        pstr.as_deref().unwrap_or("<none>"),
                        detail.replace('\t', " ")
                    ));
                }
            }
        }
    }

    let reports = PathBuf::from("audit/reports");
    let _ = fs::create_dir_all(&reports);
    let _ = fs::write(reports.join("compare.tsv"), &lines);
    let _ = fs::write(reports.join("unsupported.tsv"), &unsupported);

    println!(
        "样本 {} 条：crate 可编译 {}，不可编译 {}",
        st.exprs, st.compiled, st.unsupported
    );
    println!(
        "对拍 {} 组（行 × params）：通过 {}，硬差异 {}，放宽 {}，宽容日期差异 {}",
        st.cases, st.pass, st.diff, st.widened, st.soft_dates
    );
    if !unsupported.is_empty() {
        println!("不可编译清单：audit/reports/unsupported.tsv");
    }
    println!("明细：audit/reports/compare.tsv");

    if st.diff == 0 { 0 } else { 1 }
}
