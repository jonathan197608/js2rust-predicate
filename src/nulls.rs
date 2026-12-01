//! 空值判别的编译期扫描（合并 / 区分两种空值模型）。
//!
//! 定型的 Rust 类型里 `Option<T>` 只有一个 `None`，而 JS 有 `undefined` 与 `null`
//! 两个值。默认模型把它们**合并**，此时源码里出现的严格判别
//! （`=== null`、`!== undefined`、`typeof x === "undefined"`、`=== void 0`）
//! 就是"翻译会悄悄改语义"的信号，必须在编译期拦下来。
//!
//! 本模块用 crate 内的词法器扫描源码（不会把字符串字面量里的 `=== null` 误判），
//! 给出带字节偏移的判别清单；是否阻断由调用方按配置决定：
//!
//! 已知边界：`${...}` 模板片段里的比较看不到（词法器把模板整体当一个记号）；
//! 谓词语料里没有这种写法，js2rust 若遇到请先在上游把模板常量折叠掉。
//!
//! ```text
//! scan(src)  ->  Vec<NullCompare>          // 纯事实，位置 + 形态
//! check(src, NullMode::Merge) -> Vec<Diagnostic>   // 合并模式下严格判别即 E_NULL_STRICT
//! ```

use crate::chain::{Code, Diagnostic};
use crate::error::{Error, ErrorKind};
use crate::lexer::{Lexer, Op, Tok};

/// 空值判别的形态。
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
    /// 是否"严格"判别（只在区分模型下才有意义）。
    pub fn is_strict(self) -> bool {
        matches!(
            self,
            NullForm::StrictNull
                | NullForm::StrictUndefined
                | NullForm::TypeofUndefined
                | NullForm::VoidZero
        )
    }

    /// 源码里对应的写法（诊断文案用）。
    pub fn as_str(self) -> &'static str {
        match self {
            NullForm::LooseNull => "== null",
            NullForm::LooseUndefined => "== undefined",
            NullForm::StrictNull => "=== null",
            NullForm::StrictUndefined => "=== undefined",
            NullForm::TypeofUndefined => "typeof … === \"undefined\"",
            NullForm::VoidZero => "=== void 0",
        }
    }
}

/// 一次空值判别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NullCompare {
    offset: usize,
    form: NullForm,
}

impl NullCompare {
    /// 比较运算符在源码中的字节偏移。
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// 判别形态。
    pub fn form(&self) -> NullForm {
        self.form
    }
}

/// 空值模型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NullMode {
    /// `undefined` 与 `null` 都折成 `None`（默认）
    Merge,
    /// 两者区分（`Option<Option<T>>` 或带哨兵的类型），严格判别合法
    Distinct,
}

/// 扫描源码里所有的空值判别。
///
/// 输入应当是**谓词表达式**（契约内语法）。整段 JS 会因正则、模板插值等直接返回
/// 错误——这类源码本来也进不了定型模式，调用方应在传入前筛掉。
pub fn scan(src: &str) -> Result<Vec<NullCompare>, Error> {
    let tokens = Lexer::new(src).tokenize()?;
    // 正则在词法器里被拆成 `/` 除法记号，内容会被逐记号误报（`/undefined === null/`
    // 会报两条严格判别）。契约内语法本来就不含正则/除法，遇到直接拒绝。
    if let Some(t) = tokens.iter().find(|t| matches!(t.tok, Tok::Op(Op::Slash))) {
        return Err(
            Error::new(ErrorKind::Unsupported, "正则与除法不在契约内").with_offset(t.offset)
        );
    }
    let mut out: Vec<NullCompare> = Vec::new();

    for (i, t) in tokens.iter().enumerate() {
        let tok = &t.tok;
        match tok {
            Tok::Op(Op::Eq3) | Tok::Op(Op::Ne3) | Tok::Op(Op::Eq2) | Tok::Op(Op::Ne2) => {
                // 比较链 `a === null === undefined` 的第二个 `===` 比较的是布尔结果，
                // 不是空值判别：左操作数本身就是上一条比较的右操作数时跳过。
                if is_comparison_rhs(&tokens, i - 1) {
                    continue;
                }
                let strict = matches!(tok, Tok::Op(Op::Eq3) | Tok::Op(Op::Ne3));
                match tokens.get(i + 1).map(|t| &t.tok) {
                    Some(Tok::Ident("null")) => record(
                        &mut out,
                        t.offset,
                        if strict {
                            NullForm::StrictNull
                        } else {
                            NullForm::LooseNull
                        },
                    ),
                    Some(Tok::Ident("undefined")) => record(
                        &mut out,
                        t.offset,
                        if strict {
                            NullForm::StrictUndefined
                        } else {
                            NullForm::LooseUndefined
                        },
                    ),
                    // `=== void 0` / `=== void(0)` / `=== void (((0)))`
                    Some(Tok::Ident("void")) if strict => {
                        let j = skip_parens(&tokens, i + 2);
                        if matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::Num(n)) if *n == 0.0) {
                            record(&mut out, t.offset, NullForm::VoidZero);
                        }
                    }
                    _ => {}
                }
            }
            // `null === x` / `void 0 === x` 这类左值写法；字段名叫 `null`/`undefined`
            // 不算判别（`item.undefined === null` 里 `undefined` 是属性名）
            Tok::Ident("null") | Tok::Ident("undefined") => {
                let prev = i.checked_sub(1).and_then(|j| tokens.get(j)).map(|t| &t.tok);
                // 属性名（`item.undefined`）不是判别；也不是前一个比较的右操作数
                // （`a == null === b` 里的 `null` 已被 `==` 记过，`===` 是布尔比较）
                if matches!(
                    prev,
                    Some(Tok::Dot | Tok::OptDot | Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2))
                ) {
                    continue;
                }
                let is_null = matches!(tok, Tok::Ident("null"));
                let offset = tokens.get(i + 1).map_or(t.offset, |n| n.offset);
                match tokens.get(i + 1).map(|t| &t.tok) {
                    Some(Tok::Op(Op::Eq3)) | Some(Tok::Op(Op::Ne3)) => record(
                        &mut out,
                        offset,
                        if is_null {
                            NullForm::StrictNull
                        } else {
                            NullForm::StrictUndefined
                        },
                    ),
                    Some(Tok::Op(Op::Eq2)) | Some(Tok::Op(Op::Ne2)) => record(
                        &mut out,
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
            // `void 0 === x`：左值侧的 void 形态
            Tok::Ident("void") => {
                let mut j = skip_parens(&tokens, i + 1);
                if !matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::Num(n)) if *n == 0.0) {
                    continue;
                }
                j += 1;
                while matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::RParen)) {
                    j += 1;
                }
                if matches!(
                    tokens.get(j).map(|t| &t.tok),
                    Some(Tok::Op(Op::Eq3 | Op::Ne3))
                ) {
                    record(&mut out, tokens[j].offset, NullForm::VoidZero);
                }
            }
            // `typeof x === "undefined"`：往后找同层级的比较符。typeof 结果恒为字符串，
            // `==`/`!=` 与 `===`/`!==` 语义等价，一并识别。
            Tok::Ident("typeof") => {
                // 括号深度区分「typeof 操作数内部的括号」与「包住整个 typeof 表达式的
                // 括号」：`typeof (a) === ...` 与 `(typeof a) === ...` 都要认，但
                // `typeof (a === 'undefined')` 里的 `===` 属于操作数内部，不能认。
                let mut depth = 0i32;
                // 长度由词法器决定，不设固定窗口（长成员链不能漏判）。
                for k in 1..tokens.len().saturating_sub(i) {
                    let t = &tokens[i + k];
                    match t.tok {
                        Tok::LParen | Tok::LBracket => depth += 1,
                        Tok::RParen | Tok::RBracket => depth = (depth - 1).max(0),
                        Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2) if depth == 0 => {
                            let is_undefined = matches!(
                                tokens.get(i + k + 1).map(|t| &t.tok),
                                Some(Tok::Str(s)) if s.as_ref() == "undefined"
                            );
                            if is_undefined {
                                record(&mut out, t.offset, NullForm::TypeofUndefined);
                            }
                            break;
                        }
                        // 边界只在最外层生效；`typeof (a && b) === ...` 里的 `&&`
                        // 位于 depth=1，不能当成表达式边界。
                        Tok::Comma | Tok::Op(Op::AndAnd | Op::OrOr | Op::Assign) if depth == 0 => {
                            break;
                        }
                        Tok::Semi | Tok::LBrace | Tok::RBrace | Tok::Eof => break,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    Ok(out)
}

/// 按空值模型检查：合并模式下，严格判别一律报 [`Code::NullStrict`]。
///
/// 区分模式下本函数不产生诊断——此时哪些路径真能区分由调用方按
/// `strict_paths` 配置逐条校验（库不替业务决定）。
pub fn check(src: &str, mode: NullMode) -> Result<Vec<Diagnostic>, Error> {
    let compares = scan(src)?;
    let mut out = Vec::new();
    if mode == NullMode::Merge {
        for c in compares.iter().filter(|c| c.form().is_strict()) {
            out.push(
                Diagnostic::new(
                    Code::NullStrict,
                    format!(
                        "`{}` 是严格空值判别，合并模型下 undefined 与 null 无法区分",
                        c.form().as_str()
                    ),
                )
                .with_offset(c.offset())
                .with_suggestion("改成 `== null` / `!= null`；确实需要区分时把该链配到 distinct"),
            );
        }
    }
    Ok(out)
}

fn record(out: &mut Vec<NullCompare>, offset: usize, form: NullForm) {
    // 一个比较运算符只产生一条判别：`void 0 === null` 会同时命中 void 分支与
    // `=== null` 分支，只保留先记录的那条（左侧 void 形态优先）。
    if !out.iter().any(|c| c.offset == offset) {
        out.push(NullCompare { offset, form });
    }
}

/// 跳过 `void` 操作数外任意层括号：`void(0)` / `void (((0)))` 等价。
fn skip_parens(tokens: &[crate::lexer::Token<'_>], mut j: usize) -> usize {
    while matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::LParen)) {
        j += 1;
    }
    j
}

/// `tokens[j]` 是否是紧邻前一条比较运算符的右操作数。
///
/// 比较链 `a === null === b` 中，第二个 `===` 的左操作数 `null` 正是上一条比较的右值，
/// 此时整条链的值已经是布尔，第二个比较不构成空值判别。
fn is_comparison_rhs(tokens: &[crate::lexer::Token<'_>], j: usize) -> bool {
    matches!(
        tokens.get(j).map(|t| &t.tok),
        Some(Tok::Ident("null" | "undefined" | "true" | "false") | Tok::Num(_) | Tok::Str(_))
    ) && matches!(
        j.checked_sub(1).and_then(|k| tokens.get(k)).map(|t| &t.tok),
        Some(Tok::Op(Op::Eq3 | Op::Ne3 | Op::Eq2 | Op::Ne2))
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
    fn regex_is_rejected_instead_of_false_positive() {
        let err = scan("/undefined === null/").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);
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
        ];
        for (src, expected) in cases {
            let found = scan(src).unwrap();
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            assert_eq!(found[0].form(), expected, "{src}");
        }
    }
}
