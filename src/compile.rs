//! 编译：语法树 → 节点树。
//!
//! 编译期做的事：
//!
//! 1. **路径预绑定**：`item.profile.code` 折成 `[item, "profile", "code"]`，求值不再切字符串；
//! 2. **字面量数组特化**：`["a","b"].includes(x)` → 编译期排序常量表（≤31 元素二分、≥32 哈希）；
//! 3. **常量折叠**：`!true`、`true && x` 之类直接折掉；
//! 4. **模板字面量**：仅当全部片段为常量时折叠为常量字符串（运行期拼接会在 M4 用 arena 补上）。
//!
//! 编译失败的表达式不会进 `Program`，因此求值路径可以假设结构合法。

#![allow(dead_code)]

use crate::ast::{BinOp, Binding, Expr, Global, Method, Program as Ast};
use crate::error::{Error, ErrorKind};
use crate::parser;
use crate::set::ConstSet;

/// 编译期常量。
#[derive(Clone, Debug)]
pub(crate) enum ConstVal {
    /// `undefined`
    Undefined,
    /// `null`
    Null,
    /// 布尔
    Bool(bool),
    /// 数字
    Num(f64),
    /// 字符串
    Str(Box<str>),
}

/// 路径根。
#[derive(Clone, Copy, Debug)]
pub(crate) enum PathBase {
    /// `item`
    Item,
    /// `params`
    Params,
    /// 槽位
    Local(u16),
}

impl PathBase {
    fn to_node(self) -> Node {
        match self {
            PathBase::Item => Node::Item,
            PathBase::Params => Node::Params,
            PathBase::Local(i) => Node::Local(i),
        }
    }
}

/// 路径上的一段。
#[derive(Clone, Debug)]
pub(crate) struct PathSeg {
    /// 属性名
    pub name: Box<str>,
    /// 该段是否为 `?.`
    pub optional: bool,
}

/// 关系运算符。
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

/// 节点树。求值只走这棵树，零分配。
#[derive(Debug)]
pub(crate) enum Node {
    /// 常量
    Const(ConstVal),
    /// `item`
    Item,
    /// `params`
    Params,
    /// 槽位
    Local(u16),
    /// 预绑定路径
    Path {
        base: PathBase,
        segs: Box<[PathSeg]>,
    },
    /// 动态基座上的成员访问
    Member {
        base: Box<Node>,
        name: Box<str>,
        optional: bool,
    },
    /// `.length`
    Length { base: Box<Node>, optional: bool },
    /// 下标访问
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
    /// 字面量数组上的 `.includes`
    ConstIncludes { set: ConstSet, hay: Box<Node> },
    /// `.some(x => expr)`
    Some {
        base: Box<Node>,
        slot: u16,
        body: Box<Node>,
        optional: bool,
    },
    /// `parseInt(x)`
    ParseInt(Box<Node>),
    /// `Array.isArray(x)`
    IsArray(Box<Node>),
    /// `!x`
    Not(Box<Node>),
    /// `&&`
    And(Box<Node>, Box<Node>),
    /// `||`
    Or(Box<Node>, Box<Node>),
    /// `===`
    StrictEq(Box<Node>, Box<Node>),
    /// `==`
    LooseEq(Box<Node>, Box<Node>),
    /// 关系比较
    Rel {
        op: RelOp,
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    /// 绑定语句
    Set { slot: u16, value: Box<Node> },
}

/// 编译产物。
#[derive(Debug)]
pub struct Program {
    pub(crate) steps: Box<[Node]>,
    pub(crate) result: Node,
    pub(crate) slots: u16,
}

/// 编译入口。
pub fn compile(src: &str) -> Result<Program, Error> {
    let ast = parser::parse(src)?;
    compile_ast(&ast)
}

fn compile_ast(ast: &Ast) -> Result<Program, Error> {
    let mut steps = Vec::with_capacity(ast.bindings.len());
    for Binding { slot, value } in &ast.bindings {
        let node = build(value)?;
        steps.push(Node::Set {
            slot: *slot,
            value: Box::new(node),
        });
    }
    let result = build(&ast.result)?;
    Ok(Program {
        steps: steps.into_boxed_slice(),
        result,
        slots: ast.slots,
    })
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
            let arg = args.first().ok_or_else(|| unsupported("方法缺少参数"))?;
            // 字面量数组特化：`["a","b"].includes(x)`
            if matches!(method, Method::Includes) {
                if let Expr::Array(items) = &**base {
                    return Ok(Node::ConstIncludes {
                        set: const_set(items)?,
                        hay: Box::new(build(arg)?),
                    });
                }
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
                Method::Includes | Method::IndexOf => Node::Call {
                    base: Box::new(build(base)?),
                    method: *method,
                    optional: *optional,
                    arg: Box::new(build(arg)?),
                },
            }
        }
        Expr::GlobalCall { global, args } => {
            let arg = args.first().ok_or_else(|| unsupported("调用缺少参数"))?;
            let inner = build(arg)?;
            match global {
                Global::ParseInt => Node::ParseInt(Box::new(inner)),
                Global::IsArray => Node::IsArray(Box::new(inner)),
            }
        }
        Expr::Not(inner) => {
            let node = build(inner)?;
            match node {
                Node::Const(c) => Node::Const(ConstVal::Bool(!const_truthy(&c))),
                other => Node::Not(Box::new(other)),
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            let l = build(lhs)?;
            let r = build(rhs)?;
            match op {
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
                match build(p)? {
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
                            "模板字面量目前只支持常量片段（运行期拼接在 M4 补上）",
                        ));
                    }
                }
            }
            Node::Const(ConstVal::Str(out.into()))
        }
        Expr::Arrow { .. } => return Err(unsupported("回调只能出现在 `.some` 里")),
    })
}

/// 把成员链折成 `(根, 段列表)`；根不是 `item`/`params`/局部变量时返回 `None`。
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

/// JS 数字转字符串（整数不带 `.0`）。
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
    if n.fract() == 0.0 && n.abs() < 1e21 {
        return format!("{}", n as i64);
    }
    format!("{n}")
}

/// 字面量数组 → 常量集合。元素必须同类型（全字符串或全数字）。
fn const_set(items: &[Expr]) -> Result<ConstSet, Error> {
    if items.is_empty() {
        return Err(unsupported("空数组字面量只能用于 `.includes`"));
    }
    if items.iter().all(|it| matches!(it, Expr::Str(_))) {
        let mut strs = Vec::with_capacity(items.len());
        for it in items {
            let Expr::Str(v) = it else { unreachable!() };
            strs.push(v.as_str().into());
        }
        return Ok(ConstSet::from_strs(strs));
    }
    if items.iter().all(|it| matches!(it, Expr::Num(_))) {
        let mut ints = Vec::with_capacity(items.len());
        let mut nums = Vec::with_capacity(items.len());
        for it in items {
            let Expr::Num(n) = it else { unreachable!() };
            if n.fract() == 0.0 {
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
