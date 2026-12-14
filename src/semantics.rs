//! The JS semantics layer: truthiness, equality, comparison, string length, integer parsing.
//!
//! All the "looks simple but is full of edge cases" rules live here, in one module so that
//! they can be tested rule by rule.

use core::cmp::Ordering;

use crate::value::{Data, Val};

/// JS truthiness.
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

/// `SameValueZero`: like `===` except that NaN equals itself (used by
/// `Array.prototype.includes`).
pub(crate) fn same_value_zero<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> bool {
    match (a, b) {
        (Val::Num(x), Val::Num(y)) => x.is_nan() && y.is_nan() || x == y,
        _ => strict_eq(a, b),
    }
}

/// Strict equality `===`: different types are false, numbers compare as `f64`.
///
/// Arrays and objects have reference semantics and a cursor cannot express reference
/// identity, so this function returns false for them; callers (`eval::Node::StrictEq`, the
/// array `.includes`/`.indexOf`) report `Unsupported` whenever a reference is involved, so
/// this placeholder never reaches the user.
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

/// Abstract equality `==`: primitives only.
///
/// Arrays and objects always compare false here (JS would go through ToPrimitive, a form
/// that never appears in real predicates; the audit goldens catch any deviation).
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

/// Abstract relational comparison, the common basis of `<` `<=` `>` `>=`.
///
/// When both sides are strings it compares by **UTF-16 code-unit order** (the ECMAScript
/// rule; outside the BMP this differs from Rust's code-point order — for instance
/// `"😀" < "\u{FFFD}"` is true in JS and false by code points); otherwise both sides are
/// converted to numbers (any NaN yields `None`).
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

/// Compares two JS strings by UTF-16 code units.
///
/// For pure ASCII, UTF-8 byte order equals UTF-16 code-unit order, which one `is_ascii` fast
/// path covers (date, identifier and status-code fields on the hot path are all ASCII).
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

/// Abstract numeric conversion (`ToNumber`).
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

/// The full ECMAScript `WhiteSpace` + `LineTerminator` set.
///
/// `char::is_whitespace` cannot be used: it also counts U+0085 (NEL), which JS does not treat
/// as whitespace (`"\\u00851" == 1` is false). Zs, tab, line terminators and BOM are listed
/// individually per the specification.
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

/// JS `Number(string)`: trims surrounding whitespace, the empty string is 0, `0x`/`0o`/`0b`
/// prefixes and `Infinity` are accepted.
///
/// Rust's `parse::<f64>` additionally accepts `inf`/`infinity`/`nan`, which JS rejects, so
/// the literal shape is validated before parsing.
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

/// Strips a `0x`/`0o`/`0b` prefix (case-insensitive) and returns the remaining digits.
fn strip_radix<'s>(s: &'s str, prefix: &str) -> Option<&'s str> {
    let head = s.get(..2)?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(&s[2..])
    } else {
        None
    }
}

/// Accumulates in the given radix (JS allows strings longer than f64 precision, so a
/// floating-point approximation is fine).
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

/// Whether this is a well-formed decimal literal:
/// `[+-]? (digits [. digits?]? | .digits) ([eE][+-]?digits)?`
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

/// JS string length: counted in UTF-16 code units (an emoji counts as 2).
pub(crate) fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// The complete JS `parseInt(str, radix)` behaviour (ES2020 §18.2.5):
///
/// - radix goes through numeric conversion and is then truncated (`'16'` → 16, `['16']` →
///   16; NaN/±Inf behave like absent, i.e. 0 → automatic mode);
/// - `r == 0` (automatic): a `0x` prefix means hexadecimal, otherwise a decimal prefix is
///   taken;
/// - `r < 2 || r > 36` (including 1, negatives and 37): always `NaN`;
/// - `r == 16`: an optional `0x`/`0X` prefix may be stripped (`parseInt('0x10', 16)` = 16,
///   `parseInt('ff', 16)` = 255); other radices take the longest valid digit prefix;
/// - the sign is handled **before** stripping the radix prefix (`parseInt('-0x10', 16)` =
///   -16);
/// - no valid digits after whitespace and an optional sign → `NaN`.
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
