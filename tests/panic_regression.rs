//! panic 回归：对公开入口做结构化与随机输入压测，任何 panic 都是失败。

use js2rust_predicate::chain::{self, Chain, SegType, Segment};
use js2rust_predicate::{compile, nulls};

fn no_panic(name: &str, src: &str) {
    let r = std::panic::catch_unwind(|| {
        let _ = compile(src);
        let _ = nulls::scan(src);
        let _ = nulls::check(src, nulls::NullMode::Merge);
    });
    if r.is_err() {
        panic!("PANIC in {name}: src={src:?}");
    }
}

#[test]
fn structured_inputs_never_panic() {
    let mut cases: Vec<String> = Vec::new();
    // 长链 / 深嵌套
    for n in [1, 10, 31, 32, 33, 64, 200, 1000, 5000] {
        cases.push("!".repeat(n) + "item.a");
        cases.push("(".repeat(n) + "item.a" + &")".repeat(n));
        cases.push("item".to_string() + &".a".repeat(n));
        cases.push("item".to_string() + &"[0]".repeat(n));
        cases.push("[".repeat(n) + "1" + &"]".repeat(n));
        cases.push("`".to_string() + &"${".repeat(n) + "1" + &"}".repeat(n) + &"`".repeat(n));
        cases.push("item.a".to_string() + &" ?? null".repeat(n));
        cases.push("item.a".to_string() + &" === null".repeat(n));
        cases.push("item.a".to_string() + &" && item.b ||".repeat(n) + " null");
        cases.push("/*".to_string() + &"a".repeat(n));
        cases.push("\"".to_string() + &"a".repeat(n));
        cases.push("`".to_string() + &"a".repeat(n));
        cases.push("`\\".to_string() + &"a".repeat(n) + "`");
        cases.push("const x = 1;".repeat(n));
    }
    // 数字极值 / 特殊码点
    cases.extend([
        "item[1e300] === undefined".to_string(),
        "item[-1e300] === undefined".to_string(),
        "item[1e308] === undefined".to_string(),
        "item[9007199254740993] === undefined".to_string(),
        "item[NaN] === undefined".to_string(),
        "item.a[1e300]".to_string(),
        "\"😀\"[1e300] === undefined".to_string(),
        "\"😀\"[1] === undefined".to_string(),
        "\"😀\"[100000000000000000000] === undefined".to_string(),
        "'\\u{10FFFF}' === '\\u{10FFFF}'".to_string(),
        "'\\uD800' === 'x'".to_string(),
        "'\\uDE00' === 'x'".to_string(),
        "'\\u{110000}' === 'x'".to_string(),
        "'a\u{2028}b' === 'x'".to_string(),
        "item.\u{4e2d} === null".to_string(),
        "\u{4e2d}".to_string(),
        "'\\xZZ' === 'x'".to_string(),
        "`${/* } */ 3}`".to_string(),
        "`${// }\n 3}`".to_string(),
        "item?.a ?? null".to_string(),
        "null ?? item?.a".to_string(),
        "item.a ?? null === undefined".to_string(),
        "null === item.a ?? null".to_string(),
    ]);
    for (i, src) in cases.iter().enumerate() {
        no_panic(&format!("case#{i}"), src);
    }
}

#[test]
fn random_utf8_never_panics() {
    let mut seed: u64 = 0x1234_5678_9abc_def0;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let alphabet = [
        'a', 'b', '!', '?', '.', '[', ']', '(', ')', '{', '}', '\'', '"', '`', '$', '\\', '/', '*',
        '=', '<', '>', '&', '|', ';', ',', ':', '0', '1', 'e', 'x', 'u', '\n', '\r', ' ', '😀',
        '中',
    ];
    for n in 0..20_000u32 {
        let len = (next() % 40) as usize;
        let src: String = (0..len)
            .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
            .collect();
        no_panic(&format!("random#{n}"), &src);
    }
}

#[test]
fn chain_api_never_panics() {
    let mut seed: u64 = 0xdead_beef_1234_5678;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let names = [
        "a",
        "gen",
        "_",
        "$",
        "中",
        "😀",
        "",
        "|",
        "a)|r.2:y",
        "Object.<string, x)|r.2:y>",
    ];
    for n in 0..5000u32 {
        let k = (next() % 6) as usize;
        let segs: Vec<Segment<'_>> = (0..k)
            .map(|_| {
                let name = names[(next() % names.len() as u64) as usize];
                match next() % 3 {
                    0 => Segment::field(name, SegType::Present, false),
                    1 => Segment::const_index((next() % 1000) as f64, SegType::Present, false),
                    _ => Segment::var_index(name, chain::IndexTy::F64, SegType::Unknown, false),
                }
            })
            .collect();
        let chain = Chain::item(&segs);
        let r = std::panic::catch_unwind(|| {
            let _ = chain::plan(&chain);
            let _ = chain::assign_names(std::slice::from_ref(&chain));
            let _ = chain::render_path(&chain);
        });
        assert!(r.is_ok(), "PANIC in chain api at #{n}");

        let jsdoc = names[(next() % names.len() as u64) as usize];
        let r = std::panic::catch_unwind(|| {
            let _ = chain::jsdoc_map(jsdoc);
        });
        assert!(r.is_ok(), "PANIC in jsdoc_map at #{n}: {jsdoc:?}");
    }
}
