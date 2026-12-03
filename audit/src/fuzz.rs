//! 随机表达式差分 fuzz：从原子池递归组合谓词，在 rquickjs 与原生求值间比对。
//!
//! 可复现（固定种子 LCG），只统计「静默差异」——JS 与 crate 给出不同的布尔，
//! 或 JS 有结果而 crate 在非契约外错误上拒绝。编译期拒绝和 `Unsupported`/
//! `Type`/`Limit` 都算契约内，不计失败。

use serde_json::json;

use js2rust_predicate::{ErrorKind, compile};

use crate::adapt::Json;
use crate::legacy::{Legacy, Outcome};

const ATOMS: &[&str] = &[
    "item.a",
    "item.b",
    "item.s",
    "item.n",
    "item.arr",
    "item.o",
    "item?.a",
    "item?.s?.length",
    "item.arr?.[0]",
    "item.s?.startsWith('a')",
    "parseInt(item.s)",
    "isArray(item.arr)",
    "item.s.length",
    "item.arr.length",
    "item.arr[0]",
    "item.s[0]",
    "item.s[1]",
    "item.o['length']",
    // 第十一轮审计补强：Date 对象、字符串 length、ToPropertyKey、parseInt(数组)、
    // 可选链短路形参。此前原子池缺这些形态，导致多轮审计都没覆盖到。
    "new Date(item.n).getTime()",
    "new Date(item.s).getTime()",
    "new Date(0).getTime()",
    "new Date(item.n) == 0",
    "new Date(item.n) === 'x'",
    "!!new Date(item.n)",
    "item.s['length']",
    "'abc'['length']",
    "item.o[true]",
    "item.o[null]",
    "item.o[undefined]",
    "item.arr[true]",
    "parseInt(item.arr)",
    "item.a?.includes(item.b)",
    "item.a?.[item.b]",
    // 第十二轮补强：全局数值常量与字符串转义
    "NaN",
    "Infinity",
    "-Infinity",
    "item.n !== NaN",
    "1 / 0 === Infinity",
    // 第十四轮补强：数值域 ToPrimitive 与一元负号泛化
    "Math.floor(item.a)",
    "Math.floor(item.o)",
    "-item.s",
    "-item.a",
    "item.a - item.n",
    // 第十五轮补强：parseInt 带进位制
    "parseInt(item.s, 16) === 255",
    "parseInt(item.s, 10) === 10",
    "parseInt(item.n, 8) === NaN",
    "parseInt(item.arr, 16)",
    "0",
    "1",
    "-1",
    "'a'",
    "'😀'",
    "true",
    "false",
    "null",
    "undefined",
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn pick(&mut self, n: usize) -> usize {
        (self.next() as usize) % n
    }
}

fn make_expr(rng: &mut Rng, depth: usize) -> String {
    if depth == 0 {
        return ATOMS[rng.pick(ATOMS.len())].to_string();
    }
    match rng.pick(8) {
        0 => format!(
            "({}) === ({})",
            make_expr(rng, depth - 1),
            make_expr(rng, depth - 1)
        ),
        1 => format!(
            "({}) !== ({})",
            make_expr(rng, depth - 1),
            make_expr(rng, depth - 1)
        ),
        2 => format!(
            "({}) == ({})",
            make_expr(rng, depth - 1),
            make_expr(rng, depth - 1)
        ),
        3 => format!(
            "({}) && ({})",
            make_expr(rng, depth - 1),
            make_expr(rng, depth - 1)
        ),
        4 => format!(
            "({}) || ({})",
            make_expr(rng, depth - 1),
            make_expr(rng, depth - 1)
        ),
        5 => format!(
            "({}) ?? ({})",
            make_expr(rng, depth - 1),
            make_expr(rng, depth - 1)
        ),
        6 => format!("!({})", make_expr(rng, depth - 1)),
        _ => make_expr(rng, 0),
    }
}

fn rows() -> Vec<serde_json::Value> {
    vec![
        json!({}),
        json!({ "a": null, "b": 0, "s": "abc", "n": 2, "arr": [1, 2], "o": { "length": 3 } }),
        json!({ "a": false, "b": true, "s": "", "n": -1, "arr": [], "o": {} }),
        json!({ "a": 0, "b": null, "s": "😀abc", "n": 0, "arr": [null, 1], "o": { "0": 5 } }),
        json!({ "a": "x", "b": "y", "s": "a😀b", "n": 12, "arr": ["a", "b"], "o": { "length": 2 } }),
        json!({ "a": { "x": 1 }, "b": null, "s": null, "n": 99, "arr": null, "o": null }),
        json!({ "a": true, "b": null, "s": "12abc", "n": 1.5, "arr": [0], "o": { "length": 0 } }),
        json!({ "a": null, "b": false, "s": "undefined", "n": 5, "arr": [{}, null], "o": { "a": 1 } }),
    ]
}

pub fn run() -> i32 {
    let rows = rows();
    let legacy = Legacy::new();
    // 默认种子/样本数保持可复现；审计时可用环境变量换种子扩大覆盖。
    let seed = std::env::var("JP_FUZZ_SEED")
        .ok()
        .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0x5eed_1234_5678_9abc);
    let count: usize = std::env::var("JP_FUZZ_COUNT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let mut rng = Rng(seed);
    let mut total = 0usize;
    let mut compiled = 0usize;
    let mut same = 0usize;
    let mut rejected = 0usize;
    let mut silent = 0usize;

    for _ in 0..count {
        let js = make_expr(&mut rng, 3);
        let prog = match compile(&js) {
            Ok(p) => p,
            Err(_) => continue,
        };
        compiled += 1;
        let old = legacy.run(&js, None, &rows);
        for (i, row) in rows.iter().enumerate() {
            total += 1;
            let mine = prog.eval(Json(row), None);
            match (&old[i], &mine) {
                (Outcome::Bool(a), Ok(b)) if a == b => same += 1,
                (Outcome::Error, Err(_)) => same += 1,
                (Outcome::Bool(_), Err(_)) => {
                    let e = mine.err().map(|e| e.kind()).unwrap();
                    if matches!(
                        e,
                        ErrorKind::Unsupported | ErrorKind::Type | ErrorKind::Limit
                    ) {
                        rejected += 1;
                    } else {
                        silent += 1;
                        println!(
                            "静默差异：{js}\n  行 {i}: rquickjs={:?} 原生={e:?}\n  数据 {row}",
                            old[i]
                        );
                        if silent >= 20 {
                            break;
                        }
                    }
                }
                (Outcome::Error, Ok(b)) => {
                    silent += 1;
                    println!("静默差异：{js}\n  行 {i}: rquickjs=Error 原生=Ok({b})\n  数据 {row}");
                    if silent >= 20 {
                        break;
                    }
                }
                (Outcome::Bool(a), Ok(b)) => {
                    silent += 1;
                    println!("静默差异：{js}\n  行 {i}: rquickjs={a} 原生={b}\n  数据 {row}");
                    if silent >= 20 {
                        break;
                    }
                }
            }
        }
        if silent >= 20 {
            break;
        }
    }
    println!(
        "随机 fuzz（seed={seed:#x}）：生成 {count} / 可编译 {compiled}，{total} 组：一致 {same}，契约外拒绝 {rejected}，静默差异 {silent}"
    );
    i32::from(silent > 0)
}
