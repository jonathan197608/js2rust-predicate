//! Compile-time scanning of null comparisons (for the merged and distinct null models).
//!
//! A typed Rust type has a single `Option<T>` / `None`, while JS has two values,
//! `undefined` and `null`. The default model **merges** them, and in that model any strict
//! discrimination in the source (`=== null`, `!== undefined`,
//! `typeof x === "undefined"`, `=== void 0`) is a signal that "the translation would
//! silently change semantics", so it has to be caught at compile time.
//!
//! This module scans with the crate's own lexer (so a `=== null` inside a string literal is
//! not misdetected) and reports comparisons with byte offsets; whether to block is the
//! caller's configuration decision.
//!
//! Known limitation: comparisons inside `${...}` template fragments are invisible (the lexer
//! treats a template as a single token); real predicates never take this shape, and js2rust
//! should constant-fold templates upstream if it ever meets one.
//!
//! ```text
//! scan(src)  ->  Vec<NullCompare>          // plain facts: position + form
//! check(src, NullMode::Merge) -> Vec<Diagnostic>   // in merged mode a strict form is E_NULL_STRICT
//! ```

use std::collections::HashSet;

use crate::chain::{Code, Diagnostic};
use crate::error::Error;
use crate::lexer::{Lexer, Op, Seg, Tok};

/// The form of a null comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NullForm {
    /// `== null`
    LooseNull,
    /// `== undefined`
    LooseUndefined,
    /// `=== null`
    StrictNull,
    /// `=== undefined`
    StrictUndefined,
    /// `typeof x === "undefined"`
    TypeofUndefined,
    /// `=== void 0`
    VoidZero,
}

impl NullForm {
    /// Whether this is a "strict" form (only meaningful in the distinct model).
    pub fn is_strict(self) -> bool {
        matches!(
            self,
            NullForm::StrictNull
                | NullForm::StrictUndefined
                | NullForm::TypeofUndefined
                | NullForm::VoidZero
        )
    }

    /// The corresponding source spelling, used in diagnostic messages.
    pub fn as_str(self) -> &'static str {
        match self {
            NullForm::LooseNull => "== null",
            NullForm::LooseUndefined => "== undefined",
            NullForm::StrictNull => "=== null",
            NullForm::StrictUndefined => "=== undefined",
            // `==` 与 `===` 对 typeof 结果语义相同，文案不写死运算符
            NullForm::TypeofUndefined => "typeof … 判 \"undefined\"",
            NullForm::VoidZero => "=== void 0",
        }
    }
}

/// A single null comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NullCompare {
    offset: usize,
    form: NullForm,
}

impl NullCompare {
    /// Byte offset of the comparison operator in the source.
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// The comparison form.
    pub fn form(&self) -> NullForm {
        self.form
    }
}

/// The null model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NullMode {
    /// Both `undefined` and `null` collapse to `None` (the default)
    Merge,
    /// The two are kept apart (`Option<Option<T>>` or a sentinel-carrying type), so strict
    /// forms are legal
    Distinct,
}

/// Scans every null comparison in the source.
///
/// The input should be a **predicate expression** (in-contract syntax). Regexes are out of
/// contract: the lexer splits them into `/` division tokens, which can produce false
/// positives, so the caller should filter out out-of-contract sources first. Comparisons
/// inside template interpolations are invisible as well (the lexer treats a template as a
/// single token).
pub fn scan(src: &str) -> Result<Vec<NullCompare>, Error> {
    let tokens = Lexer::new(src).tokenize()?;
    let mut out: Vec<NullCompare> = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    // 前缀括号深度：原先每个 typeof 都回头重扫 `tokens[..i]`，在
    // `typeof a; `.repeat(N) 上是 O(N²)。一次预计算后 O(1) 取用。
    let mut prefix_depth: Vec<i32> = Vec::with_capacity(tokens.len());
    let mut depth_before = 0i32;
    for t in &tokens {
        prefix_depth.push(depth_before);
        match t.tok {
            Tok::LParen | Tok::LBracket => depth_before += 1,
            Tok::RParen | Tok::RBracket => depth_before = (depth_before - 1).max(0),
            _ => {}
        }
    }

    for (i, t) in tokens.iter().enumerate() {
        let tok = &t.tok;
        match tok {
            Tok::Op(Op::Eq3) | Tok::Op(Op::Ne3) | Tok::Op(Op::Eq2) | Tok::Op(Op::Ne2) => {
                // 比较链 `a === null === undefined` 的第二个 `===` 比较的是布尔结果，
                // 不是空值判别：左操作数本身就是上一条比较的右操作数时跳过。
                if i > 0 && is_comparison_rhs(&tokens, i - 1) {
                    continue;
                }
                let strict = matches!(tok, Tok::Op(Op::Eq3) | Tok::Op(Op::Ne3));
                // `typeof` 的结果恒为字符串，与 null/undefined 比较不判别；
                // 这类比较由下面的 typeof 分支负责。
                if lhs_is_typeof(&tokens, i) {
                    continue;
                }
                // 括号不影响等价性：`a === (null)` 与 `a === null` 同一判别。
                let r = skip_parens(&tokens, i + 1);
                match tokens.get(r).map(|t| &t.tok) {
                    Some(Tok::Ident("null")) => record(
                        &mut out,
                        &mut seen,
                        t.offset,
                        if strict {
                            NullForm::StrictNull
                        } else {
                            NullForm::LooseNull
                        },
                    ),
                    Some(Tok::Ident("undefined")) => record(
                        &mut out,
                        &mut seen,
                        t.offset,
                        if strict {
                            NullForm::StrictUndefined
                        } else {
                            NullForm::LooseUndefined
                        },
                    ),
                    // `void <任意表达式>` 恒为 undefined，不限于 `void 0`。
                    // 宽松的 `x == void 0` 等价于 `x == null`，按宽松 undefined 记，
                    // 否则调用方在 distinct 模式下会漏掉这一处（无从得知它存在）。
                    Some(Tok::Ident("void")) if is_void_operand(&tokens, r + 1) => record(
                        &mut out,
                        &mut seen,
                        t.offset,
                        if strict {
                            NullForm::VoidZero
                        } else {
                            NullForm::LooseUndefined
                        },
                    ),
                    _ => {}
                }
            }
            // `null === x` / `(undefined) === x` 这类左值写法；字段名叫
            // `null`/`undefined` 不算判别（`item.undefined === null` 里是属性名）
            Tok::Ident("null") | Tok::Ident("undefined") => {
                let prev = i.checked_sub(1).and_then(|j| tokens.get(j)).map(|t| &t.tok);
                // 属性名（`item.undefined`）不是判别；也不是前一个比较的右操作数
                // （`a == null === b` 里的 `null` 已被 `==` 记过，`===` 是布尔比较）
                // 括号包裹的右操作数（`a === (null)`）由比较符分支负责，不要双记。
                if matches!(
                    prev,
                    Some(Tok::Dot | Tok::OptDot | Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2))
                ) || is_compare_operand(&tokens, i)
                {
                    continue;
                }
                let is_null = matches!(tok, Tok::Ident("null"));
                // 跳过右值侧的闭合括号：`(null) === a` 的 `===` 在 RParen 之后
                let mut k = i + 1;
                while matches!(tokens.get(k).map(|t| &t.tok), Some(Tok::RParen)) {
                    k += 1;
                }
                let offset = tokens.get(k).map_or(t.offset, |n| n.offset);
                match tokens.get(k).map(|t| &t.tok) {
                    Some(Tok::Op(Op::Eq3)) | Some(Tok::Op(Op::Ne3)) => record(
                        &mut out,
                        &mut seen,
                        offset,
                        if is_null {
                            NullForm::StrictNull
                        } else {
                            NullForm::StrictUndefined
                        },
                    ),
                    Some(Tok::Op(Op::Eq2)) | Some(Tok::Op(Op::Ne2)) => record(
                        &mut out,
                        &mut seen,
                        offset,
                        if is_null {
                            NullForm::LooseNull
                        } else {
                            NullForm::LooseUndefined
                        },
                    ),
                    _ => {}
                }
            }
            // `void 0 === x`：左值侧的 void 形态（`void (1+2)` 等任意操作数同样恒 undefined）
            Tok::Ident("void") => {
                let operand = skip_parens(&tokens, i + 1);
                if !is_void_operand(&tokens, operand) {
                    continue;
                }
                let mut j = operand + 1;
                while matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::RParen)) {
                    j += 1;
                }
                let form = match tokens.get(j).map(|t| &t.tok) {
                    Some(Tok::Op(Op::Eq3 | Op::Ne3)) => NullForm::VoidZero,
                    // `void 0 == x` 是宽松比较，等价于 `x == null`
                    Some(Tok::Op(Op::Eq2 | Op::Ne2)) => NullForm::LooseUndefined,
                    _ => continue,
                };
                record(&mut out, &mut seen, tokens[j].offset, form);
            }
            // `typeof x === "undefined"`：往后找同层级的比较符。typeof 结果恒为字符串，
            // `==`/`!=` 与 `===`/`!==` 语义等价，一并识别。
            Tok::Ident("typeof") => {
                // 括号深度区分「typeof 操作数内部的括号」与「包住整个 typeof 表达式的
                // 括号」：`typeof (a) === ...` 与 `(typeof a) === ...` 都要认，但
                // `typeof (a === 'undefined')` 里的 `===` 属于操作数内部，不能认。
                // 起始深度要算上 typeof **之前**尚未闭合的左括号：`(typeof a ?? b)
                // === 'undefined'` 里的 `??` 位于 depth=1，不能当成最外层边界。
                let mut depth = prefix_depth[i];
                // typeof 的操作数可能以一元运算符开头（`typeof -a`），所以只有
                // 已经出现过操作数时，后面的二元运算符才说明 typeof 结果被继续
                // 变换（`typeof a + b === 'undefined'` 不是对 typeof 结果的判别）。
                let mut seen_operand = false;
                // 长度由词法器决定，不设固定窗口（长成员链不能漏判）。
                for k in 1..tokens.len().saturating_sub(i) {
                    let t = &tokens[i + k];
                    match t.tok {
                        // 同一个无边界区间里出现多个 typeof 时，若每个都扫到区间
                        // 末尾，`typeof a + `.repeat(N) 会退化成 O(N²)（88 KiB 实测
                        // 308 ms）。后一个 typeof 的结果与前一个的比较无关，截断。
                        Tok::Ident("typeof") => break,
                        Tok::LParen | Tok::LBracket => depth += 1,
                        Tok::RParen | Tok::RBracket => {
                            depth = (depth - 1).max(0);
                            if depth == 0 {
                                seen_operand = true;
                            }
                        }
                        Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2) if depth == 0 => {
                            if is_undefined_rhs(&tokens, i + k + 1) {
                                record(&mut out, &mut seen, t.offset, NullForm::TypeofUndefined);
                            }
                            break;
                        }
                        // 关系/算术运算符的优先级高于相等，出现后 typeof 结果已经
                        // 不是比较的左操作数了（`typeof a < b === 'undefined'`）。
                        Tok::Op(
                            Op::Plus
                            | Op::Minus
                            | Op::Star
                            | Op::Slash
                            | Op::Percent
                            | Op::Lt
                            | Op::Le
                            | Op::Gt
                            | Op::Ge,
                        ) if depth == 0 && seen_operand => break,
                        Tok::Ident("in" | "instanceof") if depth == 0 && seen_operand => break,
                        // 边界只在最外层生效；`typeof (a && b) === ...` 里的 `&&`
                        // 位于 depth=1，不能当成表达式边界。
                        // `??` 与 `&&`/`||` 同为逻辑边界：`typeof a ?? b === null`
                        // 里的 `=== null` 作用于 `b`，不是 typeof 的结果。
                        Tok::Comma | Tok::Op(Op::AndAnd | Op::OrOr | Op::Nullish | Op::Assign)
                            if depth == 0 =>
                        {
                            break;
                        }
                        Tok::Semi | Tok::LBrace | Tok::RBrace | Tok::Eof => break,
                        Tok::Ident(_) | Tok::Num(_) | Tok::Str(_) | Tok::Tpl(_) if depth == 0 => {
                            seen_operand = true;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    Ok(out)
}

/// Checks against a null model: in merged mode every strict form reports
/// [`Code::NullStrict`].
///
/// In distinct mode this function produces no diagnostics; which paths can really keep the
/// two apart is then validated item by item by the caller's `strict_paths` configuration
/// (the library does not make business decisions).
pub fn check(src: &str, mode: NullMode) -> Result<Vec<Diagnostic>, Error> {
    let compares = scan(src)?;
    let mut out = Vec::new();
    if mode == NullMode::Merge {
        for c in compares.iter().filter(|c| c.form().is_strict()) {
            out.push(
                Diagnostic::new(
                    Code::NullStrict,
                    format!(
                        "严格空值判别（{}），合并模型下 undefined 与 null 无法区分",
                        match c.form() {
                            NullForm::StrictNull => "null",
                            NullForm::StrictUndefined => "undefined",
                            NullForm::VoidZero => "void 0",
                            NullForm::TypeofUndefined => "typeof … 判 undefined",
                            _ => "",
                        }
                    ),
                )
                .with_offset(c.offset())
                .with_suggestion("改成 `== null` / `!= null`；确实需要区分时把该链配到 distinct"),
            );
        }
    }
    Ok(out)
}

fn record(out: &mut Vec<NullCompare>, seen: &mut HashSet<usize>, offset: usize, form: NullForm) {
    // 一个比较运算符只产生一条判别：`void 0 === null` 会同时命中 void 分支与
    // `=== null` 分支，只保留先记录的那条（左侧 void 形态优先）。
    // 用 HashSet 去重：原先对 out 线性扫描，在 `a === null; `.repeat(N) 上是 O(N²)。
    if seen.insert(offset) {
        out.push(NullCompare { offset, form });
    }
}

/// Skips any number of parentheses around the `void` operand: `void(0)` and
/// `void (((0)))` are equivalent.
fn skip_parens(tokens: &[crate::lexer::Token<'_>], mut j: usize) -> usize {
    while matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::LParen)) {
        j += 1;
    }
    j
}

/// Whether `tokens[j]` is the right operand of the immediately preceding comparison.
///
/// In the chain `a === null === b` the left operand of the second `===`, `null`, is exactly
/// the right-hand value of the previous comparison; the chain is already boolean there, so
/// the second comparison is not a null discrimination.
fn is_comparison_rhs(tokens: &[crate::lexer::Token<'_>], j: usize) -> bool {
    // `a === (null) === b`：第二个比较符左侧是闭合括号，先跳到匹配的左括号，
    // 看它前面是否就是比较符——是则第二个比较是布尔比较，不构成空值判别。
    if matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::RParen)) {
        let mut k = j;
        let mut depth = 0i32;
        while k > 0 {
            k -= 1;
            match &tokens[k].tok {
                Tok::RParen => depth += 1,
                Tok::LParen if depth == 0 => break,
                Tok::LParen => depth -= 1,
                _ => {}
            }
        }
        return k > 0
            && matches!(
                tokens.get(k - 1).map(|t| &t.tok),
                Some(Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2))
            );
    }
    matches!(
        tokens.get(j).map(|t| &t.tok),
        Some(Tok::Ident("null" | "undefined" | "true" | "false") | Tok::Num(_) | Tok::Str(_))
    ) && matches!(
        j.checked_sub(1).and_then(|k| tokens.get(k)).map(|t| &t.tok),
        Some(Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2))
    )
}

/// Whether the `null`/`undefined` at `tokens[j]` is the right operand of some comparison
/// (left parentheses may intervene: the `null` in `a === (null)` is recorded by the
/// comparison branch).
fn is_compare_operand(tokens: &[crate::lexer::Token<'_>], mut j: usize) -> bool {
    while j > 0 && matches!(tokens.get(j - 1).map(|t| &t.tok), Some(Tok::LParen)) {
        j -= 1;
    }
    j > 0
        && matches!(
            tokens.get(j - 1).map(|t| &t.tok),
            Some(Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2))
        )
}

/// Whether the left side of the comparison starts with `typeof` (its result is always a
/// string, so comparing it with null/undefined is not a null discrimination).
fn lhs_is_typeof(tokens: &[crate::lexer::Token<'_>], i: usize) -> bool {
    let mut j = i;
    let mut depth = 0i32;
    while j > 0 {
        j -= 1;
        match &tokens[j].tok {
            Tok::Ident("typeof") => return true,
            Tok::RParen | Tok::RBracket => depth += 1,
            Tok::LParen | Tok::LBracket => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            // 比较链 `a === b === null`：第二个比较符左侧已经是布尔结果，
            // 不可能由 typeof 判别；截断同时避免长链回头扫成 O(N²)。
            Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2) if depth == 0 => break,
            Tok::Comma | Tok::Semi | Tok::Op(Op::AndAnd | Op::OrOr | Op::Nullish | Op::Assign)
                if depth == 0 =>
            {
                break;
            }
            _ => {}
        }
    }
    false
}

/// Whether `void` is followed by an operand. `void <any expression>` is always undefined,
/// not only `void 0`.
fn is_void_operand(tokens: &[crate::lexer::Token<'_>], j: usize) -> bool {
    !matches!(
        tokens.get(j).map(|t| &t.tok),
        None | Some(
            Tok::Eof
                | Tok::Semi
                | Tok::Comma
                | Tok::RParen
                | Tok::RBracket
                | Tok::Op(
                    Op::Eq3
                        | Op::Ne3
                        | Op::Eq2
                        | Op::Ne2
                        | Op::AndAnd
                        | Op::OrOr
                        | Op::Nullish
                        | Op::Assign
                )
        )
    )
}

/// Whether the right-hand side is equivalent to `"undefined"`: a string literal, a template
/// with a single literal fragment, or either of those wrapped in parentheses.
fn is_undefined_rhs(tokens: &[crate::lexer::Token<'_>], j: usize) -> bool {
    let r = skip_parens(tokens, j);
    let matched = match tokens.get(r).map(|t| &t.tok) {
        Some(Tok::Str(s)) => s.as_ref() == "undefined",
        Some(Tok::Tpl(segs)) => {
            matches!(segs.as_slice(), [Seg::Lit(s)] if s.as_ref() == "undefined")
        }
        _ => false,
    };
    if !matched {
        return false;
    }
    // `'undefined' + x` / `'undefined'.length` / `'undefined'[0]` 等右侧还有
    // 更高优先级的运算，RHS 不是单纯的字符串字面量，不能算 typeof 判别。
    !matches!(
        tokens.get(r + 1).map(|t| &t.tok),
        Some(
            Tok::Dot
                | Tok::OptDot
                | Tok::LBracket
                | Tok::LParen
                | Tok::Ident("in" | "instanceof")
                | Tok::Op(
                    Op::Plus
                        | Op::Minus
                        | Op::Star
                        | Op::Slash
                        | Op::Percent
                        | Op::Lt
                        | Op::Le
                        | Op::Gt
                        | Op::Ge
                )
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_strict_and_loose_forms() {
        let src = r"
            item.a === null
            && item.b !== undefined
            && item.c == null
            && item.d != undefined
            && typeof item.e === 'undefined'
            && item.f === void 0
        ";
        let found = scan(src).unwrap();
        let forms: Vec<NullForm> = found.iter().map(|c| c.form()).collect();
        assert_eq!(
            forms,
            vec![
                NullForm::StrictNull,
                NullForm::StrictUndefined,
                NullForm::LooseNull,
                NullForm::LooseUndefined,
                NullForm::TypeofUndefined,
                NullForm::VoidZero,
            ]
        );
        assert!(found.iter().any(|c| c.form().is_strict()));
    }

    #[test]
    fn ignores_string_literals_and_comments() {
        let src = r#"
            // item.a === null
            "item.b !== undefined"
            && item.c == null
        "#;
        let found = scan(src).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].form(), NullForm::LooseNull);
    }

    #[test]
    fn merge_mode_rejects_strict_only() {
        let src = "item.a === null || item.b == null || typeof item.c === \"undefined\"";
        let diags = check(src, NullMode::Merge).unwrap();
        assert_eq!(diags.len(), 2);
        assert!(diags.iter().all(|d| d.code() == Code::NullStrict));
        assert!(
            diags
                .iter()
                .all(|d| d.severity() == crate::chain::Severity::Error)
        );
        assert!(diags[0].offset().is_some());

        assert!(check(src, NullMode::Distinct).unwrap().is_empty());
    }

    #[test]
    fn loose_void_compare_is_recorded_as_loose_undefined() {
        // `x == void 0` 与 `x == null` 等价：merge 模式不该报，但扫描必须记下来，
        // 否则 distinct 模式的调用方看不到这一处
        for src in [
            "x == void 0",
            "void 0 == x",
            "(void 0) != (x)",
            "x == void (1 + 2)",
        ] {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), NullForm::LooseUndefined, "{src}");
            assert!(!found[0].form().is_strict(), "{src}");
            assert!(check(src, NullMode::Merge).unwrap().is_empty(), "{src}");
        }

        // 严格形态仍然一律拦下
        for src in ["x === void 0", "void 0 === x"] {
            let found = scan(src).unwrap();
            assert_eq!(found[0].form(), NullForm::VoidZero, "{src}");
            assert_eq!(check(src, NullMode::Merge).unwrap().len(), 1, "{src}");
        }
    }

    #[test]
    fn typeof_detection_survives_long_member_chains() {
        // 6 个记号之后才出现 `===`，固定窗口会漏
        let src = "typeof item.myself.code === 'undefined'";
        let found = scan(src).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].form(), NullForm::TypeofUndefined);

        // 逗号是边界，不能跨到隔壁表达式
        let src = "typeof item.a, b === 'undefined'";
        assert!(scan(src).unwrap().is_empty());
    }

    #[test]
    fn typeof_detection_survives_parentheses() {
        for src in [
            "typeof (item.a) === 'undefined'",
            "(typeof item.a) === 'undefined'",
            "typeof ((item.a)) !== 'undefined'",
        ] {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), NullForm::TypeofUndefined, "{src}");
        }

        // 比较符在 typeof 操作数内部，不是对 typeof 结果的判别
        assert!(scan("typeof (item.a === 'undefined')").unwrap().is_empty());
    }

    #[test]
    fn typeof_does_not_cross_logical_operators() {
        let src = "typeof item.a && item.b === 'undefined'";
        assert!(scan(src).unwrap().is_empty());
        let src = "typeof item.a || item.b !== null";
        assert_eq!(scan(src).unwrap().len(), 1); // 右值的 `!== null` 仍应识别
        assert_eq!(scan(src).unwrap()[0].form(), NullForm::StrictNull);
    }

    #[test]
    fn nullish_is_a_logical_boundary_for_null_discrimination() {
        // `??` 与 `&&`/`||` 同为逻辑边界。JS 里 `===` 优先级高于 `??`：
        // `typeof a ?? b === null` 等价于 `typeof a ?? (b === null)`，
        // 右侧是真实判别；若把 `??` 当普通记号，lhs_is_typeof 会一路回溯到
        // typeof 而漏报（fail-open，合并模型下静默改写语义）。
        let found = scan("typeof a ?? b === null").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].form(), NullForm::StrictNull);
        assert_eq!(
            check("typeof a ?? b === null", NullMode::Merge)
                .unwrap()
                .len(),
            1
        );

        // 反向：`typeof a ?? b === 'undefined'` 里的 `===` 作用于 `b`，
        // 不是 typeof 结果，两侧都不能报 TypeofUndefined。
        assert!(scan("typeof a ?? b === 'undefined'").unwrap().is_empty());

        // 括号改变结合方式后，`===` 确实作用于 typeof 结果，必须报。
        let found = scan("(typeof a ?? b) === 'undefined'").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].form(), NullForm::TypeofUndefined);

        // void 侧同理：`void 0 ?? a === null` 的 `=== null` 作用于 `a`。
        let found = scan("void 0 ?? a === null").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].form(), NullForm::StrictNull);
    }

    #[test]
    fn void_zero_accepts_parenthesized_and_left_value_forms() {
        for src in [
            "item.a === void(0)",
            "item.a === void (0)",
            "void 0 === item.a",
            "void(0) !== item.a",
        ] {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), NullForm::VoidZero, "{src}");
        }
    }

    #[test]
    fn one_operator_yields_one_discriminant() {
        for src in [
            "void 0 === null",
            "void(0) === null",
            "void 0 === undefined",
        ] {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), NullForm::VoidZero, "{src}");
        }
        // 左值先记录者优先：`null === void 0` 保留 StrictNull
        let found = scan("null === void 0").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].form(), NullForm::StrictNull);
        assert_eq!(check("void 0 === null", NullMode::Merge).unwrap().len(), 1);
    }

    #[test]
    fn void_recognizes_nested_parentheses() {
        for src in ["void (((0))) === item.a", "item.a === void ((0))"] {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), NullForm::VoidZero, "{src}");
        }
    }

    #[test]
    fn typeof_recognizes_loose_equality_and_nested_logic() {
        for src in [
            "typeof item.a == 'undefined'",
            "typeof item.a != 'undefined'",
            "typeof (item.a && item.b) === 'undefined'",
            "typeof ((item.a || item.b)) !== 'undefined'",
            "typeof item.m0.m1.m2.m3.m4.m5.m6.m7 === 'undefined'",
        ] {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), NullForm::TypeofUndefined, "{src}");
        }
    }

    #[test]
    fn property_named_null_or_undefined_is_not_a_check() {
        for (src, want) in [
            ("item.undefined === null", NullForm::StrictNull),
            ("item.null === undefined", NullForm::StrictUndefined),
        ] {
            let found = scan(src).unwrap();
            // 只有右侧的真判别，属性名本身不算
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), want, "{src}");
        }
    }

    #[test]
    fn division_is_allowed_and_regex_is_caller_responsibility() {
        // 0.1.5 起 `/` 是合法的算术运算符，不能整体拒绝
        let found = scan("item.a / 2 === null").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].form(), NullForm::StrictNull);
    }

    #[test]
    fn typeof_is_not_confused_by_higher_precedence_operators() {
        for src in [
            "typeof a < b === 'undefined'",
            "typeof a > b === 'undefined'",
            "typeof a + b === 'undefined'",
            "typeof a - b === 'undefined'",
            "typeof a === 'undefined' + x",
            "typeof a === ('undefined' + x)",
            "typeof a === 'undefined'.length",
            "typeof a === 'undefined'[0]",
        ] {
            assert!(scan(src).unwrap().is_empty(), "{src}");
        }
        // 一元负号是 typeof 操作数的一部分，仍应识别
        let found = scan("typeof -a === 'undefined'").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].form(), NullForm::TypeofUndefined);
    }

    #[test]
    fn plain_comparisons_are_not_null_checks() {
        let src = "item.a === 0 && item.b === '' && item.c === false";
        assert!(scan(src).unwrap().is_empty());
    }

    #[test]
    fn whole_predicate_from_corpus_shape() {
        let src = "item.status?.status_id !== 0 && item.status?.status_id !== 1";
        let diags = check(src, NullMode::Merge).unwrap();
        assert!(diags.is_empty(), "数字比较不应被当成空值判别");
    }

    #[test]
    fn chained_comparisons_are_not_null_checks() {
        // `a == null === b` 的真判别只有 `== null` 一次；后面是布尔比较
        let cases = [
            ("a == null === b", NullForm::LooseNull),
            ("a === null === b", NullForm::StrictNull),
            ("a === null === undefined", NullForm::StrictNull),
            // 括号包裹的比较右操作数仍是上一条比较的右值
            ("a === (null) === undefined", NullForm::StrictNull),
        ];
        for (src, expected) in cases {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            assert_eq!(found[0].form(), expected, "{src}");
        }
    }

    #[test]
    fn parenthesized_null_operands_are_recognized_once() {
        let cases = [
            ("a === (null)", NullForm::StrictNull),
            ("a !== ((undefined))", NullForm::StrictUndefined),
            ("(null) === a", NullForm::StrictNull),
            ("a === (void 0)", NullForm::VoidZero),
        ];
        for (src, expected) in cases {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            assert_eq!(found[0].form(), expected, "{src}");
        }
    }

    #[test]
    fn void_of_any_expression_is_undefined() {
        for src in ["a === void 1", "a === void -0", "void 1 === a"] {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), NullForm::VoidZero, "{src}");
        }
    }

    #[test]
    fn typeof_undefined_accepts_template_and_parenthesized_string() {
        for src in [
            "typeof a === 'undefined'",
            "typeof a === `undefined`",
            "typeof a === ('undefined')",
        ] {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}");
            assert_eq!(found[0].form(), NullForm::TypeofUndefined, "{src}");
        }
    }

    #[test]
    fn typeof_result_is_never_null() {
        for src in ["typeof a === null", "typeof a !== null"] {
            assert!(scan(src).unwrap().is_empty(), "{src}");
        }
    }

    #[test]
    fn long_inputs_scan_in_linear_time() {
        // 曾经每个 typeof 回头重扫前缀、往后扫到区间末尾，且 record 对结果线性
        // 去重；`typeof a + ` * 4000 在 release 下要 90 ms 且随规模平方增长。
        // 这里用宽松阈值钉住复杂度回归（O(n) 实际 < 5 ms，O(n²) > 90 ms）。
        let cases = [
            "typeof a; ".repeat(4000),
            "typeof a + ".repeat(4000),
            "a === null; ".repeat(4000),
            "a === ".repeat(4000),
        ];
        for src in cases {
            let start = std::time::Instant::now();
            let r = scan(&src).unwrap();
            let elapsed = start.elapsed();
            assert!(
                elapsed.as_secs() < 2,
                "扫描退化：{} bytes 用时 {elapsed:?}",
                src.len()
            );
            assert_eq!(
                r.len(),
                if src.starts_with("a === null") {
                    4000
                } else {
                    0
                }
            );
        }
    }

    #[test]
    fn typeof_boundary_truncation_does_not_miss_real_checks() {
        // 新增的「遇到下一个 typeof 截断」只能阻止跨 typeof 的误判，
        // 不能漏掉每个 typeof 各自紧邻的比较。
        let found = scan("typeof a === 'undefined' && typeof b === 'undefined'").unwrap();
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|c| c.form() == NullForm::TypeofUndefined));
        // 拼接里 `typeof b === 'undefined'` 本身是真实判别，仍要报（且只报这一条）
        assert_eq!(
            scan("typeof a + typeof b === 'undefined'").unwrap().len(),
            1
        );
    }

    #[test]
    fn diagnostic_text_does_not_assume_specific_operator() {
        let d = check("a !== null", NullMode::Merge).unwrap();
        assert_eq!(d.len(), 1);
        assert!(!d[0].to_string().contains("`=== null`"));
    }
}
