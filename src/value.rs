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
/// 实现方必须保证 [`Data::kind`] 与对应的 `as_*` 一致；不一致时求值器会静默
/// 使用兜底值（`false` / `NaN` / `""`），不会替适配器纠错。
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
    /// Date 对象：只保留 epoch 毫秒（整数），但保留"引用类型"的语义。
    ///
    /// 不能直接降成 `Num`：Date 在 JS 里是对象，真值恒真，`===` 比引用，
    /// `==`/字符串化走 Date 的 `ToPrimitive`；降成数字会静默改写这些上下文。
    Date(f64),
    /// 空对象（`params` 缺省时的占位：生产端是 `JSON.parse("{}")`）
    ///
    /// 没有对应的数据游标，所有属性读取都得到 `undefined`，与空对象一致。
    EmptyObj,
    /// 可选链已在某段短路：语义等于 `undefined`，但后续链式节点必须原样透传，
    /// 不能按"空基座解引用"报错（`item?.a.length` 在 `item` 为 null 时整链为 undefined）。
    ///
    /// 只在链式节点之间流动，进入比较/真值判断前由 `eval::norm` 归一成 `Undefined`。
    ShortCircuit,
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
            Val::Date(n) => write!(f, "Date({n})"),
            Val::EmptyObj => f.write_str("{}"),
            Val::ShortCircuit => f.write_str("undefined"),
        }
    }
}
