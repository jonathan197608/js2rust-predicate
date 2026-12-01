//! 广谱差分：把 `??` × 可选链 × `.some` × 下标 × 全局函数的交叉组合
//! 在 rquickjs 0.6.2 与原生求值之间逐行比对。
//!
//! 与 `strings` / `nullish` 的分工：那两个只覆盖单一新特性；这里专打交叉点，
//! 并把结果分成三类：完全一致 / 契约外拒绝（`Unsupported` 等）/ 静默差异。
//! 只有第三类算 bug。

use serde_json::json;

use js2rust_predicate::compile;

use crate::adapt::Json;
use crate::legacy::{Legacy, Outcome};

const EXPRS: &[&str] = &[
    // `??` × 可选链 × 短路
    "item.a ?? false",
    "item?.a ?? false",
    "item?.a?.b ?? false",
    "item.a ?? item.b === null",
    "(item.a ?? item.b) === null",
    "item.a ?? (item.b ?? false)",
    "item.a === null ?? false",
    "item.arr.some(x => x?.a ?? false)",
    "item.arr.some(x => (x?.a ?? 0) === 0)",
    "item.arr?.some(x => x?.a ?? false)",
    // 可选链 × 括号 × 下标
    "(item?.a).b === undefined",
    "(item?.a)?.b === undefined",
    "item?.a.b === undefined",
    "item?.a?.b === undefined",
    "(item?.arr)[0] === undefined",
    "item?.arr?.[0] === undefined",
    // 字符串方法 × 参数 ToString / 可选链 / 回调
    "item.s.indexOf('a') === 0",
    "item.s.indexOf('😀') === 1",
    "item.s.includes('ab')",
    "item.s.startsWith('ab')",
    "item.s.endsWith('ab')",
    "item.s.startsWith(item.p)",
    "item.s.endsWith(item.p)",
    "item.s.startsWith(item.n)",
    "item.s.startsWith(null)",
    "item.s?.startsWith('a')",
    "item.arr.some(x => x.includes('a'))",
    // 下标 × length × UTF-16
    "item.arr[0] === 1",
    "item.arr['0'] === 1",
    "item.arr.length === 2",
    "item.arr[item.n] === undefined",
    "item.arr[-1] === undefined",
    "item.arr[1.5] === undefined",
    "item.arr['01'] === undefined",
    "item.s.length === 3",
    "item.s[0] === 'a'",
    "item.s[1] === '😀'",
    // 对象属性 / 可空字典
    "item.o.length === 3",
    "item.o['length'] === 3",
    "item.o[0] === undefined",
    "item.o?.a === undefined",
    // 全局函数
    "parseInt(item.s) === 12",
    "parseInt(item.n) === 1",
    "isArray(item.arr)",
    "isArray(item.s)",
    "isArray(item?.arr)",
    // 逻辑 / 关系 / 绑定
    "item.a && item.b",
    "item.a || item.b",
    "!item.a",
    "item.a === true",
    "item.n > 0",
    "item.n <= 10",
    "item.s < 'b'",
    "item.n === item.p",
    "const x = item.a ?? 1; x === 1",
    "const x = item.s; x.startsWith('a')",
    "item.arr.some(x => x === 1)",
    "item.arr.some(x => x.a === 1)",
    "item.arr.some(x => x?.a === 1)",
    "item.arr.some(x => !x)",
];

fn rows() -> Vec<serde_json::Value> {
    vec![
        json!({}),
        json!({ "a": null, "b": null }),
        json!({ "a": false, "b": true }),
        json!({ "a": 0, "b": 1 }),
        json!({ "a": "", "b": "x" }),
        json!({ "a": { "x": 1 }, "b": null }),
        json!({ "arr": null, "a": null }),
        json!({ "arr": [], "a": null }),
        json!({ "arr": [1, 2], "a": 1 }),
        json!({ "arr": [{}, null, { "a": 1 }], "a": null }),
        json!({ "arr": ["apple", "avocado"], "a": null }),
        json!({ "arr": [0, null, false], "a": null }),
        json!({ "s": null }),
        json!({ "s": "" }),
        json!({ "s": "ab" }),
        json!({ "s": "abc" }),
        json!({ "s": "abc123" }),
        json!({ "s": "😀abc" }),
        json!({ "s": "a😀b" }),
        json!({ "s": "abc", "p": "ab" }),
        json!({ "s": "abc", "p": "" }),
        json!({ "s": "abc", "n": 2 }),
        json!({ "s": "abc", "n": null }),
        json!({ "o": { "length": 3, "a": 1 } }),
        json!({ "o": { "0": 5 } }),
        json!({ "s": "12abc", "n": 12 }),
        json!({ "a": true, "b": false }),
        json!({ "n": 5, "p": 5 }),
    ]
}

pub fn run() -> i32 {
    let rows = rows();
    let legacy = Legacy::new();
    let mut total = 0usize;
    let mut same = 0usize;
    let mut rejected = 0usize;
    let mut silent = 0usize;

    for js in EXPRS {
        let prog = match compile(js) {
            Ok(p) => p,
            Err(_) => continue, // 编译期拒绝是契约内行为，不计入
        };
        let old = legacy.run(js, None, &rows);
        for (i, row) in rows.iter().enumerate() {
            total += 1;
            let mine = prog.eval(Json(row), None);
            match (&old[i], &mine) {
                (Outcome::Bool(a), Ok(b)) if a == b => same += 1,
                (Outcome::Error, Err(_)) => same += 1,
                (Outcome::Bool(_), Err(_)) => {
                    // JS 有结果而 crate 显式拒绝：查是不是契约外拒绝
                    let e = mine.err().map(|e| e.kind()).unwrap();
                    if matches!(
                        e,
                        js2rust_predicate::ErrorKind::Unsupported
                            | js2rust_predicate::ErrorKind::Type
                            | js2rust_predicate::ErrorKind::Limit
                    ) {
                        rejected += 1;
                    } else {
                        silent += 1;
                        println!(
                            "静默差异：{js}\n  行 {i}: rquickjs={:?} 原生={e:?}\n  数据 {row}",
                            old[i]
                        );
                    }
                }
                (Outcome::Error, Ok(b)) => {
                    silent += 1;
                    println!("静默差异：{js}\n  行 {i}: rquickjs=Error 原生=Ok({b})\n  数据 {row}");
                }
                (Outcome::Bool(a), Ok(b)) => {
                    silent += 1;
                    println!("静默差异：{js}\n  行 {i}: rquickjs={a} 原生={b}\n  数据 {row}");
                }
            }
        }
    }
    println!(
        "广谱差分：{} 组，一致 {same}，契约外拒绝 {rejected}，静默差异 {silent}",
        total
    );
    i32::from(silent > 0)
}
