//! The lexer: splits source text into tokens that carry byte offsets.
//!
//! Only in-contract tokens are recognized; regexes, `@`, single `&`/`|` and the like answer
//! `Unsupported` immediately, so errors surface at compile time rather than at evaluation
//! time.

use std::borrow::Cow;

use crate::error::{Error, ErrorKind};

/// Operators and punctuation.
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
    /// `??` (nullish coalescing): takes the right operand only when the left one is
    /// null/undefined
    Nullish,
}

/// One fragment of a template literal.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Seg<'a> {
    /// A literal fragment (escapes already decoded)
    Lit(Cow<'a, str>),
    /// Source inside `${ … }`, handed back to the parser for a second pass
    Src { src: &'a str, offset: usize },
}

/// A token.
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

/// A token with its byte offset.
#[derive(Clone, Debug)]
pub(crate) struct Token<'a> {
    pub tok: Tok<'a>,
    pub offset: usize,
    /// Whether a physical newline was crossed before this token (including newlines inside
    /// block comments).
    ///
    /// JS ASI looks only at line breaks, never at "could the grammar continue", so deciding
    /// where a declaration ends needs this fact; without it the only options are accepting
    /// `const a = 1 a === 1` (wrong) or rejecting legal declarations that end with a newline
    /// (a shape many real predicates use).
    pub newline_before: bool,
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
            let newline_before = self.skip_trivia()?;
            let offset = self.pos;
            if self.pos >= self.bytes.len() {
                out.push(Token {
                    tok: Tok::Eof,
                    offset,
                    newline_before,
                });
                return Ok(out);
            }
            // `.5` 是合法数字字面量，必须先于 `.` 属性记号判断
            if self.peek_byte() == Some(b'.') && matches!(self.peek_at(1), Some(b'0'..=b'9')) {
                let tok = self.number()?;
                out.push(Token {
                    tok,
                    offset,
                    newline_before,
                });
                continue;
            }
            // `**` 与 `...` 是 JS 里有名有姓的语法，本 crate 不支持。若交给单字符表
            // 拆成两个 `*` / 三个 `.`，下游只会报「意外的记号」（Syntax），门禁就会
            // 把「契约外语法」说成「源码写错」，指错方向。
            if self.peek_byte() == Some(b'*') && self.peek_at(1) == Some(b'*') {
                return Err(Self::err(
                    ErrorKind::Unsupported,
                    offset,
                    "幂运算 `**` 不支持",
                ));
            }
            if self.peek_byte() == Some(b'.')
                && self.peek_at(1) == Some(b'.')
                && self.peek_at(2) == Some(b'.')
            {
                return Err(Self::err(
                    ErrorKind::Unsupported,
                    offset,
                    "展开/剩余语法 `...` 不支持",
                ));
            }
            let tok = self.next_tok()?;
            out.push(Token {
                tok,
                offset,
                newline_before,
            });
        }
    }

    fn err(kind: ErrorKind, offset: usize, msg: &str) -> Error {
        Error::new(kind, msg.to_string()).with_offset(offset)
    }

    /// Skips whitespace and comments, returning whether a physical newline was crossed
    /// (newlines inside comments count too).
    ///
    /// The whitespace set follows ECMAScript: beyond ASCII whitespace it includes NBSP, BOM
    /// (U+FEFF) and the Unicode spaces; U+2028/U+2029 are treated as line terminators (and
    /// also end a `//` comment).
    fn skip_trivia(&mut self) -> Result<bool, Error> {
        let mut newline = false;
        loop {
            let Some(ch) = self.peek_char() else {
                return Ok(newline);
            };
            match ch {
                '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                    newline = true;
                    self.pos += ch.len_utf8();
                }
                c if c.is_ascii_whitespace() => self.pos += 1,
                c if crate::semantics::is_js_space(c) => self.pos += c.len_utf8(),
                '/' if self.peek_at(1) == Some(b'/') => {
                    self.pos += 2;
                    while let Some(c) = self.peek_char() {
                        self.pos += c.len_utf8();
                        if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                            newline = true;
                            break;
                        }
                    }
                }
                '/' if self.peek_at(1) == Some(b'*') => {
                    let start = self.pos;
                    self.pos += 2;
                    let mut closed = false;
                    while self.pos < self.bytes.len() {
                        if self.bytes[self.pos] == b'*' && self.peek_at(1) == Some(b'/') {
                            self.pos += 2;
                            closed = true;
                            break;
                        }
                        // 块注释跨行同样触发 ASI（规范：注释里的换行算换行）
                        let c = self.peek_char().unwrap_or('\0');
                        if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                            newline = true;
                        }
                        self.pos += c.len_utf8();
                    }
                    if !closed {
                        return Err(Self::err(ErrorKind::Syntax, start, "块注释未闭合"));
                    }
                }
                _ => return Ok(newline),
            }
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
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
                } else if self.peek_at(1) == Some(b'?') {
                    // `??` 与 `?.` 都以 `?` 开头，必须先判 `?.`：`?.[` 是可选下标。
                    // `??=` 交给解析器：这里产出 `Op::Nullish` + `Op::Assign`，
                    // 赋值在 `peek_binop` 里按契约拒绝。
                    self.pos += 2;
                    Ok(Tok::Op(Op::Nullish))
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
            other => {
                // 多字节字符的首字节是 UTF-8 编码值（如 `中` → 228），直接打印
                // 数字没有意义；在合法范围内还原成字符显示。
                let ch = self.src[start..].chars().next().unwrap_or(other as char);
                Err(Self::err(
                    ErrorKind::Unsupported,
                    start,
                    &format!("不支持的字符 `{ch}`"),
                ))
            }
        }
    }

    /// The `!` / `=` family: `!=` `!==` `==` `===` `=>` `=`, plus a lone `!`.
    ///
    /// Both families share the shape "check whether the next byte is `=`, then whether the
    /// one after that is `=`"; they differ only in the two/three-character operators and in
    /// which single-character fallback applies.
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

    /// The `<` / `>` family: `<=` / `>=` when followed by `=`, otherwise the single
    /// character.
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

    /// `&&` / `||`: only the doubled form is a legal operator; a single character is a
    /// bitwise operator and is rejected.
    ///
    /// 位运算是契约外语法（不是用户写错），所以报 `Unsupported` 而不是 `Syntax`：
    /// 门禁按 kind 给修法提示，`Syntax` 会把人引到「改 js 里的错字」这条死路上。
    fn logical_family(&mut self, b: u8, start: usize) -> Result<Tok<'a>, Error> {
        if self.peek_at(1) == Some(b) {
            self.pos += 2;
            return Ok(Tok::Op(if b == b'&' { Op::AndAnd } else { Op::OrOr }));
        }
        Err(Self::err(
            ErrorKind::Unsupported,
            start,
            &format!("位运算 `{}` 不在支持范围（只有 `&&` / `||`）", b as char),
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
        // sloppy mode 的前导零字面量是 legacy octal（`0123` → 83）。静默当十进制
        // 会给出错误结果；显式拒绝，让调用方看到契约边界。
        // `0` 单独出现、以及 `0.` / `0e` 不是 legacy octal；但 `01.5` / `00.5`
        // 是（第二个字符就是数字，无论后面有没有小数点），不能豁免。
        if self.peek_byte() == Some(b'0') && matches!(self.peek_at(1), Some(b'0'..=b'9')) {
            return Err(Self::err(
                ErrorKind::Unsupported,
                start,
                "前导零数字（legacy octal）不支持",
            ));
        }
        while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        // 小数点：允许 `0.` / `1.`（JS 合法），也允许 `.5`（入口在上面的 tokenize 分流）
        if self.peek_byte() == Some(b'.') {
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
            // JS 字符串不能跨物理行（外加反斜杠的行续接除外，那在下面的
            // 转义分支里跳过）。字面换行必须报 Syntax，不能静默收进字符串。
            if b == b'\n' || b == b'\r' {
                return Err(Self::err(
                    ErrorKind::Syntax,
                    start,
                    "字符串内不允许字面换行",
                ));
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
        // `raw` 从引号后一位开始，转义的字节偏移基准是 `start + 1`
        Ok(Tok::Str(lit(raw, start + 1, escaped, false)?))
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
                    push_literal(&mut segs, &self.src[lit_start..lit_end], lit_start, escaped)?;
                    self.pos += 1;
                    return Ok(Tok::Tpl(segs));
                }
                b'\\' => {
                    escaped = true;
                    self.pos += 2;
                }
                b'$' if self.peek_at(1) == Some(b'{') => {
                    let lit_end = self.pos;
                    push_literal(&mut segs, &self.src[lit_start..lit_end], lit_start, escaped)?;
                    escaped = false;
                    self.pos += 2;
                    let src_start = self.pos;
                    let mut depth = 1usize;
                    while let Some(c) = self.peek_byte() {
                        match c {
                            // 注释里的 `}` 不是插值终结符；与 skip_trivia 的规则一致
                            b'/' if self.peek_at(1) == Some(b'/') => {
                                self.pos += 2;
                                while let Some(lc) = self.peek_char() {
                                    self.pos += lc.len_utf8();
                                    if matches!(lc, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                                        break;
                                    }
                                }
                            }
                            b'/' if self.peek_at(1) == Some(b'*') => {
                                self.pos += 2;
                                while let Some(bc) = self.peek_byte() {
                                    if bc == b'*' && self.peek_at(1) == Some(b'/') {
                                        self.pos += 2;
                                        break;
                                    }
                                    self.pos += 1;
                                }
                            }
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
    segs.push(Seg::Lit(lit(raw, start, escaped, true)?));
    Ok(())
}

/// A literal fragment: decode into an owned string when escapes are present, otherwise
/// borrow the source slice directly.
///
/// String literals and template fragments share this path so the decode/borrow branch is not
/// written twice.
fn lit(
    raw: &str,
    offset: usize,
    escaped: bool,
    normalize_newlines: bool,
) -> Result<Cow<'_, str>, Error> {
    if escaped {
        Ok(Cow::Owned(decode_escapes(raw, offset, normalize_newlines)?))
    } else if normalize_newlines && raw.contains('\r') {
        Ok(Cow::Owned(normalize_template_newlines(raw)))
    } else {
        Ok(Cow::Borrowed(raw))
    }
}

/// The cooked value of a template literal normalizes raw CRLF / CR to LF (an escaped `\r`
/// is left alone).
fn normalize_template_newlines(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            out.push('\n');
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A single-character punctuation mark.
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

/// A single-character operator.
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

/// Decodes escape sequences in strings and templates.
fn decode_escapes(raw: &str, offset: usize, normalize_newlines: bool) -> Result<String, Error> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c != '\\' {
            if normalize_newlines && c == '\r' {
                out.push('\n');
                if matches!(chars.peek().map(|(_, c)| *c), Some('\n')) {
                    chars.next();
                }
            } else {
                out.push(c);
            }
            continue;
        }
        let Some((_, e)) = chars.next() else {
            return Err(Error::new(ErrorKind::Syntax, "转义序列在末尾截断").with_offset(offset + i));
        };
        match e {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\u{000B}'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000C}'),
            '0' => {
                // sloppy JS 的 `\01`..`\07` 是 legacy octal escape；静默解成
                // NUL + 数字会改写字符串。契约只支持 `\0`，遇到后续八进制位拒绝。
                // `\08`/`\09` 在 sloppy JS 里就是 NUL + "8"/"9"，保持原样。
                if matches!(chars.peek().map(|(_, c)| *c), Some('0'..='7')) {
                    return Err(Error::new(
                        ErrorKind::Unsupported,
                        "legacy octal 转义（`\\0` + 八进制位）不支持",
                    )
                    .with_offset(offset + i));
                }
                out.push('\0');
            }
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            '`' => out.push('`'),
            '/' => out.push('/'),
            '$' => out.push('$'),
            'x' => {
                // `\xHH`：两个十六进制位
                let mut hex = String::with_capacity(2);
                for _ in 0..2 {
                    match chars.next() {
                        Some((_, h)) if h.is_ascii_hexdigit() => hex.push(h),
                        _ => {
                            return Err(Error::new(
                                ErrorKind::Unsupported,
                                "`\\x` 需要 2 位十六进制",
                            )
                            .with_offset(offset + i));
                        }
                    }
                }
                let cp = u32::from_str_radix(&hex, 16).unwrap_or(0xFFFD);
                out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
            }
            'u' => {
                let cp = match chars.peek().map(|(_, c)| *c) {
                    // ES6 `\u{...}`：可变长十六进制
                    Some('{') => {
                        chars.next();
                        let mut hex = String::with_capacity(6);
                        loop {
                            match chars.next() {
                                Some((_, '}')) => break,
                                Some((_, h)) if h.is_ascii_hexdigit() => hex.push(h),
                                _ => {
                                    return Err(Error::new(
                                        ErrorKind::Unsupported,
                                        "`\\u{...}` 缺少右花括号或非十六进制",
                                    )
                                    .with_offset(offset + i));
                                }
                            }
                        }
                        u32::from_str_radix(&hex, 16).map_err(|_| {
                            Error::new(ErrorKind::Unsupported, "非法的 `\\u{...}` 码点")
                                .with_offset(offset + i)
                        })?
                    }
                    _ => {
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
                        let first = u32::from_str_radix(&hex, 16).unwrap_or(0xFFFD);
                        // 代理对：`\uD83D\uDE00` 合成 U+1F600。孤立代理无法用
                        // Rust str 表达，按既有契约报 Unsupported。
                        if (0xD800..=0xDBFF).contains(&first) {
                            let save = chars.clone();
                            let mut low = String::new();
                            if matches!(chars.next(), Some((_, '\\')))
                                && matches!(chars.next(), Some((_, 'u')))
                            {
                                for _ in 0..4 {
                                    match chars.next() {
                                        Some((_, h)) if h.is_ascii_hexdigit() => low.push(h),
                                        _ => break,
                                    }
                                }
                                if low.len() == 4 {
                                    let second = u32::from_str_radix(&low, 16).unwrap_or(0xFFFD);
                                    if (0xDC00..=0xDFFF).contains(&second) {
                                        0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
                                    } else {
                                        // 不是低代理，回退到只处理高位
                                        chars = save;
                                        first
                                    }
                                } else {
                                    chars = save;
                                    first
                                }
                            } else {
                                chars = save;
                                first
                            }
                        } else {
                            first
                        }
                    }
                };
                match char::from_u32(cp) {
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
