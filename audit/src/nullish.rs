//! `??` 差分：同一批表达式在 rquickjs（生产同款 0.6.2）与原生求值下逐行比对。
//!
//! 目的不是替代 `compare`（那是对业务样本），而是在新语法落地时把
//! 「nullish 与 falsy 的边界」逐值钉死：`0`/`''`/`false` 不取右值，
//! `null`/`undefined`/缺失字段/可选链短路才取右值。

use serde_json::json;

use js2rust_predicate::compile;

use crate::adapt::Json;
use crate::legacy::{Legacy, Outcome};

const EXPRS: &[&str] = &[
    "(item.v ?? 'fb') !== 'fb'",
    "(item.v ?? 'fb') === 'fb'",
    "(item.n ?? 0) === 0",
    "(item.v ?? 0) === 0",
    "(item.b ?? true) === false",
    "(item.import?.link_phone ?? '').includes(item.q)",
    "(item.a ?? item.b ?? 'x') === 'x'",
    "(item.arr?.[0] ?? 'z') === 'z'",
    "(item.arr?.length ?? 0) === 0",
    "(item.deep?.x?.y ?? 0) > 0",
    "!(item.v ?? false)",
];

fn rows() -> Vec<serde_json::Value> {
    vec![
        json!({}),
        json!({ "v": null }),
        json!({ "v": 0, "n": 0, "b": false, "q": "138" }),
        json!({ "v": "", "n": 1, "b": true, "q": "138" }),
        json!({ "v": false }),
        json!({ "v": "x" }),
        json!({ "v": "fb", "n": 3 }),
        json!({ "v": 0.0, "n": -0.0 }),
        json!({ "import": null, "q": "138" }),
        json!({ "import": {}, "q": "138" }),
        json!({ "import": { "link_phone": null }, "q": "138" }),
        json!({ "import": { "link_phone": "1380000" }, "q": "138" }),
        json!({ "import": { "link_phone": "" }, "q": "138" }),
        json!({ "arr": [] }),
        json!({ "arr": ["z"] }),
        json!({ "arr": [null] }),
        json!({ "arr": null }),
        json!({ "deep": {} }),
        json!({ "deep": { "x": {} } }),
        json!({ "deep": { "x": { "y": 0 } } }),
        json!({ "deep": { "x": { "y": 3 } } }),
        json!({ "a": null, "b": "y" }),
        json!({ "a": "z", "b": "y" }),
        json!({ "a": "", "b": "x" }),
        json!({ "b": "x" }),
        json!({ "a": "x", "b": null }),
        json!({ "a": 0, "b": 0 }),
        json!({ "v": true, "b": null }),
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
        "?? 差分：{} 条表达式 × {} 行 = {cases} 组，差异 {bad}",
        EXPRS.len(),
        rows.len()
    );
    i32::from(bad > 0)
}
