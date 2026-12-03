//! 第十一轮审计发现的回归用例。
//!
//! 每条用例都对应审计里一次 Node 实测确认的 JS 语义偏离，锁住修复不被回退。
//! 期望值均在 Node（rquickjs 同源引擎）下复核过；无法保真的形态要求
//! **显式报错**（`Unsupported`/`Type`），不允许静默给出错误布尔值。

use js2rust_predicate::{Data, ErrorKind, Kind, compile};

/// 最小 `serde_json` 适配器（测试专用）。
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

fn truth(src: &str) -> bool {
    let row = serde_json::Value::Null;
    let p = compile(src).unwrap_or_else(|e| panic!("{src} 应可编译：{e}"));
    p.eval(Js(&row), None)
        .unwrap_or_else(|e| panic!("{src} 应求值成功：{e}"))
}

fn run_on(src: &str, row: &serde_json::Value) -> Result<bool, js2rust_predicate::Error> {
    let p = compile(src).unwrap_or_else(|e| panic!("{src} 应可编译：{e}"));
    p.eval(Js(row), None)
}

fn truth_on(src: &str, row: &serde_json::Value) -> bool {
    run_on(src, row).unwrap_or_else(|e| panic!("{src} 应求值成功：{e}"))
}

/// 编译或求值任一阶段报出指定错误即可（具体阶段由实现决定）。
fn rejects(src: &str, kind: ErrorKind) {
    let row = serde_json::Value::Null;
    match compile(src) {
        Err(e) => assert_eq!(e.kind(), kind, "{src}"),
        Ok(p) => {
            let err = p
                .eval(Js(&row), None)
                .expect_err(&format!("{src} 应报错，不能静默返回结果"));
            assert_eq!(err.kind(), kind, "{src}");
        }
    }
}

// ---------------------------------------------------------------- Date 对象模型

#[test]
fn date_is_an_object_not_a_number() {
    // Date 的默认 ToPrimitive 是字符串，`== 0` 为 false；对象恒真
    assert!(!truth("new Date(0) == 0"));
    assert!(truth("new Date(0) != 0"));
    assert!(!truth("!new Date(0)"));
    // 方法参数同样不能把 Date 降成毫秒数
    assert!(!truth("[1].includes(new Date(1))"));
    // JS：String(日期) 不可能是 "0"
    rejects("'0'.startsWith(new Date(0))", ErrorKind::Type);
    // parseInt(Date) 是 NaN（NaN !== NaN）
    assert!(!truth("parseInt(new Date(0)) === parseInt(new Date(0))"));
    // 局部变量绕过编译期 DateNew 检查后仍保持对象语义
    assert!(!truth("const d = new Date(0); d === 0"));
    // 两个 Date 的 `|===` 是引用比较，游标无身份信息 → fail-closed
    rejects(
        "const a = new Date(0); const b = new Date(0); a === b",
        ErrorKind::Unsupported,
    );
    // Date 与字符串的 `==` 需要 Date.prototype.toString，契约外 → fail-closed
    rejects("new Date(0) == 'Thu'", ErrorKind::Unsupported);
}

#[test]
fn time_clip_truncates_and_normalizes_negative_zero() {
    // TimeClip：先 ToIntegerOrInfinity（向零取整），-0 归一为 +0
    assert!(truth("new Date(1.5).getTime() === 1"));
    assert!(truth("new Date(1.9999).getTime() === 1"));
    assert!(truth("new Date(-0.0001).getTime() === 0"));
    assert!(!truth("new Date(-0.5) < 0"));
    // -0 归一：1 / -0 是 -Infinity（不大于 0），1 / +0 是 Infinity
    assert!(truth("1 / new Date(-0.0001).getTime() > 0"));
    // 超出 ±8.64e15 是非法日期
    assert!(!truth("new Date(8640000000000001) > 0"));
    assert!(!truth("new Date(-8640000000000001) < 0"));
    // 小数秒任意位数只取前 3 位毫秒
    assert!(truth(
        "new Date('2024-01-01T00:00:00.123456789Z').getTime() === 1704067200123"
    ));
    // `Date.now()` 是整数毫秒
    assert!(truth("Math.floor(Date.now()) === Date.now()"));
}

#[test]
fn get_time_accepts_only_real_date_bases() {
    assert!(truth("(new Date(0)).getTime() === 0"));
    assert!(truth("const d = new Date(0); d.getTime() === 0"));
    // 基座是数字：JS 抛 TypeError，不能静默返回数字
    rejects("Date.now().getTime() > 0", ErrorKind::Type);
    let null_row = serde_json::json!({ "a": null });
    assert_eq!(
        run_on("item.a.getTime() > 0", &null_row)
            .unwrap_err()
            .kind(),
        ErrorKind::Type
    );
    rejects("(1).getTime() > 0", ErrorKind::Type);
    // 可选调用对 nullish 基座短路
    assert!(truth_on("item.a?.getTime() === undefined", &null_row));
}

// ---------------------------------------------------------------- 可选链短路

#[test]
fn optional_chain_short_circuits_before_arguments_and_keys() {
    let row = serde_json::json!({ "a": null, "b": {} });
    // JS 在求值参数/键之前就短路：`item.b.c` 根本不会被读，更不会对 null 调方法
    assert!(truth_on("item.a?.includes(item.b.c) === undefined", &row));
    assert!(truth_on("item.a?.[item.b.c] === undefined", &row));
    // 非可选形态仍应报错（基座 null 上调用方法）
    assert_eq!(
        run_on("item.a.includes(item.b.c)", &row)
            .unwrap_err()
            .kind(),
        ErrorKind::Runtime
    );
}

// ---------------------------------------------------------------- 属性键与下标

#[test]
fn string_and_array_length_property() {
    assert!(truth("'abc'['length'] === 3"));
    assert!(truth("'abc'['length'] !== undefined"));
    assert!(truth("'😀'['length'] === 2"));
    // 数组字面量只允许作 `.includes` 接收者，数组长度用行数据验证
    let row = serde_json::json!({ "l": ["a", "b"] });
    assert!(truth_on("item.l['length'] === 2", &row));
}

#[test]
fn to_property_key_covers_primitive_booleans_and_null() {
    let row = serde_json::json!({ "o": { "true": 1, "null": 2, "undefined": 3, "0": 4 } });
    assert!(truth_on("item.o[true] === 1", &row));
    assert!(truth_on("item.o[false] === undefined", &row));
    assert!(truth_on("item.o[null] === 2", &row));
    assert!(truth_on("item.o[undefined] === 3", &row));
    // 数字键按 String(n)
    assert!(truth_on("item.o[0] === 4", &row));
    // 布尔/空值下标用在数组上是 undefined，不是类型错误
    let arr = serde_json::json!({ "l": [10] });
    assert!(truth_on("item.l[true] === undefined", &arr));
    assert!(truth_on("item.l[null] === undefined", &arr));
    // 引用键需要 ToPropertyKey 的完整 ToString，契约外
    let err = run_on("const k = item.o; item.o[k] === undefined", &row).expect_err("引用键应报错");
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

#[test]
fn bare_prototype_methods_are_rejected_not_undefined() {
    // `"abc".includes` 在 JS 是函数，不是 undefined；游标表达不了身份 → fail-closed
    rejects("'abc'.includes === undefined", ErrorKind::Unsupported);
    rejects("new Date(0).getTime === undefined", ErrorKind::Unsupported);
}

// ---------------------------------------------------------------- parseInt

#[test]
fn parse_int_converts_arrays_via_to_string() {
    // 数组字面量只允许作 `.includes` 接收者，这里用行数据数组验证 ToString
    let row = serde_json::json!({
        "one": [1], "pair": [1, 2], "frac": [1.5], "nul": [null], "empty": []
    });
    assert!(truth_on("parseInt(item.one) === 1", &row));
    assert!(truth_on("parseInt(item.pair) === 1", &row));
    assert!(truth_on("parseInt(item.frac) === 1", &row));
    // [null]/[] → "" → NaN（NaN 与自身不等）
    assert!(!truth_on("parseInt(item.nul) === parseInt(item.nul)", &row));
    assert!(!truth_on(
        "parseInt(item.empty) === parseInt(item.empty)",
        &row
    ));
    // 引用元素的数组需要完整 ToString，契约外
    let nested = serde_json::json!({ "l": [[1]] });
    assert_eq!(
        run_on("parseInt(item.l) === 1", &nested)
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
}

// ---------------------------------------------------------------- 词法与语法边界

#[test]
fn var_hoisting_allows_self_reference() {
    // `var a = a`：声明提升后右侧读到 undefined
    assert!(truth("var a = a; a === undefined"));
    assert!(truth("var a = 1; a === 1"));
    // 重复 var 声明合法
    assert!(truth("var a = 1; var a = 2; a === 2"));
    // var 不能覆盖 const/let
    rejects("const a = 1; var a = 2", ErrorKind::Syntax);
    rejects("let a = 1; var a = 2", ErrorKind::Syntax);
}

#[test]
fn octal_escape_after_nul_is_rejected() {
    // `'\01'` 在 sloppy JS 是 U+0001；本 crate 只支持 \0 表示 NUL → fail-closed
    rejects("'\\01'.length === 1", ErrorKind::Unsupported);
    // `\0` 后跟 8/9 不是八进制位，仍是 NUL + 数字
    assert!(truth("'\\08'.length === 2"));
    assert!(truth("'\\09'.length === 2"));
}

#[test]
fn template_raw_newlines_are_normalized_to_lf() {
    assert!(truth("`a\r\nb` === 'a\\nb'"));
    assert!(truth("`a\rb` === 'a\\nb'"));
    assert!(truth("`a\nb` === 'a\\nb'"));
}

#[test]
fn js_whitespace_and_line_terminators() {
    // BOM / NBSP 在 JS 里是空白
    assert!(truth("\u{FEFF}1 === 1"));
    assert!(truth("1\u{00A0}===\u{00A0}1"));
    // U+2028/U+2029 是行终止符，可终止 `//` 注释
    assert!(truth("1 === 1 // comment\u{2028} || true"));
    assert!(truth("1 === 1 // comment\u{2029} || true"));
}

// ---------------------------------------------------------------- nulls 扫描

#[test]
fn null_scan_allows_division_and_ignores_higher_precedence() {
    use js2rust_predicate::nulls::{self, NullForm, NullMode};

    let found = nulls::scan("item.a / 2 === null").expect("剔除前的代数扫描不应拒绝除法");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].form(), NullForm::StrictNull);

    for src in [
        "typeof a < b === 'undefined'",
        "typeof a + b === 'undefined'",
        "typeof a === 'undefined' + x",
        "typeof a === 'undefined'.length",
    ] {
        assert!(nulls::scan(src).expect("可扫描").is_empty(), "{src}");
    }
    // 合并模式下严格判别仍应报诊断（行为未被放宽）
    let diags = nulls::check("item.a / 2 === null", NullMode::Merge).expect("可扫描");
    assert_eq!(diags.len(), 1);
}

// ------------------------------------------------- 第十二轮审计（0.1.7）

#[test]
fn date_only_parsing_accepts_one_or_two_digit_month_day() {
    // quickjs/V8 的非零填充 date-only 走 legacy 路径，按部署时区 +08:00 解释
    // （零填充按 UTC）：2024-01-01 的 UTC 午夜是 1704067200000，+08 零点是 -28800000
    let _ = serde_json::json!({});
    for t in ["2024-1-01", "2024-01-1", "2024-1-1"] {
        let r = serde_json::json!({ "t": t });
        assert!(
            run_on("new Date(item.t).getTime() === 1704038400000", &r).unwrap(),
            "{t}"
        );
    }
    // 带 ISO 时间的非零填充拒绝（quickjs/Node 一致）
    let r = serde_json::json!({ "t": "2024-1-1T00:00:00" });
    assert!(!run_on("new Date(item.t).getTime() > 0", &r).unwrap());
}

#[test]
fn midnight_2400_rolls_to_next_day() {
    assert!(truth(
        "new Date('2024-01-01T24:00:00').getTime() === new Date('2024-01-02T00:00:00').getTime()"
    ));
    assert!(truth(
        "new Date('2024-01-01T24:00:00Z').getTime() === new Date('2024-01-02T00:00:00Z').getTime()"
    ));
    assert!(truth(
        "new Date('2024-01-02T24:00:00.000').getTime() === 1704211200000"
    ));
    // 25 点与 24:01 拒绝
    assert!(!truth("new Date('2024-01-01T25:00:00') > 0"));
    assert!(!truth("new Date('2024-01-01T24:01:00') > 0"));
}

#[test]
fn legacy_calendar_forms_stay_nan_by_contract() {
    // 斜杠、MM/DD/YYYY、单值年份、自然语言：契约外（差分软计数清单），保持 NaN
    let r = serde_json::json!({ "t": "2024/01/01" });
    assert!(!run_on("new Date(item.t).getTime() > 0", &r).unwrap());
    let r = serde_json::json!({ "t": "01/02/2024" });
    assert!(!run_on("new Date(item.t).getTime() > 0", &r).unwrap());
    let r = serde_json::json!({ "t": "2001" });
    assert!(!run_on("new Date(item.t).getTime() > 0", &r).unwrap());
    let r = serde_json::json!({ "t": "Jan 1 2024" });
    assert!(!run_on("new Date(item.t).getTime() > 0", &r).unwrap());
}

#[test]
fn date_new_reference_arguments_follow_to_primitive() {
    // `new Date([1])` → Array#toString "1" → 单值年份属契约外，取 NaN
    //（quickjs 会按 legacy 解析成 2001 年，与斜杠形态同列宽容差异）
    let r = serde_json::json!({ "a": [1] });
    assert!(!run_on("new Date(item.a).getTime() > 0", &r).unwrap());
    // `["2024-01-01"]` → "2024-01-01" → UTC 零点（数组 ToPrimitive 真实可用的形态）
    let r = serde_json::json!({ "a": ["2024-01-01"] });
    assert!(run_on("new Date(item.a).getTime() === 1704067200000", &r).unwrap());
    // 空数组 / 空对象 → "" / "[object Object]" → NaN
    let r = serde_json::json!({ "a": [], "o": {} });
    assert!(!run_on("new Date(item.a) > 0", &r).unwrap());
    assert!(!run_on("new Date(item.o) > 0", &r).unwrap());
    // 引用元素数组需要完整 ToString → Unsupported（同 parseInt）
    let nested = serde_json::json!({ "a": [[1]] });
    assert_eq!(
        run_on("new Date(item.a) > 0", &nested).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn global_number_constants() {
    let r = serde_json::json!({ "n": 1 });
    // NaN 参与 === 恒 false（与 JS 一致）
    assert!(run_on("item.n !== NaN", &r).unwrap());
    assert!(!run_on("item.n === NaN", &r).unwrap());
    assert!(run_on("item.n !== -Infinity", &r).unwrap());
    // Infinity 常量
    assert!(truth("1 / 0 === Infinity"));
    assert!(truth("0 - 1 / 0 === -Infinity"));
    assert!(truth("Infinity > 1700000000000"));
    // parseInt 產生 NaN 后与常量比较
    assert!(!truth("parseInt('x') === NaN"));
    // 遮蔽 NaN/Infinity 属契约外（不能声明）
    rejects("const NaN = 1; NaN === 1", ErrorKind::Syntax);
    rejects("const Infinity = 1", ErrorKind::Syntax);
}

#[test]
fn vertical_tab_escape() {
    // `\v` 是 JS 合法转义（U+000B）
    assert!(truth("'a\\vb'.length === 3"));
    assert!(truth("'\\v' === '\\u{000B}'"));
}

// ------------------------------------------------- 第十四轮审计（0.1.9）

#[test]
fn to_primitive_number_in_arith_and_floor() {
    // 数组 join 后按数字算（JS：`[1] - 0` = 1、`[3.7]` floor = 3）
    let r = serde_json::json!({ "a": [1], "f": [3.7], "pair": [1, 2] });
    assert!(run_on("item.a - 0 === 1", &r).unwrap());
    assert!(run_on("Math.floor(item.f) === 3", &r).unwrap());
    // `[1,2]` → "1,2" → NaN
    assert!(!run_on("item.pair - 1 === 0", &r).unwrap());
    // 空数组 → "" → 0（JS：`[] - 1` = -1）
    let r = serde_json::json!({ "e": [] });
    assert!(run_on("item.e - 1 === -1", &r).unwrap());
    // 对象 → "[object Object]" → NaN
    let r = serde_json::json!({ "o": {} });
    assert!(!run_on("item.o * 2 === 0", &r).unwrap());
    assert!(!run_on("Math.floor(item.o) === 0", &r).unwrap());
    // 引用元素数组需要完整 ToString → Unsupported
    let nested = serde_json::json!({ "a": [[1]] });
    assert_eq!(
        run_on("Math.floor(item.a) === 1", &nested)
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn unary_minus_generalizes_beyond_numeric_literals() {
    // `-'5'` = -5（ToNumeric 取负）
    assert!(truth("-'5' === -5"));
    assert!(truth("-'abc' !== -'abc'")); // NaN
    assert!(truth("-null === 0"));
    assert!(truth("-true === -1"));
    assert!(truth("-undefined !== -undefined")); // NaN
    assert!(truth("-(new Date(0)) === 0")); // Date 的 number hint
    // `--x` 是递减，契约外
    rejects("--item.a", ErrorKind::Unsupported);
}

#[test]
fn math_floor_ignores_extra_arguments() {
    // JS 忽略多余参数：Math.floor(3.7, 99) = 3
    assert!(truth("Math.floor(3.7, 99) === 3"));
    // 零参也合法：Math.floor() = NaN（undefined 参数）
    assert!(truth("Math.floor() !== Math.floor()"));
    assert!(!truth("Math.floor() === 0"));
}

// ------------------------------------------------- 第十五轮审计（0.1.10）

#[test]
fn parse_int_with_radix() {
    // JS 合法的二参形态，真实代码里很常见；radix 有真实语义（与 floor 的无语义多余参不同）
    assert!(truth("parseInt('12abc', 10) === 12"));
    assert!(truth("parseInt('ff', 16) === 255"));
    assert!(truth("parseInt('0x10', 16) === 16"));
    assert!(truth("parseInt('-0x10', 16) === -16"));
    assert!(truth("parseInt('10', 8) === 8"));
    assert!(truth("parseInt('101', 2) === 5"));
    // radix 0 / NaN / ±Infinity / undefined → 自动模式
    assert!(truth("parseInt('12abc', 0) === 12"));
    assert!(truth("parseInt('12', NaN) === 12"));
    assert!(truth("parseInt('0x1A', undefined) === 26"));
    // radix 经 ToPrimitive：字符串/单元素数组都能给 16
    assert!(truth("parseInt('ff', '16') === 255"));
    let r = serde_json::json!({ "a": ["16"] });
    assert!(run_on("parseInt('ff', item.a) === 255", &r).unwrap());
    // 越界 radix（1、负数、37）恒 NaN
    for bad in ["1", "-1", "37"] {
        let src = format!("parseInt('12', {bad}) !== parseInt('12', {bad})");
        assert!(truth(&src));
    }
    // `parseInt(255, 16)`：数字先字符串化 "255" 再按 16 进制 = 597（JS 语义）
    assert!(truth("parseInt(255, 16) === 597"));
    // 零参与尾逗号
    assert!(truth("parseInt() !== parseInt()"));
    assert!(truth("parseInt('1',) === 1"));
    // 第三个参数与 JS 一致忽略
    assert!(truth("parseInt('1', 10, 99) === 1"));
}

#[test]
fn array_is_array_zero_arg_is_false() {
    // JS：Array.isArray() = isArray(undefined) = false（此前编译期 Syntax）
    assert!(!truth("Array.isArray()"));
    assert!(!truth("Array.isArray(undefined)"));
}
