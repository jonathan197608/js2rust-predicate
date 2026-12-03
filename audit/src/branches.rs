//! `if` 语句差分：同一批行与参数，rquickjs 0.6.2 与原生求值逐行比对。
//!
//! 判定与 `broad` 一致：
//!
//! - 两边都是布尔且相同 / 两边都报错 → 一致
//! - JS 有结果、本实现**显式**拒绝（Unsupported/Type/Limit）→ 契约外拒绝
//! - JS 有结果、本实现给出错误值或静默报错 → **静默差异**（bug）

use serde_json::json;

use js2rust_predicate::compile;

use crate::adapt::Json;
use crate::legacy::{Legacy, Outcome};

const PROGRAMS: &[&str] = &[
    // 真值矩阵：条件取各种类型，命中 then 就把 f 翻成 true
    "var f = false\nif (item.v) { f = true }\nf",
    "var f = false\nif (!item.v) { f = true }\nf",
    "var f = false\nif (item.v) f = true\nf",
    // 互斥两支，各读一侧字段
    "var f = false\nif (item.c) { f = item.a === 1 } else { f = item.b === 2 }\nf",
    "var f = false\nif (item.c) f = item.a === 1\nelse f = item.b === 2\nf",
    // 悬空 else：必须绑定内层 if（换行写法才合法，同一行在 JS 里是 SyntaxError）
    "var f = false\nif (item.a)\n  if (item.b)\n    f = true\n  else\n    f = false\nf",
    // 空块 / 空 else
    "var f = false\nif (item.a) {}\nif (item.b) { f = true } else {}\nf",
    // else if 链
    "var lv = 0\nif (item.n >= 3) { lv = 3 } else if (item.n >= 2) { lv = 2 } else { lv = 1 }\nlv === 2",
    "var lv = 0\nif (item.n >= 3) lv = 3\nelse if (item.n >= 2) lv = 2\nelse lv = 1\nlv === 3",
    // 嵌套
    "var o = 0\nif (item.a) { if (item.b) { o = 1 } else { o = 2 } } else { o = 3 }\no === 2",
    "var o = 0\nif (item.a)\n  if (item.b)\n    o = 1\n  else\n    o = 2\no === 2",
    // 分支内多条赋值：后一条覆盖前一条
    "var m = ''\nif (item.c) {\n  m = 'x'\n  m = 'y'\n} else { m = 'z' }\nm === 'y'",
    // 分支只赋值一部分变量，其余保持默认
    "var a = true\nvar b = true\nif (item.c) { a = item.a === 1 }\nb && !a",
    // 条件本身是可选链 / 空值合并 / 数组真值
    "var f = false\nif (item.a?.b) { f = true }\nf",
    "var f = false\nif (item.n ?? 0) { f = true }\nf",
    "var f = false\nif ([1, 2].includes(item.n)) { f = true }\nf",
    // 未命中分支里含会抛 TypeError 的求值：必须不执行
    "var f = false\nif (item.c) { f = params.deep.missing === 1 }\nf",
    "var f = true\nif (!item.c) { f = params.deep.missing === 1 }\nf",
    // 分支里用箭头函数（.some）——槽位分配与赋值不能串
    "var d = false\nvar list = item.arr\nif (list && list.length !== 0) { d = list.some(r => r?.a === 1) }\nd",
    // 条件用字符串 / 对象 / 数字零
    "var f = false\nif (item.s) { f = true }\nf",
    "var f = false\nif (item.o) { f = true }\nf",
    "var f = false\nif (item.n) { f = true }\nf",
    // 槽位里存引用类型：`===` 在 JS 是引用比较，值模型必须拒绝而不是比内容
    "var a = [1]\nvar b = [1]\na === b",
    "var a = [1]\na === a",
    "var a = item.arr\nvar b = item.arr\na === b",
    "var a = item.o\nvar b = item.o\na === b",
    "var a = item.arr\nvar b = [1]\na === b",
    "var a = new Date(0)\nvar b = new Date(0)\na === b",
    "var a = new Date(0)\na == a",
    // 嵌套 else 绑定内层 if（悬空 else）
    "var f = false\nif (item.a)\n  if (item.b)\n    f = true\n  else\n    f = false\nf",
];

fn rows() -> Vec<serde_json::Value> {
    vec![
        json!({}),
        json!({ "v": null }),
        json!({ "v": false }),
        json!({ "v": true }),
        json!({ "v": 0 }),
        json!({ "v": 1 }),
        json!({ "v": "" }),
        json!({ "v": "x" }),
        json!({ "v": [] }),
        json!({ "v": [0] }),
        json!({ "c": true, "a": 1, "b": 2 }),
        json!({ "c": true, "a": 1, "b": 3 }),
        json!({ "c": false, "a": 1, "b": 2 }),
        json!({ "c": false, "a": 2, "b": 2 }),
        json!({ "c": null, "a": null, "b": null }),
        json!({ "n": 0 }),
        json!({ "n": 1 }),
        json!({ "n": 2 }),
        json!({ "n": 3 }),
        json!({ "n": 5 }),
        json!({ "a": true, "b": true }),
        json!({ "a": true, "b": false }),
        json!({ "a": false, "b": true }),
        json!({ "a": null, "b": null }),
        json!({ "a": { "b": 1 }, "b": 0 }),
        json!({ "a": { "b": 0 }, "b": 1 }),
        json!({ "arr": [] }),
        json!({ "arr": [{ "a": 1 }] }),
        json!({ "arr": [{ "a": 2 }, { "a": 1 }] }),
        json!({ "arr": null }),
        json!({ "s": "" }),
        json!({ "s": "x" }),
        json!({ "o": {} }),
        json!({ "o": { "k": 1 } }),
    ]
}

fn params() -> Vec<Option<serde_json::Value>> {
    vec![
        None,
        Some(json!({})),
        Some(json!({ "deep": { "missing": 1 } })),
        Some(json!({ "deep": null })),
    ]
}

pub fn run() -> i32 {
    let rows = rows();
    let params = params();
    let legacy = Legacy::new();
    let mut total = 0usize;
    let mut same = 0usize;
    let mut rejected = 0usize;
    let mut silent = 0usize;

    for js in PROGRAMS {
        let prog = match compile(js) {
            Ok(p) => p,
            Err(e) => {
                println!("编译期拒绝（需确认是否契约内）：{js}\n  {e}");
                rejected += 1;
                continue;
            }
        };
        for p in &params {
            let pstr = p.as_ref().map(|v| serde_json::to_string(v).unwrap());
            let old = legacy.run(js, pstr.as_deref(), &rows);
            let adapted = p.as_ref().map(Json);
            for (i, row) in rows.iter().enumerate() {
                total += 1;
                let mine = prog.eval(Json(row), adapted);
                match (&old[i], &mine) {
                    (Outcome::Bool(a), Ok(b)) if a == b => same += 1,
                    (Outcome::Error, Err(_)) => same += 1,
                    (Outcome::Bool(_), Err(_)) => {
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
                                "静默差异：{js}\n  行 {i} 参数 {p:?}: rquickjs={:?} 原生错误 {e:?}\n  数据 {row}",
                                old[i]
                            );
                        }
                    }
                    (Outcome::Error, Ok(b)) => {
                        silent += 1;
                        println!(
                            "静默差异：{js}\n  行 {i} 参数 {p:?}: rquickjs=Error 原生=Ok({b})\n  数据 {row}"
                        );
                    }
                    (Outcome::Bool(a), Ok(b)) => {
                        silent += 1;
                        println!(
                            "静默差异：{js}\n  行 {i} 参数 {p:?}: rquickjs={a} 原生={b}\n  数据 {row}"
                        );
                    }
                }
            }
        }
    }
    println!(
        "if 差分：{} 组，一致 {same}，契约外拒绝 {rejected}，静默差异 {silent}",
        total
    );
    i32::from(silent > 0)
}
