//! 标准库基准（不引 criterion，保持 dev-dependencies 干净）。
//!
//! 跑法：`cargo run --release --example bench`
//!
//! 覆盖四个形态：4 子句混合谓词、25 个数字的 `.includes`（二分档）、
//! 3 个字符串的 `.includes`（二分档）、40 个字符串的 `.includes`（哈希档）。
//! 同时用计数分配器验证热路径零分配。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use js2rust_predicate::{Data, Kind, compile};

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocs() -> usize {
    ALLOCS.load(Ordering::Relaxed)
}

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

const N: u32 = 200_000;

fn report(name: &str, expr: &str, row: Json<'_>, params: Option<Json<'_>>) {
    let t0 = Instant::now();
    let p = compile(expr).expect("compile");
    let cold_ns = t0.elapsed().as_nanos();

    let before = allocs();
    let mut hits = 0u32;
    let t1 = Instant::now();
    for _ in 0..N {
        if p.eval(row, params).expect("eval") {
            hits += 1;
        }
    }
    let ns = t1.elapsed().as_nanos() as f64 / f64::from(N);
    let allocs_hot = allocs() - before;

    println!(
        "{name:<20} {ns:>7.1} ns/行  编译 {cold_ns:>6} ns  热路径分配 {allocs_hot:>3}  命中 {hits}/{N}"
    );
}

fn main() {
    // 形态 1：4 子句混合谓词（现状最典型的写法）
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
    report(
        "4 子句混合",
        "item.status.status_id !== 0 && item.status.status_id !== 1 \
         && params.codes.includes(item.code) && item.myself?.xf_phone !== ''",
        row,
        Some(params),
    );

    // 形态 2：25 个数字的 `.includes`（语料最长形态，二分档）
    let st = [("status_id", Json::Num(30.0))];
    let status = Json::Obj(&st);
    let r2 = [("status", status)];
    report(
        "25 数字 includes",
        "[22,26,28,30,32,34,36,38,40,42,44,46,48,50,52,54,56,58,60,62,64,66,68,70,72]\
         .includes(item.status.status_id)",
        Json::Obj(&r2),
        None,
    );

    // 形态 3：3 个字符串的 `.includes`（二分档）
    let c = [("code", Json::Str("托收签约"))];
    report(
        "3 字符串 includes",
        "[\"银行止付冻结\",\"托收签约\",\"营业停复机\"].includes(item.code)",
        Json::Obj(&c),
        None,
    );

    // 形态 4：40 个字符串的 `.includes`（哈希档）
    let mut expr = String::from("[");
    for i in 0..40 {
        if i > 0 {
            expr.push(',');
        }
        expr.push_str(&format!("\"K{i}\""));
    }
    expr.push_str("].includes(item.code)");
    let c40 = [("code", Json::Str("K39"))];
    report("40 字符串 includes", &expr, Json::Obj(&c40), None);
}
