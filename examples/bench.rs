//! 一个 O(1) 的吞吐量冒烟基准（M4 会换成 criterion）。
//!
//! 跑法：`cargo run --release --example bench`

use std::time::Instant;

use js2rust_predicate::{Data, Kind, compile};

#[derive(Clone, Copy)]
#[allow(dead_code)]
enum Json<'a> {
    Null,
    Num(f64),
    Str(&'a str),
    Arr(&'a [Json<'a>]),
    Obj(&'a [(&'a str, Json<'a>)]),
}

impl<'a, 'x: 'a> Data<'a> for Json<'x> {
    fn kind(&self) -> Kind {
        match self {
            Json::Null => Kind::Null,
            Json::Num(_) => Kind::Number,
            Json::Str(_) => Kind::String,
            Json::Arr(_) => Kind::Array,
            Json::Obj(_) => Kind::Object,
        }
    }
    fn get(&self, key: &str) -> Option<Self> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| *k == key).map(|(_, v)| *v),
            _ => None,
        }
    }
    fn at(&self, i: usize) -> Option<Self> {
        match self {
            Json::Arr(items) => items.get(i).copied(),
            _ => None,
        }
    }
    fn len(&self) -> usize {
        match self {
            Json::Arr(items) => items.len(),
            Json::Str(s) => s.chars().map(char::len_utf16).sum(),
            _ => 0,
        }
    }
    fn as_str(&self) -> Option<&'a str> {
        match self {
            Json::Str(s) => Some(*s),
            _ => None,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
    fn as_bool(&self) -> Option<bool> {
        None
    }
}

fn main() {
    const EXPR: &str = "item.status.status_id !== 0 && item.status.status_id !== 1 \
         && params.codes.includes(item.code) && item.myself?.xf_phone !== ''";

    let t0 = Instant::now();
    let program = compile(EXPR).expect("compile");
    let compile_us = t0.elapsed().as_micros();

    // 行数据：status.status_id = 2，code = "ABC"，myself.xf_phone = "138"
    let sid = [("status_id", Json::Num(2.0))];
    let status = Json::Obj(&sid);
    let phone_kv = [("xf_phone", Json::Str("138"))];
    let myself = Json::Obj(&phone_kv);
    let row_kv = [
        ("status", status),
        ("code", Json::Str("ABC")),
        ("myself", myself),
    ];
    let row = Json::Obj(&row_kv);

    let codes = [Json::Str("XYZ"), Json::Str("ABC")];
    let params_kv = [("codes", Json::Arr(&codes))];
    let params = Json::Obj(&params_kv);

    let n = 200_000u32;
    let t1 = Instant::now();
    let mut hits = 0u32;
    for _ in 0..n {
        if program.eval(row, Some(params)).expect("eval") {
            hits += 1;
        }
    }
    let elapsed = t1.elapsed();
    let ns_per_row = elapsed.as_nanos() as f64 / f64::from(n);

    let rounds = 10_000u32;
    let t2 = Instant::now();
    for _ in 0..rounds {
        let _ = compile(EXPR).expect("compile");
    }
    let per_compile = t2.elapsed().as_nanos() as f64 / f64::from(rounds);

    println!("compile 冷启动: {compile_us} µs");
    println!("compile 稳态:   {per_compile:.0} ns/次（{rounds} 次平均）");
    println!("eval:           {ns_per_row:.1} ns/行（{hits}/{n} 命中）");
    println!("总耗时:          {elapsed:?}");
}
