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
//! ```text
//! scan(src)  ->  Vec<NullCompare>          // 纯事实，位置 + 形态
//! check(src, NullMode::Merge) -> Vec<Diagnostic>   // 合并模式下严格判别即 E_NULL_STRICT
//! ```

use crate::chain::{Code, Diagnostic};
use crate::error::Error;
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
/// 遇到词法器不认的语法（正则字面量等）会直接返回错误——这类源码本来也进不了
/// 定型模式。
pub fn scan(src: &str) -> Result<Vec<NullCompare>, Error> {
    let tokens = Lexer::new(src).tokenize()?;
    let mut out: Vec<NullCompare> = Vec::new();

    for (i, t) in tokens.iter().enumerate() {
        let tok = &t.tok;
        match tok {
            Tok::Op(Op::Eq3) | Tok::Op(Op::Ne3) | Tok::Op(Op::Eq2) | Tok::Op(Op::Ne2) => {
                let strict = matches!(tok, Tok::Op(Op::Eq3) | Tok::Op(Op::Ne3));
                match tokens.get(i + 1).map(|t| &t.tok) {
                    Some(Tok::Ident("null")) => {
                        record(
                            &mut out,
                            t.offset,
                            if strict {
                                NullForm::StrictNull
                            } else {
                                NullForm::LooseNull
                            },
                        );
                    }
                    Some(Tok::Ident("undefined")) => {
                        record(
                            &mut out,
                            t.offset,
                            if strict {
                                NullForm::StrictUndefined
                            } else {
                                NullForm::LooseUndefined
                            },
                        );
                    }
                    // `=== void 0`
                    Some(Tok::Ident("void")) if strict => {
                        if let Some(Tok::Num(n)) = tokens.get(i + 2).map(|t| &t.tok) {
                            if *n == 0.0 {
                                record(&mut out, t.offset, NullForm::VoidZero);
                            }
                        }
                    }
                    _ => {}
                }
            }
            // `null === x` / `undefined !== x` 这类左值写法
            Tok::Ident("null") | Tok::Ident("undefined") => {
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
            // `typeof x === "undefined"`：往后找同层级的 `=== "undefined"`
            Tok::Ident("typeof") => {
                for k in 1..=5 {
                    let Some(Tok::Op(Op::Eq3) | Tok::Op(Op::Ne3)) =
                        tokens.get(i + k).map(|t| &t.tok)
                    else {
                        continue;
                    };
                    let is_undefined = matches!(
                        tokens.get(i + k + 1).map(|t| &t.tok),
                        Some(Tok::Str(s)) if s.as_ref() == "undefined"
                    );
                    if is_undefined {
                        if let Some(op) = tokens.get(i + k) {
                            record(&mut out, op.offset, NullForm::TypeofUndefined);
                        }
                    }
                    break;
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
    if !out.iter().any(|c| c.offset == offset && c.form == form) {
        out.push(NullCompare { offset, form });
    }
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
}
