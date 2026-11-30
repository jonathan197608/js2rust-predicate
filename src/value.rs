//! 值模型：外部数据游标（[`Data`]）与求值期内部值（`Val`）。

/// 值的种类。
///
/// 真实数据里没有 `Undefined`——键缺失由 [`Data::get`] 返回 `None` 表达，
/// 求值器内部再把它映射成 `Val::Undefined`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// JSON `null`。
    Null,
    /// 布尔。
    Bool,
    /// 数字。整数与浮点统一按 `f64` 处理（JS 语义）。
    Number,
    /// 字符串。
    String,
    /// 数组。
    Array,
    /// 对象。
    Object,
}

/// 只读数据游标。
///
/// 游标必须是 `Copy` 的（通常只包一层引用）。求值器会在整条表达式的求值过程中
/// 反复复制游标，不持有任何所有权，也不做内存分配。
///
/// 生命周期 `'a` 表示底层数据的生命周期，用于让 [`Data::as_str`] 直接借用原始
/// 字符串而不复制，这是"零分配求值"的前提。
///
/// # 例
///
/// ```ignore
/// #[derive(Clone, Copy)]
/// pub struct Json<'a>(&'a serde_json::Value);
///
/// impl<'a> js2rust_predicate::Data<'a> for Json<'a> {
///     fn kind(&self) -> Kind { /* ... */ }
///     fn get(&self, key: &str) -> Option<Self> {
///         self.0.as_object()?.get(key).map(Json)
///     }
///     fn as_str(&self) -> Option<&'a str> { self.0.as_str() }
///     // ...
/// }
/// ```
// `len` 只用于 `.length`，这里没有"空"的单一语义，不提供 is_empty
#[allow(clippy::len_without_is_empty)]
pub trait Data<'a>: Copy {
    /// 当前节点种类。
    fn kind(&self) -> Kind;

    /// 按对象键取值。键不存在返回 `None`，对应 JS 的 `undefined`。
    fn get(&self, key: &str) -> Option<Self>;

    /// 按数组下标取值。越界返回 `None`。
    fn at(&self, index: usize) -> Option<Self>;

    /// 数组元素个数；字符串返回 UTF-16 码元长度；其余返回 0。
    fn len(&self) -> usize;

    /// 字符串值。
    fn as_str(&self) -> Option<&'a str>;

    /// 数字值。实现方需同时覆盖整数与浮点。
    fn as_f64(&self) -> Option<f64>;

    /// 布尔值。
    fn as_bool(&self) -> Option<bool>;
}

/// 求值期的值：数据借用、字面量、或中间结果。
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum Val<'a, D: Data<'a>> {
    /// `undefined`（键缺失）
    Undefined,
    /// `null`
    Null,
    /// 布尔
    Bool(bool),
    /// 数字
    Num(f64),
    /// 借用的字符串
    Str(&'a str),
    /// 数组游标
    Arr(D),
    /// 对象游标
    Obj(D),
    /// 空对象（`params` 缺省时的占位：生产端是 `JSON.parse("{}")`）
    ///
    /// 没有对应的数据游标，所有属性读取都得到 `undefined`，与空对象一致。
    EmptyObj,
}

impl<'a, D: Data<'a>> Val<'a, D> {
    // 求值器（M4）落地前暂无调用点
    #[allow(dead_code)]
    pub(crate) fn kind(&self) -> Option<Kind> {
        Some(match self {
            Val::Undefined => return None,
            Val::Null => Kind::Null,
            Val::Bool(_) => Kind::Bool,
            Val::Num(_) => Kind::Number,
            Val::Str(_) => Kind::String,
            Val::Arr(_) => Kind::Array,
            Val::Obj(_) | Val::EmptyObj => Kind::Object,
        })
    }
}

impl<'a, D: Data<'a>> std::fmt::Debug for Val<'a, D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Val::Undefined => f.write_str("undefined"),
            Val::Null => f.write_str("null"),
            Val::Bool(b) => write!(f, "{b}"),
            Val::Num(n) => write!(f, "{n}"),
            Val::Str(s) => write!(f, "{s:?}"),
            Val::Arr(_) => f.write_str("[array]"),
            Val::Obj(_) => f.write_str("{object}"),
            Val::EmptyObj => f.write_str("{}"),
        }
    }
}
