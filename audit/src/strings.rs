//! `.startsWith` / `.endsWith` 差分：同一批表达式在 rquickjs（生产同款 0.6.2）
//! 与原生求值下逐行比对。
//!
//! 关注三件事：空串边界、非 BMP（emoji）边界、参数按 ToString 收（数字 2026 → "2026"）。

use serde_json::json;

use js2rust_predicate::compile;

use crate::adapt::Json;
use crate::legacy::{Legacy, Outcome};

const EXPRS: &[&str] = &[
    "item.s.startsWith('ab')",
    "item.s.startsWith('')",
    "item.s.endsWith('cd')",
    "item.s.endsWith('')",
    "item.s.startsWith(item.p)",
    "item.s.endsWith(item.p)",
    "item.s.startsWith(item.n)",
    "item.s.startsWith('😀')",
    "item.s.endsWith('😀')",
    "'abcdef'.startsWith('abc')",
    "'abcdef'.endsWith('def')",
    "item.s.startsWith('a') && item.s.endsWith('f')",
    "!item.s.startsWith('a')",
    "item.s?.startsWith('a')",
    "item.arr?.some(x => x.startsWith('a'))",
    "item.s.startsWith('AB')",
];

fn rows() -> Vec<serde_json::Value> {
    vec![
        json!({}),
        json!({ "s": null }),
        json!({ "s": "" }),
        json!({ "s": "ab" }),
        json!({ "s": "abcd" }),
        json!({ "s": "xabcd" }),
        json!({ "s": "😀abc" }),
        json!({ "s": "订单😀x" }),
        json!({ "s": "ab", "p": "" }),
        json!({ "s": "ab", "p": "ab" }),
        json!({ "s": "abcd", "p": "cd" }),
        json!({ "s": "abcd", "p": "😀" }),
        json!({ "s": "ab", "n": 2026 }),
        json!({ "s": "ab", "n": 0 }),
        json!({ "s": "ab", "n": null }),
        json!({ "s": "ab", "arr": ["apple", "avocado"] }),
        json!({ "s": "ab", "arr": [] }),
        json!({ "s": "ab", "arr": null }),
        json!({ "s": "ab", "arr": [1, "apple"] }),
        json!({ "s": 5 }),
        json!({ "s": true }),
    ]
}

pub fn run() -> i32 {
    let rows = rows();
    let legacy = Legacy::new();
    let mut cases = 0usize;
    let mut bad = 0usize;

    for js in EXPRS {
        let prog = match compile(js) {
            Ok(p) => p,
            Err(e) => {
                println!("编译失败：{js}\n  {e}");
                bad += 1;
                continue;
            }
        };
        let old = legacy.run(js, None, &rows);
        for (i, row) in rows.iter().enumerate() {
            cases += 1;
            let mine = prog.eval(Json(row), None);
            let same = match (&old[i], &mine) {
                (Outcome::Bool(a), Ok(b)) => a == b,
                (Outcome::Error, Err(_)) => true,
                _ => false,
            };
            if !same {
                bad += 1;
                println!(
                    "差异：{js}\n  行 {i}: rquickjs={:?} 原生={:?}\n  数据 {row}",
                    old[i],
                    mine.map_err(|e| e.to_string())
                );
            }
        }
    }

    println!(
        "startsWith/endsWith 差分：{} 条表达式 × {} 行 = {cases} 组，差异 {bad}",
        EXPRS.len(),
        rows.len()
    );
    i32::from(bad > 0)
}
