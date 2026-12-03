//! 语法树。只在编译期存在，求值不触碰它。

/// 编译产物：若干语句（绑定 / 赋值 / 条件）+ 末条表达式。
pub(crate) struct Program {
    /// 语句列表，按顺序执行。
    pub steps: Vec<Stmt>,
    /// 末条表达式即谓词结果。
    pub result: Expr,
    /// 槽位总数（绑定 + `.some` 回调参数）。
    pub slots: u16,
}

/// 一条语句。
///
/// 语法面刻意只有三种：声明、对已声明变量的赋值、`if`。`while` / `for` / `return`
/// 仍在解析期回 `Unsupported`——谓词必须是可终止的纯表达式，环与提前返回无法
/// 保证单行求值的预算。
#[derive(Debug)]
pub(crate) enum Stmt {
    /// `const` / `let` / `var` 声明
    Bind(Binding),
    /// 对已声明的 `var` / `let` 重新赋值（`const` 在解析期就拒绝）
    Assign { slot: u16, value: Expr },
    /// `if (cond) { … } else { … }`；`else` 缺省时 `otherwise` 为空。
    If {
        cond: Expr,
        then: Vec<Stmt>,
        otherwise: Vec<Stmt>,
    },
}

/// 一条 `const/let/var` 绑定。
#[derive(Debug)]
pub(crate) struct Binding {
    /// 目标槽位
    pub slot: u16,
    /// 取值表达式
    pub value: Expr,
}

/// 二元运算符。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BinOp {
    And,
    Or,
    /// `??`：左值为 null/undefined 时取右值，其余情况原样返回左值
    Nullish,
    /// `-`：只在数值域成立（日期算术靠它）
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    Eq3,
    Ne3,
    Eq2,
    Ne2,
    Lt,
    Le,
    Gt,
    Ge,
}

/// 白名单方法调用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Includes,
    Some,
    IndexOf,
    /// `.startsWith(x)`：纯前缀比较，只支持一个参数
    StartsWith,
    /// `.endsWith(x)`：纯后缀比较，只支持一个参数
    EndsWith,
    /// `.getTime()`：日期表达式的恒等取数，无参数
    GetTime,
}

/// 白名单全局函数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Global {
    ParseInt,
    IsArray,
}

/// 表达式。
#[derive(Debug)]
pub(crate) enum Expr {
    /// `undefined`
    Undefined,
    /// `null`
    Null,
    /// 布尔字面量
    Bool(bool),
    /// 数字字面量
    Num(f64),
    /// 字符串字面量（编译期已解码转义）
    Str(String),
    /// 数组字面量
    Array(Vec<Expr>),
    /// 槽位引用
    Local(u16),
    /// `item`
    Item,
    /// `params`
    Params,
    /// `.name` / `?.name` / `.length`
    Member {
        base: Box<Expr>,
        name: Box<str>,
        optional: bool,
    },
    /// `[expr]` / `?.[expr]`
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        optional: bool,
    },
    /// 白名单方法调用
    Call {
        base: Box<Expr>,
        method: Method,
        optional: bool,
        args: Vec<Expr>,
    },
    /// 白名单全局函数调用
    GlobalCall { global: Global, args: Vec<Expr> },
    /// 括号包裹的子表达式。
    ///
    /// JS 的可选链短路只在**同一条连续链**内传播；括号会打断链：
    /// `(item?.a).length` 在 `item` 为 null 时抛 TypeError，而 `item?.a.length` 短路。
    /// 因此括号需要显式成节点，编译后在求值期归一短路哨兵。
    Group(Box<Expr>),
    /// `!x`
    Not(Box<Expr>),
    /// 二元运算
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// 模板字面量：字符串片段与插值片段拼接
    Template(Vec<Expr>),
    /// `.some` 的回调参数与函数体
    Arrow { slot: u16, body: Box<Expr> },
    /// `new Date()` / `new Date(x)`：字面量参数，`None` 取当前时刻
    DateNew(Option<Box<Expr>>),
    /// `Date.now()`
    DateNow,
    /// `Math.floor(x)`
    MathFloor(Box<Expr>),
}
