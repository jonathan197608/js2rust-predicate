//! 端到端：编译真实业务里常见的表达式形态，再对内存 JSON 求值。
//!
//! 这里刻意不引入 serde——适配器是调用方的责任，本 crate 只认 `Data` 游标。

use js2rust_predicate::{Data, ErrorKind, Kind, compile};

/// 手写的最小 JSON 值，用来验证游标协议。
#[derive(Clone, Copy, Debug)]
enum Json<'a> {
    Null,
    Bool(bool),
    Num(f64),
    Str(&'a str),
    Arr(&'a [Json<'a>]),
    Obj(&'a [(&'a str, Json<'a>)]),
}

// 注意 `'x: 'a` 的协变写法：让"短的 Program 借用"也能配"长的数据生命周期"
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

fn obj<'a>(kv: &'a [(&'a str, Json<'a>)]) -> Json<'a> {
    Json::Obj(kv)
}

#[test]
fn program_is_send_and_sync() {
    fn assert<T: Send + Sync>() {}
    assert::<js2rust_predicate::Program>();
}

#[test]
fn value_predicate() {
    let p = compile("item.state.value!==0 && item.state.value!==1").unwrap();

    let sid0 = [("value", Json::Num(0.0))];
    let st0 = obj(&sid0);
    let kv0 = [("state", st0)];
    let row0 = obj(&kv0);

    let sid1 = [("value", Json::Num(1.0))];
    let st1 = obj(&sid1);
    let kv1 = [("state", st1)];
    let row1 = obj(&kv1);

    let sid2 = [("value", Json::Num(2.0))];
    let st2 = obj(&sid2);
    let kv2 = [("state", st2)];
    let row2 = obj(&kv2);

    assert!(!p.eval(row0, None).unwrap());
    assert!(!p.eval(row1, None).unwrap());
    assert!(p.eval(row2, None).unwrap());
}

#[test]
fn optional_chain_short_circuits() {
    let p = compile("item.profile?.phone === 'acct-0001'").unwrap();

    let plain = [("code", Json::Str("A"))];
    let missing = obj(&plain);
    // profile 整个缺失：`?.` 短路成 undefined，与字符串严格不等
    assert!(!p.eval(missing, None).unwrap());

    let phone = [("phone", Json::Str("acct-0001"))];
    let profile = obj(&phone);
    let hit_kv = [("profile", profile)];
    let hit = obj(&hit_kv);
    assert!(p.eval(hit, None).unwrap());
}

#[test]
fn non_optional_chain_on_missing_base_errors() {
    let p = compile("item.profile.phone === 'acct'").unwrap();
    let plain = [("code", Json::Str("A"))];
    let missing = obj(&plain);
    let err = p.eval(missing, None).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Runtime);
}

#[test]
fn literal_array_includes() {
    let p = compile("[\"type_a\",\"type_b\"].includes(item.code)").unwrap();

    let code = [("code", Json::Str("type_b"))];
    assert!(p.eval(obj(&code), None).unwrap());

    let normal = [("code", Json::Str("ok"))];
    assert!(!p.eval(obj(&normal), None).unwrap());

    let null_code = [("code", Json::Null)];
    assert!(!p.eval(obj(&null_code), None).unwrap());
}

#[test]
fn params_chain() {
    let p = compile("params.codes.includes(item.code)").unwrap();

    let codes = [Json::Str("A"), Json::Str("B")];
    let arr = Json::Arr(&codes);
    let pkv = [("codes", arr)];
    let params = obj(&pkv);

    let row_b = [("code", Json::Str("B"))];
    assert!(p.eval(obj(&row_b), Some(params)).unwrap());

    let row_c = [("code", Json::Str("C"))];
    assert!(!p.eval(obj(&row_c), Some(params)).unwrap());

    // params 缺省即 undefined，`.codes` 会抛 TypeError
    let err = p.eval(obj(&row_b), None).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Runtime);
}

#[test]
fn optional_params() {
    let p = compile("params?.codes?.includes(item.code)").unwrap();
    let row_b = [("code", Json::Str("B"))];
    // params 缺省时整个链短路成 undefined；生产的 `eval::<bool>` 对 undefined 抛转换错误，
    // 所以这里也必须是错误（不是 false）
    let err = p.eval(obj(&row_b), None).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Runtime);
}

#[test]
fn length_and_some() {
    let p = compile("item.list?.length > 0").unwrap();

    let one = [Json::Num(1.0)];
    let l1 = [("list", Json::Arr(&one))];
    assert!(p.eval(obj(&l1), None).unwrap());

    let empty: [Json<'_>; 0] = [];
    let l0 = [("list", Json::Arr(&empty))];
    assert!(!p.eval(obj(&l0), None).unwrap());

    let null_list = [("list", Json::Null)];
    assert!(!p.eval(obj(&null_list), None).unwrap());

    let none: [(&str, Json<'_>); 0] = [];
    assert!(!p.eval(obj(&none), None).unwrap());

    let p = compile("item.arr?.some(x => x.state === 1)").unwrap();

    let st0 = [("state", Json::Num(0.0))];
    let st1 = [("state", Json::Num(1.0))];
    let el0 = obj(&st0);
    let el1 = obj(&st1);
    let items = [el0, el1];
    let arr = Json::Arr(&items);
    let kv = [("arr", arr)];
    assert!(p.eval(obj(&kv), None).unwrap());

    let only0 = [el0];
    let arr0 = Json::Arr(&only0);
    let kv0 = [("arr", arr0)];
    assert!(!p.eval(obj(&kv0), None).unwrap());

    let none: [(&str, Json<'_>); 0] = [];
    // 同上：`undefined?.some(...)` → undefined → 生产端抛转换错误
    let err = p.eval(obj(&none), None).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Runtime);
}

#[test]
fn starts_with_and_ends_with() {
    let kv = [("s", Json::Str("order-2026")), ("t", Json::Str("abc"))];
    let row = obj(&kv);

    let p = compile("item.s.startsWith('order')").unwrap();
    assert!(p.eval(row, None).unwrap());

    let p = compile("item.s.endsWith('2026')").unwrap();
    assert!(p.eval(row, None).unwrap());

    let p = compile("item.s.startsWith('2026')").unwrap();
    assert!(!p.eval(row, None).unwrap());

    // 空串：前缀/后缀都命中（与 JS 一致）
    let p = compile("item.s.startsWith('')").unwrap();
    assert!(p.eval(row, None).unwrap());
    let p = compile("item.s.endsWith('')").unwrap();
    assert!(p.eval(row, None).unwrap());

    // 参数按 ToString 收：数字 2026 视作 "2026"
    let p = compile("item.s.endsWith(2026)").unwrap();
    assert!(p.eval(row, None).unwrap());

    // 非 BMP：emoji 计两个码元，但前缀/后缀按字符边界比较，结果与 JS 相同
    let uni = [("u", Json::Str("订单😀x"))];
    let urow = obj(&uni);
    let p = compile("item.u.startsWith('订单')").unwrap();
    assert!(p.eval(urow, None).unwrap());
    let p = compile("item.u.endsWith('😀x')").unwrap();
    assert!(p.eval(urow, None).unwrap());
    let p = compile("item.u.endsWith('😀')").unwrap();
    assert!(!p.eval(urow, None).unwrap());

    // 可选链：基座缺失 → undefined，不会抛错，`!` 之后为 true
    let none: [(&str, Json<'_>); 0] = [];
    let p = compile("!(item.missing?.startsWith('a'))").unwrap();
    assert!(p.eval(obj(&none), None).unwrap());

    // 基座不是字符串：与 `.includes` 同一套判定，记 `Type`
    let nums = [("n", Json::Num(1.0))];
    let nrow = obj(&nums);
    let p = parse("item.n.startsWith('1')");
    assert_eq!(p.eval(nrow, None).unwrap_err().kind(), ErrorKind::Type);

    // 只在 `.some` 回调里使用也成立
    let elems = [
        obj(&[("name", Json::Str("apple"))]),
        obj(&[("name", Json::Str("banana"))]),
    ];
    let arr = [("list", Json::Arr(&elems))];
    let p = compile("item.list.some(x => x.name.startsWith('a'))").unwrap();
    assert!(p.eval(obj(&arr), None).unwrap());

    // 只支持一个参数：第二个参数在编译期就拒掉
    let err = compile("item.s.startsWith('a', 1)").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

fn parse(src: &str) -> js2rust_predicate::Program {
    compile(src).unwrap()
}

#[test]
fn bindings_and_undefined() {
    let p = compile("const a = item.a; a !== null && a !== undefined").unwrap();

    let num = [("a", Json::Num(5.0))];
    assert!(p.eval(obj(&num), None).unwrap());

    let null_a = [("a", Json::Null)];
    assert!(!p.eval(obj(&null_a), None).unwrap());

    // 键缺失 → undefined
    let none: [(&str, Json<'_>); 0] = [];
    assert!(!p.eval(obj(&none), None).unwrap());
}

#[test]
fn double_negation_and_parse_int() {
    let p = compile("!!item.flag").unwrap();
    let t = [("flag", Json::Bool(true))];
    assert!(p.eval(obj(&t), None).unwrap());
    let f = [("flag", Json::Bool(false))];
    assert!(!p.eval(obj(&f), None).unwrap());

    let p = compile("parseInt(params.limit) > 3").unwrap();
    let nine = [("limit", Json::Str("10"))];
    let params = obj(&nine);
    let none: [(&str, Json<'_>); 0] = [];
    assert!(p.eval(obj(&none), Some(params)).unwrap());

    let two = [("limit", Json::Str("2x"))];
    let params2 = obj(&two);
    assert!(!p.eval(obj(&none), Some(params2)).unwrap());
}

#[test]
fn is_array_and_index_of() {
    let p = compile("Array.isArray(item.list) && item.list.indexOf(item.code) > -1").unwrap();

    let codes = [Json::Str("A"), Json::Str("B")];
    let arr = Json::Arr(&codes);
    let row = [("list", arr), ("code", Json::Str("B"))];
    assert!(p.eval(obj(&row), None).unwrap());

    let bad = [
        ("list", Json::Str("not an array")),
        ("code", Json::Str("B")),
    ];
    assert!(!p.eval(obj(&bad), None).unwrap());
}

#[test]
fn loose_equal_against_null() {
    let p = compile("item.a != null").unwrap();

    let null_a = [("a", Json::Null)];
    assert!(!p.eval(obj(&null_a), None).unwrap());

    let none: [(&str, Json<'_>); 0] = [];
    assert!(!p.eval(obj(&none), None).unwrap()); // undefined != null → false

    let zero = [("a", Json::Num(0.0))];
    assert!(p.eval(obj(&zero), None).unwrap());

    let empty_s = [("a", Json::Str(""))];
    assert!(p.eval(obj(&empty_s), None).unwrap());
}

#[test]
fn strict_equal_is_type_sensitive() {
    let p = compile("item.a === 1").unwrap();
    let s = [("a", Json::Str("1"))];
    assert!(!p.eval(obj(&s), None).unwrap());
    let n = [("a", Json::Num(1.0))];
    assert!(p.eval(obj(&n), None).unwrap());
}

#[test]
fn utf16_length() {
    let p = compile("item.name.length === 2").unwrap();
    let emoji = [("name", Json::Str("😀"))];
    assert!(p.eval(obj(&emoji), None).unwrap());
    let cn = [("name", Json::Str("中文"))];
    assert!(p.eval(obj(&cn), None).unwrap());
    let abc = [("name", Json::Str("abc"))];
    assert!(!p.eval(obj(&abc), None).unwrap());
}

#[test]
fn number_compare_coerces_strings() {
    let p = compile("item.n > 3").unwrap();
    let n = [("n", Json::Num(4.0))];
    assert!(p.eval(obj(&n), None).unwrap());
    let s = [("n", Json::Str("10"))];
    assert!(p.eval(obj(&s), None).unwrap());
    let bad = [("n", Json::Str("abc"))];
    assert!(!p.eval(obj(&bad), None).unwrap());
}

#[test]
fn template_with_const_parts() {
    let p = compile("`code_1` === item.code").unwrap();
    let row = [("code", Json::Str("code_1"))];
    assert!(p.eval(obj(&row), None).unwrap());

    // 运行期片段暂不支持（M4 用 arena 补上）
    let err = compile("`code_${item.id}` === item.code").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

#[test]
fn numeric_literal_array_includes() {
    // 25 个整数元素：走 i64 比较 + 排序二分档
    let p = compile(
        "[11,13,15,17,19,21,23,25,27,29,31,33,35,37,39,41,43,45,47,49,51,53,55,57,59]\
         .includes(item.state.value)",
    )
    .unwrap();

    let hits = [("value", Json::Num(31.0))];
    let st = obj(&hits);
    let kv = [("state", st)];
    assert!(p.eval(obj(&kv), None).unwrap());

    let miss = [("value", Json::Num(32.0))];
    let st2 = obj(&miss);
    let kv2 = [("state", st2)];
    assert!(!p.eval(obj(&kv2), None).unwrap());

    // 类型敏感：字符串 "31" 不等于数字 31
    let str_hit = [("value", Json::Str("31"))];
    let st3 = obj(&str_hit);
    let kv3 = [("state", st3)];
    assert!(!p.eval(obj(&kv3), None).unwrap());
}

#[test]
fn numeric_array_negation_and_dynamic_base() {
    let p = compile("![0,1,2].includes(item.state.value)").unwrap();
    let s2 = [("value", Json::Num(2.0))];
    let st = obj(&s2);
    let kv = [("state", st)];
    assert!(!p.eval(obj(&kv), None).unwrap());

    let s9 = [("value", Json::Num(9.0))];
    let st2 = obj(&s9);
    let kv2 = [("state", st2)];
    assert!(p.eval(obj(&kv2), None).unwrap());
}

#[test]
fn large_literal_array_uses_hash_tier() {
    // ≥32 元素走哈希档；构造 40 个编码
    let mut src = String::from("[");
    for i in 0..40 {
        if i > 0 {
            src.push(',');
        }
        src.push_str(&format!("\"K{i}\""));
    }
    src.push_str("].includes(item.code)");
    let p = compile(&src).unwrap();

    let hit = [("code", Json::Str("K39"))];
    assert!(p.eval(obj(&hit), None).unwrap());
    let miss = [("code", Json::Str("K40"))];
    assert!(!p.eval(obj(&miss), None).unwrap());
}

#[test]
fn mixed_literal_array_is_rejected() {
    let err = compile("[\"a\",1].includes(item.code)").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

#[test]
fn non_bool_result_errors() {
    // 生产端 `eval::<bool>` 对非布尔完成值抛转换错误，这里必须一致
    let p = compile("item.a").unwrap();
    let num = [("a", Json::Num(5.0))];
    let err = p.eval(obj(&num), None).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Runtime);

    let yes = [("a", Json::Bool(true))];
    assert!(p.eval(obj(&yes), None).unwrap());
}

#[test]
fn params_default_is_empty_object() {
    // 生产端 params 缺省是 JSON.parse("{}")，即空对象；缺键读出来是 undefined
    let p = compile("params?.codes === undefined").unwrap();
    let row: [(&str, Json<'_>); 0] = [];
    assert!(p.eval(obj(&row), None).unwrap());
}

#[test]
fn array_includes_is_same_value_zero() {
    // `Array.prototype.includes` 用 SameValueZero：NaN 命中自身，±0 互通
    let p = compile("params.list.includes(item.v)").unwrap();
    let items = [Json::Num(f64::NAN), Json::Num(0.0)];
    let list = [("list", Json::Arr(&items))];
    let params = obj(&list);

    let nan = [("v", Json::Num(f64::NAN))];
    assert!(p.eval(obj(&nan), Some(params)).unwrap());

    let neg_zero = [("v", Json::Num(-0.0))];
    assert!(p.eval(obj(&neg_zero), Some(params)).unwrap());

    let miss = [("v", Json::Num(1.0))];
    assert!(!p.eval(obj(&miss), Some(params)).unwrap());
}

#[test]
fn huge_integer_literals_do_not_collapse() {
    // 超出 i64 精确范围的整数字面量退回浮点集合，避免 `as i64` 饱和后互相命中
    let p = compile("[10000000000000000000].includes(item.n)").unwrap();
    let hit = [("n", Json::Num(1e19))];
    assert!(p.eval(obj(&hit), None).unwrap());
    let miss = [("n", Json::Num(2e19))];
    assert!(!p.eval(obj(&miss), None).unwrap());
}

#[test]
fn number_stringification_matches_js() {
    // 数字转字符串只在字符串方法参数/模板折叠里出现，规则与 `String(n)` 对齐
    let p = compile("item.s.includes(1e21)").unwrap();
    let s = [("s", Json::Str("x1e+21y"))];
    assert!(p.eval(obj(&s), None).unwrap());

    let p2 = compile("item.s.includes(1e-7)").unwrap();
    let s2 = [("s", Json::Str("x1e-7y"))];
    assert!(p2.eval(obj(&s2), None).unwrap());

    let p3 = compile("item.s.includes(0.000001)").unwrap();
    let s3 = [("s", Json::Str("x0.000001y"))];
    assert!(p3.eval(obj(&s3), None).unwrap());
}

// ---- 第二轮审计的回归用例 ----

#[test]
fn some_param_shadows_outer_binding() {
    // 回调参数必须遮蔽外层同名绑定。旧实现正向查找到外层槽位，这里会静默算错。
    let p = compile("const x = item.a; item.list.some(x => x === 1)").unwrap();
    let list = [Json::Num(1.0), Json::Num(2.0)];
    let kv = [("a", Json::Num(0.0)), ("list", Json::Arr(&list))];
    assert!(p.eval(obj(&kv), None).unwrap());
}

#[test]
fn some_param_is_scoped_to_callback() {
    // 回调参数出作用域后不可见：JS 是 ReferenceError，这里在编译期拒绝
    let e = compile("item.list.some(x => x === 1) && x === 1").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
}

#[test]
fn duplicate_declaration_rules() {
    // `const`/`let` 重复声明在 JS 里是语法错误
    let e = compile("const a = 1; const a = 2; a === 2").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Syntax);
    // `var` 允许重复，后者遮蔽前者
    let p = compile("var a = 1; var a = 2; a === 2").unwrap();
    let none: [(&'static str, Json<'static>); 0] = [];
    assert!(p.eval(obj(&none), None).unwrap());
}

#[test]
fn length_on_non_container_is_undefined() {
    let empty: [(&'static str, Json<'static>); 0] = [];
    let p = compile("item.o.length > 0").unwrap();
    assert!(!p.eval(obj(&[("o", obj(&empty))]), None).unwrap());

    // JS 里数字/布尔上的 `.length` 同样是 undefined，不是抛错
    let p2 = compile("item.n.length === 0").unwrap();
    assert!(!p2.eval(obj(&[("n", Json::Num(7.0))]), None).unwrap());
}

#[test]
fn empty_array_includes_is_false() {
    let p = compile("[].includes(item.a)").unwrap();
    assert!(!p.eval(obj(&[("a", Json::Num(1.0))]), None).unwrap());
}

#[test]
fn string_order_is_utf16_not_codepoint() {
    // "😀"(U+1F600) 在 UTF-16 里首码元 0xD83D，小于 U+FFFD；按码点序结论相反
    let p = compile("item.s < '\u{FFFD}'").unwrap();
    assert!(p.eval(obj(&[("s", Json::Str("\u{1F600}"))]), None).unwrap());

    // ASCII 快路径与字节序一致
    let p2 = compile("item.s < 'b'").unwrap();
    assert!(p2.eval(obj(&[("s", Json::Str("abc"))]), None).unwrap());
}

#[test]
fn float_set_includes_treats_negative_zero_as_zero() {
    // 集合非全整数时走 NumSorted（total_cmp 排序），`±0` 必须互通
    let p = compile("[1.5, -0].includes(item.z)").unwrap();
    assert!(p.eval(obj(&[("z", Json::Num(0.0))]), None).unwrap());
}

#[test]
fn parse_int_edges() {
    let p = compile("parseInt(item.s) === 16").unwrap();
    assert!(p.eval(obj(&[("s", Json::Str("0x10"))]), None).unwrap());

    // parseInt(Infinity) 在 JS 里先字符串化成 "Infinity"，得到 NaN
    let q = compile("parseInt(item.inf) === parseInt(item.inf)").unwrap();
    assert!(
        !q.eval(obj(&[("inf", Json::Num(f64::INFINITY))]), None)
            .unwrap()
    );
}

#[test]
fn to_number_matches_js_for_radix_and_infinity() {
    let p = compile("item.hex == 16").unwrap();
    assert!(p.eval(obj(&[("hex", Json::Str("0x10"))]), None).unwrap());

    let q = compile("item.inf > 1e308").unwrap();
    assert!(
        q.eval(obj(&[("inf", Json::Str("Infinity"))]), None)
            .unwrap()
    );

    // JS 不认小写 "inf" / "infinity"
    let r = compile("item.bad == 0").unwrap();
    assert!(!r.eval(obj(&[("bad", Json::Str("inf"))]), None).unwrap());
}

#[test]
fn array_string_key_is_index() {
    let list = [Json::Num(1.0), Json::Num(2.0)];
    let p = compile("item.list['0'] === 1").unwrap();
    assert!(p.eval(obj(&[("list", Json::Arr(&list))]), None).unwrap());

    let q = compile("item.list['length'] === 2").unwrap();
    assert!(q.eval(obj(&[("list", Json::Arr(&list))]), None).unwrap());

    // 非规范数字键（"01"）在数组上是普通属性，取到 undefined
    let r = compile("item.list['01'] !== 1").unwrap();
    assert!(r.eval(obj(&[("list", Json::Arr(&list))]), None).unwrap());
}

#[test]
fn optional_index_short_circuits() {
    let list = [Json::Num(1.0)];
    let p = compile("item.list?.[0] === 1").unwrap();
    assert!(p.eval(obj(&[("list", Json::Arr(&list))]), None).unwrap());

    // 缺失基座：`undefined?.[0]` 是 undefined
    let q = compile("item.miss?.[0] === undefined").unwrap();
    assert!(q.eval(obj(&[]), None).unwrap());
}

#[test]
fn parse_int_on_numbers_follows_js_stringification() {
    // Node: parseInt(1e21) === 1, parseInt(1e-7) === 1, parseInt(1.9) === 1
    for (src, want) in [
        ("parseInt(1e21) === 1", true),
        ("parseInt(1e-7) === 1", true),
        ("parseInt(1.9) === 1", true),
        ("parseInt(1e21) === 1e21", false),
    ] {
        let p = compile(src).unwrap();
        assert_eq!(p.eval(obj(&[]), None).unwrap(), want, "{src}");
    }
}

#[test]
fn surrogate_middle_index_is_explicitly_unsupported() {
    // JS: "😀"[0] 是孤立高代理 \ud83d，[1] 是孤立低代理 \ude00；
    // Rust str 都表达不了，必须显式 Unsupported（不能把 [0] 误当完整字符）。
    for src in ["item[0] === '😀'", "item[1] === undefined"] {
        let p = compile(src).unwrap();
        assert_eq!(
            p.eval(Json::Str("😀"), None).err().map(|e| e.kind()),
            Some(ErrorKind::Unsupported),
            "{src}"
        );
    }

    let r = compile("item[2] === undefined").unwrap();
    assert!(r.eval(Json::Str("😀"), None).unwrap());
}

#[test]
fn optional_chain_short_circuits_the_whole_tail() {
    // `?.` 一旦触发，后续 .length / [i] / 方法调用全部短路成 undefined，
    // 不能按"空基座解引用"报错（与 JS 一致）。
    for src in [
        "item?.a['x'] === undefined",
        "item?.a.length === undefined",
        "item?.a.includes('x') === undefined",
        "item?.a.indexOf('x') === undefined",
        "item?.list.some(x => x === 1) === undefined",
    ] {
        let p = compile(src).unwrap();
        assert!(p.eval(Json::Null, None).unwrap(), "{src}");
    }

    // 中间某段可选：a 为 null 时 b 及其后的调用一起短路
    let null_a = obj(&[("a", Json::Null)]);
    let q = compile("item.a?.b.includes('x') === undefined").unwrap();
    assert!(q.eval(null_a, None).unwrap());

    // 基座非空但键缺失时仍按 JS 抛错（`.includes` 在 undefined 上是 TypeError）
    let missing = obj(&[]);
    let r = compile("item.a?.b.includes('x')").unwrap();
    assert_eq!(
        r.eval(missing, None).unwrap_err().kind(),
        ErrorKind::Runtime
    );

    // 短路哨兵不能跨表达式泄漏：绑定后是普通 undefined，`x.length` 在 JS 抛 TypeError
    let s = compile("const x = item?.a; x === undefined").unwrap();
    assert!(s.eval(Json::Null, None).unwrap());
    let t = compile("const x = item?.a; x.length === undefined").unwrap();
    assert_eq!(
        t.eval(Json::Null, None).unwrap_err().kind(),
        ErrorKind::Runtime
    );

    // 括号也打断可选链：`item?.a.length` 短路，但 `(item?.a).length` 抛 TypeError
    let u = compile("(item?.a).length === undefined").unwrap();
    assert_eq!(
        u.eval(Json::Null, None).unwrap_err().kind(),
        ErrorKind::Runtime
    );
    let v = compile("(item?.a) === undefined").unwrap();
    assert!(v.eval(Json::Null, None).unwrap());
}

#[test]
fn some_callback_param_shadows_roots_and_builtins() {
    let kv1 = [("id", Json::Num(1.0))];
    let kv2 = [("id", Json::Num(2.0))];
    let e1 = obj(&kv1);
    let e2 = obj(&kv2);
    let list = [e1, e2];
    let kv_row = [("list", Json::Arr(&list)), ("id", Json::Num(99.0))];
    let row = obj(&kv_row);
    // JS: `some(item => item.id === 2)` 的 `item` 是元素，遮蔽行数据
    let p = compile("item.list.some(item => item.id === 2)").unwrap();
    assert!(p.eval(row, None).unwrap());

    let nums = [Json::Num(1.0), Json::Num(2.0)];
    let kv_row2 = [("list", Json::Arr(&nums))];
    let row2 = obj(&kv_row2);
    let q = compile("item.list.some(parseInt => parseInt === 2)").unwrap();
    assert!(q.eval(row2, None).unwrap());

    // 保留字/字面量 cannot be a param name（Node 报 SyntaxError）
    assert_eq!(
        compile("item.list.some(null => null === 2)")
            .unwrap_err()
            .kind(),
        ErrorKind::Syntax
    );
    assert_eq!(
        compile("item.list.some(do => do === 2)")
            .unwrap_err()
            .kind(),
        ErrorKind::Syntax
    );
    // `undefined` 不是保留字（只是全局属性），可以作为形参名
    let u = compile("item.list.some(undefined => undefined === 2)").unwrap();
    assert!(u.eval(row2, None).unwrap());
}

#[test]
fn object_own_length_and_to_property_key() {
    // 对象自有 `length` 字段优先于"对象没有 length"的兜底
    let p = compile("item.length === 3").unwrap();
    assert!(p.eval(obj(&[("length", Json::Num(3.0))]), None).unwrap());

    // 数字下标先按 String(n) 转键；字符串下标按规范数字串取 UTF-16 码元
    let map = [("0", Json::Str("zero"))];
    let q = compile("item.map[0] === 'zero'").unwrap();
    assert!(q.eval(obj(&[("map", obj(&map))]), None).unwrap());
    let r = compile("'abc'['1'] === 'b'").unwrap();
    assert!(r.eval(Json::Null, None).unwrap());
}

#[test]
fn template_interpolation_ignores_comment_braces() {
    // 注释内的 `}` 不是插值终结符
    let p = compile("`${ /* } */ 3}` === '3'").unwrap();
    assert!(p.eval(Json::Null, None).unwrap());
    let q = compile("`${ // } \n 3}` === '3'").unwrap();
    assert!(q.eval(Json::Null, None).unwrap());
}

#[test]
fn float_includes_treats_signed_zero_as_same_value() {
    // JS `[-0.5, 0].includes(-0)` 为 true（SameValueZero）
    let p = compile("[-0.5, 0].includes(item.x)").unwrap();
    let neg = [("x", Json::Num(-0.0))];
    assert!(p.eval(obj(&neg), None).unwrap());
    let q = compile("[-0.5, -0].includes(item.x)").unwrap();
    let pos = [("x", Json::Num(0.0))];
    assert!(q.eval(obj(&pos), None).unwrap());
}

#[test]
fn js_whitespace_excludes_nel() {
    // U+0085(NEL) 不是 JS WhiteSpace；U+00A0(NBSP) 是
    let q = compile("item == 1").unwrap();
    assert!(!q.eval(Json::Str("\u{85}1\u{85}"), None).unwrap());
    assert!(q.eval(Json::Str("\u{a0}1\u{a0}"), None).unwrap());
    let r = compile("parseInt(item) === 1").unwrap();
    assert!(!r.eval(Json::Str("\u{85}1"), None).unwrap());
    assert!(r.eval(Json::Str("\u{a0}1"), None).unwrap());
}

#[test]
fn short_circuit_skips_unsupported_rhs_at_compile_time() {
    // JS 短路后右值不求值；右值含契约外语法不应拖累整条表达式
    let p = compile("false && [1,2][0]").unwrap();
    assert!(!p.eval(Json::Null, None).unwrap());
    let q = compile("true || [1,2][0]").unwrap();
    assert!(q.eval(Json::Null, None).unwrap());
}

#[test]
fn template_constant_folding_strips_parentheses() {
    // `${(1)}` 与 `${1}` 在 JS 等价，括号不改变常量性
    let p = compile("`${(1)}` === '1'").unwrap();
    assert!(p.eval(Json::Null, None).unwrap());
    let q = compile("`${((1))}` === '1'").unwrap();
    assert!(q.eval(Json::Null, None).unwrap());
}

#[test]
fn to_primitive_comparisons_are_explicitly_unsupported() {
    // JS `[] <= 'hello'` 为 true（[] → ""），crate 不能静默按 false 处理
    let items = [Json::Num(1.0), Json::Num(2.0)];
    let kv = [("arr", Json::Arr(&items))];
    let p = compile("item.arr <= 'hello'").unwrap();
    assert_eq!(
        p.eval(obj(&kv), None).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    // `[] == false` 在 JS 为 true，同样不能静默为 false
    let empty: [Json; 0] = [];
    let kv_empty = [("arr", Json::Arr(&empty))];
    let q = compile("item.arr == false").unwrap();
    assert_eq!(
        q.eval(obj(&kv_empty), None).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    // 严格比较不受影响：引用身份恒 false 仍是既有契约
    let r = compile("item.arr === 'x'").unwrap();
    assert!(!r.eval(obj(&kv), None).unwrap());
}

// ---- `??`（空值合并）----
//
// 与 `||` 的关键差异：`0`/`''`/`false` 都不是 nullish，`??` 不取右值。
// 这些用例把差异钉住，避免有人日后图省事把它改写成 `||`。

#[test]
fn nullish_keeps_falsy_left_value() {
    // 换成 `||` 会得到 false：这正是 `??` 不能被 `||` 顶替的原因
    let p = compile("(item.v ?? 'fallback') !== 'fallback'").unwrap();

    let zeros = [("v", Json::Num(0.0))];
    assert!(p.eval(obj(&zeros), None).unwrap());
    let empty = [("v", Json::Str(""))];
    assert!(p.eval(obj(&empty), None).unwrap());
    let no = [("v", Json::Bool(false))];
    assert!(p.eval(obj(&no), None).unwrap());
    // 缺失才取右值
    let plain = [("code", Json::Str("A"))];
    assert!(!p.eval(obj(&plain), None).unwrap());
    let nulls = [("v", Json::Null)];
    assert!(!p.eval(obj(&nulls), None).unwrap());
}

#[test]
fn nullish_takes_right_on_null_or_undefined() {
    let p = compile("(item.missing ?? 'fallback') === 'fallback'").unwrap();
    let plain = [("code", Json::Str("A"))];
    assert!(p.eval(obj(&plain), None).unwrap());
    let nulls = [("missing", Json::Null)];
    assert!(p.eval(obj(&nulls), None).unwrap());
    let hit = [("missing", Json::Str("x"))];
    assert!(!p.eval(obj(&hit), None).unwrap());

    let q = compile("item.missing ?? true").unwrap();
    assert!(q.eval(obj(&plain), None).unwrap());
    assert!(q.eval(obj(&nulls), None).unwrap());
    let f = [("missing", Json::Bool(false))];
    assert!(!q.eval(obj(&f), None).unwrap());
}

#[test]
fn nullish_on_optional_chain() {
    // 可选链短路成 undefined，`??` 视为 nullish → 取右值
    let p = compile("(item.import?.link_phone ?? '') === ''").unwrap();
    let plain = [("code", Json::Str("A"))];
    assert!(p.eval(obj(&plain), None).unwrap());

    let phone = [("link_phone", Json::Str("138"))];
    let import = obj(&phone);
    let kv = [("import", import)];
    assert!(!p.eval(obj(&kv), None).unwrap());
}

#[test]
fn nullish_chains_left_associative() {
    let p = compile("(item.a ?? item.b ?? 'x') === 'x'").unwrap();
    let plain = [("code", Json::Str("A"))];
    assert!(p.eval(obj(&plain), None).unwrap());

    let b = [("b", Json::Str("y"))];
    assert!(!p.eval(obj(&b), None).unwrap());

    let a = [("a", Json::Null), ("b", Json::Str("y"))];
    assert!(!p.eval(obj(&a), None).unwrap());

    let both = [("a", Json::Str("z")), ("b", Json::Str("y"))];
    assert!(!p.eval(obj(&both), None).unwrap());
}

#[test]
fn nullish_works_with_includes_and_params() {
    let p = compile("(item.import?.link_phone ?? '').includes(params.phone)").unwrap();
    let phone = [("phone", Json::Str("138"))];
    let params = obj(&phone);

    // import 缺失 → '' 不含 '138'
    let plain = [("code", Json::Str("A"))];
    assert!(!p.eval(obj(&plain), Some(params)).unwrap());

    let hit_kv = [("link_phone", Json::Str("13800000000"))];
    let import = obj(&hit_kv);
    let kv = [("import", import)];
    assert!(p.eval(obj(&kv), Some(params)).unwrap());
}

#[test]
fn nullish_coalesces_to_bool_result() {
    let p = compile("item.flag ?? false").unwrap();
    let plain = [("code", Json::Str("A"))];
    assert!(!p.eval(obj(&plain), None).unwrap());
    let t = [("flag", Json::Bool(true))];
    assert!(p.eval(obj(&t), None).unwrap());
    let f = [("flag", Json::Bool(false))];
    assert!(!p.eval(obj(&f), None).unwrap());
}

/// 故意在越界下标上 panic 的适配器：用来证明 crate 不会把饱和的
/// `usize::MAX` 传给外部 `Data::at`（外部用 `vec[i]` 实现时会炸）。
#[derive(Clone, Copy)]
struct StrictIndex<'a> {
    items: &'a [Json<'a>],
}

impl<'a> Data<'a> for StrictIndex<'a> {
    fn kind(&self) -> Kind {
        Kind::Array
    }
    fn get(&self, _: &str) -> Option<Self> {
        None
    }
    fn at(&self, index: usize) -> Option<Self> {
        assert!(index < self.items.len(), "越界下标 {index} 泄漏到适配器");
        self.items.get(index).map(|_| *self)
    }
    fn len(&self) -> usize {
        self.items.len()
    }
    fn as_str(&self) -> Option<&'a str> {
        None
    }
    fn as_f64(&self) -> Option<f64> {
        self.items.first().and_then(Json::as_f64)
    }
    fn as_bool(&self) -> Option<bool> {
        None
    }
}

#[test]
fn huge_array_index_never_reaches_adapter() {
    let items = [Json::Num(1.0)];
    let row = StrictIndex { items: &items };
    // 1e300 as usize 饱和成 usize::MAX；裁剪后应直接得到 undefined。
    for src in [
        "item[1e300] === undefined",
        "item[1e308] === undefined",
        "item[-1e300] === undefined",
        "item[9007199254740993] === undefined",
        "item[1] === undefined",
    ] {
        let p = compile(src).unwrap();
        assert!(p.eval(row, None).unwrap(), "{src}");
    }
    // 合法下标 0 仍要照常交给适配器，不能被裁剪误伤
    let p = compile("item[0] !== undefined").unwrap();
    assert!(p.eval(row, None).unwrap());
}

#[test]
fn huge_string_array_index_never_reaches_adapter() {
    let items = [Json::Num(1.0)];
    let row = StrictIndex { items: &items };
    for src in [
        "item[\"18446744073709551615\"] === undefined",
        "item[\"999999999999999999999999999999\"] === undefined",
        "item[\"1\"] === undefined",
        "item[\"01\"] === undefined",
    ] {
        let p = compile(src).unwrap();
        assert!(p.eval(row, None).unwrap(), "{src}");
    }
    let p = compile("item[\"0\"] !== undefined").unwrap();
    assert!(p.eval(row, None).unwrap());
}

#[test]
fn non_bmp_start_code_unit_is_not_the_whole_char() {
    // JS 按 UTF-16 码元取下标："a😀b"[1] 是孤立高代理 \ud83d，
    // 不是完整 emoji；Rust str 表达不了单独代理，必须显式契约外拒绝。
    let row = obj(&[("s", Json::Str("a😀b"))]);
    for src in [
        "item.s[1] === '😀'",
        "item.s[2] === '😀'",
        "item['s'][1] === '😀'",
    ] {
        let p = compile(src).unwrap();
        assert_eq!(
            p.eval(row, None).err().map(|e| e.kind()),
            Some(ErrorKind::Unsupported),
            "{src}"
        );
    }
    // BMP 与越界行为不变
    let p = compile("item.s[0] === 'a'").unwrap();
    assert!(p.eval(row, None).unwrap());
    let p = compile("item.s[3] === 'b'").unwrap();
    assert!(p.eval(row, None).unwrap());
    let p = compile("item.s[4] === undefined").unwrap();
    assert!(p.eval(row, None).unwrap());
}

#[test]
fn reference_identity_comparisons_are_unsupported_not_silent_false() {
    let arr = [Json::Num(1.0)];
    let nested = [("o", Json::Arr(&arr)), ("arr", Json::Arr(&arr))];
    let row = Json::Obj(&nested);
    // JS 里 `item.o === item.o` 为 true（同一引用）；游标没有身份信息，
    // 必须显式拒绝，不能静默当成 false 参与逻辑运算。
    for src in [
        "item.o === item.o",
        "item.o !== item.o",
        "item.o === item.arr",
        "item.arr.includes(item.o)",
        "item.arr.indexOf(item.o) === 0",
    ] {
        let p = compile(src).unwrap();
        assert_eq!(
            p.eval(row, None).err().map(|e| e.kind()),
            Some(ErrorKind::Unsupported),
            "{src}"
        );
    }
    // 一边是引用、一边是原始值时类型必不同，恒 false，无需拒绝
    let p = compile("item.o === 1").unwrap();
    assert!(!p.eval(row, None).unwrap());
    let p = compile("item.o === null").unwrap();
    assert!(!p.eval(row, None).unwrap());
    // 原始值之间仍按值比较
    let p = compile("item.arr[0] === 1").unwrap();
    assert!(p.eval(row, None).unwrap());
}
