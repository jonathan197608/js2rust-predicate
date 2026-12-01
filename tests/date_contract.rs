//! Date 内建契约：crate 不实现 Date，所有形态必须在**编译期**显式拒绝，
//! 不能因短路、子表达式或成员访问降级成静默错判。
//! 局部同名遮蔽（`const Date = ...` / `.some(Date => ...)`）是合法 JS，
//! 此时按局部变量处理，不是内建 Date。

use js2rust_predicate::{Data, ErrorKind, Kind, compile};

#[derive(Clone, Copy)]
struct Num(f64);

impl<'a> Data<'a> for Num {
    fn kind(&self) -> Kind {
        Kind::Number
    }
    fn get(&self, _: &str) -> Option<Self> {
        None
    }
    fn at(&self, _: usize) -> Option<Self> {
        None
    }
    fn len(&self) -> usize {
        0
    }
    fn as_str(&self) -> Option<&'a str> {
        None
    }
    fn as_f64(&self) -> Option<f64> {
        Some(self.0)
    }
    fn as_bool(&self) -> Option<bool> {
        None
    }
}

fn unsupported(src: &str) {
    let err = compile(src)
        .err()
        .unwrap_or_else(|| panic!("{src} 不应编译通过"));
    assert_eq!(err.kind(), ErrorKind::Unsupported, "{src}");
}

#[test]
fn every_date_form_is_rejected() {
    for src in [
        "Date",
        "Date()",
        "Date.now()",
        "Date.parse('x')",
        "Date.UTC(2020)",
        "Date.prototype",
        "Date['now']()",
        "new Date()",
        "new Date().getTime() > 0",
        "new Date(item.a) > 0",
        "typeof Date === 'undefined'",
        "Date === null",
    ] {
        unsupported(src);
    }
}

#[test]
fn short_circuit_does_not_hide_date() {
    // 即使右支永不被求值，Date 仍在编译期被扫到并拒绝。
    for src in [
        "false && new Date() > 0",
        "true || new Date() > 0",
        "null ?? new Date() > 0",
        "item.a === null && new Date(item.a) > 0",
        "false ? new Date() > 0 : true",
    ] {
        unsupported(src);
    }
}

#[test]
fn date_as_local_name_is_not_treated_as_builtin() {
    // JS 允许用 Date 作局部变量名遮蔽全局，语义按局部变量走。
    let p = compile("const Date = 1; Date === 1").unwrap();
    assert!(p.eval(Num(0.0), None).unwrap());
    // 局部名只有原始值语义，`.now()` 仍不在白名单方法里。
    unsupported("const Date = 1; Date.now() > 0");
}
