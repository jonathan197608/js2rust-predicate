//! Evaluation: a single walk over the node tree, no allocation, no vtable.
//!
//! Constraint: every string is borrowed from the data or from the compilation output (`'a`
//! covers both); the only potential allocation is formatting when a `Num` takes part in a
//! string method (a shape the current code never produces).

use std::borrow::Cow;
use std::marker::PhantomData;

use crate::ast::Method;
use crate::compile::{ArithOp, ConstVal, Node, PathBase, PathSeg, Program, RelOp, format_num};
use crate::date;
use crate::error::{Error, ErrorKind};
use crate::semantics;
use crate::set::Probe;
use crate::value::{Data, Kind, Val};

/// Kept in sync with the parser's slot limit.
const MAX_SLOTS: usize = 16;

struct Cx<'a, D: Data<'a>> {
    row: D,
    params: Option<D>,
    _l: PhantomData<&'a ()>,
}

impl Program {
    /// Evaluates one row of data.
    ///
    /// `row` is `item` and `params` is `params` (`undefined` when not passed). Both must have
    /// the same type — an enum adapter covering both data sources is enough.
    ///
    /// Whether an `Err` fails closed is the caller's decision.
    pub fn eval<'a, D: Data<'a>>(&'a self, row: D, params: Option<D>) -> Result<bool, Error> {
        // 编译期已知槽位数；固定数组必须容得下，否则是解析器/编译器漂移
        debug_assert!(usize::from(self.slots) <= MAX_SLOTS, "槽位数超出上限");
        let mut slots: [Option<Val<'a, D>>; MAX_SLOTS] = [None; MAX_SLOTS];
        let cx = Cx {
            row,
            params,
            _l: PhantomData,
        };
        for step in self.steps.iter() {
            exec(step, &cx, &mut slots)?;
        }
        let out = norm(eval_node(&self.result, &cx, &mut slots)?);
        // 与生产端对齐：rquickjs 把完成值按 `bool` 严格转换，非布尔值是**错误**而非
        // truthiness（`undefined?.includes(x)`、裸 `parseInt(...)` 都属此类）。
        match out {
            Val::Bool(b) => Ok(b),
            other => Err(runtime(&format!(
                "filter 表达式结果不是布尔（完成值 {:?}，生产端会抛转换错误）",
                other
            ))),
        }
    }
}

fn runtime(msg: &str) -> Error {
    Error::new(ErrorKind::Runtime, msg.to_string())
}

/// Executes one statement.
///
/// Bindings, assignments and conditions share this entry point: an `if` condition uses JS
/// truthiness and **only the matching branch runs** — no fallible evaluation on the branch
/// that is not taken (such as reading a property of `undefined`) may happen at all, which is
/// what separates a JS `if` from "evaluate both sides, then choose".
fn exec<'a, D: Data<'a>>(
    step: &'a Node,
    cx: &Cx<'a, D>,
    slots: &mut [Option<Val<'a, D>>; MAX_SLOTS],
) -> Result<(), Error> {
    match step {
        Node::Set { slot, value } => {
            // 短路哨兵只在**同一条链**内透传；一旦绑定到变量就成了普通
            // undefined，后续 `x.length` 在 JS 里是 TypeError 而不是短路。
            let v = norm(eval_node(value, cx, slots)?);
            slot_set(slots, *slot, v)
        }
        Node::If {
            cond,
            then,
            otherwise,
        } => {
            let c = norm(eval_node(cond, cx, slots)?);
            let branch = if truthy(&c) { then } else { otherwise };
            for stmt in branch.iter() {
                exec(stmt, cx, slots)?;
            }
            Ok(())
        }
        _ => Err(runtime("非语句节点")),
    }
}

/// JS `ToBoolean`, used only for `if` conditions.
///
/// Note that `Date` is an object and always truthy (Invalid Date included); `NaN`, `0`,
/// `""`, `null` and `undefined` are falsy; arrays and objects (empty ones included) are
/// truthy.
fn truthy<'a, D: Data<'a>>(v: &Val<'a, D>) -> bool {
    match v {
        Val::Undefined | Val::Null | Val::ShortCircuit => false,
        Val::Bool(b) => *b,
        Val::Num(n) => *n != 0.0 && !n.is_nan(),
        Val::Str(s) => !s.is_empty(),
        Val::Arr(_) | Val::Obj(_) | Val::Date(_) | Val::EmptyObj => true,
    }
}

/// A type mismatch (a shape where JS would yield `undefined` or throw a TypeError; here it
/// is an explicit error).
fn type_err(msg: &str) -> Error {
    Error::new(ErrorKind::Type, msg.to_string())
}

/// Whether a comparison needs JS `ToPrimitive` first (arrays and objects). Strict comparison
/// does not come here: `===` being always false for reference identity is an existing part of
/// the contract, unrelated to `ToPrimitive`.
fn needs_to_primitive<'a, D: Data<'a>>(v: &Val<'a, D>) -> bool {
    matches!(v, Val::Arr(_) | Val::Obj(_) | Val::EmptyObj)
}

/// `ToPrimitive` in the numeric domain (`-`/`*`/`/` and the argument conversion of
/// `Math.floor`).
///
/// Arrays follow `Array#toString` (joining primitive elements, reusing the same path as
/// `parseInt`/`new Date`): `[]` → `""` → 0, `[1]` → 1, `[1,2]` → `"1,2"` → NaN; reference
/// elements would need a full `ToString` → `Unsupported`. An object is `"[object Object]"`,
/// never a number → NaN (data-side field values cannot carry a custom `valueOf`, so they are
/// treated as plain JS objects). Everything else goes through [`semantics::to_number`] (for a
/// Date that is its time value).
fn to_primitive_number<'a, D: Data<'a>>(v: &Val<'a, D>) -> Result<f64, Error> {
    match v {
        Val::Arr(d) => Ok(semantics::str_to_number(&array_to_js_string(*d)?)),
        Val::Obj(_) | Val::EmptyObj => Ok(f64::NAN),
        other => semantics::to_number(other)
            .ok_or_else(|| type_err("数值转换需要 ToNumber（该类型契约外）")),
    }
}

/// Whether the value is a JS reference type. `Data` is an allocation-free cursor with no
/// object identity, so `===` / `.includes` / `.indexOf` between two references cannot be
/// decided (the same reference is true in JS, different ones are false). Callers must report
/// `Unsupported` explicitly instead of silently treating it as false.
fn needs_identity<'a, D: Data<'a>>(v: &Val<'a, D>) -> bool {
    matches!(v, Val::Arr(_) | Val::Obj(_) | Val::EmptyObj)
}

/// Normalizes the optional-chain short-circuit sentinel to `undefined`: call it only where a
/// value is **consumed** (comparisons, truthiness tests, method arguments, the final
/// result); between chain nodes the sentinel must pass through untouched.
fn norm<'a, D: Data<'a>>(v: Val<'a, D>) -> Val<'a, D> {
    match v {
        Val::ShortCircuit => Val::Undefined,
        other => other,
    }
}

/// Names of methods and properties on the standard prototypes.
///
/// The data model keeps own fields only; in JS, however, `"abc".includes` / `[].map` /
/// `({}).toString` yield functions. A cursor has no function values, and silently returning
/// `undefined` would silently change the predicate result whenever `()` is forgotten. Common
/// prototype members are listed here and answer `Unsupported` explicitly when accessed;
/// unknown fields still behave like a missing JS property and return `undefined`.
const OBJECT_PROTO: &[&str] = &[
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

const ARRAY_PROTO: &[&str] = &[
    "at",
    "concat",
    "constructor",
    "copyWithin",
    "entries",
    "every",
    "fill",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "forEach",
    "includes",
    "indexOf",
    "join",
    "keys",
    "lastIndexOf",
    "map",
    "pop",
    "push",
    "reduce",
    "reduceRight",
    "reverse",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "toLocaleString",
    "toString",
    "unshift",
    "values",
];

const STRING_PROTO: &[&str] = &[
    "anchor",
    "at",
    "big",
    "blink",
    "bold",
    "charAt",
    "charCodeAt",
    "codePointAt",
    "concat",
    "constructor",
    "endsWith",
    "fixed",
    "fontcolor",
    "fontsize",
    "includes",
    "indexOf",
    "isWellFormed",
    "italics",
    "lastIndexOf",
    "link",
    "localeCompare",
    "match",
    "matchAll",
    "normalize",
    "padEnd",
    "padStart",
    "repeat",
    "replace",
    "replaceAll",
    "search",
    "slice",
    "small",
    "split",
    "startsWith",
    "strike",
    "sub",
    "substr",
    "substring",
    "sup",
    "toLocaleLowerCase",
    "toLocaleUpperCase",
    "toLowerCase",
    "toString",
    "toUpperCase",
    "toWellFormed",
    "trim",
    "trimEnd",
    "trimStart",
    "valueOf",
];

const NUMBER_PROTO: &[&str] = &[
    "constructor",
    "toExponential",
    "toFixed",
    "toLocaleString",
    "toPrecision",
    "toString",
    "valueOf",
];

const BOOLEAN_PROTO: &[&str] = &["constructor", "toString", "valueOf"];

const DATE_PROTO: &[&str] = &[
    "constructor",
    "getDate",
    "getDay",
    "getFullYear",
    "getHours",
    "getMilliseconds",
    "getMinutes",
    "getMonth",
    "getSeconds",
    "getTime",
    "getTimezoneOffset",
    "getUTCDate",
    "getUTCDay",
    "getUTCFullYear",
    "getUTCHours",
    "getUTCMilliseconds",
    "getUTCMinutes",
    "getUTCMonth",
    "getUTCSeconds",
    "getYear",
    "setDate",
    "setFullYear",
    "setHours",
    "setMilliseconds",
    "setMinutes",
    "setMonth",
    "setSeconds",
    "setTime",
    "setUTCDate",
    "setUTCFullYear",
    "setUTCHours",
    "setUTCMilliseconds",
    "setUTCMinutes",
    "setUTCMonth",
    "setUTCSeconds",
    "setYear",
    "toDateString",
    "toISOString",
    "toJSON",
    "toLocaleDateString",
    "toLocaleString",
    "toLocaleTimeString",
    "toString",
    "toTimeString",
    "toUTCString",
    "valueOf",
];

fn is_prototype_member<'a, D: Data<'a>>(v: &Val<'a, D>, name: &str) -> bool {
    match v {
        Val::Str(_) => STRING_PROTO.contains(&name),
        Val::Num(_) => NUMBER_PROTO.contains(&name),
        Val::Bool(_) => BOOLEAN_PROTO.contains(&name),
        Val::Arr(_) => ARRAY_PROTO.contains(&name),
        Val::Obj(_) | Val::EmptyObj => OBJECT_PROTO.contains(&name),
        Val::Date(_) => DATE_PROTO.contains(&name),
        Val::Undefined | Val::Null | Val::ShortCircuit => false,
    }
}

fn prototype_error(name: &str) -> Error {
    Error::new(
        ErrorKind::Unsupported,
        format!("属性 `{name}` 是内置原型方法/属性，本 crate 没有函数值，契约外"),
    )
}

/// Reads a slot: out of range or uninitialized both return an error, never an index panic.
fn slot_ref<'a, D: Data<'a>>(slots: &[Option<Val<'a, D>>], i: u16) -> Result<Val<'a, D>, Error> {
    slots
        .get(usize::from(i))
        .copied()
        .flatten()
        .ok_or_else(|| runtime("槽位越界或未初始化"))
}

/// Writes a slot.
fn slot_set<'a, D: Data<'a>>(
    slots: &mut [Option<Val<'a, D>>],
    i: u16,
    v: Val<'a, D>,
) -> Result<(), Error> {
    match slots.get_mut(usize::from(i)) {
        Some(slot) => {
            *slot = Some(v);
            Ok(())
        }
        None => Err(runtime("槽位越界")),
    }
}

fn val_of<'a, D: Data<'a>>(d: D) -> Val<'a, D> {
    match d.kind() {
        Kind::Null => Val::Null,
        Kind::Bool => Val::Bool(d.as_bool().unwrap_or(false)),
        Kind::Number => Val::Num(d.as_f64().unwrap_or(f64::NAN)),
        Kind::String => Val::Str(d.as_str().unwrap_or("")),
        Kind::Array => Val::Arr(d),
        Kind::Object => Val::Obj(d),
    }
}

fn const_to_val<'a, D: Data<'a>>(c: &'a ConstVal) -> Val<'a, D> {
    match c {
        ConstVal::Undefined => Val::Undefined,
        ConstVal::Null => Val::Null,
        ConstVal::Bool(b) => Val::Bool(*b),
        ConstVal::Num(n) => Val::Num(*n),
        ConstVal::Str(s) => Val::Str(s),
    }
}

/// JS stringification, used only by string methods and constant-array comparisons.
fn to_js_string<'a, D: Data<'a>>(v: &Val<'a, D>) -> Option<Cow<'a, str>> {
    match v {
        Val::Str(s) => Some(Cow::Borrowed(*s)),
        Val::Num(n) => Some(Cow::Owned(format_num(*n))),
        Val::Bool(b) => Some(Cow::Borrowed(if *b { "true" } else { "false" })),
        Val::Null => Some(Cow::Borrowed("null")),
        Val::Undefined | Val::ShortCircuit => Some(Cow::Borrowed("undefined")),
        // Date 的默认 ToPrimitive 是 Date.prototype.toString（含时区/本地化），
        // 不能降成毫秒数字；字符串方法/模板遇到 Date 一律 fail-closed。
        Val::Date(_) => None,
        Val::Arr(_) | Val::Obj(_) => None,
        Val::EmptyObj => None,
    }
}

/// A flat approximation of JS `Array.prototype.toString`: comma-join the primitive elements.
///
/// `parseInt` stringifies its argument first, and `[1]` is `"1"` in JS. As soon as an array
/// holds reference elements (nested arrays/objects) a full `ToString` would need recursion and
/// object identity, which is out of contract; that case reports `Unsupported` explicitly
/// instead of silently falling back to NaN.
fn array_to_js_string<'a, D: Data<'a>>(d: D) -> Result<String, Error> {
    let mut out = String::new();
    for i in 0..d.len() {
        if i > 0 {
            out.push(',');
        }
        let Some(el) = d.at(i) else { continue };
        match val_of(el) {
            Val::Null | Val::Undefined => {}
            Val::Str(s) => out.push_str(s),
            Val::Num(n) => out.push_str(&format_num(n)),
            Val::Bool(b) => out.push_str(if b { "true" } else { "false" }),
            Val::Date(_) | Val::Arr(_) | Val::Obj(_) | Val::EmptyObj | Val::ShortCircuit => {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "`parseInt` 的数组参数含引用元素，需要完整 ToString，契约外",
                ));
            }
        }
    }
    Ok(out)
}

fn eval_node<'a, D: Data<'a>>(
    n: &'a Node,
    cx: &Cx<'a, D>,
    slots: &mut [Option<Val<'a, D>>],
) -> Result<Val<'a, D>, Error> {
    match n {
        Node::Const(c) => Ok(const_to_val(c)),
        Node::Item => Ok(val_of(cx.row)),
        // 括号打断可选链：`(item?.a)` 的值是普通 undefined，外层的 `.length` 会抛错
        Node::Group(inner) => Ok(norm(eval_node(inner, cx, slots)?)),
        // `params` 缺省时生产端是 `JSON.parse("{}")`，即空对象；不是 undefined
        Node::Params => Ok(match cx.params {
            Some(p) => val_of(p),
            None => Val::EmptyObj,
        }),
        Node::Local(i) => slot_ref(slots, *i),
        Node::Path { base, segs } => resolve(*base, segs, cx, slots),
        Node::Member {
            base,
            name,
            optional,
        } => {
            let v = eval_node(base, cx, slots)?;
            if matches!(v, Val::ShortCircuit) {
                return Ok(Val::ShortCircuit);
            }
            lookup(v, name, *optional)
        }
        Node::Length { base, optional } => {
            let v = eval_node(base, cx, slots)?;
            if matches!(v, Val::ShortCircuit) {
                return Ok(Val::ShortCircuit);
            }
            match v {
                Val::Str(s) => Ok(Val::Num(semantics::utf16_len(s) as f64)),
                Val::Arr(d) => Ok(Val::Num(d.len() as f64)),
                // 对象可能有自有 `length` 字段；先按属性读，缺失才是 undefined
                Val::Obj(d) => Ok(d.get("length").map_or(Val::Undefined, val_of)),
                Val::EmptyObj => Ok(Val::Undefined),
                Val::Undefined | Val::Null if *optional => Ok(Val::ShortCircuit),
                Val::Undefined | Val::Null => Err(runtime("读取 null/undefined 的 `.length`")),
                // 数字、布尔、Date 装箱后没有自有 `length`，取到的是 undefined（不是抛错）
                Val::Num(_) | Val::Bool(_) | Val::Date(_) => Ok(Val::Undefined),
                Val::ShortCircuit => Ok(Val::ShortCircuit),
            }
        }
        Node::Index {
            base,
            index,
            optional,
        } => {
            let b = eval_node(base, cx, slots)?;
            if matches!(b, Val::ShortCircuit) {
                return Ok(Val::ShortCircuit);
            }
            // JS 的 `a?.[i]` 在 a 为 nullish 时整链短路，`i` 根本不会求值。
            // 必须在求值下标之前判空，否则下标里的 TypeError 会泄漏出来。
            if *optional && matches!(b, Val::Undefined | Val::Null) {
                return Ok(Val::ShortCircuit);
            }
            let i = eval_node(index, cx, slots)?;
            index_into(b, norm(i), *optional)
        }
        Node::Call {
            base,
            method,
            optional,
            arg,
        } => {
            let b = eval_node(base, cx, slots)?;
            if matches!(b, Val::ShortCircuit) {
                return Ok(Val::ShortCircuit);
            }
            // 同上：`a?.includes(f())` 在 a 为 nullish 时不会求值 f()。
            if *optional && matches!(b, Val::Undefined | Val::Null) {
                return Ok(Val::ShortCircuit);
            }
            let a = eval_node(arg, cx, slots)?;
            call_method(b, *method, *optional, norm(a))
        }
        Node::ConstIncludes { set, hay } => {
            let v = norm(eval_node(hay, cx, slots)?);
            let probe = match v {
                Val::Str(s) => Probe::Str(s),
                Val::Num(n) => Probe::Num(n),
                _ => Probe::Other,
            };
            Ok(Val::Bool(set.contains(probe)))
        }
        Node::Some {
            base,
            slot,
            body,
            optional,
        } => {
            let b = eval_node(base, cx, slots)?;
            match b {
                Val::ShortCircuit => Ok(Val::ShortCircuit),
                Val::Arr(d) => {
                    for i in 0..d.len() {
                        let Some(el) = d.at(i) else { continue };
                        slot_set(slots, *slot, val_of(el))?;
                        if semantics::truthy(&norm(eval_node(body, cx, slots)?)) {
                            return Ok(Val::Bool(true));
                        }
                    }
                    Ok(Val::Bool(false))
                }
                Val::Undefined | Val::Null if *optional => Ok(Val::ShortCircuit),
                Val::Undefined | Val::Null => Err(runtime("`.some` 的调用基座是 null/undefined")),
                _ => Err(type_err("`.some` 只能用于数组")),
            }
        }
        Node::ParseInt { arg, radix } => {
            let v = norm(eval_node(arg, cx, slots)?);
            // radix 经数值域 ToPrimitive 再取整：`'16'` → 16、`['16']` → 16、
            // NaN/±Infinity/undefined/null → 0（自动模式），对齐 JS 的 ToInt32 语义
            let r = match radix {
                Some(rx) => {
                    let rv = norm(eval_node(rx, cx, slots)?);
                    Some(to_primitive_number(&rv)?)
                }
                None => None,
            };
            let parse = |text: &str| semantics::parse_int_radix(text, r);
            let n = match v {
                Val::Str(s) => parse(s),
                // JS 先字符串化再取数字前缀：`parseInt(1.9)` → 1，
                // `parseInt(1e21)` → 1（`String(1e21)` 是 "1e+21"），`parseInt(Infinity)` → NaN
                Val::Num(n) if n.is_finite() => parse(&format_num(n)),
                // `parseInt(new Date(0))` 先转成 Date 字符串（以星期名开头）→ NaN
                Val::Date(_) => f64::NAN,
                // JS 的 Array#toString 是逗号 join；只支持原始元素，引用元素 fail-closed
                Val::Arr(d) => parse(&array_to_js_string(d)?),
                // JS `parseInt(true)` 先转字符串 "true" 再取数字前缀，得到 NaN
                _ => f64::NAN,
            };
            Ok(Val::Num(n))
        }
        Node::IsArray(inner) => {
            let v = norm(eval_node(inner, cx, slots)?);
            Ok(Val::Bool(matches!(v, Val::Arr(_))))
        }
        Node::Not(inner) => {
            let v = norm(eval_node(inner, cx, slots)?);
            Ok(Val::Bool(!semantics::truthy(&v)))
        }
        Node::And(l, r) => {
            let lv = norm(eval_node(l, cx, slots)?);
            if semantics::truthy(&lv) {
                // 逻辑运算跨过了链的边界：右值即使是短路线，结果也是普通值。
                Ok(norm(eval_node(r, cx, slots)?))
            } else {
                Ok(lv)
            }
        }
        Node::Or(l, r) => {
            let lv = norm(eval_node(l, cx, slots)?);
            if semantics::truthy(&lv) {
                Ok(lv)
            } else {
                Ok(norm(eval_node(r, cx, slots)?))
            }
        }
        // `??` 只看 null/undefined，不看 falsy：`0 ?? 1` → 0、`'' ?? 'x'` → ''。
        // 可选链短路的哨兵先归一成 undefined，所以 `item?.a ?? b` 在 item 缺失时取 b，
        // 与 JS 把 `(item?.a)` 当 undefined 再合并一致。
        Node::Nullish(l, r) => {
            let lv = norm(eval_node(l, cx, slots)?);
            match lv {
                Val::Null | Val::Undefined => Ok(norm(eval_node(r, cx, slots)?)),
                other => Ok(other),
            }
        }
        Node::StrictEq(l, r) => {
            let lv = norm(eval_node(l, cx, slots)?);
            let rv = norm(eval_node(r, cx, slots)?);
            // 引用之间要做身份比较（`item.o === item.o` 在 JS 为 true），
            // 而 Data 游标没有身份信息；静默按 false 会改写语义。
            // 一边是引用、一边是原始值则类型必不同，恒 false，无需拒绝。
            // Date 同理：编译期只能拒绝 AST 上的 DateNew，局部变量绕过后
            // 两个日期引用是否相同无法判定，必须 fail-closed。
            if matches!((&lv, &rv), (Val::Date(_), Val::Date(_))) {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "Date 之间的 `===`/`!==` 需要引用身份，契约外".to_string(),
                ));
            }
            if needs_identity(&lv) && needs_identity(&rv) {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "对象/数组之间的 `===`/`!==` 需要引用身份，契约外".to_string(),
                ));
            }
            Ok(Val::Bool(semantics::strict_eq(&lv, &rv)))
        }
        Node::LooseEq(l, r) => {
            let lv = norm(eval_node(l, cx, slots)?);
            let rv = norm(eval_node(r, cx, slots)?);
            // Date 的默认 ToPrimitive 走 Date.prototype.toString（字符串 hint），
            // 不是数值：`new Date(0) == 0` 在 JS 为 false。Date 与数字/布尔可安全
            // 判 false；与字符串/Date/数组/对象比较需要真实 Date 字符串或引用身份，
            // 无法在本 crate 中表达，显式 fail-closed。
            if matches!(lv, Val::Date(_)) || matches!(rv, Val::Date(_)) {
                let other = if matches!(lv, Val::Date(_)) { &rv } else { &lv };
                return match other {
                    Val::Null | Val::Undefined => Ok(Val::Bool(false)),
                    Val::Num(_) | Val::Bool(_) => Ok(Val::Bool(false)),
                    _ => Err(Error::new(
                        ErrorKind::Unsupported,
                        "Date 参与 `==`/`!=` 需要 ToPrimitive 或引用身份，契约外".to_string(),
                    )),
                };
            }
            // 数组/对象参与 `==` 要走 ToPrimitive（数组 join、对象 "[object Object]"）。
            // 本 crate 的 Val::Str 只能借用，无法承载 join 出的字符串；静默按 false
            // 处理会错判（`[] == false` 在 JS 为 true），显式报 Unsupported。
            // 与 null/undefined 比较恒 false，无需 ToPrimitive，保持原行为。
            if (needs_to_primitive(&lv) || needs_to_primitive(&rv))
                && !matches!(lv, Val::Null | Val::Undefined)
                && !matches!(rv, Val::Null | Val::Undefined)
            {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "数组/对象参与 `==`/`!=` 需要 ToPrimitive，契约外".to_string(),
                ));
            }
            Ok(Val::Bool(semantics::loose_eq(&lv, &rv)))
        }
        Node::Rel { op, lhs, rhs } => {
            let lv = norm(eval_node(lhs, cx, slots)?);
            let rv = norm(eval_node(rhs, cx, slots)?);
            if needs_to_primitive(&lv) || needs_to_primitive(&rv) {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "数组/对象参与关系比较需要 ToPrimitive，契约外".to_string(),
                ));
            }
            let ord = semantics::compare(&lv, &rv);
            let out = match (ord, op) {
                (Some(o), RelOp::Lt) => o.is_lt(),
                (Some(o), RelOp::Le) => o.is_le(),
                (Some(o), RelOp::Gt) => o.is_gt(),
                (Some(o), RelOp::Ge) => o.is_ge(),
                (None, _) => false,
            };
            Ok(Val::Bool(out))
        }
        // `new Date()` 取真实时钟；参数按 JS 的 ToPrimitive 语义折算成时刻。
        Node::DateNew(arg) => {
            let ms = match arg {
                None => date::now_ms(),
                Some(a) => match norm(eval_node(a, cx, slots)?) {
                    Val::Num(n) => date::clip(n),
                    // `new Date(dateObject)` 按 ES 规范直接复制其 time value
                    Val::Date(n) => date::clip(n),
                    Val::Str(s) => date::parse(s),
                    // `new Date(null)` 是 epoch 0，`new Date(true)` 是 1
                    Val::Null => 0.0,
                    Val::Bool(b) => {
                        if b {
                            1.0
                        } else {
                            0.0
                        }
                    }
                    // `new Date(undefined)` 是 Invalid Date
                    Val::Undefined => f64::NAN,
                    // 数组走 ToPrimitive（join 再当字符串解析）：quickjs 实测
                    // `new Date([])` → NaN、`new Date([1])` → 2001-01-01。
                    // 引用元素的数组需要完整 ToString → Unsupported（同 parseInt）。
                    Val::Arr(d) => date::parse(&array_to_js_string(d)?),
                    // 普通对象 ToPrimitive 是 "[object Object]" → 不可解析 → NaN
                    // （quickjs 实测 `new Date({})` 为 NaN）。
                    Val::Obj(_) | Val::EmptyObj => f64::NAN,
                    // 短路哨兵已在上面归一成 undefined
                    Val::ShortCircuit => f64::NAN,
                },
            };
            Ok(Val::Date(ms))
        }
        Node::DateNow => Ok(Val::Num(date::now_ms())),
        Node::GetTime { base, optional } => {
            let v = eval_node(base, cx, slots)?;
            if matches!(v, Val::ShortCircuit) {
                return Ok(Val::ShortCircuit);
            }
            if *optional && matches!(v, Val::Undefined | Val::Null) {
                return Ok(Val::ShortCircuit);
            }
            match v {
                // `.getTime()` 只接受真正的 Date 值；`Date.now()` 是数字，
                // 在 JS 里调用 `.getTime()` 会抛 TypeError，不能静默返回时间戳。
                Val::Date(n) => Ok(Val::Num(n)),
                other => Err(type_err(&format!(
                    "`.getTime()` 的基座不是 Date（得到 {other:?}）"
                ))),
            }
        }
        Node::MathFloor(inner) => {
            let v = norm(eval_node(inner, cx, slots)?);
            // JS：`Math.floor([3.7])` = 3、`Math.floor({})` = NaN（ToPrimitive）
            let n = to_primitive_number(&v)?;
            Ok(Val::Num(n.floor()))
        }
        Node::Arith { op, lhs, rhs } => {
            let lv = norm(eval_node(lhs, cx, slots)?);
            let rv = norm(eval_node(rhs, cx, slots)?);
            // 数值域 ToPrimitive：`[1] - 0` = 1（join）、`{} * 2` = NaN（对齐 JS）
            let a = to_primitive_number(&lv)?;
            let b = to_primitive_number(&rv)?;
            // f64 的 `/` 与 JS 一致：`x/0` → ±Infinity，`0/0` → NaN
            Ok(Val::Num(match op {
                ArithOp::Sub => a - b,
                ArithOp::Mul => a * b,
                ArithOp::Div => a / b,
            }))
        }
        Node::Set { .. } | Node::If { .. } => Err(runtime("语句节点不能出现在表达式位置")),
    }
}

fn resolve<'a, D: Data<'a>>(
    base: PathBase,
    segs: &'a [PathSeg],
    cx: &Cx<'a, D>,
    slots: &mut [Option<Val<'a, D>>],
) -> Result<Val<'a, D>, Error> {
    let mut v = match base {
        PathBase::Item => val_of(cx.row),
        PathBase::Params => match cx.params {
            Some(p) => val_of(p),
            None => Val::EmptyObj,
        },
        PathBase::Local(i) => slot_ref(slots, i)?,
    };
    for seg in segs {
        // `?.` 一旦在任一段短路，整条链后续所有访问都不再发生（JS optional chain 语义），
        // 用哨兵一路透传到链尾；键缺失则只产生 undefined，让后续段按 JS 规则抛错。
        if matches!(v, Val::ShortCircuit) {
            return Ok(Val::ShortCircuit);
        }
        if matches!(v, Val::Undefined | Val::Null) {
            if seg.optional {
                return Ok(Val::ShortCircuit);
            }
            return Err(runtime(&format!(
                "读取 `{}` 时基座是 null/undefined（JS 会抛 TypeError）",
                seg.name
            )));
        }
        // 对象先查自有字段；没有自有字段时，内置原型成员要 fail-closed
        // （`item.o.toString` 在 JS 里是函数，不是 undefined）。
        v = match &v {
            Val::Obj(d) => match d.get(&seg.name) {
                Some(x) => val_of(x),
                None if is_prototype_member(&v, &seg.name) => {
                    return Err(prototype_error(&seg.name));
                }
                None => Val::Undefined,
            },
            _ if is_prototype_member(&v, &seg.name) => {
                return Err(prototype_error(&seg.name));
            }
            // 数组/空对象/原始类型上的未知属性在 JS 里是 undefined
            _ => Val::Undefined,
        };
    }
    Ok(v)
}

/// A single member access; with `?.` an empty base short-circuits the whole chain and the
/// sentinel is returned.
fn lookup<'a, D: Data<'a>>(v: Val<'a, D>, name: &str, optional: bool) -> Result<Val<'a, D>, Error> {
    match v {
        Val::Obj(d) => match d.get(name) {
            Some(x) => Ok(val_of(x)),
            None if is_prototype_member(&Val::Obj(d), name) => Err(prototype_error(name)),
            None => Ok(Val::Undefined),
        },
        Val::ShortCircuit => Ok(Val::ShortCircuit),
        Val::Undefined | Val::Null => {
            if optional {
                Ok(Val::ShortCircuit)
            } else {
                Err(runtime(&format!(
                    "读取 `{name}` 时基座是 null/undefined（JS 会抛 TypeError）"
                )))
            }
        }
        // 原始类型/数组/Date/空对象：内置原型成员显式失败，未知属性才是 undefined
        other if is_prototype_member(&other, name) => Err(prototype_error(name)),
        _ => Ok(Val::Undefined),
    }
}

fn object_property<'a, D: Data<'a>>(d: D, key: &str) -> Result<Val<'a, D>, Error> {
    match d.get(key) {
        Some(x) => Ok(val_of(x)),
        None if OBJECT_PROTO.contains(&key) => Err(prototype_error(key)),
        None => Ok(Val::Undefined),
    }
}

fn index_into<'a, D: Data<'a>>(
    base: Val<'a, D>,
    index: Val<'a, D>,
    optional: bool,
) -> Result<Val<'a, D>, Error> {
    match (base, index) {
        (Val::ShortCircuit, _) => Ok(Val::ShortCircuit),
        (Val::Arr(d), Val::Num(n)) => {
            // `n as usize` 在 n ≥ 2^64 时会饱和成 usize::MAX。把它交给外部
            // `Data::at` 实现会在用 `vec[i]` 的适配器上直接 panic；即使契约
            // 要求越界返回 None，也不该把明显越界的下标传出去。先按数组
            // 长度裁剪，越界即 undefined（JS 语义本就如此）。
            if !(0.0..(d.len() as f64)).contains(&n) || n.fract() != 0.0 {
                return Ok(Val::Undefined);
            }
            Ok(d.at(n as usize).map_or(Val::Undefined, val_of))
        }
        // JS ToPropertyKey：数字键先按 String(n) 转字符串，再查对象属性
        (Val::Obj(d), Val::Num(n)) => {
            let key = format_num(n);
            Ok(d.get(&key).map_or(Val::Undefined, val_of))
        }
        (Val::Obj(d), Val::Str(s)) => object_property(d, s),
        (Val::Obj(d), Val::Bool(b)) => object_property(d, if b { "true" } else { "false" }),
        (Val::Obj(d), Val::Null) => object_property(d, "null"),
        (Val::Obj(d), Val::Undefined) => object_property(d, "undefined"),
        (Val::Obj(_), Val::Date(_) | Val::Arr(_) | Val::Obj(_) | Val::EmptyObj) => Err(Error::new(
            ErrorKind::Unsupported,
            "对象下标是引用类型，需要 ToPropertyKey，契约外".to_string(),
        )),
        // 数组上的字符串键：`"length"` 是元属性，规范数字串是下标，其余是普通属性
        (Val::Arr(d), Val::Str(s)) => {
            if s == "length" {
                return Ok(Val::Num(d.len() as f64));
            }
            // 与数字下标分支同样要按 `d.len()` 裁剪：`canonical_index` 接受
            // `"18446744073709551615"`（= usize::MAX），裸传给外部 `Data::at`
            // 会在用 `vec[i]` 的适配器上 panic。
            match canonical_index(s) {
                Some(k) if k < d.len() => Ok(d.at(k).map_or(Val::Undefined, val_of)),
                _ if ARRAY_PROTO.contains(&s) => Err(prototype_error(s)),
                _ => Ok(Val::Undefined),
            }
        }
        // 数组上的 bool/null/undefined/Date 键不是数组下标，数据数组没有自有属性
        (Val::Arr(_), Val::Bool(_) | Val::Null | Val::Undefined | Val::Date(_)) => {
            Ok(Val::Undefined)
        }
        (Val::Arr(_), Val::Arr(_) | Val::Obj(_) | Val::EmptyObj) => Err(Error::new(
            ErrorKind::Unsupported,
            "数组下标是引用类型，需要 ToPropertyKey，契约外".to_string(),
        )),
        // 字符串下标同样走 ToPropertyKey：规范数字串按 UTF-16 码元取字符
        (Val::Str(s), Val::Str(idx)) => {
            if idx == "length" {
                return Ok(Val::Num(semantics::utf16_len(s) as f64));
            }
            match canonical_index(idx) {
                Some(k) => match utf16_char_at(s, k) {
                    Utf16At::Char(c) => Ok(Val::Str(c)),
                    Utf16At::None => Ok(Val::Undefined),
                    Utf16At::Surrogate => Err(Error::new(
                        ErrorKind::Unsupported,
                        "非 BMP 字符的 UTF-16 中间码元是孤立代理，无法用 Rust str 表示",
                    )),
                },
                _ if STRING_PROTO.contains(&idx) => Err(prototype_error(idx)),
                None => Ok(Val::Undefined),
            }
        }
        (Val::Str(s), Val::Num(n)) => {
            if n < 0.0 || n.fract() != 0.0 {
                return Ok(Val::Undefined);
            }
            match utf16_char_at(s, n as usize) {
                Utf16At::Char(c) => Ok(Val::Str(c)),
                Utf16At::None => Ok(Val::Undefined),
                // JS 会返回孤立代理码元 "\ud800" 一类字符串，Rust 的 str 无法表示
                Utf16At::Surrogate => Err(Error::new(
                    ErrorKind::Unsupported,
                    "非 BMP 字符的 UTF-16 中间码元是孤立代理，无法用 Rust str 表示",
                )),
            }
        }
        (Val::Str(_), Val::Bool(_) | Val::Null | Val::Undefined | Val::Date(_)) => {
            Ok(Val::Undefined)
        }
        (Val::Str(_), Val::Arr(_) | Val::Obj(_) | Val::EmptyObj) => Err(Error::new(
            ErrorKind::Unsupported,
            "字符串下标是引用类型，需要 ToPropertyKey，契约外".to_string(),
        )),
        // Date 是对象：已知原型成员（如 getTime）是函数，未知属性是 undefined
        (Val::Date(_), Val::Str(s)) => {
            if DATE_PROTO.contains(&s) {
                Err(prototype_error(s))
            } else {
                Ok(Val::Undefined)
            }
        }
        (Val::Date(_), Val::Bool(_) | Val::Null | Val::Undefined | Val::Num(_) | Val::Date(_)) => {
            Ok(Val::Undefined)
        }
        (Val::Date(_), Val::Arr(_) | Val::Obj(_) | Val::EmptyObj) => Err(Error::new(
            ErrorKind::Unsupported,
            "Date 下标是引用类型，需要 ToPropertyKey，契约外".to_string(),
        )),
        (Val::Undefined | Val::Null, _) if optional => Ok(Val::ShortCircuit),
        (Val::Undefined | Val::Null, _) => Err(runtime("对 null/undefined 取下标")),
        (Val::Num(_), Val::Str(s)) => {
            if NUMBER_PROTO.contains(&s) {
                Err(prototype_error(s))
            } else {
                Ok(Val::Undefined)
            }
        }
        (Val::Bool(_), Val::Str(s)) => {
            if BOOLEAN_PROTO.contains(&s) {
                Err(prototype_error(s))
            } else {
                Ok(Val::Undefined)
            }
        }
        (Val::EmptyObj, Val::Str(s)) => {
            if OBJECT_PROTO.contains(&s) {
                Err(prototype_error(s))
            } else {
                Ok(Val::Undefined)
            }
        }
        (Val::Num(_) | Val::Bool(_) | Val::EmptyObj, _) => Ok(Val::Undefined),
        (Val::Arr(_), _) => Err(type_err("数组下标必须是整数")),
        (Val::Str(_), _) => Ok(Val::Undefined),
        _ => Ok(Val::Undefined),
    }
}

/// A canonical numeric key for an array: `"0"`/`"12"` are indices, while `"01"`/`"+1"`/
/// `"-1"`/`"a"` are not (those are plain properties on an array and yield `undefined`).
fn canonical_index(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.is_empty() || !b[0].is_ascii_digit() {
        return None;
    }
    if b.len() > 1 && b[0] == b'0' {
        return None;
    }
    s.parse::<usize>().ok()
}

enum Utf16At<'a> {
    /// A borrowed slice of one whole character.
    Char(&'a str),
    /// Falls inside a surrogate pair: JS returns a lone surrogate, which a Rust `str`
    /// cannot express.
    Surrogate,
    /// Out of bounds.
    None,
}

fn utf16_char_at(s: &str, idx: usize) -> Utf16At<'_> {
    let mut pos = 0usize;
    for (byte, ch) in s.char_indices() {
        let units = ch.len_utf16();
        if pos == idx {
            // 非 BMP 字符的起始码元是孤立高代理：JS `"😀"[0]` / `"a😀b"[1]`
            // 返回 `"\ud83d"`，不等于完整字符。Rust str 表达不了单独代理，
            // 与落在代理对中间的低代理一样按契约外拒绝，不能静默返回整字符。
            return if units == 1 {
                match s.get(byte..byte + ch.len_utf8()) {
                    Some(c) => Utf16At::Char(c),
                    None => Utf16At::None,
                }
            } else {
                Utf16At::Surrogate
            };
        }
        if units == 2 && pos < idx && idx < pos + units {
            return Utf16At::Surrogate;
        }
        pos += units;
    }
    Utf16At::None
}

fn call_method<'a, D: Data<'a>>(
    base: Val<'a, D>,
    method: Method,
    optional: bool,
    arg: Val<'a, D>,
) -> Result<Val<'a, D>, Error> {
    if matches!(base, Val::ShortCircuit) {
        return Ok(Val::ShortCircuit);
    }
    if matches!(base, Val::Undefined | Val::Null) && optional {
        return Ok(Val::ShortCircuit);
    }
    match base {
        Val::Str(s) => {
            let Some(needle) = to_js_string(&arg) else {
                return Err(type_err("字符串方法的参数不能是数组/对象"));
            };
            match method {
                Method::Includes => Ok(Val::Bool(s.contains(needle.as_ref()))),
                Method::IndexOf => Ok(Val::Num(match s.find(needle.as_ref()) {
                    Some(byte) => semantics::utf16_len(&s[..byte]) as f64,
                    None => -1.0,
                })),
                Method::StartsWith => Ok(Val::Bool(s.starts_with(needle.as_ref()))),
                Method::EndsWith => Ok(Val::Bool(s.ends_with(needle.as_ref()))),
                Method::Some => Err(type_err("`.some` 只能用于数组")),
                Method::GetTime => Err(runtime("`.getTime()` 走独立节点")),
            }
        }
        Val::Arr(d) => match method {
            Method::Includes | Method::IndexOf if needs_identity(&arg) => Err(Error::new(
                ErrorKind::Unsupported,
                "数组方法的引用参数需要身份比较，契约外".to_string(),
            )),
            Method::Includes => {
                for i in 0..d.len() {
                    let Some(el) = d.at(i) else { continue };
                    if semantics::same_value_zero(&val_of(el), &arg) {
                        return Ok(Val::Bool(true));
                    }
                }
                Ok(Val::Bool(false))
            }
            Method::IndexOf => {
                for i in 0..d.len() {
                    let Some(el) = d.at(i) else { continue };
                    if semantics::strict_eq(&val_of(el), &arg) {
                        return Ok(Val::Num(i as f64));
                    }
                }
                Ok(Val::Num(-1.0))
            }
            Method::StartsWith => Err(type_err("`.startsWith` 只能用于字符串")),
            Method::EndsWith => Err(type_err("`.endsWith` 只能用于字符串")),
            Method::Some => Err(type_err("`.some` 走独立节点")),
            Method::GetTime => Err(runtime("`.getTime()` 走独立节点")),
        },
        Val::Undefined | Val::Null => Err(runtime("对 null/undefined 调用方法")),
        _ => Err(type_err("基座不是数组或字符串")),
    }
}
