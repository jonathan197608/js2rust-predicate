//! The Pratt parser: turns the token stream into a syntax tree while enforcing the syntax
//! contract.
//!
//! Out-of-contract syntax answers `Unsupported` (with an offset) right here, instead of
//! surfacing only at evaluation time.

use crate::ast::{BinOp, Binding, Expr, Global, Method, Program, Stmt};
use crate::error::{Error, ErrorKind};
use crate::lexer::{Lexer, Op, Seg, Tok, Token};

/// Node-count limit, so a hostile expression cannot stall compilation.
const MAX_NODES: usize = 1024;
/// Nesting-depth limit.
const MAX_DEPTH: u32 = 32;
/// Slot limit (`const` bindings plus `.some` callback parameters).
const MAX_SLOTS: u16 = 16;
/// Limit on the number of segments in a single access chain.
///
/// `postfix()` parses `.a` / `[i]` / `?.a` chains in a loop, so `MAX_DEPTH` does not cover
/// them; yet `compile::build` recurses over a left-leaning `Member`/`Index` tree. Without a
/// cap, a 1000-segment chain overflows the stack of a 2 MiB worker thread (abort, which
/// `catch_unwind` cannot intercept). Real predicates never approach 64 segments, and going
/// beyond returns `Limit` explicitly.
const MAX_CHAIN_SEGS: usize = 64;

/// The parse entry point.
pub(crate) fn parse(src: &str) -> Result<Program, Error> {
    Parser::new(src)?.program()
}

struct Parser<'a> {
    toks: Vec<Token<'a>>,
    pos: usize,
    /// Scope stack: name → slot. Lookup starts at the tail, so later scopes shadow outer
    /// bindings of the same name.
    locals: Vec<(String, u16)>,
    /// `var` name → slot. A repeated `var` declaration reuses the same slot (function
    /// scope).
    var_slots: Vec<(String, u16)>,
    /// Slots held by `const`: an assignment statement hitting one of them is a syntax error
    /// (`const` is not writable).
    const_slots: Vec<u16>,
    /// Total slots allocated so far (monotonic), which becomes `Program::slots`.
    next_slot: u16,
    nodes: usize,
    depth: u32,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Result<Self, Error> {
        Ok(Self {
            toks: Lexer::new(src).tokenize()?,
            pos: 0,
            locals: Vec::new(),
            var_slots: Vec::new(),
            const_slots: Vec::new(),
            next_slot: 0,
            nodes: 0,
            depth: 0,
        })
    }

    // ---- 游标 ----

    fn peek(&self) -> &Tok<'a> {
        const EOF: Tok<'static> = Tok::Eof;
        self.toks.get(self.pos).map_or(&EOF, |t| &t.tok)
    }

    fn peek_at(&self, n: usize) -> Option<&Tok<'a>> {
        self.toks.get(self.pos + n).map(|t| &t.tok)
    }

    /// Whether a physical newline was crossed before the current token (the ASI criterion).
    fn newline_before(&self) -> bool {
        self.toks.get(self.pos).is_some_and(|t| t.newline_before)
    }

    fn offset(&self) -> usize {
        self.toks
            .get(self.pos)
            .or_else(|| self.toks.last())
            .map_or(0, |t| t.offset)
    }

    fn bump(&mut self) {
        if !matches!(self.peek(), Tok::Eof) {
            self.pos += 1;
        }
    }

    // ---- 错误 ----

    fn syntax(&self, msg: &str) -> Error {
        Error::new(ErrorKind::Syntax, msg.to_string()).with_offset(self.offset())
    }

    fn unsupported(&self, msg: &str) -> Error {
        Error::new(ErrorKind::Unsupported, msg.to_string()).with_offset(self.offset())
    }

    fn limit(&self, msg: &str) -> Error {
        Error::new(ErrorKind::Limit, msg.to_string()).with_offset(self.offset())
    }

    fn node(&mut self) -> Result<(), Error> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.limit("节点数超过 1024"));
        }
        Ok(())
    }

    fn alloc_slot(&mut self, name: String) -> Result<u16, Error> {
        if self.next_slot >= MAX_SLOTS {
            return Err(self.limit("槽位数超过 16"));
        }
        let slot = self.next_slot;
        self.next_slot += 1;
        self.locals.push((name, slot));
        Ok(slot)
    }

    /// Finds a slot by name, walking the scope stack backwards so inner bindings shadow
    /// outer ones.
    fn lookup(&self, name: &str) -> Option<u16> {
        self.locals
            .iter()
            .rev()
            .find(|(n, _)| n.as_str() == name)
            .map(|&(_, slot)| slot)
    }

    // ---- 顶层 ----

    fn program(&mut self) -> Result<Program, Error> {
        let mut steps = Vec::new();
        while let Tok::Ident(next) = *self.peek() {
            match next {
                "const" | "let" | "var" => {
                    self.bump();
                    for binding in self.decl(next)? {
                        steps.push(Stmt::Bind(binding));
                    }
                }
                "if" => steps.push(self.if_stmt()?),
                // 语句级赋值：标识符后面紧跟 `=`（`==`/`===` 属表达式，留给 result）
                _ if self.starts_assignment() => steps.push(self.assign_stmt()?),
                _ => break,
            }
        }
        let result = self.expr()?;
        if matches!(self.peek(), Tok::Semi) {
            self.bump();
        }
        // 语句级的多余记号分两类：`=>`、逗号是 JS 语法但契约外，报 Unsupported；
        // 其余（两个表达式挨着、括号没配平等）才是真的写错了。
        match self.peek() {
            Tok::Eof => {}
            Tok::Arrow => {
                return Err(self.unsupported("箭头函数只支持 `.some(x => expr)` 里的形态"));
            }
            Tok::Comma => return Err(self.unsupported("逗号运算符不支持")),
            _ => return Err(self.syntax("表达式之后出现多余记号")),
        }
        Ok(Program {
            steps,
            result,
            slots: self.next_slot,
        })
    }

    /// Whether the next tokens start an assignment statement (a declared name followed by
    /// `=`).
    fn starts_assignment(&self) -> bool {
        matches!(self.peek(), Tok::Ident(name) if self.lookup(name).is_some())
            && matches!(self.peek_at(1), Some(Tok::Op(Op::Assign)))
    }

    /// `x = expr`, ended by a semicolon or ASI.
    fn assign_stmt(&mut self) -> Result<Stmt, Error> {
        let name = match self.peek() {
            Tok::Ident(n) => n.to_string(),
            _ => return Err(self.syntax("赋值缺少目标")),
        };
        let Some(slot) = self.lookup(&name) else {
            return Err(self.unsupported(&format!(
                "赋值目标 `{name}` 未声明（先在语句开头用 var/let 声明）"
            )));
        };
        if self.const_slots.contains(&slot) {
            return Err(self.syntax("不能给 `const` 绑定赋值"));
        }
        self.bump();
        self.bump();
        let value = self.expr()?;
        self.end_stmt()?;
        self.node()?;
        Ok(Stmt::Assign { slot, value })
    }

    /// `if (cond) <branch> [else <branch>]`.
    fn if_stmt(&mut self) -> Result<Stmt, Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(self.limit("嵌套层数超过 32"));
        }
        self.node()?;
        self.bump();
        if !matches!(self.peek(), Tok::LParen) {
            return Err(self.syntax("`if` 后缺少 `(`"));
        }
        self.bump();
        let cond = self.expr()?;
        if !matches!(self.peek(), Tok::RParen) {
            return Err(self.syntax("`if` 的条件缺少 `)`"));
        }
        self.bump();
        let then = self.branch()?;
        let otherwise = if matches!(self.peek(), Tok::Ident("else")) {
            self.bump();
            if matches!(self.peek(), Tok::Ident("if")) {
                vec![self.if_stmt()?]
            } else {
                self.branch()?
            }
        } else {
            Vec::new()
        };
        self.depth -= 1;
        Ok(Stmt::If {
            cond,
            then,
            otherwise,
        })
    }

    /// A branch body: `{ … }` or a single statement (including `else if` chains).
    fn branch(&mut self) -> Result<Vec<Stmt>, Error> {
        if matches!(self.peek(), Tok::LBrace) {
            self.bump();
            let mut out = Vec::new();
            while !matches!(self.peek(), Tok::RBrace) {
                if matches!(self.peek(), Tok::Eof) {
                    return Err(self.syntax("分支块未闭合"));
                }
                out.push(self.branch_stmt()?);
            }
            self.bump();
            Ok(out)
        } else {
            Ok(vec![self.branch_stmt()?])
        }
    }

    /// The statements a branch may contain: assignments and nested `if`.
    ///
    /// Declarations are rejected inside a branch: slots are allocated once at compile time,
    /// and `var` hoisting plus block-scoped `let` shadowing cannot be expressed equivalently
    /// in a flat slot model. An explicit error beats silently changing semantics.
    fn branch_stmt(&mut self) -> Result<Stmt, Error> {
        match self.peek() {
            Tok::Ident("const") | Tok::Ident("let") | Tok::Ident("var") => {
                Err(self.unsupported("分支内不支持声明（声明请写在 `if` 之前，分支内只做赋值）"))
            }
            Tok::Ident("if") => self.if_stmt(),
            Tok::Ident(_) if self.starts_assignment() => self.assign_stmt(),
            _ => Err(self.unsupported("分支内只支持赋值与嵌套 `if`")),
        }
    }

    /// Statement end: a semicolon, the following `}`, or an ASI newline all end it.
    fn end_stmt(&mut self) -> Result<(), Error> {
        if matches!(self.peek(), Tok::Semi) {
            self.bump();
            Ok(())
        } else if matches!(self.peek(), Tok::RBrace) || self.newline_before() {
            Ok(())
        } else {
            Err(self.syntax("语句缺少 `;`"))
        }
    }

    fn decl(&mut self, kw: &str) -> Result<Vec<Binding>, Error> {
        let name = match self.peek() {
            Tok::Ident(n) => n.to_string(),
            _ => return Err(self.syntax("声明后缺少变量名")),
        };
        if is_reserved_decl_name(&name) {
            return Err(self.syntax("不能声明保留名"));
        }
        let existing = self
            .locals
            .iter()
            .rev()
            .find(|(n, _)| n.as_str() == name)
            .map(|&(_, slot)| slot);
        let mut out = Vec::new();
        let slot = if kw == "var" {
            match existing {
                Some(slot) => {
                    // `var` 允许重复声明，但必须仍是 var 绑定；覆盖 const/let 是 SyntaxError。
                    if !self.var_slots.iter().any(|(n, _)| n.as_str() == name) {
                        return Err(self.syntax("`var` 不能覆盖同作用域的 `const`/`let`"));
                    }
                    slot
                }
                None => {
                    let slot = self.alloc_slot(name.clone())?;
                    self.var_slots.push((name, slot));
                    // 先写入 undefined，模拟 var 提升：`var a = a` 读到 undefined，
                    // 而不是未初始化错误。
                    out.push(Binding {
                        slot,
                        value: Expr::Undefined,
                    });
                    slot
                }
            }
        } else {
            // `const`/`let` 重复声明在 JS 里是语法错误
            if existing.is_some() {
                return Err(self.syntax("重复声明（`const`/`let` 不许重复，换名或改用 `var`）"));
            }
            let slot = self.alloc_slot(name)?;
            if kw == "const" {
                self.const_slots.push(slot);
            }
            slot
        };
        self.bump();
        if !matches!(self.peek(), Tok::Op(Op::Assign)) {
            return Err(self.syntax("声明缺少 `=`"));
        }
        self.bump();
        let value = self.expr()?;
        // 声明以分号或 ASI 换行结束：`const a = 1` 换行后写下一句是合法的，
        // 同一行的 `const a = 1 a === 1` 是语法错误。词法器给了换行事实，
        // 两种情形才能同时判对（否则要么放过错的、要么拒掉对）。
        if matches!(self.peek(), Tok::Semi) {
            self.bump();
        } else if !self.newline_before() {
            return Err(self.syntax("声明缺少 `;`"));
        }
        out.push(Binding { slot, value });
        for _ in 0..out.len() {
            self.node()?;
        }
        Ok(out)
    }

    // ---- 表达式 ----

    fn expr(&mut self) -> Result<Expr, Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(self.limit("嵌套层数超过 32"));
        }
        let out = self.binary(1);
        self.depth -= 1;
        out
    }

    fn binary(&mut self, min_prec: u8) -> Result<Expr, Error> {
        let mut lhs = self.unary()?;
        let mut ops = 0usize;
        while let Some((op, prec)) = self.peek_binop()? {
            // 同层左结合运算符也会构造左倾树，`build()` 对它递归下降。
            // 与 postfix 链同理，必须在解析期截断，否则长链让工作线程 abort。
            ops += 1;
            if ops > MAX_CHAIN_SEGS {
                return Err(self.limit("同层运算符链超过 64 段"));
            }
            if prec < min_prec {
                break;
            }
            // JS 规定 `??` 不能与 `&&`/`||` 在同层直接混用（SyntaxError），
            // 只能靠括号分层。这里按同样规则拒绝，避免"看起来能跑、语义随实现漂移"。
            if let Some(bare) = bare_logical(&lhs) {
                if op == BinOp::Nullish && bare != BinOp::Nullish {
                    return Err(self.syntax("`??` 不能与 `&&`/`||` 直接混用，请加括号"));
                }
                if op != BinOp::Nullish && bare == BinOp::Nullish {
                    return Err(self.syntax("`??` 不能与 `&&`/`||` 直接混用，请加括号"));
                }
            }
            self.bump();
            let rhs = self.binary(prec + 1)?;
            if op == BinOp::Nullish && bare_logical(&rhs).is_some() {
                return Err(self.syntax("`??` 不能与 `&&`/`||` 直接混用，请加括号"));
            }
            self.node()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn peek_binop(&self) -> Result<Option<(BinOp, u8)>, Error> {
        Ok(Some(match self.peek() {
            Tok::Op(Op::OrOr) => (BinOp::Or, 1),
            // `??` 与 `||` 同级：这样 `a ?? b ?? c` 自然左结合，
            // 而 `a ?? b || c` 会在 `binary()` 的混用检查里被拒。
            Tok::Op(Op::Nullish) => (BinOp::Nullish, 1),
            Tok::Op(Op::AndAnd) => (BinOp::And, 2),
            Tok::Op(Op::Eq3) => (BinOp::Eq3, 3),
            Tok::Op(Op::Ne3) => (BinOp::Ne3, 3),
            Tok::Op(Op::Eq2) => (BinOp::Eq2, 3),
            Tok::Op(Op::Ne2) => (BinOp::Ne2, 3),
            Tok::Op(Op::Minus) => (BinOp::Sub, 5),
            Tok::Op(Op::Star) => (BinOp::Mul, 6),
            Tok::Op(Op::Slash) => (BinOp::Div, 6),
            Tok::Op(Op::Lt) => (BinOp::Lt, 4),
            Tok::Op(Op::Le) => (BinOp::Le, 4),
            Tok::Op(Op::Gt) => (BinOp::Gt, 4),
            Tok::Op(Op::Ge) => (BinOp::Ge, 4),
            Tok::Ident("instanceof" | "in" | "of") => {
                return Err(self.unsupported("不支持 `instanceof` / `in`"));
            }
            Tok::Op(Op::Assign) => return Err(self.unsupported("赋值语句")),
            // `+` 在 JS 里是数值加法还是字符串拼接取决于运行期类型，契约外；
            // `%` 与 `+=` 同理，不在谓词的用法里。
            Tok::Op(Op::Plus | Op::Percent) => {
                return Err(self.unsupported("只支持 `-` `*` `/` 三种算术运算"));
            }
            _ => return Ok(None),
        }))
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        match self.peek() {
            Tok::Bang => {
                // `!` 链此前绕过了 `expr()` 的深度计数：1024 个节点上限要等递归
                // 返回时才逐个计入，栈已经先溢出了。递归前先记账。
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    self.depth -= 1;
                    return Err(self.limit("嵌套层数超过 32"));
                }
                self.bump();
                let inner = self.unary();
                self.depth -= 1;
                let inner = inner?;
                self.node()?;
                Ok(Expr::Not(Box::new(inner)))
            }
            Tok::Op(Op::Minus) => match self.peek_at(1) {
                Some(Tok::Num(v)) => {
                    let v = -*v;
                    self.bump();
                    self.bump();
                    self.node()?;
                    Ok(Expr::Num(v))
                }
                // `-Infinity`：一元负号作用于全局常量
                Some(Tok::Ident("Infinity")) => {
                    self.bump();
                    self.bump();
                    self.node()?;
                    Ok(Expr::Num(f64::NEG_INFINITY))
                }
                // `--x` 是 JS 的递减（需要赋值目标），明确拒绝，不解析成 -(-x)
                Some(Tok::Op(Op::Minus)) => Err(self.unsupported("`--x` 是递减运算，契约外")),
                // 一元负号泛化：`-x` ≡ `0 - x`（求值期走 ToNumber 取负，
                // `-'5'` → -5、`-null` → 0、`-[1]` → -1，与 JS ToNumeric 一致）
                _ => {
                    self.bump();
                    self.depth += 1;
                    if self.depth > MAX_DEPTH {
                        self.depth -= 1;
                        return Err(self.limit("嵌套层数超过 32"));
                    }
                    let inner = self.unary();
                    self.depth -= 1;
                    let inner = inner?;
                    self.node()?;
                    Ok(Expr::Binary {
                        op: BinOp::Sub,
                        lhs: Box::new(Expr::Num(0.0)),
                        rhs: Box::new(inner),
                    })
                }
            },
            _ => self.postfix(),
        }
    }

    fn postfix(&mut self) -> Result<Expr, Error> {
        let mut e = self.primary()?;
        let mut segs = 0usize;
        loop {
            // 链段在 `build()` 里是递归下降；必须在解析期截断，否则工作线程的
            // 小栈上会 abort（而不是返回可捕获的 `Limit`）。
            if matches!(self.peek(), Tok::Dot | Tok::OptDot | Tok::LBracket) {
                segs += 1;
                if segs > MAX_CHAIN_SEGS {
                    return Err(self.limit("单条访问链超过 64 段"));
                }
            }
            match self.peek() {
                Tok::Dot => {
                    self.bump();
                    e = self.member_tail(e, false)?;
                }
                Tok::OptDot => {
                    self.bump();
                    // `?.[i]`：可选下标。基座为 null/undefined 时短路成 undefined
                    if matches!(self.peek(), Tok::LBracket) {
                        self.bump();
                        let index = self.expr()?;
                        if !matches!(self.peek(), Tok::RBracket) {
                            return Err(self.syntax("下标未闭合"));
                        }
                        self.bump();
                        self.node()?;
                        e = Expr::Index {
                            base: Box::new(e),
                            index: Box::new(index),
                            optional: true,
                        };
                    } else {
                        e = self.member_tail(e, true)?;
                    }
                }
                Tok::LBracket => {
                    self.bump();
                    let index = self.expr()?;
                    if !matches!(self.peek(), Tok::RBracket) {
                        return Err(self.syntax("下标未闭合"));
                    }
                    self.bump();
                    self.node()?;
                    e = Expr::Index {
                        base: Box::new(e),
                        index: Box::new(index),
                        optional: false,
                    };
                }
                Tok::LParen => {
                    return Err(self.unsupported("只支持白名单方法调用"));
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn member_tail(&mut self, base: Expr, optional: bool) -> Result<Expr, Error> {
        let name = match self.peek() {
            Tok::Ident(n) => n.to_string(),
            Tok::LParen => return Err(self.unsupported("不支持可选调用 `f?.()`")),
            _ => return Err(self.syntax("`.` 之后缺少属性名")),
        };
        self.bump();
        if matches!(self.peek(), Tok::LParen) {
            let method = match name.as_str() {
                "includes" => Method::Includes,
                "indexOf" => Method::IndexOf,
                "some" => Method::Some,
                "startsWith" => Method::StartsWith,
                "endsWith" => Method::EndsWith,
                "getTime" => Method::GetTime,
                other => return Err(self.unsupported(&format!("方法 `.{other}` 不在白名单"))),
            };
            self.bump();
            // `.getTime()` 不收参数：直接吃掉 `)`，编译期再校验基座是 Date 表达式
            let args = if method == Method::GetTime {
                if !matches!(self.peek(), Tok::RParen) {
                    return Err(self.unsupported("`.getTime()` 不接受参数"));
                }
                self.bump();
                Vec::new()
            } else {
                self.call_args(method)?
            };
            self.node()?;
            return Ok(Expr::Call {
                base: Box::new(base),
                method,
                optional,
                args,
            });
        }
        self.node()?;
        Ok(Expr::Member {
            base: Box::new(base),
            name: name.into_boxed_str(),
            optional,
        })
    }

    fn call_args(&mut self, method: Method) -> Result<Vec<Expr>, Error> {
        let mut args = Vec::new();
        if matches!(self.peek(), Tok::RParen) {
            return Err(self.syntax("调用缺少参数"));
        }
        match method {
            Method::Some => {
                let param = match self.peek() {
                    Tok::Ident(n) => n.to_string(),
                    _ => return Err(self.unsupported("`.some` 只支持 `x => expr` 形式")),
                };
                // 与 JS 一致：保留字与字面量不能作形参名（Node 会报 SyntaxError）。
                if is_reserved_word(&param) {
                    return Err(self.syntax(&format!("`{param}` 不能作回调形参名")));
                }
                self.bump();
                if !matches!(self.peek(), Tok::Arrow) {
                    return Err(self.unsupported("`.some` 只支持 `x => expr` 形式"));
                }
                self.bump();
                // 回调参数只活在回调体内：退出时弹栈，避免泄漏到外层作用域
                let mark = self.locals.len();
                let slot = self.alloc_slot(param)?;
                let body = self.expr()?;
                self.locals.truncate(mark);
                self.node()?;
                args.push(Expr::Arrow {
                    slot,
                    body: Box::new(body),
                });
            }
            _ => args.push(self.expr()?),
        }
        if !matches!(self.peek(), Tok::RParen) {
            return Err(match method {
                Method::StartsWith => self.unsupported("`.startsWith` 只支持一个参数"),
                Method::EndsWith => self.unsupported("`.endsWith` 只支持一个参数"),
                _ => self.unsupported("不支持多参数调用"),
            });
        }
        self.bump();
        Ok(args)
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        self.node()?;
        let tok = self.peek().clone();
        match tok {
            Tok::Num(v) => {
                self.bump();
                Ok(Expr::Num(v))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(Expr::Str(s.into_owned()))
            }
            Tok::Tpl(segs) => {
                self.bump();
                self.template(segs)
            }
            Tok::LParen => {
                self.bump();
                let inner = self.expr()?;
                // `(a, b)` 是逗号运算符：契约外，不是括号没闭合
                if matches!(self.peek(), Tok::Comma) {
                    return Err(self.unsupported("逗号运算符不支持"));
                }
                if !matches!(self.peek(), Tok::RParen) {
                    return Err(self.syntax("括号未闭合"));
                }
                self.bump();
                // 括号打断可选链的短路传播，必须保留成显式节点
                self.node()?;
                Ok(Expr::Group(Box::new(inner)))
            }
            Tok::LBracket => {
                self.bump();
                self.array()
            }
            Tok::LBrace => Err(self.unsupported("对象字面量")),
            Tok::Op(Op::Slash) => Err(self.unsupported("正则字面量 / 除法")),
            // 同一次门禁里最容易出现的三种「JS 合法、契约外」形态，逐个点名：
            // 一元 `+`（ToNumber）、箭头函数、逗号运算符。
            Tok::Op(Op::Plus) => {
                Err(self.unsupported("一元 `+` 不支持（需要 ToNumber 时用 `Number` 之外的写法）"))
            }
            Tok::Arrow => Err(self.unsupported("箭头函数只支持 `.some(x => expr)` 里的形态")),
            Tok::Comma => Err(self.unsupported("逗号运算符不支持")),
            Tok::Ident(name) => self.ident(name),
            _ => Err(self.syntax("意外的记号")),
        }
    }

    fn ident(&mut self, name: &'a str) -> Result<Expr, Error> {
        // 局部绑定（`.some` 回调参数、`const` 变量）优先于根名与内建名：
        // JS 里 `some(item => item.id === 2)` 的 `item` 是元素，不是行数据。
        // 但 `null`/`true`/`false` 是保留字面量，不能作回调形参（调用方已在 call_args 拒绝）。
        if let Some(i) = self.lookup(name) {
            self.bump();
            return Ok(Expr::Local(i));
        }
        match name {
            "true" => {
                self.bump();
                Ok(Expr::Bool(true))
            }
            "false" => {
                self.bump();
                Ok(Expr::Bool(false))
            }
            "null" => {
                self.bump();
                Ok(Expr::Null)
            }
            "undefined" => {
                self.bump();
                Ok(Expr::Undefined)
            }
            // JS 全局只读数值常量（可作普通值比较：`x !== NaN`、`1/0 === Infinity`）
            "NaN" => {
                self.bump();
                Ok(Expr::Num(f64::NAN))
            }
            "Infinity" => {
                self.bump();
                Ok(Expr::Num(f64::INFINITY))
            }
            "item" => {
                self.bump();
                Ok(Expr::Item)
            }
            "params" => {
                self.bump();
                Ok(Expr::Params)
            }
            "parseInt" => {
                self.bump();
                // `parseInt(str[, radix])`：radix 有真实语义（第二参），第三个起 JS 忽略；
                // 零参也合法（`parseInt()` = NaN，undefined 参数）
                let args = self.global_call_args()?;
                self.node()?;
                Ok(Expr::GlobalCall {
                    global: Global::ParseInt,
                    args,
                })
            }
            "Array" => {
                self.bump();
                if !matches!(self.peek(), Tok::Dot) {
                    return Err(self.unsupported("只支持 `Array.isArray(x)`"));
                }
                self.bump();
                match self.peek() {
                    Tok::Ident("isArray") => self.bump(),
                    _ => return Err(self.unsupported("只支持 `Array.isArray(x)`")),
                }
                let args = self.global_call_args()?;
                self.node()?;
                Ok(Expr::GlobalCall {
                    global: Global::IsArray,
                    args,
                })
            }
            "typeof" | "function" | "this" | "delete" | "void" | "await" | "yield" | "class"
            | "while" | "for" | "if" | "return" | "instanceof" | "in" => {
                Err(self.unsupported(&format!("不支持关键字 `{name}`")))
            }
            "Date" => self.date_builtin(),
            "Math" => self.math_builtin(),
            "new" => self.new_expr(),
            "JSON" | "String" | "Number" | "Boolean" | "Object" | "RegExp" => {
                Err(self.unsupported(&format!("不支持内置对象 `{name}`")))
            }
            _ => match self.lookup(name) {
                Some(i) => {
                    self.bump();
                    Ok(Expr::Local(i))
                }
                None => Err(self.unsupported(&format!("未声明的标识符 `{name}`"))),
            },
        }
    }

    /// `Date.now()`. Any other `Date.*` member or `Date['now']` is out of contract.
    fn date_builtin(&mut self) -> Result<Expr, Error> {
        self.bump();
        if !matches!(self.peek(), Tok::Dot) {
            return Err(self.unsupported("只支持 `Date.now()`"));
        }
        self.bump();
        match self.peek() {
            Tok::Ident("now") => {
                self.bump();
                if !matches!(self.peek(), Tok::LParen) {
                    return Err(self.syntax("调用缺少 `(`"));
                }
                self.bump();
                if !matches!(self.peek(), Tok::RParen) {
                    return Err(self.unsupported("`Date.now()` 不接受参数"));
                }
                self.bump();
                self.node()?;
                Ok(Expr::DateNow)
            }
            _ => Err(self.unsupported("只支持 `Date.now()`")),
        }
    }

    /// `Math.floor(x)`. Other `Math.*` members are out of contract (`ceil`/`round` are
    /// expected to be precomputed by the caller).
    fn math_builtin(&mut self) -> Result<Expr, Error> {
        self.bump();
        if !matches!(self.peek(), Tok::Dot) {
            return Err(self.unsupported("只支持 `Math.floor(x)`"));
        }
        self.bump();
        match self.peek() {
            Tok::Ident("floor") => {
                self.bump();
            }
            _ => return Err(self.unsupported("只支持 `Math.floor(x)`")),
        }
        // JS 的 Math.floor 只用第一个参数、忽略其余（`Math.floor(3.7, 99)` = 3）；
        // 与 `parseInt(str, radix)` 不同——那里第二参有真实语义，仍单参白名单。
        let first = self.floor_args()?;
        self.node()?;
        Ok(Expr::MathFloor(Box::new(first)))
    }

    /// The argument list of `Math.floor`: no argument → undefined → NaN, extra arguments
    /// are ignored (JS semantics).
    fn floor_args(&mut self) -> Result<Expr, Error> {
        let args = self.global_call_args()?;
        Ok(args.into_iter().next().unwrap_or(Expr::Undefined))
    }

    /// The argument list of a global call: no arguments, comma separation and a trailing
    /// comma are supported (JS allows `f(1,)`). Each argument is charged to the node budget
    /// separately, so an over-deep expression returns `Limit` during parsing.
    fn global_call_args(&mut self) -> Result<Vec<Expr>, Error> {
        if !matches!(self.peek(), Tok::LParen) {
            return Err(self.syntax("调用缺少 `(`"));
        }
        self.bump();
        let mut args = Vec::new();
        loop {
            if matches!(self.peek(), Tok::RParen) {
                break;
            }
            let a = self.expr()?;
            self.node()?;
            args.push(a);
            match self.peek() {
                Tok::Comma => {
                    self.bump();
                    // 尾逗号：`f(1,)` 合法，下一轮直接命中 RParen
                }
                Tok::RParen => break,
                _ => return Err(self.syntax("括号未闭合")),
            }
        }
        self.bump(); // RParen
        Ok(args)
    }

    /// `new Date(...)`: no argument takes the current instant, one argument is parsed per
    /// the contract, and anything else is out of contract.
    fn new_expr(&mut self) -> Result<Expr, Error> {
        self.bump();
        match self.peek() {
            Tok::Ident("Date") => {
                self.bump();
            }
            _ => return Err(self.unsupported("只支持 `new Date(...)`")),
        }
        // 局部 `Date` 会遮蔽内建，`new Date()` 的语义就无法静态确定
        if self.lookup("Date").is_some() {
            return Err(self.unsupported("`Date` 被局部变量遮蔽"));
        }
        if !matches!(self.peek(), Tok::LParen) {
            return Err(self.syntax("调用缺少 `(`"));
        }
        self.bump();
        if matches!(self.peek(), Tok::RParen) {
            self.bump();
            self.node()?;
            return Ok(Expr::DateNew(None));
        }
        let arg = self.expr()?;
        if !matches!(self.peek(), Tok::RParen) {
            return Err(self.unsupported("`new Date` 只收一个字符串/数字参数（年月日形式契约外）"));
        }
        self.bump();
        self.node()?;
        Ok(Expr::DateNew(Some(Box::new(arg))))
    }

    fn array(&mut self) -> Result<Expr, Error> {
        let mut items = Vec::new();
        if matches!(self.peek(), Tok::RBracket) {
            self.bump();
            self.node()?;
            return Ok(Expr::Array(items));
        }
        loop {
            items.push(self.expr()?);
            if matches!(self.peek(), Tok::Comma) {
                self.bump();
                if matches!(self.peek(), Tok::RBracket) {
                    break;
                }
                continue;
            }
            break;
        }
        if !matches!(self.peek(), Tok::RBracket) {
            return Err(self.syntax("数组字面量未闭合"));
        }
        self.bump();
        self.node()?;
        Ok(Expr::Array(items))
    }

    fn template(&mut self, segs: Vec<Seg<'a>>) -> Result<Expr, Error> {
        let mut parts = Vec::new();
        for seg in segs {
            match seg {
                Seg::Lit(s) => {
                    self.node()?;
                    parts.push(Expr::Str(s.into_owned()));
                }
                Seg::Src { src, offset } => {
                    let inner = self.sub_expr(src, offset)?;
                    parts.push(inner);
                }
            }
        }
        self.node()?;
        Ok(Expr::Template(parts))
    }

    /// Parses template-interpolation source as a standalone expression and maps offsets
    /// back to the original text.
    fn sub_expr(&mut self, src: &'a str, offset: usize) -> Result<Expr, Error> {
        let mut sub = Parser::new(src).map_err(|e| e.shift(offset))?;
        sub.locals = self.locals.clone();
        // 插值不是新作用域：深度、节点预算与槽位计数必须接着主解析器用，
        // 否则嵌套模板能把计数清零，绕过上限把栈打穿；槽位少报则会让
        // 插值里 `.some` 的参数写到 `Program::slots` 之外
        sub.depth = self.depth;
        sub.nodes = self.nodes;
        sub.next_slot = self.next_slot;
        let inner = sub.expr().map_err(|e| e.shift(offset))?;
        self.nodes = sub.nodes;
        self.next_slot = sub.next_slot;
        if !matches!(sub.peek(), Tok::Eof) {
            let mut err = sub.syntax("插值里有多个表达式");
            err = err.shift(offset);
            return Err(err);
        }
        Ok(inner)
    }
}

/// An `&&`/`||`/`??` node that is not wrapped in parentheses.
///
/// The JS mixing restriction applies only at the **same level**: `(a && b) ?? c` is legal
/// while `a && b ?? c` is not. `Expr::Group` is an explicit node, which is exactly what
/// distinguishes the two spellings.
fn bare_logical(e: &Expr) -> Option<BinOp> {
    match e {
        Expr::Binary {
            op: op @ (BinOp::And | BinOp::Or | BinOp::Nullish),
            ..
        } => Some(*op),
        _ => None,
    }
}

/// JS reserved words and literals cannot be used as binding or parameter names.
///
/// `undefined` is not a keyword (it is a global property): JS allows
/// `some(undefined => ...)` and `const undefined = 1`, so it must not be rejected here.
fn is_reserved_word(name: &str) -> bool {
    matches!(
        name,
        "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "implements"
            | "import"
            | "in"
            | "instanceof"
            | "interface"
            | "let"
            | "new"
            | "null"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "return"
            | "static"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
    )
}

fn is_reserved_decl_name(name: &str) -> bool {
    // `NaN`/`Infinity` 是普通全局绑定（不是保留字），JS 允许 `const NaN = 1`；
    // 但本 crate 把它们当常量折叠，遮蔽后语义不可静态确定，编译期拒绝。
    is_reserved_word(name)
        || matches!(
            name,
            "item" | "params" | "parseInt" | "Array" | "NaN" | "Infinity"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> Program {
        match parse(src) {
            Ok(p) => p,
            Err(e) => panic!("应通过：{src}\n  got {e}"),
        }
    }

    fn kind_of(src: &str) -> ErrorKind {
        match parse(src) {
            Ok(_) => panic!("应被拒绝：{src}"),
            Err(e) => e.kind(),
        }
    }

    fn err_of(src: &str) -> Error {
        match parse(src) {
            Ok(_) => panic!("应被拒绝：{src}"),
            Err(e) => e,
        }
    }

    #[test]
    fn parses_corpus_shapes() {
        ok("item.status.status_id!==0 && item.status.status_id!==1");
        ok("item?.profile?.code === 'x'");
        ok("item.profile?.phone === '13800000000'");
        ok("[\"type_a\",\"type_b\"].includes(item.code)");
        ok("params.codes.includes(item.code)");
        ok("params?.codes?.includes(item.code)");
        ok("item.list?.length > 0");
        ok("item.list.length !== 0");
        ok("!!item.flag");
        ok("Array.isArray(item.list) && item.list.indexOf(item.code) > -1");
        ok("parseInt(params.limit) > 3");
        ok("item.arr?.some(x => x.status === 1)");
        ok("`code_${item.id}` === item.code");
        ok("const a = item.a; a !== null && a !== undefined");
        ok("let s = item.s; var n = parseInt(s); n > 0 && s !== ''");
        ok("-1 < item.n && item.n <= 10");
        ok("(item.a || item.b) && !(item.c != 0)");
        ok("item.a\n  &&\n  item.b");
        // `??` 契约：同级左结合，与 `&&`/`||` 混用必须加括号
        ok("item.a ?? ''");
        ok("item.a ?? item.b ?? ''");
        ok("(item.a || item.b) ?? ''");
        ok("item.a ?? (item.b || item.c)");
        ok("item.a ?? (item.b && item.c)");
        ok("item?.a ?? item.b.c");
        ok("(item.a ?? '') !== ''");
        // Date / 算术
        ok("new Date(item.t) >= new Date(params.start)");
        ok("Date.now() - new Date('2024-01-01') > 0");
        ok("new Date('2024-01-01T08:00:00+08:00').getTime() > 0");
        ok("Math.floor(item.n / 60) === 1");
        ok("(new Date() - new Date(item.t)) / 1000 <= 30 * 24 * 60 * 60");
        ok("new Date() <= new Date(item.t) && item.t !== ''");
    }

    #[test]
    fn rejects_nullish_mixing_without_parens() {
        // JS 语义：nullish 与逻辑运算同层混用是 SyntaxError
        assert_eq!(kind_of("item.a || item.b ?? ''"), ErrorKind::Syntax);
        assert_eq!(kind_of("item.a ?? item.b || item.c"), ErrorKind::Syntax);
        assert_eq!(kind_of("item.a && item.b ?? ''"), ErrorKind::Syntax);
        assert_eq!(kind_of("item.a ?? item.b && item.c"), ErrorKind::Syntax);
        // `?` 三元仍然不支持，别被 `??` 的加入顺带放过
        assert_eq!(kind_of("item.a ? 1 : 2"), ErrorKind::Unsupported);
        // `??=` 是赋值，按既有契约拒绝：`??` 的右值位置先撞上 `=`，报 Syntax
        assert_eq!(kind_of("item.a ??= 1"), ErrorKind::Syntax);
    }

    #[test]
    fn rejects_out_of_contract() {
        assert_eq!(kind_of("/x/.test(item.code)"), ErrorKind::Unsupported);
        assert_eq!(kind_of("new Date(2024, 0, 1) > 0"), ErrorKind::Unsupported);
        assert_eq!(
            kind_of("Date.parse('2024-01-01') > 0"),
            ErrorKind::Unsupported
        );
        assert_eq!(kind_of("new Date().getTime(1) > 0"), ErrorKind::Unsupported);
        assert_eq!(
            kind_of("typeof item.a === 'string'"),
            ErrorKind::Unsupported
        );
        assert_eq!(kind_of("item.a + 1 > 2"), ErrorKind::Unsupported);
        assert_eq!(kind_of("item.a = 1"), ErrorKind::Unsupported);
        assert_eq!(kind_of("item.list.map(x => x)"), ErrorKind::Unsupported);
        assert_eq!(
            kind_of("item.list.filter(x => x).length > 0"),
            ErrorKind::Unsupported
        );
        assert_eq!(kind_of("item.a instanceof Object"), ErrorKind::Unsupported);
        assert_eq!(kind_of("'a' in item"), ErrorKind::Unsupported);
        assert_eq!(kind_of("Math.max(item.a, 2)"), ErrorKind::Unsupported);
        assert_eq!(kind_of("{a: 1}"), ErrorKind::Unsupported);
        assert_eq!(kind_of("while(true){}"), ErrorKind::Unsupported);
        assert_eq!(kind_of("function f(){}"), ErrorKind::Unsupported);
        assert_eq!(kind_of("item.a ? 1 : 2"), ErrorKind::Unsupported);
        assert_eq!(kind_of("item.a === "), ErrorKind::Syntax);
        assert_eq!(kind_of("item.a ==="), ErrorKind::Syntax);
        assert_eq!(
            kind_of("item.a.includes(item.b, 1)"),
            ErrorKind::Unsupported
        );
        assert_eq!(kind_of("foo(item.a)"), ErrorKind::Unsupported);
    }

    #[test]
    fn rejects_legacy_octal_literals() {
        // sloppy mode 的 `0123` 是 83；静默折成十进制 123 会错判
        for src in ["item.a === 0123", "item.a === 010", "item.a === 077"] {
            assert_eq!(kind_of(src), ErrorKind::Unsupported, "{src}");
        }
        // 普通数字和不带前导零的小数/指数不受影响
        ok("item.a === 0");
        ok("item.a === 0.5");
        ok("item.a === 1e21");
    }

    #[test]
    fn escape_error_offset_points_at_backslash() {
        // `'a\q'`：引号@0、a@1、反斜杠@2
        assert_eq!(err_of("'a\\q'").offset(), Some(2));
        // 模板片段：反引号@0、x@1、${1}@2-4、a@5、反斜杠@6
        assert_eq!(err_of("`x${1}a\\q`").offset(), Some(7));
        // 多字节字符按字节偏移：`'😀\q'` 反斜杠在 1 + 4 = 5
        assert_eq!(err_of("'😀\\q'").offset(), Some(5));
    }

    #[test]
    fn unsupported_character_shows_char_not_byte() {
        let e = err_of("中");
        assert!(e.to_string().contains('中'), "{}", e);
    }

    #[test]
    fn accepts_js_number_forms() {
        ok("item.a === .5");
        ok("item.a === 0.");
        ok("item.a === 0.5");
        ok("item.a === 1e21");
    }

    #[test]
    fn accepts_unicode_and_hex_escapes() {
        ok("'\\x41' === 'A'");
        ok("'\\uD83D\\uDE00' === '\\u{1F600}'");
        // 孤立代理仍拒绝（Rust str 表达不了）
        assert_eq!(kind_of("'\\uD83D' === 'x'"), ErrorKind::Unsupported);
    }

    #[test]
    fn rejects_too_deep() {
        let deep = format!("{}item.a{}", "(".repeat(40), ")".repeat(40));
        assert_eq!(kind_of(&deep), ErrorKind::Limit);
    }

    #[test]
    fn long_not_chain_hits_depth_limit_without_stack_overflow() {
        // `unary()` 曾绕开深度计数，800 个 `!` 在 debug 构建下直接栈溢出
        let src = format!("{}item.a", "!".repeat(800));
        assert_eq!(kind_of(&src), ErrorKind::Limit);
        // 合法短链仍然可用
        ok("!!item.a");
    }

    #[test]
    fn long_access_chain_hits_segment_limit_without_stack_overflow() {
        // `postfix()` 是循环，不受 `MAX_DEPTH` 约束；而 `compile::build` 对
        // 左倾的 Member/Index 树递归下降。200 段链曾让 2 MiB 栈的测试线程
        // 直接 abort（SIGABRT，catch_unwind 抓不到）。
        for tail in ["[0]", ".a", "?.a"] {
            let src = format!("item{}", tail.repeat(200));
            assert_eq!(kind_of(&src), ErrorKind::Limit, "tail={tail}");
        }
        // 64 段边界本身可用，65 段起拒绝
        ok(&format!("item{}", "[0]".repeat(64)));
        assert_eq!(
            kind_of(&format!("item{}", "[0]".repeat(65))),
            ErrorKind::Limit
        );
    }

    #[test]
    fn long_binary_chain_hits_operator_limit_without_stack_overflow() {
        // `binary()` 的同层左结合循环同样构造左倾树；200 段 `??` 曾让 2 MiB
        // 栈的测试线程 abort。
        for tail in [" ?? null", " === null", " || item.b"] {
            let src = format!("item.a{}", tail.repeat(200));
            assert_eq!(kind_of(&src), ErrorKind::Limit, "tail={tail}");
        }
        ok(&format!("item.a{}", " ?? null".repeat(64)));
        assert_eq!(
            kind_of(&format!("item.a{}", " ?? null".repeat(65))),
            ErrorKind::Limit
        );
    }

    #[test]
    fn nested_templates_share_depth_budget() {
        // 每层插值都新起一个子解析器，深度/节点计数必须继承，否则可以无限套
        let mut src = String::from("item.a");
        for _ in 0..40 {
            src = format!("`${{{src}}}`");
        }
        assert_eq!(kind_of(&src), ErrorKind::Limit);
    }

    #[test]
    fn rejects_unbalanced() {
        assert_eq!(kind_of("(item.a"), ErrorKind::Syntax);
        assert_eq!(kind_of("item.a)"), ErrorKind::Syntax);
        assert_eq!(kind_of("'unterminated"), ErrorKind::Syntax);
        assert_eq!(kind_of("`unterminated"), ErrorKind::Syntax);
    }

    #[test]
    fn callback_param_scope_is_isolated() {
        // 回调参数遮蔽外层同名绑定，出回调体即失效（JS 是 ReferenceError）
        ok("const x = item.a; item.list.some(x => x === 1)");
        assert_eq!(
            kind_of("item.list.some(x => x === 1) && x === 1"),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn duplicate_declaration_rules() {
        assert_eq!(
            kind_of("const a = 1; const a = 2; a === 2"),
            ErrorKind::Syntax
        );
        assert_eq!(kind_of("let a = 1; let a = 2; a === 2"), ErrorKind::Syntax);
        // `var` 允许重复声明，后者遮蔽前者
        ok("var a = 1; var a = 2; a === 2");
    }

    #[test]
    fn optional_index_and_optional_call() {
        ok("item.a?.[0] === 1");
        ok("item.a?.[1].b === 1");
        assert_eq!(kind_of("item.a?.(1)"), ErrorKind::Unsupported);
    }

    #[test]
    fn slots_and_bindings_align() {
        // 绑定先占槽位，`.some` 回调参数不抢号
        let p = ok("const a = item.list.some(x => x === 1); a && item.b");
        assert_eq!(p.slots, 2);
        assert_eq!(p.steps.len(), 1);
        match &p.steps[0] {
            Stmt::Bind(b) => assert_eq!(b.slot, 0),
            other => panic!("期望一条绑定，实得 {other:?}"),
        }
    }

    #[test]
    fn declarations_end_at_semicolon_or_newline() {
        // 同一行缺分号是语法错误（JS 也不会做 ASI）
        for src in [
            "const a = 1 a === 1",
            "let a = 1 a === 1",
            "var a = 1 a === 1",
        ] {
            assert_eq!(kind_of(src), ErrorKind::Syntax, "{src}");
        }
        ok("const a = 1; a === 1");

        // 换行结尾就是合法的 ASI，真实谓词常见这种写法
        ok("const a = 1\na === 1");
        ok("var a = 1\nvar b = 2\n!!(a && b)");
        ok("const a = 1\r\na === 1");
        // 块注释里的换行同样触发 ASI
        ok("const a = 1 /* x\n y */\na === 1");
        // 行尾注释不是换行前的最后记号时不能当 ASI
        assert_eq!(kind_of("const a = 1 /* x */ a === 1"), ErrorKind::Syntax);
        // 表达式本身可以跨行：换行不打断运算符，此时不做 ASI
        ok("const a = 1\n === 1\na");
    }

    #[test]
    fn string_literal_cannot_span_physical_line() {
        for src in ["'a\nb' === 'ab'", "\"a\rb\" === 'ab'"] {
            assert_eq!(kind_of(src), ErrorKind::Syntax, "{src}");
        }
    }

    #[test]
    fn leading_zero_with_fraction_is_rejected() {
        for src in ["item.a === 01.5", "item.a === 00.5"] {
            assert_eq!(kind_of(src), ErrorKind::Unsupported, "{src}");
        }
        ok("item.a === 0.5");
    }
}
