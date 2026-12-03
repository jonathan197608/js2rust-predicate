//! JS 语义层：真值、相等、比较、字符串长度、整数解析。
//!
//! 这里集中了所有"看起来简单但边界极多"的规则，单独成模块以便逐条测试。

use core::cmp::Ordering;

use crate::value::{Data, Val};

/// JS 真值判断。
pub(crate) fn truthy<'a, D: Data<'a>>(v: &Val<'a, D>) -> bool {
    match v {
        Val::Undefined | Val::ShortCircuit | Val::Null => false,
        Val::Bool(b) => *b,
        Val::Num(n) => *n != 0.0 && !n.is_nan(),
        Val::Str(s) => !s.is_empty(),
        // 数组、对象与 Date 恒为真（空数组、epoch 0、Invalid Date 也都是对象）
        Val::Arr(_) | Val::Obj(_) | Val::Date(_) | Val::EmptyObj => true,
    }
}

/// `SameValueZero`：`===` 的差别只在 NaN 与自身相等（`Array.prototype.includes` 用它）。
pub(crate) fn same_value_zero<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> bool {
    match (a, b) {
        (Val::Num(x), Val::Num(y)) => x.is_nan() && y.is_nan() || x == y,
        _ => strict_eq(a, b),
    }
}

/// 严格相等 `===`：类型不同即 false，数字按 `f64` 比较。
///
/// 数组/对象是引用语义，游标无法表达引用身份：本函数对它们返回 false，
/// 但调用方（`eval::Node::StrictEq`、数组 `.includes`/`.indexOf`）在引用参与时
/// 会先报 `Unsupported`，不让这个占位结果流到用户面前。
pub(crate) fn strict_eq<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> bool {
    match (a, b) {
        (Val::Undefined, Val::Undefined) => true,
        (Val::Null, Val::Null) => true,
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::Num(x), Val::Num(y)) => x == y,
        (Val::Str(x), Val::Str(y)) => x == y,
        _ => false,
    }
}

/// 抽象相等 `==`：只覆盖原始类型。
///
/// 数组/对象参与比较时一律返回 false（JS 会走 ToPrimitive，真实谓词中不存在该用法；
/// 审计阶段的 goldens 会捕捉任何偏离）。
pub(crate) fn loose_eq<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> bool {
    use Val::*;
    match (a, b) {
        (Undefined, Undefined) | (Null, Null) => true,
        (Undefined, Null) | (Null, Undefined) => true,
        (Undefined, _) | (_, Undefined) => false,
        (Null, _) | (_, Null) => false,
        (Bool(x), Bool(y)) => x == y,
        (Num(x), Num(y)) => x == y,
        (Str(x), Str(y)) => x == y,
        (Arr(_), _) | (_, Arr(_)) | (Obj(_), _) | (_, Obj(_)) => false,
        (EmptyObj, _) | (_, EmptyObj) => false,
        _ => match (to_number(a), to_number(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

/// 抽象关系比较（`<` `<=` `>` `>=` 的共同基础）。
///
/// 两侧都是字符串时按 **UTF-16 码元序**（ECMAScript 的规则；BMP 之外与 Rust 的
/// 码点序不同，如 `"😀" < "\u{FFFD}"` 在 JS 为 true、按码点序为 false）；
/// 否则都转成数字（NaN 参与则返回 `None`）。
pub(crate) fn compare<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> Option<Ordering> {
    match (a, b) {
        (Val::Str(x), Val::Str(y)) => Some(str_cmp_utf16(x, y)),
        _ => {
            let x = to_number(a)?;
            let y = to_number(b)?;
            x.partial_cmp(&y)
        }
    }
}

/// 按 UTF-16 码元比较两个 JS 字符串。
///
/// 纯 ASCII 时 UTF-8 字节序与 UTF-16 码元序一致，走一次 `is_ascii` 快路径
/// （日期、编号、状态码这类热路径字段都是 ASCII）。
fn str_cmp_utf16(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a.cmp(b);
    }
    let mut ai = a.encode_utf16();
    let mut bi = b.encode_utf16();
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(u), Some(v)) if u == v => continue,
            (Some(u), Some(v)) => return u.cmp(&v),
        }
    }
}

/// 抽象数值转换（`ToNumber`）。
pub(crate) fn to_number<'a, D: Data<'a>>(v: &Val<'a, D>) -> Option<f64> {
    match v {
        Val::Num(n) => Some(*n),
        Val::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Val::Null => Some(0.0),
        Val::Undefined | Val::ShortCircuit => Some(f64::NAN),
        Val::Str(s) => Some(str_to_number(s)),
        // Date 的 ToNumber（number hint）就是 epoch 毫秒
        Val::Date(n) => Some(*n),
        // 数组/对象在 JS 里走 ToPrimitive，此处不实现
        Val::Arr(_) | Val::Obj(_) | Val::EmptyObj => None,
    }
}

/// ECMAScript `WhiteSpace` + `LineTerminator` 全集。
///
/// 不能用 `char::is_whitespace`：它多算了 U+0085(NEL)，JS 不把它当空白
/// （`"\\u00851" == 1` 为 false）。按规范逐个列出 Zs/制表/换行/BOM。
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{0009}' | '\u{000b}' | '\u{000c}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
                | '\u{000a}'
                | '\u{000d}'
                | '\u{2028}'
                | '\u{2029}'
    )
}

/// JS `Number(string)`：去首尾空白、空串为 0、`0x`/`0o`/`0b` 前缀、`Infinity`。
///
/// Rust 的 `parse::<f64>` 额外接受 `inf`/`infinity`/`nan` 等 JS 不认的写法，
/// 所以先校验字面量形状，再做解析。
pub(crate) fn str_to_number(s: &str) -> f64 {
    let t = s.trim_matches(is_js_space);
    if t.is_empty() {
        return 0.0;
    }
    if let Some(h) = strip_radix(t, "0x") {
        return radix_value(h, 16);
    }
    if let Some(h) = strip_radix(t, "0o") {
        return radix_value(h, 8);
    }
    if let Some(h) = strip_radix(t, "0b") {
        return radix_value(h, 2);
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if is_decimal_literal(t) {
        t.parse::<f64>().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

/// 去掉 `0x`/`0o`/`0b` 前缀（大小写不敏感），返回剩余数字串。
fn strip_radix<'s>(s: &'s str, prefix: &str) -> Option<&'s str> {
    let head = s.get(..2)?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(&s[2..])
    } else {
        None
    }
}

/// 按进制累加（JS 允许超出 f64 精度的长串，按浮点近似即可）。
fn radix_value(digits: &str, radix: u32) -> f64 {
    if digits.is_empty() {
        return f64::NAN;
    }
    let mut value = 0.0f64;
    for c in digits.chars() {
        match c.to_digit(radix) {
            Some(d) => value = value * f64::from(radix) + f64::from(d),
            None => return f64::NAN,
        }
    }
    value
}

/// 是否是合法的十进制数字面量形状：`[+-]? (digits [. digits?]? | .digits) ([eE][+-]?digits)?`
fn is_decimal_literal(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let mut digits = 0usize;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let mut exp_digits = 0usize;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            exp_digits += 1;
        }
        if exp_digits == 0 {
            return false;
        }
    }
    i == b.len()
}

/// JS 字符串长度：按 UTF-16 码元计（emoji 占 2）。
pub(crate) fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// JS `parseInt(str, radix)` 的完整形态（ES2020 §18.2.5）：
///
/// - radix 经数字转换后取整（`'16'` → 16、`['16']` → 16；NaN/±Inf 与缺省同为 0 → 自动模式）；
/// - `r == 0`（自动）：`0x` 前缀走十六进制，否则取十进制前缀；
/// - `r < 2 || r > 36`（含 1、负数、37）：恒 `NaN`；
/// - `r == 16`：允许剥离可选的 `0x`/`0X` 前缀（`parseInt('0x10', 16)` = 16，
///   `parseInt('ff', 16)` = 255）；其余进制按该进制取连续合法数字前缀；
/// - 符号在进位制剥离**之前**处理（`parseInt('-0x10', 16)` = -16）；
/// - 空白、正负号之后无合法数字 → `NaN`。
pub(crate) fn parse_int_radix(s: &str, radix: Option<f64>) -> f64 {
    let r = match radix {
        // -0 / NaN / ±Infinity 一律按 0（自动模式）处理，对齐 ToInt32 语义
        Some(r) => {
            let t = r.trunc();
            if !t.is_finite() || t == 0.0 {
                0
            } else {
                t as i64
            }
        }
        None => 0,
    };
    if r != 0 && !(2..=36).contains(&r) {
        return f64::NAN;
    }
    let t = s.trim_start_matches(is_js_space);
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    if r == 0 {
        if let Some(hex) = strip_radix(rest, "0x") {
            let digits: String = hex.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            let v = radix_value(&digits, 16);
            return if neg { -v.abs() } else { v };
        }
    } else if r == 16 && strip_radix(rest, "0x").is_some() {
        let hex = &rest[2..];
        let digits: String = hex.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        let v = radix_value(&digits, 16);
        return if neg { -v.abs() } else { v };
    }
    // 十进制（r==0）或任意 2–36 进制的数字前缀
    let mut value = 0.0f64;
    let mut any = false;
    for c in rest.chars() {
        match c.to_digit(if r == 0 { 10 } else { r as u32 }) {
            Some(d) => {
                let base = f64::from(if r == 0 { 10u32 } else { r as u32 });
                value = value * base + f64::from(d);
                any = true;
            }
            None => break,
        }
    }
    if !any {
        return f64::NAN;
    }
    if neg { -value } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Kind;

    #[derive(Clone, Copy)]
    struct Dummy;

    impl<'a> Data<'a> for Dummy {
        fn kind(&self) -> Kind {
            Kind::Object
        }
        fn get(&self, _key: &str) -> Option<Self> {
            None
        }
        fn at(&self, _index: usize) -> Option<Self> {
            None
        }
        fn len(&self) -> usize {
            0
        }
        fn as_str(&self) -> Option<&'a str> {
            None
        }
        fn as_f64(&self) -> Option<f64> {
            None
        }
        fn as_bool(&self) -> Option<bool> {
            None
        }
    }

    fn undef() -> Val<'static, Dummy> {
        Val::Undefined
    }
    fn null() -> Val<'static, Dummy> {
        Val::Null
    }
    fn b(v: bool) -> Val<'static, Dummy> {
        Val::Bool(v)
    }
    fn n(v: f64) -> Val<'static, Dummy> {
        Val::Num(v)
    }
    fn s(v: &'static str) -> Val<'static, Dummy> {
        Val::Str(v)
    }
    fn arr() -> Val<'static, Dummy> {
        Val::Arr(Dummy)
    }
    fn obj() -> Val<'static, Dummy> {
        Val::Obj(Dummy)
    }

    #[test]
    fn truthiness_table() {
        assert!(!truthy(&undef()));
        assert!(!truthy(&null()));
        assert!(!truthy(&b(false)));
        assert!(truthy(&b(true)));
        assert!(!truthy(&n(0.0)));
        assert!(!truthy(&n(-0.0)));
        assert!(!truthy(&n(f64::NAN)));
        assert!(truthy(&n(1.0)));
        assert!(!truthy(&s("")));
        assert!(truthy(&s("0")));
        // 空数组、空对象恒为真
        assert!(truthy(&arr()));
        assert!(truthy(&obj()));
    }

    #[test]
    fn strict_equality_table() {
        assert!(strict_eq(&undef(), &undef()));
        assert!(strict_eq(&null(), &null()));
        // undefined 与 null 严格不等
        assert!(!strict_eq(&undef(), &null()));
        // 类型不同一律 false
        assert!(!strict_eq(&n(1.0), &s("1")));
        assert!(!strict_eq(&b(true), &n(1.0)));
        // NaN 与自身不等
        assert!(!strict_eq(&n(f64::NAN), &n(f64::NAN)));
        // -0 与 0 相等
        assert!(strict_eq(&n(-0.0), &n(0.0)));
        // 字符串按值比较
        assert!(strict_eq(&s("中"), &s("中")));
        assert!(!strict_eq(&arr(), &arr()));
    }

    #[test]
    fn loose_equality_table() {
        assert!(loose_eq(&null(), &undef()));
        assert!(loose_eq(&undef(), &null()));
        assert!(loose_eq(&s("1"), &n(1.0)));
        assert!(loose_eq(&n(1.0), &s("1")));
        // "" -> 0
        assert!(loose_eq(&s(""), &n(0.0)));
        // false -> 0
        assert!(loose_eq(&b(false), &n(0.0)));
        assert!(loose_eq(&b(true), &n(1.0)));
        // " 12 " -> 12
        assert!(loose_eq(&s(" 12 "), &n(12.0)));
        // "1a" -> NaN，与任何值都不等
        assert!(!loose_eq(&s("1a"), &n(1.0)));
        // undefined 不与数字相等
        assert!(!loose_eq(&undef(), &n(0.0)));
        // null 只与 undefined/null 相等
        assert!(!loose_eq(&null(), &n(0.0)));
        // 字符串之间按值
        assert!(loose_eq(&s("a"), &s("a")));
        // 数组/对象不参与抽象相等
        assert!(!loose_eq(&arr(), &n(0.0)));
    }

    #[test]
    fn ordering_table() {
        assert_eq!(compare(&s("a"), &s("b")), Some(Ordering::Less));
        assert_eq!(compare(&n(1.0), &n(2.0)), Some(Ordering::Less));
        assert_eq!(compare(&s("2"), &n(10.0)), Some(Ordering::Less));
        assert_eq!(compare(&n(2.0), &n(2.0)), Some(Ordering::Equal));
        // NaN 参与比较无定序
        assert_eq!(compare(&n(f64::NAN), &n(1.0)), None);
        assert_eq!(compare(&undef(), &n(1.0)), None);
    }

    #[test]
    fn utf16_length_table() {
        assert_eq!(utf16_len("abc"), 3);
        assert_eq!(utf16_len("中文"), 2);
        assert_eq!(utf16_len("😀"), 2);
        assert_eq!(utf16_len("a😀b"), 4);
        assert_eq!(utf16_len(""), 0);
    }

    #[test]
    fn parse_int_table() {
        assert_eq!(parse_int_radix("42", None), 42.0);
        assert_eq!(parse_int_radix(" -7abc", None), -7.0);
        assert_eq!(parse_int_radix("+15", None), 15.0);
        assert_eq!(parse_int_radix("3.9", None), 3.0);
        assert!(parse_int_radix("abc", None).is_nan());
        assert!(parse_int_radix("", None).is_nan());
    }

    #[test]
    fn to_number_table() {
        assert_eq!(to_number(&n(3.0)), Some(3.0));
        assert_eq!(to_number(&b(true)), Some(1.0));
        assert_eq!(to_number(&null()), Some(0.0));
        assert_eq!(to_number(&s("")), Some(0.0));
        assert!(to_number(&undef()).unwrap().is_nan());
        assert_eq!(to_number(&arr()), None);
    }
}
