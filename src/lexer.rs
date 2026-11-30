//! 词法器：把源码切成带偏移的记号。
//!
//! 只认契约内的记号；遇到正则、`@`、单 `&`/`|` 等直接回 `Unsupported`，
//! 让错误在编译期暴露而不是留到求值期。

#![allow(dead_code)]

use std::borrow::Cow;

use crate::error::{Error, ErrorKind};

/// 运算符与标点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Eq3,
    Ne3,
    Eq2,
    Ne2,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Assign,
}

/// 模板字面量的一个片段。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Seg<'a> {
    /// 字面片段（转义已解码）
    Lit(Cow<'a, str>),
    /// `${ ... }` 里的源码，交给解析器二次解析
    Src { src: &'a str, offset: usize },
}

/// 记号。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok<'a> {
    Num(f64),
    Str(Cow<'a, str>),
    Tpl(Vec<Seg<'a>>),
    Ident(&'a str),
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Semi,
    Colon,
    Dot,
    OptDot,
    Arrow,
    Bang,
    Question,
    Op(Op),
    Eof,
}

/// 带偏移的记号。
#[derive(Clone, Debug)]
pub(crate) struct Token<'a> {
    pub tok: Tok<'a>,
    pub offset: usize,
}

pub(crate) struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    pub(crate) fn tokenize(mut self) -> Result<Vec<Token<'a>>, Error> {
        let mut out = Vec::new();
        loop {
            self.skip_trivia()?;
            let offset = self.pos;
            if self.pos >= self.bytes.len() {
                out.push(Token {
                    tok: Tok::Eof,
                    offset,
                });
                return Ok(out);
            }
            let tok = self.next_tok()?;
            out.push(Token { tok, offset });
        }
    }

    fn err(kind: ErrorKind, offset: usize, msg: &str) -> Error {
        Error::new(kind, msg.to_string()).with_offset(offset)
    }

    /// 跳过空白与注释。
    fn skip_trivia(&mut self) -> Result<(), Error> {
        loop {
            match self.peek_byte() {
                Some(b) if b.is_ascii_whitespace() => self.pos += 1,
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    while let Some(b) = self.peek_byte() {
                        self.pos += 1;
                        if b == b'\n' {
                            break;
                        }
                    }
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    let start = self.pos;
                    self.pos += 2;
                    let mut closed = false;
                    while self.pos + 1 < self.bytes.len() {
                        if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                            self.pos += 2;
                            closed = true;
                            break;
                        }
                        self.pos += 1;
                    }
                    if !closed {
                        return Err(Self::err(ErrorKind::Syntax, start, "块注释未闭合"));
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<u8> {
        self.bytes.get(self.pos + n).copied()
    }

    fn next_tok(&mut self) -> Result<Tok<'a>, Error> {
        let start = self.pos;
        let b = self.peek_byte().unwrap();
        match b {
            b'0'..=b'9' => self.number(),
            b'\'' | b'"' => self.string(),
            b'`' => self.template(),
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' => Ok(self.ident()),
            b'(' => {
                self.pos += 1;
                Ok(Tok::LParen)
            }
            b')' => {
                self.pos += 1;
                Ok(Tok::RParen)
            }
            b'[' => {
                self.pos += 1;
                Ok(Tok::LBracket)
            }
            b']' => {
                self.pos += 1;
                Ok(Tok::RBracket)
            }
            b'{' => {
                self.pos += 1;
                Ok(Tok::LBrace)
            }
            b'}' => {
                self.pos += 1;
                Ok(Tok::RBrace)
            }
            b',' => {
                self.pos += 1;
                Ok(Tok::Comma)
            }
            b';' => {
                self.pos += 1;
                Ok(Tok::Semi)
            }
            b':' => {
                self.pos += 1;
                Ok(Tok::Colon)
            }
            b'.' => {
                self.pos += 1;
                Ok(Tok::Dot)
            }
            b'?' => {
                if self.peek_at(1) == Some(b'.') {
                    self.pos += 2;
                    Ok(Tok::OptDot)
                } else {
                    Err(Self::err(
                        ErrorKind::Unsupported,
                        start,
                        "不支持 `? :` 三元运算",
                    ))
                }
            }
            b'!' => {
                if self.peek_at(1) == Some(b'=') {
                    if self.peek_at(2) == Some(b'=') {
                        self.pos += 3;
                        Ok(Tok::Op(Op::Ne3))
                    } else {
                        self.pos += 2;
                        Ok(Tok::Op(Op::Ne2))
                    }
                } else {
                    self.pos += 1;
                    Ok(Tok::Bang)
                }
            }
            b'=' => {
                if self.peek_at(1) == Some(b'=') {
                    if self.peek_at(2) == Some(b'=') {
                        self.pos += 3;
                        Ok(Tok::Op(Op::Eq3))
                    } else {
                        self.pos += 2;
                        Ok(Tok::Op(Op::Eq2))
                    }
                } else if self.peek_at(1) == Some(b'>') {
                    self.pos += 2;
                    Ok(Tok::Arrow)
                } else {
                    self.pos += 1;
                    Ok(Tok::Op(Op::Assign))
                }
            }
            b'<' => {
                if self.peek_at(1) == Some(b'=') {
                    self.pos += 2;
                    Ok(Tok::Op(Op::Le))
                } else {
                    self.pos += 1;
                    Ok(Tok::Op(Op::Lt))
                }
            }
            b'>' => {
                if self.peek_at(1) == Some(b'=') {
                    self.pos += 2;
                    Ok(Tok::Op(Op::Ge))
                } else {
                    self.pos += 1;
                    Ok(Tok::Op(Op::Gt))
                }
            }
            b'&' => {
                if self.peek_at(1) == Some(b'&') {
                    self.pos += 2;
                    Ok(Tok::Op(Op::AndAnd))
                } else {
                    Err(Self::err(ErrorKind::Syntax, start, "位运算 `&` 不支持"))
                }
            }
            b'|' => {
                if self.peek_at(1) == Some(b'|') {
                    self.pos += 2;
                    Ok(Tok::Op(Op::OrOr))
                } else {
                    Err(Self::err(ErrorKind::Syntax, start, "位运算 `|` 不支持"))
                }
            }
            b'+' => {
                self.pos += 1;
                Ok(Tok::Op(Op::Plus))
            }
            b'-' => {
                self.pos += 1;
                Ok(Tok::Op(Op::Minus))
            }
            b'*' => {
                self.pos += 1;
                Ok(Tok::Op(Op::Star))
            }
            b'/' => {
                self.pos += 1;
                Ok(Tok::Op(Op::Slash))
            }
            b'%' => {
                self.pos += 1;
                Ok(Tok::Op(Op::Percent))
            }
            other => Err(Self::err(
                ErrorKind::Unsupported,
                start,
                &format!("不支持的字符 `{other}`"),
            )),
        }
    }

    fn ident(&mut self) -> Tok<'a> {
        let start = self.pos;
        while let Some(b) = self.peek_byte() {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' {
                self.pos += 1;
            } else {
                break;
            }
        }
        Tok::Ident(&self.src[start..self.pos])
    }

    fn number(&mut self) -> Result<Tok<'a>, Error> {
        let start = self.pos;
        if self.peek_byte() == Some(b'0') && matches!(self.peek_at(1), Some(b'x') | Some(b'X')) {
            return Err(Self::err(
                ErrorKind::Unsupported,
                start,
                "十六进制字面量不支持",
            ));
        }
        while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.peek_byte() == Some(b'.') && matches!(self.peek_at(1), Some(b'0'..=b'9')) {
            self.pos += 1;
            while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek_byte(), Some(b'e') | Some(b'E')) {
            let save = self.pos;
            self.pos += 1;
            if matches!(self.peek_byte(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            } else {
                self.pos = save;
            }
        }
        let text = &self.src[start..self.pos];
        match text.parse::<f64>() {
            Ok(v) => Ok(Tok::Num(v)),
            Err(_) => Err(Self::err(ErrorKind::Syntax, start, "数字字面量无法解析")),
        }
    }

    fn string(&mut self) -> Result<Tok<'a>, Error> {
        let quote = self.peek_byte().unwrap();
        let start = self.pos;
        self.pos += 1;
        let mut escaped = false;
        loop {
            let Some(b) = self.peek_byte() else {
                return Err(Self::err(ErrorKind::Syntax, start, "字符串未闭合"));
            };
            if b == quote {
                self.pos += 1;
                break;
            }
            if b == b'\\' {
                escaped = true;
                self.pos += 1;
                if self.peek_byte().is_none() {
                    return Err(Self::err(ErrorKind::Syntax, start, "字符串未闭合"));
                }
                // 跳过被转义的字符；`\\uXXXX` 的 4 位随后按普通字符前进，
                // 不影响找结尾（ASCII 引号与反斜杠不会出现在多字节序列里）
                self.pos += 1;
                continue;
            }
            self.pos += 1;
        }
        let raw = &self.src[start + 1..self.pos - 1];
        if escaped {
            Ok(Tok::Str(Cow::Owned(decode_escapes(raw, start)?)))
        } else {
            Ok(Tok::Str(Cow::Borrowed(raw)))
        }
    }

    fn template(&mut self) -> Result<Tok<'a>, Error> {
        let start = self.pos;
        self.pos += 1; // 反引号
        let mut segs: Vec<Seg<'a>> = Vec::new();
        let mut lit_start = self.pos;
        let mut escaped = false;
        loop {
            let Some(b) = self.peek_byte() else {
                return Err(Self::err(ErrorKind::Syntax, start, "模板字面量未闭合"));
            };
            match b {
                b'`' => {
                    let lit_end = self.pos;
                    push_literal(&mut segs, &self.src[lit_start..lit_end], start, escaped)?;
                    self.pos += 1;
                    return Ok(Tok::Tpl(segs));
                }
                b'\\' => {
                    escaped = true;
                    self.pos += 2;
                }
                b'$' if self.peek_at(1) == Some(b'{') => {
                    let lit_end = self.pos;
                    push_literal(&mut segs, &self.src[lit_start..lit_end], start, escaped)?;
                    escaped = false;
                    self.pos += 2;
                    let src_start = self.pos;
                    let mut depth = 1usize;
                    while let Some(c) = self.peek_byte() {
                        match c {
                            b'{' => {
                                depth += 1;
                                self.pos += 1;
                            }
                            b'}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                                self.pos += 1;
                            }
                            b'\'' | b'"' => {
                                let q = c;
                                self.pos += 1;
                                while let Some(d) = self.peek_byte() {
                                    if d == b'\\' {
                                        self.pos += 2;
                                        continue;
                                    }
                                    self.pos += 1;
                                    if d == q {
                                        break;
                                    }
                                }
                            }
                            _ => self.pos += 1,
                        }
                    }
                    if self.peek_byte() != Some(b'}') {
                        return Err(Self::err(ErrorKind::Syntax, start, "模板插值 `${` 未闭合"));
                    }
                    let inner = &self.src[src_start..self.pos];
                    self.pos += 1;
                    segs.push(Seg::Src {
                        src: inner,
                        offset: src_start,
                    });
                    lit_start = self.pos;
                }
                _ => self.pos += 1,
            }
        }
    }
}

fn push_literal<'a>(
    segs: &mut Vec<Seg<'a>>,
    raw: &'a str,
    start: usize,
    escaped: bool,
) -> Result<(), Error> {
    if raw.is_empty() {
        return Ok(());
    }
    let text = if escaped {
        Cow::Owned(decode_escapes(raw, start)?)
    } else {
        Cow::Borrowed(raw)
    };
    segs.push(Seg::Lit(text));
    Ok(())
}

/// 解码字符串/模板里的转义序列。
fn decode_escapes(raw: &str, offset: usize) -> Result<String, Error> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some((_, e)) = chars.next() else {
            return Err(Error::new(ErrorKind::Syntax, "转义序列在末尾截断").with_offset(offset + i));
        };
        match e {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000C}'),
            '0' => out.push('\0'),
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            '`' => out.push('`'),
            '/' => out.push('/'),
            '$' => out.push('$'),
            'u' => {
                let mut hex = String::with_capacity(4);
                for _ in 0..4 {
                    match chars.next() {
                        Some((_, h)) if h.is_ascii_hexdigit() => hex.push(h),
                        _ => {
                            return Err(Error::new(
                                ErrorKind::Unsupported,
                                "`\\u` 需要 4 位十六进制",
                            )
                            .with_offset(offset + i));
                        }
                    }
                }
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(ch) => out.push(ch),
                    None => {
                        return Err(Error::new(ErrorKind::Unsupported, "不支持的 `\\u` 转义")
                            .with_offset(offset + i));
                    }
                }
            }
            other => {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    format!("不支持的转义 `\\{other}`"),
                )
                .with_offset(offset + i));
            }
        }
    }
    Ok(out)
}
