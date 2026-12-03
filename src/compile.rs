//! 编译：语法树 → 节点树。
//!
//! 编译期做的事：
//!
//! 1. **路径预绑定**：`item.profile.code` 折成 `[item, "profile", "code"]`，求值不再切字符串；
//! 2. **字面量数组特化**：`["a","b"].includes(x)` → 编译期排序常量表（≤31 元素二分、≥32 哈希）；
//! 3. **常量折叠**：`!true`、`true && x` 之类直接折掉；
//! 4. **模板字面量**：仅当全部片段为常量时折叠为常量字符串；运行期片段按契约返回 `Unsupported`。
//!
//! 编译失败的表达式不会进 `Program`，因此求值路径可以假设结构合法。

use crate::ast::{BinOp, Binding, Expr, Global, Method, Program as Ast, Stmt as AstStmt};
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

/// 路径上的一段。
#[derive(Clone, Debug)]
pub(crate) struct PathSeg {
    /// 属性名
    pub name: Box<str>,
    /// 该段是否为 `?.`
    pub optional: bool,
}

/// 算术运算符。
#[derive(Clone, Copy, Debug)]
pub(crate) enum ArithOp {
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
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
    /// `parseInt(x[, radix])`；参数缺省时对齐 JS（`parseInt()` = NaN）
    ParseInt {
        arg: Box<Node>,
        radix: Option<Box<Node>>,
    },
    /// `Array.isArray(x)`
    IsArray(Box<Node>),
    /// 括号边界：求值期把内部的可选链短路哨兵归一成 `undefined`
    Group(Box<Node>),
    /// `!x`
    Not(Box<Node>),
    /// `&&`
    And(Box<Node>, Box<Node>),
    /// `||`
    Or(Box<Node>, Box<Node>),
    /// `??`：左值 null/undefined 时求右值，其余情况返回左值
    Nullish(Box<Node>, Box<Node>),
    /// `===`
    StrictEq(Box<Node>, Box<Node>),
    /// `==`
    LooseEq(Box<Node>, Box<Node>),
    /// `new Date()` / `new Date(x)`
    DateNew(Option<Box<Node>>),
    /// `Date.now()`
    DateNow,
    /// `.getTime()`：求值期要求基座是真正的 Date 对象，`?.` 可短路
    GetTime { base: Box<Node>, optional: bool },
    /// `Math.floor(x)`
    MathFloor(Box<Node>),
    /// 算术：`-` `*` `/`（数值域）
    Arith {
        op: ArithOp,
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    /// 关系比较
    Rel {
        op: RelOp,
        lhs: Box<Node>,
        rhs: Box<Node>,
    },
    /// 绑定语句
    Set { slot: u16, value: Box<Node> },
    /// 条件语句：条件取 JS 真值，只执行命中的那一支。
    ///
    /// 两支都是语句序列（赋值 / 嵌套 `if`），不含表达式求值结果——
    /// 谓词结果始终是 `Program::result`，`if` 不产生值。
    If {
        cond: Box<Node>,
        then: Box<[Node]>,
        otherwise: Box<[Node]>,
    },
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

/// 哪些槽位可能装的是 Date。
///
/// 槽位是扁平且可复用的，赋值还可能发生在任意分支里，所以这里做一次保守的不动点：
/// 只要某个槽位在**任何一条**语句里被赋过 Date（或别名指向已知 Date 槽位），就标记它。
/// 标记只用于拒绝 `===`/`!==`，不会影响其它运算——多标一个槽位最多让一条本就可疑的
/// 写法在编译期报错，不会放过真正的差异。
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
                if !mark.get(idx).copied().unwrap_or(false) && is_date_like(value, mark) {
                    if let Some(flag) = mark.get_mut(idx) {
                        *flag = true;
                        *changed = true;
                    }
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

/// 表达式的值是否可能为 Date：字面 `new Date(…)`、括号包裹、指向已标记槽位的别名，
/// 以及逻辑运算的结果——JS 的 `&&`/`||`/`??` 返回**操作数本身**而不是布尔值，
/// `var a = 1 && new Date(0)` 里 `a` 就是 Date；漏掉这条就会被 `a === b` 逃到求值期。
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

/// 语句里的表达式逐条做 Date 严格比较检查（含分支与条件）。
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

/// 表达式树里 `Date` 参与 `===`/`!==` 一律编译期拒绝。
///
/// 与 `build` 里对字面 `new Date(…)` 的检查同源，这里补上"经槽位逃逸"的那条路：
/// `var a = new Date(x); a === b` 在 AST 上看不到 `DateNew`，但值模型同样会把引用
/// 比较降成时刻比较。拒绝发生在编译期，调用方在启动阶段就能发现，而不是等到某一行
/// 求值时才报错。
fn reject_date_identity(e: &Expr, mark: &[bool]) -> Result<(), Error> {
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

/// 语句序列 → 步骤序列。分支体递归编译，保持与源码同样的执行顺序。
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
            // JS 的 Date 是对象：`d1 === d2` 比的是引用（恒 false），而本 crate 把
            // 日期降成数字，`===` 会变成比时刻——静默差一整个语义。要求改 `.getTime()`
            // 或关系比较，别让 `===` 悄悄换掉含义。
            //
            // 只有**两侧都是 Date** 才危险：Date 与原始值类型必不同，恒 false，值模型
            // 给出同一个答案，不必拒绝。`==` 在 JS 走 ToPrimitive，行为另算。
            if matches!(op, BinOp::Eq3 | BinOp::Ne3) && is_date_expr(lhs) && is_date_expr(rhs) {
                return Err(unsupported(
                    "Date 之间的 `===`/`!==` 在 JS 里是引用比较（恒 false），请改用 `>=`/`<` 或 `.getTime()`",
                ));
            }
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

/// AST 上是否为 Date 对象表达式（括号不算语义边界）。
///
/// `Date.now()` 返回的是数字，不是 Date 对象：`Date.now() === item.t` 是合法的
/// 数值比较，不能按 Date 引用比较拒绝。
fn is_date_expr(e: &Expr) -> bool {
    match e {
        Expr::DateNew(_) => true,
        Expr::Group(inner) => is_date_expr(inner),
        _ => false,
    }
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

/// JS 数字转字符串（`String(n)`）。
///
/// 复刻 ECMAScript 的两条边界：十进制指数 `>= 21` 或 `<= -7` 时用指数记法
/// （`1e+21` / `1e-7`），其余用普通的定点记法；`-0` 输出 `"0"`。
///
/// 最短往返的十进制尾数直接取自 Rust 的 `{:e}`。
///
/// 已知极窄边界：当 f64 精确值恰好落在两个最短十进制表示的中点时
/// （如 `771558860699787.3` 的真实值是 `.25`），ECMAScript 取偶数尾数（`.2`），
/// Rust 取较大的（`.3`）。这类值在 20000 个随机 f64 中约 5 个，且只影响
/// 数字的字符串展示；真实谓词通常不含模板常量数字比较，故不引入
/// 高精度的等距判定（那会牺牲零依赖与热路径开销）。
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

/// 把 `1.5e3` 形态的尾数展开成定点记法（只在 `-6 <= exp <= 20` 时调用）。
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

/// 字面量数组 → 常量集合。元素必须同类型（全字符串或全数字）。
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
