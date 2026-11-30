//! 词法器：把源码切成带偏移的记号。
//!
//! 只认契约内的记号；遇到正则、`@`、单 `&`/`|` 等直接回 `Unsupported`，
//! 让错误在编译期暴露而不是留到求值期。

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
        let Some(b) = self.peek_byte() else {
            return Ok(Tok::Eof);
        };

        // 单字符记号查表：标点与单字符运算符共 15 种，原先各占一个分支
        if let Some(tok) = punct_tok(b).or_else(|| single_op(b).map(Tok::Op)) {
            self.pos += 1;
            return Ok(tok);
        }

        match b {
            b'0'..=b'9' => self.number(),
            b'\'' | b'"' => self.string(),
            b'`' => self.template(),
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' => Ok(self.ident()),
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
            b'!' | b'=' => Ok(self.eq_family(b)),
            b'<' | b'>' => Ok(self.rel_family(b)),
            b'&' | b'|' => self.logical_family(b, start),
            other => Err(Self::err(
                ErrorKind::Unsupported,
                start,
                &format!("不支持的字符 `{other}`"),
            )),
        }
    }

    /// `!` / `=` 家族：`!=` `!==` `==` `===` `=>` `=`，以及单独的 `!`。
    ///
    /// 两族的共同形状是"看后一位是否 `=`，再看后两位是否 `=`"，只在
    /// 双/三字符对应的运算符与"单字符回退是什么"上不同。
    fn eq_family(&mut self, b: u8) -> Tok<'a> {
        let (two, three, lone) = if b == b'!' {
            (Tok::Op(Op::Ne2), Tok::Op(Op::Ne3), Tok::Bang)
        } else {
            (Tok::Op(Op::Eq2), Tok::Op(Op::Eq3), Tok::Op(Op::Assign))
        };
        match (self.peek_at(1), self.peek_at(2)) {
            (Some(b'='), Some(b'=')) => {
                self.pos += 3;
                three
            }
            (Some(b'='), _) => {
                self.pos += 2;
                two
            }
            // `=>` 只属于 `=` 一族
            (Some(b'>'), _) if b == b'=' => {
                self.pos += 2;
                Tok::Arrow
            }
            _ => {
                self.pos += 1;
                lone
            }
        }
    }

    /// `<` / `>` 家族：带 `=` 时是 `<=` / `>=`，否则单字符。
    fn rel_family(&mut self, b: u8) -> Tok<'a> {
        let (two, one) = if b == b'<' {
            (Op::Le, Op::Lt)
        } else {
            (Op::Ge, Op::Gt)
        };
        if self.peek_at(1) == Some(b'=') {
            self.pos += 2;
            Tok::Op(two)
        } else {
            self.pos += 1;
            Tok::Op(one)
        }
    }

    /// `&&` / `||`：成对才是合法运算符，单个是位运算，直接拒绝。
    fn logical_family(&mut self, b: u8, start: usize) -> Result<Tok<'a>, Error> {
        if self.peek_at(1) == Some(b) {
            self.pos += 2;
            return Ok(Tok::Op(if b == b'&' { Op::AndAnd } else { Op::OrOr }));
        }
        Err(Self::err(
            ErrorKind::Syntax,
            start,
            &format!("位运算 `{}` 不支持", b as char),
        ))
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
        let start = self.pos;
        let Some(quote) = self.peek_byte() else {
            return Err(Self::err(ErrorKind::Syntax, start, "字符串未闭合"));
        };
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
        Ok(Tok::Str(lit(raw, start, escaped)?))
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
    segs.push(Seg::Lit(lit(raw, start, escaped)?));
    Ok(())
}

/// 字面片段：有转义就解码成自有字符串，否则直接借用源码切片。
///
/// 字符串字面量与模板片段共用这一处，避免"解码 / 借用"的分叉写两遍。
fn lit(raw: &str, offset: usize, escaped: bool) -> Result<Cow<'_, str>, Error> {
    if escaped {
        Ok(Cow::Owned(decode_escapes(raw, offset)?))
    } else {
        Ok(Cow::Borrowed(raw))
    }
}

/// 单字符标点。
fn punct_tok<'a>(b: u8) -> Option<Tok<'a>> {
    Some(match b {
        b'(' => Tok::LParen,
        b')' => Tok::RParen,
        b'[' => Tok::LBracket,
        b']' => Tok::RBracket,
        b'{' => Tok::LBrace,
        b'}' => Tok::RBrace,
        b',' => Tok::Comma,
        b';' => Tok::Semi,
        b':' => Tok::Colon,
        b'.' => Tok::Dot,
        _ => return None,
    })
}

/// 单字符运算符。
fn single_op(b: u8) -> Option<Op> {
    Some(match b {
        b'+' => Op::Plus,
        b'-' => Op::Minus,
        b'*' => Op::Star,
        b'/' => Op::Slash,
        b'%' => Op::Percent,
        _ => return None,
    })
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
