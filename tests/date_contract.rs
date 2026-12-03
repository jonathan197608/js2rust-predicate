//! Date 内建契约：`Date` 只保留「时刻」语义（epoch 毫秒），不做对象、不做日历字段。
//!
//! 锁住四件事：
//!
//! 1. 解析：`YYYY-MM-DD[ T]HH:MM[:SS[.mmm]][Z|±HH:MM]`，无后缀按 `+08:00`；
//! 2. 不可解析（空串、非法日历日）→ `NaN`，所有比较恒 `false`；
//! 3. `.getTime()` 只接受真正的 Date 值：参数形态编译期拒绝，基座类型在求值期校验
//!    （`item.a.getTime()`、`Date.now().getTime()` 求值抛 Type 错误，不静默返回数字）；
//! 4. 契约外形态（`Date.parse`、`new Date(y,m,d)`、`Date['now']`）显式 `Unsupported`。
//!
//! 负号偏移与 13 小时差那类边界在 `src/date.rs` 的单测里覆盖。

use js2rust_predicate::{Data, ErrorKind, Kind, compile};

/// 最小 `serde_json` 适配器（测试专用，与 `examples/serde_json_adapter.rs` 同构）。
#[derive(Clone, Copy)]
struct Js<'a>(&'a serde_json::Value);

impl<'a, 'x: 'a> Data<'a> for Js<'x> {
    fn kind(&self) -> Kind {
        match self.0 {
            serde_json::Value::Null => Kind::Null,
            serde_json::Value::Bool(_) => Kind::Bool,
            serde_json::Value::Number(_) => Kind::Number,
            serde_json::Value::String(_) => Kind::String,
            serde_json::Value::Array(_) => Kind::Array,
            serde_json::Value::Object(_) => Kind::Object,
        }
    }

    fn get(&self, key: &str) -> Option<Self> {
        match self.0 {
            serde_json::Value::Object(m) => m.get(key).map(Js),
            _ => None,
        }
    }

    fn at(&self, index: usize) -> Option<Self> {
        match self.0 {
            serde_json::Value::Array(items) => items.get(index).map(Js),
            _ => None,
        }
    }

    fn len(&self) -> usize {
        match self.0 {
            serde_json::Value::Array(items) => items.len(),
            serde_json::Value::String(s) => s.chars().map(char::len_utf16).sum(),
            _ => 0,
        }
    }

    fn as_str(&self) -> Option<&'a str> {
        self.0.as_str()
    }

    fn as_f64(&self) -> Option<f64> {
        self.0.as_f64()
    }

    fn as_bool(&self) -> Option<bool> {
        self.0.as_bool()
    }
}

fn run(src: &str, row: &serde_json::Value) -> Result<bool, js2rust_predicate::Error> {
    let p = compile(src).unwrap_or_else(|e| panic!("{src} 应可编译：{e}"));
    p.eval(Js(row), None)
}

fn truth(src: &str) -> bool {
    let row = serde_json::Value::Null;
    run(src, &row).unwrap_or_else(|e| panic!("{src} 应求值成功：{e}"))
}

fn unsupported(src: &str) {
    let err = compile(src)
        .err()
        .unwrap_or_else(|| panic!("{src} 不应编译通过"));
    assert_eq!(err.kind(), ErrorKind::Unsupported, "{src}");
}

#[test]
fn parses_iso_and_applies_default_offset() {
    // 2024-01-01T00:00:00Z = 1704067200000
    assert!(truth(
        "new Date('2024-01-01T00:00:00Z').getTime() === 1704067200000"
    ));
    // 纯日期按 UTC（ECMAScript Date-only）；带时间且无后缀才按 +08:00
    assert!(truth("new Date('2024-01-01').getTime() === 1704067200000"));
    assert!(truth(
        "new Date('2024-01-01T00:00:00').getTime() === 1704038400000"
    ));
    assert!(truth(
        "new Date('2024-01-01T08:00:00+08:00').getTime() === 1704067200000"
    ));
    assert!(truth(
        "new Date('2024-01-01T08:00:00.500+08:00').getTime() - new Date('2024-01-01T08:00:00+08:00').getTime() === 500"
    ));
}

#[test]
fn invalid_date_never_matches() {
    for src in [
        "new Date('') > 0",
        "new Date('') >= 0",
        "new Date('') < 0",
        "new Date('2024-02-30') > 0",
        "new Date('abc') <= 0",
        "new Date('bad').getTime() > 0",
        "new Date('2024-02-30') - new Date('2024-02-29') > 0",
    ] {
        assert!(!truth(src), "{src} 应为 false");
    }
    // NaN 也不小于 NaN
    assert!(!truth("new Date('bad') < new Date('bad')"));
}

#[test]
fn now_and_arithmetic() {
    assert!(truth("Date.now() > 1700000000000"));
    assert!(truth("Date.now() > new Date('2024-01-01').getTime()"));
    // 一天 = 86400000 ms
    assert!(truth(
        "Math.floor((new Date('2024-01-02') - new Date('2024-01-01')) / 86400000) === 1"
    ));
    assert!(truth(
        "(new Date('2024-01-02') - new Date('2024-01-01')) / 1000 === 86400"
    ));
    assert!(truth("Math.floor(2.5) === 2 && Math.floor(-2.5) === -3"));
}

#[test]
fn row_and_params_are_parsed_individually() {
    let rows = serde_json::json!({ "t": "2024-01-01T08:00:00+08:00" });
    assert!(run("new Date(item.t) >= new Date('2024-01-01')", &rows).unwrap());
    let bad = serde_json::json!({ "t": "" });
    assert!(!run("new Date(item.t) >= new Date('2024-01-01')", &bad).unwrap());
    let missing = serde_json::json!({});
    assert!(!run("new Date(item.t) >= new Date('2024-01-01')", &missing).unwrap());
    // `new Date(0)` 是 epoch，比 2024 小
    let numeric = serde_json::json!({ "t": 0 });
    assert!(!run("new Date(item.t) >= new Date('2024-01-01')", &numeric).unwrap());
}

#[test]
fn get_time_only_on_date_expressions() {
    // 参数形态是静态可见的，编译期直接拒绝
    unsupported("new Date().getTime(1) > 0");

    // 基座类型要执行期才知道（可能来自行数据或局部变量别名），
    // 所以这些写法可以编译，但求值必须抛 Type 错误而不是静默返回时间戳。
    let row = serde_json::json!({});
    for src in [
        "item.a.getTime() > 0",
        "params.t.getTime() > 0",
        "(1).getTime() > 0",
        "Date.now().getTime() > 0",
    ] {
        let err = run(src, &row).expect_err(&format!("{src} 应求值报错"));
        assert_eq!(err.kind(), ErrorKind::Type, "{src}");
    }

    // 真正的 Date 值（含局部变量别名）则应求值成功
    assert!(truth("const d = new Date(0); d.getTime() === 0"));
}

#[test]
fn out_of_contract_forms_are_rejected() {
    for src in [
        "Date.parse('2024-01-01') > 0",
        "Date.UTC(2024, 0, 1) > 0",
        "Date.prototype",
        "Date['now']() > 0",
        "new Date(2024, 0, 1) > 0",
        "new date() > 0",
        "typeof Date === 'undefined'",
        "Math.max(item.a, 2) > 0",
        "Math.round(item.a) > 0",
        "item.a % 2 === 0",
        "item.a + 1 > 2",
        // Date 是对象，`===` 在 JS 里比引用（恒 false）；降成数字会静默换语义
        "new Date(item.t) === new Date(item.t)",
        "new Date() !== new Date()",
        "(new Date('2024-01-01')) === (new Date('2024-01-01'))",
    ] {
        unsupported(src);
    }
    // Date 对原始值的 `===` 恒 false（类型不同），值模型同一答案，不拒绝
    assert!(!truth("new Date() === null"));
    assert!(truth("new Date() !== null"));
}

#[test]
fn date_value_equality_goes_through_get_time() {
    // 想看时刻相等必须显式取毫秒数：JS 里这对写法本来就等价于数值比较
    let row = serde_json::json!({"t":"2024-01-01"});
    for src in [
        "new Date(item.t).getTime() === 1704067200000",
        "new Date(item.t).getTime() == 1704067200000",
        "new Date(item.t).getTime() !== 1704067200001",
    ] {
        assert!(run(src, &row).unwrap_or_else(|e| panic!("{src} 应求值成功：{e}")));
    }
}

#[test]
fn local_shadow_of_date_is_not_builtin() {
    // `const Date = 1; Date === 1` 是合法 JS：标识符查找先看局部
    assert!(truth("const Date = 1; Date === 1"));
    // 但 `new Date()` 与 `Date.now()` 只认内建，局部遮蔽后语义不可静态确定
    unsupported("const Date = 1; new Date() > 0");
    unsupported("const Date = 1; Date.now() > 0");
}

#[test]
fn non_boolean_result_is_runtime_error() {
    let err = compile("new Date().getTime()")
        .unwrap()
        .eval(Js(&serde_json::Value::Null), None)
        .expect_err("数字结果应报错");
    assert_eq!(err.kind(), ErrorKind::Runtime);
}

#[test]
fn date_identity_through_slots_is_rejected_at_compile_time() {
    // `===` 在 JS 里比引用，经槽位后源码上看不到 `DateNew`，仍必须在编译期拒绝，
    // 否则值模型会把引用比较静默降成时刻比较。
    unsupported("var a = new Date(0)\nvar b = new Date(0)\na === b");
    unsupported("var a = new Date(0)\nvar b = new Date(0)\na !== b");
    unsupported("var a = new Date(0)\na === a");
    // 别名链同样要拒
    unsupported("var a = new Date(0)\nvar b = a\nb === a");
    // 只有两侧都是 Date 才需要引用身份；Date 对原始值恒 false，编译期放行
    compile("var d = 0\nif (item.flag) { d = new Date(0) }\nd === 0")
        .expect("Date 与原始值的 `===` 结果恒 false，不必拒绝");
    // `==` 不走引用比较（JS 走 ToPrimitive），编译期放行，由求值期决定
    compile("var d = new Date(0)\nd == d").expect("`==` 不在编译期拒绝面内");
}

#[test]
fn date_identity_through_logical_operators_is_rejected_at_compile_time() {
    // `&&`/`||`/`??` 返回操作数本身，Date 可以不经别名就落进槽位；
    // 漏掉这条会让 `a === b` 通过编译、到求值期才报错（正是启动期拒绝要消灭的形态）
    for src in [
        "var a = 1 && new Date(0)\nvar b = new Date(0)\na === b",
        "var a = null ?? new Date(0)\nvar b = new Date(0)\na === b",
        "var a = 0 || new Date(0)\nvar b = new Date(0)\na === b",
        "var d = new Date(0)\nvar e = d && d\nd === e",
        "var d = new Date(0)\nvar e = 0 || d\nd === e",
        "var a = new Date(0) && new Date(1)\nvar b = new Date(0)\na !== b",
    ] {
        unsupported(src);
    }
    // 槽位里是原始值时不误伤
    assert!(truth("var a = 0 || 5\nvar b = 5\na === b"));
    assert!(truth("var a = new Date(0) && 5\nvar b = 5\na === b"));
    // 条件里的 Date 不构成「两侧都是 Date」的引用比较
    compile("if (1 && new Date(0)) { } true").expect("条件里的 Date 不参与 `===`");
}
