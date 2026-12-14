//! Compilation: syntax tree to node tree.
//!
//! What happens at compile time:
//!
//! 1. **Path pre-binding**: `item.profile.code` becomes `[item, "profile", "code"]`, so
//!    evaluation never splits strings;
//! 2. **Literal-array specialization**: `["a","b"].includes(x)` becomes a constant table
//!    sorted at compile time (binary search up to 31 elements, hashing from 32);
//! 3. **Constant folding**: `!true`, `true && x` and the like are folded away;
//! 4. **Template literals**: folded into a constant string only when every fragment is
//!    constant; runtime fragments answer `Unsupported` per the contract.
//!
//! An expression that fails to compile never enters a `Program`, so the evaluation path may
//! assume a well-formed structure.

use crate::ast::{BinOp, Binding, Expr, Global, Method, Program as Ast, Stmt as AstStmt};
use crate::error::{Error, ErrorKind};
use crate::parser;
use crate::set::ConstSet;

/// A compile-time constant.
#[derive(Clone, Debug)]
pub(crate) enum ConstVal {
    /// `undefined`
    Undefined,
    /// `null`
    Null,
    /// Boolean
    Bool(bool),
    /// Number
    Num(f64),
    /// String
    Str(Box<str>),
}

/// The root of a path.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PathBase {
    /// `item`
    Item,
    /// `params`
    Params,
    /// A slot
    Local(u16),
}

/// One segment of a path.
#[derive(Clone, Debug)]
pub(crate) struct PathSeg {
    /// The property name
    pub name: Box<str>,
    /// Whether this segment came from `?.`
    pub optional: bool,
}

/// Arithmetic operators.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ArithOp {
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
}

/// Relational operators.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RelOp {
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
}

/// The node tree. Evaluation only walks this tree, without allocating.
#[derive(Debug)]
pub(crate) enum Node {
    /// A constant
    Const(ConstVal),
    /// `item`
    Item,
    /// `params`
    Params,
    /// A slot
    Local(u16),
    /// A pre-bound path
    Path {
        base: PathBase,
        segs: Box<[PathSeg]>,
    },
    /// Member access on a dynamic base
    Member {
        base: Box<Node>,
        name: Box<str>,
        optional: bool,
    },
    /// `.length`
    Length { base: Box<Node>, optional: bool },
    /// Subscript access
    Index {
        base: Box<Node>,
        index: Box<Node>,
        optional: bool,
    },
    /// `.includes(x)` / `.indexOf(x)`
    Call {
        base: Box<Node>,
        method: Method,
        optional: bool,
        arg: Box<Node>,
    },
    /// `.includes` on a literal array
    ConstIncludes { set: ConstSet, hay: Box<Node> },
    /// `.some(x => expr)`
    Some {
        base: Box<Node>,
        slot: u16,
        body: Box<Node>,
        optional: bool,
    },
    /// `parseInt(x[, radix])`; a missing argument follows JS (`parseInt()` = NaN)
    ParseInt {
        arg: Box<Node>,
        radix: Option<Box<Node>>,
    },
    /// `Array.isArray(x)`
    IsArray(Box<Node>),
    /// Parenthesis boundary: evaluation normalizes the optional-chain short-circuit
    /// sentinel inside to `undefined`
    Group(Box<Node>),
    /// `!x`
    Not(Box<Node>),
    /// `&&`
    And(Box<Node>, Box<Node>),
    /// `||`
    Or(Box<Node>, Box<Node>),
    /// `??`: evaluates the right operand when the left one is null/undefined, otherwise
    /// returns the left one
    Nullish(Box<Node>, Box<Node>),
    /// `===`
    StrictEq(Box<Node>, Box<Node>),
    /// `==`
    LooseEq(Box<Node>, Box<Node>),
    /// `new Date()` / `new Date(x)`
    DateNew(Option<Box<Node>>),
    /// `Date.now()`
    DateNow,
    /// `.getTime()`: the base must be a real Date object at evaluation time; `?.` may
    /// short-circuit it
    GetTime { base: Box<Node>, optional: bool },
    /// `Math.floor(x)`
    MathFloor(Box<Node>),
    /// Arithmetic: `-` `*` `/` in the numeric domain
    Arith {
        op: ArithOp,
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    /// Relational comparison
    Rel {
        op: RelOp,
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    /// A binding statement
    Set { slot: u16, value: Box<Node> },
    /// A conditional statement: the condition uses JS truthiness and only the matching
    /// branch runs.
    ///
    /// Both branches are statement sequences (assignments / nested `if`) and carry no
    /// expression result — the predicate result is always `Program::result`, so `if` yields
    /// no value.
    If {
        cond: Box<Node>,
        then: Box<[Node]>,
        otherwise: Box<[Node]>,
    },
}

/// The compilation output.
#[derive(Debug)]
pub struct Program {
    pub(crate) steps: Box<[Node]>,
    pub(crate) result: Node,
    pub(crate) slots: u16,
}

/// The compilation entry point.
pub fn compile(src: &str) -> Result<Program, Error> {
    let ast = parser::parse(src)?;
    compile_ast(&ast)
}

fn compile_ast(ast: &Ast) -> Result<Program, Error> {
    // `===` 的 Date 拒绝必须穿过槽位：`var a = new Date(x); a === b` 在源码里
    // 看不到 `DateNew`，但值模型仍会把"引用比较"降成"时刻比较"。
    let date_slots = date_slots(&ast.steps, ast.slots);
    reject_date_identity_stmts(&ast.steps, &date_slots)?;
    reject_date_identity(&ast.result, &date_slots)?;
    let steps = compile_stmts(&ast.steps)?;
    let result = build(&ast.result)?;
    Ok(Program {
        steps: steps.into_boxed_slice(),
        result,
        slots: ast.slots,
    })
}

/// Which slots may hold a Date.
///
/// Slots are flat and reused, and assignments may happen inside any branch, so this runs a
/// conservative fixed point: a slot is marked when **any** statement assigns a Date to it
/// (or an alias points at an already marked slot). The marks only drive the `===`/`!==`
/// rejection and affect nothing else — over-marking at worst makes an already suspicious
/// spelling fail at compile time, and never lets a real difference through.
fn date_slots(stmts: &[AstStmt], slots: u16) -> Vec<bool> {
    let mut mark = vec![false; usize::from(slots)];
    loop {
        let mut changed = false;
        mark_date_slots(stmts, &mut mark, &mut changed);
        if !changed {
            return mark;
        }
    }
}

fn mark_date_slots(stmts: &[AstStmt], mark: &mut [bool], changed: &mut bool) {
    for stmt in stmts {
        match stmt {
            AstStmt::Bind(Binding { slot, value }) | AstStmt::Assign { slot, value } => {
                let idx = usize::from(*slot);
                if !mark.get(idx).copied().unwrap_or(false)
                    && is_date_like(value, mark)
                    && let Some(flag) = mark.get_mut(idx)
                {
                    *flag = true;
                    *changed = true;
                }
            }
            AstStmt::If {
                cond: _,
                then,
                otherwise,
            } => {
                mark_date_slots(then, mark, changed);
                mark_date_slots(otherwise, mark, changed);
            }
        }
    }
}

/// Whether the value of an expression may be a Date: a literal `new Date(…)`, a
/// parenthesized one, an alias to a marked slot, or the result of a logical operator — JS
/// `&&`/`||`/`??` return **an operand itself**, not a boolean, so `a` is a Date in
/// `var a = 1 && new Date(0)`; missing that case would let `a === b` escape to evaluation
/// time.
fn is_date_like(e: &Expr, mark: &[bool]) -> bool {
    match e {
        Expr::DateNew(_) => true,
        Expr::Group(inner) => is_date_like(inner, mark),
        Expr::Local(slot) => mark.get(usize::from(*slot)).copied().unwrap_or(false),
        // `lhs && rhs`：lhs 为真（Date 恒真）时取 rhs；lhs 为假时不可能是 Date
        Expr::Binary {
            op: BinOp::And,
            rhs,
            ..
        } => is_date_like(rhs, mark),
        // `lhs || rhs` / `lhs ?? rhs`：两者都可能原样成为结果
        Expr::Binary {
            op: BinOp::Or | BinOp::Nullish,
            lhs,
            rhs,
        } => is_date_like(lhs, mark) || is_date_like(rhs, mark),
        _ => false,
    }
}

/// Runs the Date strict-comparison check over every expression in the statements (branches
/// and conditions included).
fn reject_date_identity_stmts(stmts: &[AstStmt], mark: &[bool]) -> Result<(), Error> {
    for stmt in stmts {
        match stmt {
            AstStmt::Bind(Binding { value, .. }) | AstStmt::Assign { value, .. } => {
                reject_date_identity(value, mark)?
            }
            AstStmt::If {
                cond,
                then,
                otherwise,
            } => {
                reject_date_identity(cond, mark)?;
                reject_date_identity_stmts(then, mark)?;
                reject_date_identity_stmts(otherwise, mark)?;
            }
        }
    }
    Ok(())
}

/// A `Date` taking part in `===`/`!==` anywhere in the expression tree is rejected at
/// compile time.
///
/// It shares its origin with the literal `new Date(…)` check in `build`, and covers the path
/// that escapes through a slot: `var a = new Date(x); a === b` shows no `DateNew` in the AST,
/// yet the value model would still degrade a reference comparison into an instant
/// comparison. Rejecting at compile time lets the caller find out at startup rather than on
/// the row that finally evaluates it.
fn reject_date_identity(e: &Expr, mark: &[bool]) -> Result<(), Error> {
    // let 链自 1.88 稳定，MSRV 1.96 下合法（0.1.17 曾为兼容 1.85 拆成嵌套 if）。
    if let Expr::Binary { op, lhs, rhs } = e
        && matches!(op, BinOp::Eq3 | BinOp::Ne3)
        && is_date_like(lhs, mark)
        && is_date_like(rhs, mark)
    {
        return Err(unsupported(
            "Date 之间的 `===`/`!==` 在 JS 里是引用比较（恒 false），请改用 `>=`/`<` 或 `.getTime()`",
        ));
    }
    match e {
        Expr::Group(inner) | Expr::Not(inner) | Expr::MathFloor(inner) => {
            reject_date_identity(inner, mark)
        }
        Expr::DateNew(Some(inner)) => reject_date_identity(inner, mark),
        Expr::Member { base, .. } => reject_date_identity(base, mark),
        Expr::Index { base, index, .. } => {
            reject_date_identity(base, mark)?;
            reject_date_identity(index, mark)
        }
        Expr::Call { base, args, .. } => {
            reject_date_identity(base, mark)?;
            for a in args {
                reject_date_identity(a, mark)?;
            }
            Ok(())
        }
        Expr::GlobalCall { args, .. } => {
            for a in args {
                reject_date_identity(a, mark)?;
            }
            Ok(())
        }
        Expr::Array(items) | Expr::Template(items) => {
            for it in items {
                reject_date_identity(it, mark)?;
            }
            Ok(())
        }
        Expr::Binary { lhs, rhs, .. } => {
            reject_date_identity(lhs, mark)?;
            reject_date_identity(rhs, mark)
        }
        Expr::Arrow { body, .. } => reject_date_identity(body, mark),
        Expr::DateNew(None)
        | Expr::DateNow
        | Expr::Undefined
        | Expr::Null
        | Expr::Bool(_)
        | Expr::Num(_)
        | Expr::Str(_)
        | Expr::Local(_)
        | Expr::Item
        | Expr::Params => Ok(()),
    }
}

/// A statement sequence to a step sequence. Branch bodies compile recursively, preserving
/// the execution order of the source.
fn compile_stmts(stmts: &[AstStmt]) -> Result<Vec<Node>, Error> {
    let mut out = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        out.push(match stmt {
            AstStmt::Bind(Binding { slot, value }) | AstStmt::Assign { slot, value } => Node::Set {
                slot: *slot,
                value: Box::new(build(value)?),
            },
            AstStmt::If {
                cond,
                then,
                otherwise,
            } => Node::If {
                cond: Box::new(build(cond)?),
                then: compile_stmts(then)?.into_boxed_slice(),
                otherwise: compile_stmts(otherwise)?.into_boxed_slice(),
            },
        });
    }
    Ok(out)
}

fn build(e: &Expr) -> Result<Node, Error> {
    Ok(match e {
        Expr::Undefined => Node::Const(ConstVal::Undefined),
        Expr::Null => Node::Const(ConstVal::Null),
        Expr::Bool(b) => Node::Const(ConstVal::Bool(*b)),
        Expr::Num(n) => Node::Const(ConstVal::Num(*n)),
        Expr::Str(s) => Node::Const(ConstVal::Str(s.as_str().into())),
        Expr::Item => Node::Item,
        Expr::Params => Node::Params,
        Expr::Local(i) => Node::Local(*i),
        Expr::Array(items) => {
            // 数组字面量只在 `.includes` 里出现；独立出现则无法用游标表达
            if items.is_empty() {
                return Err(unsupported("空数组字面量只能用于 `.includes`"));
            }
            return Err(unsupported("数组字面量只能作为 `.includes` 的接收者"));
        }
        Expr::Member {
            base,
            name,
            optional,
        } => {
            if &**name == "length" {
                Node::Length {
                    base: Box::new(build(base)?),
                    optional: *optional,
                }
            } else {
                match path_of(e) {
                    Some((root, segs)) => Node::Path {
                        base: root,
                        segs: segs.into_boxed_slice(),
                    },
                    None => Node::Member {
                        base: Box::new(build(base)?),
                        name: name.clone(),
                        optional: *optional,
                    },
                }
            }
        }
        Expr::Index {
            base,
            index,
            optional,
        } => Node::Index {
            base: Box::new(build(base)?),
            index: Box::new(build(index)?),
            optional: *optional,
        },
        Expr::Call {
            base,
            method,
            optional,
            args,
        } => {
            // `.getTime()` 的基座在运行时校验必须是真正 Date：这样
            // `const d = new Date(); d.getTime()` 可用（JS 合法），
            // 而 `Date.now().getTime()` / `item.a.getTime()` 会在求值期报错
            // （JS 对 number/string 调 getTime 也是 TypeError），不会静默返回数字。
            if matches!(method, Method::GetTime) {
                if !args.is_empty() {
                    return Err(unsupported("`.getTime()` 不接受参数"));
                }
                return Ok(Node::GetTime {
                    base: Box::new(build(base)?),
                    optional: *optional,
                });
            }
            let arg = args.first().ok_or_else(|| unsupported("方法缺少参数"))?;
            // 字面量数组特化：`["a","b"].includes(x)`
            if matches!(method, Method::Includes)
                && let Expr::Array(items) = &**base
            {
                return Ok(Node::ConstIncludes {
                    set: const_set(items)?,
                    hay: Box::new(build(arg)?),
                });
            }
            match method {
                Method::Some => {
                    let Expr::Arrow { slot, body } = arg else {
                        return Err(unsupported("`.some` 只支持 `x => expr`"));
                    };
                    Node::Some {
                        base: Box::new(build(base)?),
                        slot: *slot,
                        body: Box::new(build(body)?),
                        optional: *optional,
                    }
                }
                // `.getTime()` 已在上面的前置分支返回，这里只为穷尽性
                Method::GetTime => return Err(unsupported("`.getTime()` 不接受参数")),
                Method::Includes | Method::IndexOf | Method::StartsWith | Method::EndsWith => {
                    Node::Call {
                        base: Box::new(build(base)?),
                        method: *method,
                        optional: *optional,
                        arg: Box::new(build(arg)?),
                    }
                }
            }
        }
        Expr::GlobalCall { global, args } => {
            // 两个全局的缺参都按 JS 语义处理：`parseInt()` → NaN、`Array.isArray()` → false
            // 零参形态对齐 JS：`parseInt()` = NaN、`Array.isArray()` = false（undefined 参数）
            let inner = match args.first() {
                Some(a) => build(a)?,
                None => Node::Const(ConstVal::Undefined),
            };
            match global {
                Global::ParseInt => {
                    // 第二参（radix）有真实语义，第三个起与 JS 一致忽略
                    let radix = match args.get(1) {
                        Some(r) => Some(Box::new(build(r)?)),
                        None => None,
                    };
                    Node::ParseInt {
                        arg: Box::new(inner),
                        radix,
                    }
                }
                Global::IsArray => Node::IsArray(Box::new(inner)),
            }
        }
        Expr::Group(inner) => Node::Group(Box::new(build(inner)?)),
        Expr::Not(inner) => {
            let node = build(inner)?;
            match node {
                Node::Const(c) => Node::Const(ConstVal::Bool(!const_truthy(&c))),
                other => Node::Not(Box::new(other)),
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            // Date 的引用比较在 `compile_ast` 里统一拒绝（含槽位、别名与逻辑运算传递），
            // 这里不再重复判定，避免两套规则各自漂移。
            let l = build(lhs)?;
            // JS 的 `&&` / `||` 会短路：左值已能定结果时右值根本不求值。
            // 编译期也不能因为右值含契约外语法而拒绝整条表达式。
            if let Node::Const(c) = &l {
                let short = match op {
                    BinOp::And => !const_truthy(c),
                    BinOp::Or => const_truthy(c),
                    // 左值已确定非空值时可跳过右值，与 `&&` / `||` 同一约定：
                    // 契约外的语法出现在右值里不影响整条表达式成立。
                    BinOp::Nullish => !const_nullish(c),
                    _ => false,
                };
                if short {
                    return Ok(Node::Const(c.clone()));
                }
            }
            let r = build(rhs)?;
            match op {
                BinOp::Sub | BinOp::Mul | BinOp::Div => Node::Arith {
                    op: match op {
                        BinOp::Sub => ArithOp::Sub,
                        BinOp::Mul => ArithOp::Mul,
                        _ => ArithOp::Div,
                    },
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
                BinOp::And => match (&l, &r) {
                    (Node::Const(c), _) if !const_truthy(c) => Node::Const(c.clone()),
                    (Node::Const(_), _) => r,
                    _ => Node::And(Box::new(l), Box::new(r)),
                },
                BinOp::Or => match (&l, &r) {
                    (Node::Const(c), _) if const_truthy(c) => Node::Const(c.clone()),
                    (Node::Const(_), _) => r,
                    _ => Node::Or(Box::new(l), Box::new(r)),
                },
                BinOp::Nullish => match (&l, &r) {
                    (Node::Const(c), _) if const_nullish(c) => r,
                    (Node::Const(c), _) => Node::Const(c.clone()),
                    _ => Node::Nullish(Box::new(l), Box::new(r)),
                },
                BinOp::Eq3 => match (&l, &r) {
                    (Node::Const(a), Node::Const(b)) => {
                        Node::Const(ConstVal::Bool(const_strict_eq(a, b)))
                    }
                    _ => Node::StrictEq(Box::new(l), Box::new(r)),
                },
                BinOp::Ne3 => match (&l, &r) {
                    (Node::Const(a), Node::Const(b)) => {
                        Node::Const(ConstVal::Bool(!const_strict_eq(a, b)))
                    }
                    _ => Node::Not(Box::new(Node::StrictEq(Box::new(l), Box::new(r)))),
                },
                BinOp::Eq2 => Node::LooseEq(Box::new(l), Box::new(r)),
                BinOp::Ne2 => Node::Not(Box::new(Node::LooseEq(Box::new(l), Box::new(r)))),
                BinOp::Lt => Node::Rel {
                    op: RelOp::Lt,
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
                BinOp::Le => Node::Rel {
                    op: RelOp::Le,
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
                BinOp::Gt => Node::Rel {
                    op: RelOp::Gt,
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
                BinOp::Ge => Node::Rel {
                    op: RelOp::Ge,
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
            }
        }
        Expr::Template(parts) => {
            let mut out = String::new();
            for p in parts {
                // 括号只影响可选链的短路边界，不改变常量性：`${(1)}` 与 `${1}`
                // 在 JS 等价，折叠前要剥掉 Group 才能识别内层常量。
                let mut node = build(p)?;
                while let Node::Group(inner) = node {
                    node = *inner;
                }
                match node {
                    Node::Const(ConstVal::Str(s)) => out.push_str(&s),
                    Node::Const(ConstVal::Num(n)) => {
                        out.push_str(&format_num(n));
                    }
                    Node::Const(ConstVal::Bool(b)) => {
                        out.push_str(if b { "true" } else { "false" })
                    }
                    Node::Const(ConstVal::Null) => out.push_str("null"),
                    Node::Const(ConstVal::Undefined) => out.push_str("undefined"),
                    _ => {
                        return Err(unsupported(
                            "模板字面量目前只支持常量片段，运行期拼接不在契约内",
                        ));
                    }
                }
            }
            Node::Const(ConstVal::Str(out.into()))
        }
        Expr::DateNew(arg) => Node::DateNew(match arg {
            Some(a) => Some(Box::new(build(a)?)),
            None => None,
        }),
        Expr::DateNow => Node::DateNow,
        Expr::MathFloor(inner) => Node::MathFloor(Box::new(build(inner)?)),
        Expr::Arrow { .. } => return Err(unsupported("回调只能出现在 `.some` 里")),
    })
}

/// Folds a member chain into `(root, segment list)`; returns `None` when the root is not
/// `item`/`params`/a local.
fn path_of(e: &Expr) -> Option<(PathBase, Vec<PathSeg>)> {
    fn walk(e: &Expr, segs: &mut Vec<PathSeg>) -> Option<PathBase> {
        match e {
            Expr::Member {
                base,
                name,
                optional,
            } => {
                if &**name == "length" {
                    return None;
                }
                let root = walk(base, segs)?;
                segs.push(PathSeg {
                    name: name.clone(),
                    optional: *optional,
                });
                Some(root)
            }
            Expr::Item => Some(PathBase::Item),
            Expr::Params => Some(PathBase::Params),
            Expr::Local(i) => Some(PathBase::Local(*i)),
            _ => None,
        }
    }
    let mut segs = Vec::new();
    let root = walk(e, &mut segs)?;
    if segs.is_empty() {
        return None;
    }
    Some((root, segs))
}

fn unsupported(msg: &str) -> Error {
    Error::new(ErrorKind::Unsupported, msg.to_string())
}

fn const_truthy(c: &ConstVal) -> bool {
    match c {
        ConstVal::Undefined | ConstVal::Null => false,
        ConstVal::Bool(b) => *b,
        ConstVal::Num(n) => *n != 0.0 && !n.is_nan(),
        ConstVal::Str(s) => !s.is_empty(),
    }
}

fn const_nullish(c: &ConstVal) -> bool {
    matches!(c, ConstVal::Undefined | ConstVal::Null)
}

fn const_strict_eq(a: &ConstVal, b: &ConstVal) -> bool {
    match (a, b) {
        (ConstVal::Undefined, ConstVal::Undefined) => true,
        (ConstVal::Null, ConstVal::Null) => true,
        (ConstVal::Bool(x), ConstVal::Bool(y)) => x == y,
        (ConstVal::Num(x), ConstVal::Num(y)) => x == y,
        (ConstVal::Str(x), ConstVal::Str(y)) => x == y,
        _ => false,
    }
}

/// JS number to string (`String(n)`).
///
/// Replicates the two ECMAScript boundaries: exponential notation when the decimal exponent
/// is `>= 21` or `<= -7` (`1e+21` / `1e-7`), fixed notation otherwise; `-0` prints `"0"`.
///
/// The shortest round-trip decimal mantissa comes straight from Rust's `{:e}`.
///
/// A known and extremely narrow edge: when the exact f64 value sits exactly between two
/// shortest decimal representations (the true value of `771558860699787.3` is `.25`),
/// ECMAScript picks the even mantissa (`.2`) while Rust picks the larger one (`.3`). About 5
/// in 20000 random f64 values hit this, and it only affects how the number renders as a
/// string; real predicates rarely compare template constants, so no high-precision
/// tie-breaking is introduced (it would cost the zero-dependency and hot-path budget).
pub(crate) fn format_num(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_string();
    }
    if n.is_infinite() {
        return if n > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if n == 0.0 {
        return "0".to_string();
    }
    let sci = format!("{n:e}");
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if !(-6..=20).contains(&exp) {
        let sign = if exp >= 0 { '+' } else { '-' };
        return format!("{mant}e{sign}{}", exp.abs());
    }
    plain_from_scientific(mant, exp)
}

/// Expands a `1.5e3`-shaped mantissa into fixed notation (called only when
/// `-6 <= exp <= 20`).
fn plain_from_scientific(mant: &str, exp: i32) -> String {
    let (sign, rest) = match mant.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", mant),
    };
    let digits: String = rest.chars().filter(|c| *c != '.').collect();
    let int_len = i64::from(exp) + 1;
    let body = if int_len <= 0 {
        format!("0.{}{digits}", "0".repeat((-int_len) as usize))
    } else if int_len as usize >= digits.len() {
        format!("{digits}{}", "0".repeat(int_len as usize - digits.len()))
    } else {
        let (head, tail) = digits.split_at(int_len as usize);
        format!("{head}.{tail}")
    };
    format!("{sign}{body}")
}

/// A literal array to a constant set. Elements must share one type (all strings or all
/// numbers).
fn const_set(items: &[Expr]) -> Result<ConstSet, Error> {
    // `[].includes(x)` 恒为 false：给一个空集，`hay` 照常求值（JS 也会先求右侧）
    if items.is_empty() {
        return Ok(ConstSet::from_strs(Vec::new()));
    }
    if items.iter().all(|it| matches!(it, Expr::Str(_))) {
        let mut strs = Vec::with_capacity(items.len());
        for it in items {
            if let Expr::Str(v) = it {
                strs.push(v.as_str().into());
            }
        }
        return Ok(ConstSet::from_strs(strs));
    }
    if items.iter().all(|it| matches!(it, Expr::Num(_))) {
        let mut ints = Vec::with_capacity(items.len());
        let mut nums = Vec::with_capacity(items.len());
        for it in items {
            let Expr::Num(n) = it else { continue };
            // 只有落在 i64 精确范围内的整数才走整数集：超出范围的 `as i64`
            // 会饱和，两个不同的大整数会塌成同一个值
            if n.fract() == 0.0 && n.abs() < 2f64.powi(63) {
                ints.push(*n as i64);
            }
            nums.push(*n);
        }
        if ints.len() == items.len() {
            return Ok(ConstSet::from_ints(ints));
        }
        return Ok(ConstSet::from_nums(nums));
    }
    Err(unsupported("字面量数组元素必须同类型（全字符串或全数字）"))
}

#[cfg(test)]
mod tests {
    use super::format_num;

    #[test]
    fn js_number_to_string_table() {
        // 期望值由 node 的 `String(n)` 生成
        let cases = [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (1.5, "1.5"),
            (-2.25, "-2.25"),
            (1e21, "1e+21"),
            (1.000001e21, "1.000001e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (1e-6, "0.000001"),
            (0.000001234, "0.000001234"),
            (9007199254740992.0, "9007199254740992"),
            (1e19, "10000000000000000000"),
            (9223372036854775808.0, "9223372036854776000"),
            (1e300, "1e+300"),
            (1e-300, "1e-300"),
            (0.1 + 0.2, "0.30000000000000004"),
        ];
        for (n, want) in cases {
            assert_eq!(format_num(n), want, "String({n})");
        }
        assert_eq!(format_num(f64::NAN), "NaN");
        assert_eq!(format_num(f64::INFINITY), "Infinity");
        assert_eq!(format_num(f64::NEG_INFINITY), "-Infinity");
    }
}
