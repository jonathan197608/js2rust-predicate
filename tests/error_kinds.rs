//! 门禁按 `ErrorKind` 给修法提示（`Unsupported` → 上游/契约外，`Syntax` → 改 js），
//! 所以「JS 语法合法、只是契约外」的写法必须落在 `Unsupported` 上：落成 `Syntax`
//! 会让构建日志说「源码写错」，把人引去改一个怎么改都改不好的 js。

use js2rust_predicate::{ErrorKind, compile};

fn kind(src: &str) -> ErrorKind {
    compile(src).expect_err(src).kind()
}

#[test]
fn bitwise_power_and_spread_are_unsupported_not_syntax() {
    for src in [
        "item.bool & item.bool",
        "item.bool | item.bool",
        "item.num ** 2 === 13.69",
        "...item.arr",
    ] {
        assert_eq!(kind(src), ErrorKind::Unsupported, "{src}");
    }
}

#[test]
fn unary_plus_arrow_and_comma_are_unsupported() {
    for src in [
        "+item.num === 3.7",
        "item.arr[0] => 1",
        "(item.num, item.bool)",
        "item.s, item.bool",
    ] {
        assert_eq!(kind(src), ErrorKind::Unsupported, "{src}");
    }
}

#[test]
fn real_typos_stay_syntax() {
    for src in ["item.a ===", "item.a === 1 &&", "item.a === 1 item.b === 2"] {
        assert_eq!(kind(src), ErrorKind::Syntax, "{src}");
    }
}
