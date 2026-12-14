//! The syntax tree. It exists only during compilation; evaluation never touches it.

/// The compilation output: statements (bindings / assignments / conditions) plus a final
/// expression.
pub(crate) struct Program {
    /// Statements, executed in order.
    pub steps: Vec<Stmt>,
    /// The final expression is the predicate result.
    pub result: Expr,
    /// Total slot count (bindings plus `.some` callback parameters).
    pub slots: u16,
}

/// A single statement.
///
/// The surface is deliberately limited to three forms: declarations, assignment to an
/// already declared variable, and `if`. `while` / `for` / `return` still answer
/// `Unsupported` during parsing — a predicate must be a terminating pure expression, and
/// loops or early returns cannot guarantee the per-row evaluation budget.
#[derive(Debug)]
pub(crate) enum Stmt {
    /// A `const` / `let` / `var` declaration
    Bind(Binding),
    /// Reassignment of a declared `var` / `let` (`const` is rejected during parsing)
    Assign { slot: u16, value: Expr },
    /// `if (cond) { … } else { … }`; `otherwise` is empty when `else` is absent.
    If {
        cond: Expr,
        then: Vec<Stmt>,
        otherwise: Vec<Stmt>,
    },
}

/// A single `const`/`let`/`var` binding.
#[derive(Debug)]
pub(crate) struct Binding {
    /// Target slot
    pub slot: u16,
    /// The value expression
    pub value: Expr,
}

/// Binary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BinOp {
    And,
    Or,
    /// `??`: takes the right operand when the left one is null/undefined, otherwise
    /// returns the left operand unchanged
    Nullish,
    /// `-`: defined in the numeric domain only (date arithmetic relies on it)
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

/// Whitelisted method calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    Includes,
    Some,
    IndexOf,
    /// `.startsWith(x)`: a plain prefix comparison, one argument only
    StartsWith,
    /// `.endsWith(x)`: a plain suffix comparison, one argument only
    EndsWith,
    /// `.getTime()`: identity extraction from a date expression, no arguments
    GetTime,
}

/// Whitelisted global functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Global {
    ParseInt,
    IsArray,
}

/// An expression.
#[derive(Debug)]
pub(crate) enum Expr {
    /// `undefined`
    Undefined,
    /// `null`
    Null,
    /// Boolean literal
    Bool(bool),
    /// Numeric literal
    Num(f64),
    /// String literal (escapes already decoded at compile time)
    Str(String),
    /// Array literal
    Array(Vec<Expr>),
    /// Slot reference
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
    /// A whitelisted method call
    Call {
        base: Box<Expr>,
        method: Method,
        optional: bool,
        args: Vec<Expr>,
    },
    /// A whitelisted global function call
    GlobalCall { global: Global, args: Vec<Expr> },
    /// A parenthesized sub-expression.
    ///
    /// JS optional-chain short-circuiting only propagates inside **one continuous chain**;
    /// parentheses break that chain: `(item?.a).length` throws a TypeError when `item` is
    /// null, while `item?.a.length` short-circuits. Parentheses therefore need an explicit
    /// node, and the short-circuit sentinel is normalized at evaluation time.
    Group(Box<Expr>),
    /// `!x`
    Not(Box<Expr>),
    /// Binary operation
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// Template literal: string fragments concatenated with interpolations
    Template(Vec<Expr>),
    /// The callback parameter and body of `.some`
    Arrow { slot: u16, body: Box<Expr> },
    /// `new Date()` / `new Date(x)`: the argument is a literal, `None` means the current
    /// instant
    DateNew(Option<Box<Expr>>),
    /// `Date.now()`
    DateNow,
    /// `Math.floor(x)`
    MathFloor(Box<Expr>),
}
