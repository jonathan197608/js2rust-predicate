//! `if` 语句的语义契约：分支选择、惰性、真值判定与编译期拒绝面。
//!
//! 这些用例的形状取自真实谓词：先 `var` 声明若干布尔，再用 `if/else` 按参数
//! 挑选其中一条赋值路径，最后 `!!(a && b && …)` 收尾。

use js2rust_predicate::{Data, ErrorKind, Kind, compile};

#[derive(Clone, Copy, Debug)]
enum Json<'a> {
    Null,
    Bool(bool),
    Num(f64),
    Str(&'a str),
    Arr(&'a [Json<'a>]),
    Obj(&'a [(&'a str, Json<'a>)]),
}

impl<'a, 'x: 'a> Data<'a> for Json<'x> {
    fn kind(&self) -> Kind {
        match self {
            Json::Null => Kind::Null,
            Json::Bool(_) => Kind::Bool,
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

    fn at(&self, index: usize) -> Option<Self> {
        match self {
            Json::Arr(items) => items.get(index).copied(),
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
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

/// 语料里的典型形态：两个分支各自给 `f` 赋值。
const BRANCH_ASSIGN: &str = r#"
    var f = false
    if (params.channel === "pcesurf") {
        f = item.agent_subject !== params.expected
    } else {
        f = item.account !== params.account
    }
    f
"#;

fn params<'a>(kv: &'a [(&'a str, Json<'a>)]) -> Json<'a> {
    Json::Obj(kv)
}

fn row<'a>(kv: &'a [(&'a str, Json<'a>)]) -> Json<'a> {
    Json::Obj(kv)
}

#[test]
fn then_branch_is_taken() {
    let p = compile(BRANCH_ASSIGN).unwrap();
    let pv = [
        ("channel", Json::Str("pcesurf")),
        ("expected", Json::Str("S1")),
        ("account", Json::Str("A1")),
    ];
    let pj = params(&pv);
    // 命中 then：agent_subject=S2 与 expected=S1 不等 → true（account 无关）
    let rv = [
        ("agent_subject", Json::Str("S2")),
        ("account", Json::Str("A1")),
    ];
    assert!(p.eval(row(&rv), Some(pj)).unwrap());
    // then 里相等 → false，即使 account 不等
    let rv2 = [
        ("agent_subject", Json::Str("S1")),
        ("account", Json::Str("A2")),
    ];
    assert!(!p.eval(row(&rv2), Some(pj)).unwrap());
}

#[test]
fn else_branch_is_taken() {
    let p = compile(BRANCH_ASSIGN).unwrap();
    let pv = [
        ("channel", Json::Str("other")),
        ("expected", Json::Str("S1")),
        ("account", Json::Str("A1")),
    ];
    let pj = params(&pv);
    let rv = [
        ("agent_subject", Json::Str("S1")),
        ("account", Json::Str("A2")),
    ];
    assert!(p.eval(row(&rv), Some(pj)).unwrap());
    // 走 else 时 agent_subject 不参与：即使它和 expected 不等也应是 false
    let rv2 = [
        ("agent_subject", Json::Str("S9")),
        ("account", Json::Str("A1")),
    ];
    assert!(!p.eval(row(&rv2), Some(pj)).unwrap());
}

#[test]
fn branch_without_else_keeps_default() {
    let src = "var d = true\nif (item.flag) { d = false }\nd";
    let p = compile(src).unwrap();
    let t = [("flag", Json::Bool(true))];
    let f = [("flag", Json::Bool(false))];
    assert!(!p.eval(row(&t), None).unwrap());
    assert!(p.eval(row(&f), None).unwrap());
}

#[test]
fn untaken_branch_is_not_evaluated() {
    // 未命中分支里对 undefined 取属性，在 JS 里不会报错（不执行）；
    // 这里必须同样不报错，否则"先算两边"的实现会暴露出来。
    let src = r#"
        var out = false
        if (item.flag) {
            out = params.missing.deep === "x"
        }
        out
    "#;
    let p = compile(src).unwrap();
    let r = [("flag", Json::Bool(false))];
    assert!(!p.eval(row(&r), None).unwrap());
}

#[test]
fn else_if_chain() {
    let src = r#"
        var level = 0
        if (item.n >= 3) {
            level = 3
        } else if (item.n >= 2) {
            level = 2
        } else {
            level = 1
        }
        level === 2
    "#;
    let p = compile(src).unwrap();
    for (n, expect) in [
        (4.0, false),
        (3.0, false),
        (2.0, true),
        (1.0, false),
        (0.0, false),
    ] {
        let kv = [("n", Json::Num(n))];
        assert_eq!(p.eval(row(&kv), None).unwrap(), expect, "n={n}");
    }
}

#[test]
fn single_statement_branches_without_braces() {
    let src = "var f = false\nif (item.flag) f = true\nf\n";
    let p = compile(src).unwrap();
    let t = [("flag", Json::Bool(true))];
    assert!(p.eval(row(&t), None).unwrap());
}

#[test]
fn condition_uses_js_truthiness() {
    // 非布尔条件必须按 ToBoolean 判定：0/""/null/缺失/NaN 为假，其余为真。
    let src = "var f = false\nif (item.v) { f = true }\nf";
    let p = compile(src).unwrap();

    let cases: [(&str, Json, bool); 8] = [
        ("0", Json::Num(0.0), false),
        ("-0", Json::Num(-0.0), false),
        ("1", Json::Num(1.0), true),
        ("NaN", Json::Num(f64::NAN), false),
        ("''", Json::Str(""), false),
        ("'x'", Json::Str("x"), true),
        ("null", Json::Null, false),
        ("false", Json::Bool(false), false),
    ];
    for (label, v, expect) in cases {
        let kv = [("v", v)];
        assert_eq!(p.eval(row(&kv), None).unwrap(), expect, "条件={label}");
    }
    // 键缺失 → undefined → 假
    let empty: [(&str, Json); 0] = [];
    assert!(!p.eval(row(&empty), None).unwrap());
    // 空数组是对象引用，真值为真
    let none: [Json; 0] = [];
    let kv = [("v", Json::Arr(&none))];
    assert!(p.eval(row(&kv), None).unwrap());
}

#[test]
fn condition_short_circuit_sentinel_is_false() {
    // `item.a?.b` 在 a 缺失时短路成 undefined，作为条件必须是假。
    let src = "var f = true\nif (item.a?.b) { f = false }\nf";
    let p = compile(src).unwrap();
    let kv = [("x", Json::Num(1.0))];
    assert!(p.eval(row(&kv), None).unwrap());
}

#[test]
fn assignment_to_undeclared_name_is_rejected() {
    let err = compile("if (item.f) { x = true }\nx").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

#[test]
fn assignment_to_const_is_rejected() {
    let err = compile("const f = false\nif (item.f) { f = true }\nf").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Syntax);
}

#[test]
fn declaration_inside_branch_is_rejected() {
    let err = compile("if (item.f) { var x = 1 }\nx === 1").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

#[test]
fn loops_and_return_stay_unsupported() {
    for src in [
        "while (item.f) { item.g === 1 }",
        "for (;;) { item.f === 1 }",
        "return item.f === 1",
    ] {
        let err = compile(src).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported, "{src}");
    }
}

#[test]
fn missing_paren_or_brace_is_syntax_error() {
    for src in [
        "if item.f { a = 1 }\na",
        "var a = false\nif (item.f { a = true }\na",
    ] {
        let err = compile(src).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Syntax, "{src}");
    }
    // 块里出现一条不是赋值的语句：语法上是表达式语句，本契约不支持 → Unsupported
    let err = compile("var a = false\nif (item.f) { a = 1 \na").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

#[test]
fn nested_if_two_levels() {
    let src = r#"
        var out = 0
        if (item.a) {
            if (item.b) {
                out = 1
            } else {
                out = 2
            }
        } else {
            out = 3
        }
        out === 2
    "#;
    let p = compile(src).unwrap();
    let ab = [("a", Json::Bool(true)), ("b", Json::Bool(false))];
    assert!(p.eval(row(&ab), None).unwrap());
    let a = [("a", Json::Bool(false)), ("b", Json::Bool(true))];
    assert!(!p.eval(row(&a), None).unwrap());
}

#[test]
fn some_call_inside_branch() {
    // 分支内含 `.some` 回调：槽位是编译期分配的，不能与赋值槽位冲突。
    let src = r#"
        var d = false
        var list = item.attrs
        if (list && list.length !== 0) {
            d = list.some(r => r?.fee === params.fee)
        }
        d
    "#;
    let p = compile(src).unwrap();
    let fee1 = [("fee", Json::Str("F1"))];
    let fee2 = [("fee", Json::Str("F2"))];
    let items = [Json::Obj(&fee1), Json::Obj(&fee2)];
    let pv = [("fee", Json::Str("F2"))];
    let pj = params(&pv);
    let kv = [("attrs", Json::Arr(&items))];
    assert!(p.eval(row(&kv), Some(pj)).unwrap());
    // 空数组走不进分支，保持默认 false
    let empty: [Json; 0] = [];
    let kv2 = [("attrs", Json::Arr(&empty))];
    assert!(!p.eval(row(&kv2), Some(pj)).unwrap());
}

#[test]
fn result_must_still_be_expression() {
    // `if` 不产生值：以 `if` 收尾必须是语法错误，而不是被当作布尔结果。
    let err = compile("var f = false\nif (item.f) { f = true }").unwrap_err();
    assert!(
        matches!(err.kind(), ErrorKind::Syntax | ErrorKind::Unsupported),
        "{:?}",
        err.kind()
    );
}
