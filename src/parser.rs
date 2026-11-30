//! Pratt 解析器：把记号序列变成语法树，同时执行语法契约。
//!
//! 契约外的语法在这里就回 `Unsupported`（带偏移），不会留到求值期才发现。

use crate::ast::{BinOp, Binding, Expr, Global, Method, Program};
use crate::error::{Error, ErrorKind};
use crate::lexer::{Lexer, Op, Seg, Tok, Token};

/// 节点数上限，防止恶意表达式把编译期拖死。
const MAX_NODES: usize = 1024;
/// 嵌套深度上限。
const MAX_DEPTH: u32 = 32;
/// 槽位上限（`const` 绑定 + `.some` 回调参数）。
const MAX_SLOTS: u16 = 16;

/// 解析入口。
pub(crate) fn parse(src: &str) -> Result<Program, Error> {
    Parser::new(src)?.program()
}

struct Parser<'a> {
    toks: Vec<Token<'a>>,
    pos: usize,
    /// 已声明/已绑定的名字，下标即槽位。
    locals: Vec<String>,
    nodes: usize,
    depth: u32,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Result<Self, Error> {
        Ok(Self {
            toks: Lexer::new(src).tokenize()?,
            pos: 0,
            locals: Vec::new(),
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
        if self.locals.len() as u16 >= MAX_SLOTS {
            return Err(self.limit("槽位数超过 16"));
        }
        let slot = self.locals.len() as u16;
        self.locals.push(name);
        Ok(slot)
    }

    // ---- 顶层 ----

    fn program(&mut self) -> Result<Program, Error> {
        let mut bindings = Vec::new();
        while matches!(
            self.peek(),
            Tok::Ident("const") | Tok::Ident("let") | Tok::Ident("var")
        ) {
            self.bump();
            if let Some(b) = self.decl()? {
                bindings.push(b);
            }
        }
        let result = self.expr()?;
        if matches!(self.peek(), Tok::Semi) {
            self.bump();
        }
        if !matches!(self.peek(), Tok::Eof) {
            return Err(self.syntax("表达式之后出现多余记号"));
        }
        Ok(Program {
            bindings,
            result,
            slots: self.locals.len() as u16,
        })
    }

    fn decl(&mut self) -> Result<Option<Binding>, Error> {
        let name = match self.peek() {
            Tok::Ident(n) => n.to_string(),
            _ => return Err(self.syntax("声明后缺少变量名")),
        };
        if matches!(
            name.as_str(),
            "item" | "params" | "undefined" | "null" | "true" | "false" | "parseInt" | "Array"
        ) {
            return Err(self.syntax("不能声明保留名"));
        }
        self.bump();
        if !matches!(self.peek(), Tok::Op(Op::Assign)) {
            return Err(self.syntax("声明缺少 `=`"));
        }
        self.bump();
        // 先占槽位，再解析取值：取值里可能出现 `.some` 回调参数，槽位顺序才不会串
        let slot = self.alloc_slot(name)?;
        let value = self.expr()?;
        if matches!(self.peek(), Tok::Semi) {
            self.bump();
        }
        self.node()?;
        Ok(Some(Binding { slot, value }))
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
        while let Some((op, prec)) = self.peek_binop()? {
            if prec < min_prec {
                break;
            }
            self.bump();
            let rhs = self.binary(prec + 1)?;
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
            Tok::Op(Op::AndAnd) => (BinOp::And, 2),
            Tok::Op(Op::Eq3) => (BinOp::Eq3, 3),
            Tok::Op(Op::Ne3) => (BinOp::Ne3, 3),
            Tok::Op(Op::Eq2) => (BinOp::Eq2, 3),
            Tok::Op(Op::Ne2) => (BinOp::Ne2, 3),
            Tok::Op(Op::Lt) => (BinOp::Lt, 4),
            Tok::Op(Op::Le) => (BinOp::Le, 4),
            Tok::Op(Op::Gt) => (BinOp::Gt, 4),
            Tok::Op(Op::Ge) => (BinOp::Ge, 4),
            Tok::Ident("instanceof" | "in" | "of") => {
                return Err(self.unsupported("不支持 `instanceof` / `in`"));
            }
            Tok::Op(Op::Assign) => return Err(self.unsupported("赋值语句")),
            Tok::Op(Op::Plus | Op::Minus | Op::Star | Op::Slash | Op::Percent) => {
                return Err(self.unsupported("算术运算"));
            }
            _ => return Ok(None),
        }))
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        match self.peek() {
            Tok::Bang => {
                self.bump();
                let inner = self.unary()?;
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
                _ => Err(self.unsupported("只支持负数字面量，不支持算术")),
            },
            _ => self.postfix(),
        }
    }

    fn postfix(&mut self) -> Result<Expr, Error> {
        let mut e = self.primary()?;
        loop {
            match self.peek() {
                Tok::Dot => {
                    self.bump();
                    e = self.member_tail(e, false)?;
                }
                Tok::OptDot => {
                    self.bump();
                    e = self.member_tail(e, true)?;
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
            _ => return Err(self.syntax("`.` 之后缺少属性名")),
        };
        self.bump();
        if matches!(self.peek(), Tok::LParen) {
            let method = match name.as_str() {
                "includes" => Method::Includes,
                "indexOf" => Method::IndexOf,
                "some" => Method::Some,
                other => return Err(self.unsupported(&format!("方法 `.{other}` 不在白名单"))),
            };
            self.bump();
            let args = self.call_args(method)?;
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
                self.bump();
                if !matches!(self.peek(), Tok::Arrow) {
                    return Err(self.unsupported("`.some` 只支持 `x => expr` 形式"));
                }
                self.bump();
                let slot = self.alloc_slot(param)?;
                let body = self.expr()?;
                self.node()?;
                args.push(Expr::Arrow {
                    slot,
                    body: Box::new(body),
                });
            }
            _ => args.push(self.expr()?),
        }
        if !matches!(self.peek(), Tok::RParen) {
            return Err(self.unsupported("不支持多参数调用"));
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
                if !matches!(self.peek(), Tok::RParen) {
                    return Err(self.syntax("括号未闭合"));
                }
                self.bump();
                Ok(inner)
            }
            Tok::LBracket => {
                self.bump();
                self.array()
            }
            Tok::LBrace => Err(self.unsupported("对象字面量")),
            Tok::Op(Op::Slash) => Err(self.unsupported("正则字面量 / 除法")),
            Tok::Ident(name) => self.ident(name),
            _ => Err(self.syntax("意外的记号")),
        }
    }

    fn ident(&mut self, name: &'a str) -> Result<Expr, Error> {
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
                let args = self.global_args()?;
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
                let args = self.global_args()?;
                self.node()?;
                Ok(Expr::GlobalCall {
                    global: Global::IsArray,
                    args,
                })
            }
            "typeof" | "new" | "function" | "this" | "delete" | "void" | "await" | "yield"
            | "class" | "while" | "for" | "if" | "return" | "instanceof" | "in" => {
                Err(self.unsupported(&format!("不支持关键字 `{name}`")))
            }
            "Math" | "Date" | "JSON" | "String" | "Number" | "Boolean" | "Object" | "RegExp" => {
                Err(self.unsupported(&format!("不支持内置对象 `{name}`")))
            }
            _ => match self.locals.iter().position(|n| n == name) {
                Some(i) => {
                    self.bump();
                    Ok(Expr::Local(i as u16))
                }
                None => Err(self.unsupported(&format!("未声明的标识符 `{name}`"))),
            },
        }
    }

    fn global_args(&mut self) -> Result<Vec<Expr>, Error> {
        if !matches!(self.peek(), Tok::LParen) {
            return Err(self.syntax("调用缺少 `(`"));
        }
        self.bump();
        let arg = self.expr()?;
        if matches!(self.peek(), Tok::Comma) {
            return Err(self.unsupported("不支持多参数调用"));
        }
        if !matches!(self.peek(), Tok::RParen) {
            return Err(self.syntax("括号未闭合"));
        }
        self.bump();
        Ok(vec![arg])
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

    /// 把模板插值里的源码当独立表达式解析，偏移换算回原文。
    fn sub_expr(&mut self, src: &'a str, offset: usize) -> Result<Expr, Error> {
        let mut sub = Parser::new(src).map_err(|e| e.shift(offset))?;
        sub.locals = self.locals.clone();
        // 插值不是新作用域：深度与节点预算必须接着主解析器用，
        // 否则嵌套模板能把计数清零，绕过上限把栈打穿
        sub.depth = self.depth;
        sub.nodes = self.nodes;
        let inner = sub.expr().map_err(|e| e.shift(offset))?;
        self.nodes = sub.nodes;
        if !matches!(sub.peek(), Tok::Eof) {
            let mut err = sub.syntax("插值里有多个表达式");
            err = err.shift(offset);
            return Err(err);
        }
        Ok(inner)
    }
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
    }

    #[test]
    fn rejects_out_of_contract() {
        assert_eq!(kind_of("/x/.test(item.code)"), ErrorKind::Unsupported);
        assert_eq!(kind_of("new Date().getTime() > 0"), ErrorKind::Unsupported);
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
    fn rejects_too_deep() {
        let deep = format!("{}item.a{}", "(".repeat(40), ")".repeat(40));
        assert_eq!(kind_of(&deep), ErrorKind::Limit);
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
    fn slots_and_bindings_align() {
        // 绑定先占槽位，`.some` 回调参数不抢号
        let p = ok("const a = item.list.some(x => x === 1); a && item.b");
        assert_eq!(p.slots, 2);
        assert_eq!(p.bindings.len(), 1);
        assert_eq!(p.bindings[0].slot, 0);
    }
}
