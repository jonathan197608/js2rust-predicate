//! Compile-time checking of chain access (reused by codegen).
//!
//! This module **touches no data and evaluates nothing**: the input is a chain's segment
//! sequence plus each segment's static type, and the output is the three things codegen
//! needs —
//!
//! 1. **which segments need a null check**, deciding between `as_ref()?` and a bare field
//!    access;
//! 2. **which segments disagree with the JS spelling**: accessing a nullable container
//!    without `?.`, adding `?.` to a non-nullable one, a variable key on a typed struct …
//!    all errors that can be caught at compile time;
//! 3. **what this chain should be called**: deterministic, deduplicated, name clashes
//!    resolved automatically.
//!
//! The rules mirror "js2rust typed-struct chain access translation spec" one to one, and
//! the error codes keep the document numbering (`E_NONOPT_ON_OPTIONAL`,
//! `E_DYN_KEY_ON_STRUCT`, …).
//!
//! # Example
//!
//! ```text
//! item.detail?.logistics_company     // detail: Option<Detail>
//!
//! Chain {
//!     base: Base::Item,
//!     base_ty: SegType::Present,
//!     segs: [
//!         Segment::field("detail", SegType::Optional, false),
//!         Segment::field("logistics_company", SegType::Optional, true),
//!     ],
//! }
//!
//! plan(&chain).steps == [OptField("detail"), OptField("logistics_company")]
//! plan(&chain).returns_option == true
//! plan(&chain).diagnostics == []       // a leaf Option segment needs no `?.`
//! ```
//!
//! Note where `?.` belongs: the `?.` in `a?.b` is recorded on the segment being accessed,
//! `b`, and the check compares its container (the previous segment's type).
//!
//! Dropping the `?.` from the same chain yields one error (descending past an `Option`
//! field without an optional chain):
//!
//! ```text
//! plan(&chain).diagnostics[0].code_str() == "E_NONOPT_ON_OPTIONAL"
//! ```

use std::collections::BTreeSet;
use std::fmt;

/// JS array index bound (2^32): at or above it a key is not an array index and yields
/// `undefined`. It also stops `f64 as usize` from saturating to `usize::MAX` on huge
/// constants.
const MAX_ARRAY_INDEX: f64 = 4_294_967_296.0;

/// The base of a chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Base<'s> {
    /// `item` (the current row)
    Item,
    /// `params`
    Params,
    /// A local binding (a `const`/`let`/`var` variable, or a `.some` callback parameter),
    /// carrying the variable name so diagnostics and `/// js:` comments can show `x.b`
    /// instead of a placeholder
    Local(&'s str),
}

impl<'s> Base<'s> {
    fn name(self) -> &'s str {
        match self {
            Base::Item => "item",
            Base::Params => "params",
            Base::Local(name) => name,
        }
    }
}

/// The static type of a variable subscript.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IndexTy {
    /// Integer (`i64` and friends); a single `try_from` rejects negatives and overflow
    /// when converting to `usize`
    I64,
    /// Float; it needs an extra integrality check (`1.0` is an index, `1.5` is
    /// `undefined`)
    F64,
}

impl IndexTy {
    fn key(self) -> &'static str {
        match self {
            IndexTy::I64 => "i64",
            IndexTy::F64 => "f64",
        }
    }
}

/// The shape of one chain segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SegKind<'s> {
    /// `.name`, or a static key such as `["name"]` (the caller folds both into this one
    /// form when building the model)
    Field(&'s str),
    /// `[k]` with a literal subscript (already evaluated; kept as a float so an illegal
    /// index such as `1.5` stays detectable)
    ConstIndex(f64),
    /// `[expr]` with a variable subscript
    VarIndex {
        /// The variable name, used only in diagnostic text and naming
        name: &'s str,
        /// The variable's static type
        ty: IndexTy,
    },
}

/// The type of value a segment yields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegType<'s> {
    /// Always present (not optional in the JSDoc)
    Present,
    /// Nullable: the key may be missing from the data, or explicitly `null`
    Optional,
    /// An `Object.<string, T>` dictionary; the `&str` is the element type as written
    /// (used to detect mixed types)
    Map(&'s str),
    /// A nullable dictionary `Object.<string, T>|null`: access semantics match
    /// [`SegType::Map`], but the container is nullable, so a later non-optional access
    /// reports `E_NONOPT_ON_OPTIONAL`. It is a separate state because `Map`'s nullability
    /// must not be lost: losing it means letting a real TypeError through.
    OptMap(&'s str),
    /// Cannot be inferred: treated as always present, and nullability raises no error
    Unknown,
}

impl<'s> SegType<'s> {
    /// Whether this segment may be null/undefined.
    pub fn is_nullable(self) -> bool {
        matches!(self, SegType::Optional | SegType::OptMap(_))
    }

    /// Returns the element type as written when this is a dictionary (nullable or not).
    pub fn map_value(self) -> Option<&'s str> {
        match self {
            SegType::Map(v) | SegType::OptMap(v) => Some(v),
            _ => None,
        }
    }
}

/// One segment of a chain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment<'s> {
    /// The segment shape
    pub kind: SegKind<'s>,
    /// Whether the JS wrote `?.` (a static key may also be spelled `?.["..."]`, which
    /// counts as true as well)
    pub optional: bool,
    /// The type of value this segment yields
    pub ty: SegType<'s>,
}

impl<'s> Segment<'s> {
    /// A field segment.
    pub fn field(name: &'s str, ty: SegType<'s>, optional: bool) -> Self {
        Self {
            kind: SegKind::Field(name),
            optional,
            ty,
        }
    }

    /// A literal-subscript segment.
    pub fn const_index(k: f64, ty: SegType<'s>, optional: bool) -> Self {
        Self {
            kind: SegKind::ConstIndex(k),
            optional,
            ty,
        }
    }

    /// A variable-subscript segment.
    pub fn var_index(name: &'s str, index_ty: IndexTy, ty: SegType<'s>, optional: bool) -> Self {
        Self {
            kind: SegKind::VarIndex { name, ty: index_ty },
            optional,
            ty,
        }
    }
}

/// A chain: a base plus a number of segments.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chain<'s> {
    /// The base
    pub base: Base<'s>,
    /// The base's own type (`Optional` when `params` is declared nullable)
    pub base_ty: SegType<'s>,
    /// The segment sequence, in JS source order
    pub segs: &'s [Segment<'s>],
}

impl<'s> Chain<'s> {
    /// A non-nullable chain based on `item`.
    pub fn item(segs: &'s [Segment<'s>]) -> Self {
        Self {
            base: Base::Item,
            base_ty: SegType::Present,
            segs,
        }
    }

    /// A chain based on a local binding (a `const`/`let` variable or a `.some`
    /// parameter).
    pub fn local(name: &'s str, nullable: bool, segs: &'s [Segment<'s>]) -> Self {
        Self {
            base: Base::Local(name),
            base_ty: if nullable {
                SegType::Optional
            } else {
                SegType::Present
            },
            segs,
        }
    }

    /// A chain based on `params`, with its nullability given explicitly.
    pub fn params(nullable: bool, segs: &'s [Segment<'s>]) -> Self {
        Self {
            base: Base::Params,
            base_ty: if nullable {
                SegType::Optional
            } else {
                SegType::Present
            },
            segs,
        }
    }
}

/// The diagnostic severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    /// Blocks generation
    Error,
    /// Does not block, but should be cleaned up
    Warning,
}

/// Diagnostic codes, matching the numbering of the spec document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    /// An `Option` segment used as base or middle segment while the JS wrote no `?.`
    /// (`E_NONOPT_ON_OPTIONAL`)
    NonOptOnOptional,
    /// A variable key on a typed struct (`E_DYN_KEY_ON_STRUCT`)
    DynamicKeyOnStruct,
    /// A numeric constant subscript on a Map cannot be expressed as a decimal `usize`
    /// (`E_MAP_NONCANON_INDEX`): `-1` / `1.5` / very large values are legal string keys in
    /// JS, but `Step::Index` would saturate or truncate them.
    MapNonCanonicalIndex,
    /// The `T` of `Object.<string, T>` is not unique (`E_MAP_VALUE_MIXED`)
    MapValueMixed,
    /// A non-whitelisted call appears on the chain (`E_CHAIN_HAS_CALL`)
    ChainHasCall,
    /// A strict null comparison in merged mode (`E_NULL_STRICT`)
    NullStrict,
    /// Still clashing after disambiguation hit its limit (`E_NAME_UNRESOLVED`)
    NameCollisionUnresolved,
    /// `?.` written on a non-nullable field (`W_REDUNDANT_CHAIN`)
    RedundantOptionalChain,
}

impl Code {
    /// The error-code string as documented.
    pub fn as_str(self) -> &'static str {
        match self {
            Code::NonOptOnOptional => "E_NONOPT_ON_OPTIONAL",
            Code::DynamicKeyOnStruct => "E_DYN_KEY_ON_STRUCT",
            Code::MapNonCanonicalIndex => "E_MAP_NONCANON_INDEX",
            Code::MapValueMixed => "E_MAP_VALUE_MIXED",
            Code::ChainHasCall => "E_CHAIN_HAS_CALL",
            Code::NullStrict => "E_NULL_STRICT",
            Code::NameCollisionUnresolved => "E_NAME_UNRESOLVED",
            Code::RedundantOptionalChain => "W_REDUNDANT_CHAIN",
        }
    }

    /// The severity.
    pub fn severity(self) -> Severity {
        match self {
            Code::RedundantOptionalChain => Severity::Warning,
            _ => Severity::Error,
        }
    }
}

/// One diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    code: Code,
    segment: Option<usize>,
    offset: Option<usize>,
    message: String,
    suggestion: Option<String>,
}

impl Diagnostic {
    /// Builds a diagnostic.
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            segment: None,
            offset: None,
            message: message.into(),
            suggestion: None,
        }
    }

    /// Attaches it to a segment index on the chain.
    #[must_use]
    pub fn with_segment(mut self, segment: usize) -> Self {
        self.segment = Some(segment);
        self
    }

    /// Attaches a source byte offset (used by the null-comparison scan).
    #[must_use]
    pub fn with_offset(mut self, offset: usize) -> Self {
        self.offset = Some(offset);
        self
    }

    /// Adds a fix suggestion that can be pasted straight to the upstream author.
    #[must_use]
    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    /// The diagnostic code.
    pub fn code(&self) -> Code {
        self.code
    }

    /// The diagnostic code as a string.
    pub fn code_str(&self) -> &'static str {
        self.code.as_str()
    }

    /// The severity.
    pub fn severity(&self) -> Severity {
        self.code.severity()
    }

    /// The segment index on the chain (`None` for null-comparison diagnostics).
    pub fn segment(&self) -> Option<usize> {
        self.segment
    }

    /// The source byte offset.
    pub fn offset(&self) -> Option<usize> {
        self.offset
    }

    /// A human-readable message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// A fix suggestion.
    pub fn suggestion(&self) -> Option<&str> {
        self.suggestion.as_deref()
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)?;
        if let Some(s) = &self.suggestion {
            write!(f, " 建议：{s}")?;
        }
        Ok(())
    }
}

/// One step of a generation plan, describing "what kind of value this segment yields".
///
/// The `?` prefix is not expressed here — it follows from whether the **previous** step is
/// an Option, which codegen can track while rendering in order (see
/// `examples/chain_check.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'s> {
    /// A non-nullable field: `self.name`. Use [`Step::MapField`] when the container is a
    /// `Map`.
    Field(&'s str),
    /// A nullable field: `self.name.as_ref()`, yielding `Option<&T>`
    OptField(&'s str),
    /// A static key on a `Map` container: `m.get("name")`, always `Option<&T>`.
    /// `Step::Field` used to document that it degrades to `m.get` on a Map while still
    /// reporting `is_option() == false`, which conflicted with the Option semantics of
    /// `Index`/`VarIndex`; a separate step removes the ambiguity.
    MapField(&'s str),
    /// A constant subscript: `self.arr.get(k)`, yielding `Option<&T>`; when the container
    /// is a `Map` the key is the decimal string (`m["0"]`), decided by codegen from its own
    /// type table
    Index(usize),
    /// A variable subscript: `self.arr.get(idx)`, yielding `Option<&T>`
    VarIndex(IndexTy),
}

impl Step<'_> {
    /// Whether this step yields an `Option`, which decides whether the next needs a `?`.
    pub fn is_option(&self) -> bool {
        !matches!(self, Step::Field(_))
    }
}

/// The generation plan for one chain.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainPlan<'s> {
    steps: Vec<Step<'s>>,
    returns_option: bool,
    constant_undefined: bool,
    diagnostics: Vec<Diagnostic>,
}

impl<'s> ChainPlan<'s> {
    /// The per-segment instructions, one per segment (truncated when `constant_undefined`
    /// holds).
    pub fn steps(&self) -> &[Step<'s>] {
        &self.steps
    }

    /// Whether an `Option<&T>` return type should be generated (some segment was
    /// null-checked).
    pub fn returns_option(&self) -> bool {
        self.returns_option
    }

    /// The whole chain is always `undefined` in JS (negative or non-integral constant
    /// subscript), so codegen may fold it to `None`.
    pub fn is_constant_undefined(&self) -> bool {
        self.constant_undefined
    }

    /// The diagnostics, errors and warnings mixed, in segment order.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Whether any blocking diagnostic is present.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity() == Severity::Error)
    }

    /// Whether any warning is present.
    pub fn has_warnings(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity() == Severity::Warning)
    }
}

/// Produces the generation plan for one chain.
///
/// What is checked (with the spec section):
///
/// - a nullable container (nullable base, or a previous segment typed `Option`) without
///   `?.` (1.5, 2.3);
/// - a leaf `Option` segment: allowed, but the whole chain returns `Option` (1.5, 3.2);
/// - `?.` on a non-nullable segment: allowed with a warning (1.5);
/// - a negative or non-integral constant subscript: folded into a constant `undefined`
///   (4.1);
/// - a variable key on a typed struct: error; on a `Map`: allowed (4.3);
/// - mixed `Map` element types: error (4.3);
/// - an empty chain (base only): `returns_option` follows the base's nullability.
pub fn plan<'s>(chain: &Chain<'s>) -> ChainPlan<'s> {
    let mut steps = Vec::with_capacity(chain.segs.len());
    let mut diagnostics = Vec::new();
    // 空链就是基座本身：基座可空时它同样是 Option
    let mut returns_option = chain.segs.is_empty() && chain.base_ty.is_nullable();
    let mut constant_undefined = false;

    for (i, seg) in chain.segs.iter().enumerate() {
        // 本段要访问的容器：第 0 段是基座，其余是上一段取到的值
        let container_ty = if i == 0 {
            chain.base_ty
        } else {
            chain.segs[i - 1].ty
        };
        // 混合值类型的字典是契约错误，与访问形态无关（字段/常量下标/变量键都要报）。
        if let Some(value) = container_ty.map_value()
            && let Some(d) = mixed_map_value(value)
        {
            diagnostics.push(d.with_segment(i));
        }
        let container_nullable = container_ty.is_nullable();
        // 负数、非整数或超出数组下标上界的常量在**数组**上恒为 undefined（4.1），
        // 整条链可直接折成常量。但 `Object.<string, T>` 字典的键是字符串：
        // `obj[-1]` / `obj[1.5]` 查的是 `"-1"` / `"1.5"`，是合法键，不能折掉。
        let folds_undefined = match seg.kind {
            SegKind::ConstIndex(k) => {
                !matches!(container_ty, SegType::Map(_) | SegType::OptMap(_))
                    && noncanonical_index(k)
            }
            _ => false,
        };

        // 可空性判定要排在折叠之前：折叠只说明"取到 undefined"，而 JS 在容器为
        // null/undefined 时会抛 TypeError——先折叠会把 `item.detail[-1]`（detail
        // 可空却没写 `?.`）这类真实错误吞掉。
        if container_nullable && !seg.optional {
            diagnostics.push(
                Diagnostic::new(
                    Code::NonOptOnOptional,
                    format!(
                        "`{}` 的容器可空却没写可选链，缺失时会抛 TypeError",
                        render_path(chain)
                    ),
                )
                .with_segment(i)
                .with_suggestion(format!("改为 {}", render_path_opt(chain, i))),
            );
        }
        // 折叠掉的访问不会生成指令，`?.` 多余与否没有意义，不再告警
        if seg.optional
            && !container_nullable
            && container_ty != SegType::Unknown
            && !folds_undefined
        {
            diagnostics.push(
                Diagnostic::new(
                    Code::RedundantOptionalChain,
                    format!("`{}` 的容器非空，`?.` 是多余的", render_path(chain)),
                )
                .with_segment(i)
                .with_suggestion("去掉该段的 `?.`"),
            );
        }

        if folds_undefined {
            constant_undefined = true;
            break;
        }
        if let SegKind::ConstIndex(k) = seg.kind {
            // 数组上的非规范键已在上面的折叠分支里处理，这里只管字典键
            if matches!(container_ty, SegType::Map(_) | SegType::OptMap(_)) && noncanonical_index(k)
            {
                // 非规范数字键必须走字符串形式；`Step::Index(usize)` 表达不了
                diagnostics.push(
                    Diagnostic::new(
                        Code::MapNonCanonicalIndex,
                        format!("字典上的数字键 `{k}` 不是规范数组下标，请改写成字符串键"),
                    )
                    .with_segment(i)
                    .with_suggestion(format!("把 `[{k}]` 改成 `[\"{k}\"]`")),
                );
                // 不能生成 `Step::Index(k as usize)`：`-1 as usize` 会取到 0、
                // `1e300 as usize` 饱和成 usize::MAX，都是指向另一个键的错误指令。
                // 这是阻断级诊断，截断 steps 让忽略诊断的调用方也拿不到错误计划。
                break;
            }
        }

        match seg.kind {
            SegKind::Field(name) => {
                if container_ty.map_value().is_some() {
                    // `m.get("name")` 恒为 Option，与同容器上的 ConstIndex/VarIndex 一致
                    steps.push(Step::MapField(name));
                    returns_option = true;
                } else if seg.ty.is_nullable() {
                    steps.push(Step::OptField(name));
                } else {
                    steps.push(Step::Field(name));
                }
            }
            SegKind::ConstIndex(k) => {
                steps.push(Step::Index(k as usize));
                returns_option = true;
            }
            SegKind::VarIndex { name, ty } => {
                // 变量键只对 Map 合法（4.3），容器类型取上一段
                match container_ty {
                    SegType::Map(_) | SegType::OptMap(_) => {}
                    SegType::Unknown => {}
                    _ => diagnostics.push(
                        Diagnostic::new(
                            Code::DynamicKeyOnStruct,
                            format!(
                                "变量键 `[{name}]` 打在定型 struct 上，只能在 `Object.<string, T>` 上使用"
                            ),
                        )
                        .with_segment(i)
                        .with_suggestion("补 JSDoc `Object.<string, T>`，或把键改成静态字段名"),
                    ),
                }
                steps.push(Step::VarIndex(ty));
                returns_option = true;
            }
        }

        if container_nullable || seg.ty.is_nullable() {
            returns_option = true;
        }
    }

    ChainPlan {
        steps,
        returns_option,
        constant_undefined,
        diagnostics,
    }
}

/// Whether a constant subscript falls outside the canonical array index range.
///
/// On an array such keys are always `undefined` (so the whole chain is foldable); on a
/// dictionary they are legal string keys that `Step::Index(usize)` simply cannot express,
/// so the caller must rewrite them in string form. Both checks share this one function, so
/// folding and reporting cannot drift apart.
fn noncanonical_index(k: f64) -> bool {
    k.is_nan() || k < 0.0 || k.fract() != 0.0 || k >= MAX_ARRAY_INDEX
}

/// Renders a chain as JS-style text, for diagnostics and `/// js:` doc comments.
pub fn render_path(chain: &Chain<'_>) -> String {
    render_path_inner(chain, None)
}

/// Like [`render_path`], but treats segment `idx` as optional (showing what it should
/// look like in a fix suggestion).
fn render_path_opt(chain: &Chain<'_>, idx: usize) -> String {
    render_path_inner(chain, Some(idx))
}

fn render_path_inner(chain: &Chain<'_>, force_optional: Option<usize>) -> String {
    let mut out = escape_doc(chain.base.name());
    for (i, seg) in chain.segs.iter().enumerate() {
        let optional = seg.optional || force_optional == Some(i);
        let dot = if optional { "?." } else { "." };
        match seg.kind {
            SegKind::Field(name) => {
                out.push_str(dot);
                out.push_str(&escape_doc(name));
            }
            SegKind::ConstIndex(k) => {
                let bracket = if optional { "?.[" } else { "[" };
                // 直接渲染原始 f64 文本：`k as i64` 对 1e300 会饱和成 i64::MAX，
                // 诊断里显示的下标与实际键不符。
                out.push_str(&format!("{bracket}{k}]"));
            }
            SegKind::VarIndex { name, .. } => {
                let bracket = if optional { "?.[" } else { "[" };
                out.push_str(&format!("{bracket}{}]", escape_doc(name)));
            }
        }
    }
    out
}

/// Field names come from the public arguments of `Segment::field` / `Segment::var_index`
/// and may be any string (newlines and control characters included). `js_path` is written
/// into a `/// js:` line comment of a generated file, where an unescaped name could inject
/// a new line of code. Everything is folded into visible escape sequences here.
fn escape_doc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// The accessor names generated for one chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedName {
    /// The Rust function name
    pub fn_name: String,
    /// The matching JS path (written into the `/// js:` doc comment)
    pub js_path: String,
}

impl GeneratedName {
    /// The Rust function name.
    pub fn fn_name(&self) -> &str {
        &self.fn_name
    }

    /// The JS path.
    pub fn js_path(&self) -> &str {
        &self.js_path
    }
}

/// Assigns function names to a batch of chains: deterministic, identical chains
/// deduplicated, clashes resolved automatically.
///
/// Rules (spec 6.3):
///
/// 1. the base name joins the segment names with `_` (fields in snake_case, constant
///    subscripts `i{k}`, variable subscripts `at`);
/// 2. names are handed out in segment-sequence sort order, so earlier chains keep the base
///    name;
/// 3. later ones get `__2`, `__3` … up to `__6`, and a remaining clash reports
///    `E_NAME_UNRESOLVED`;
/// 4. a hit on a reserved word or derived method name first gets a `_v` suffix;
/// 5. chains with the same segment sequence, optional flags and types (the same generated
///    signature) share one name.
///
/// The output order matches the input and is safe for generating `accessors/<biz>.rs`.
///
/// The granularity is **one batch per owner type**: same-named accessors on different
/// structs live in different `impl` blocks and never clash, while mixing several types in
/// one batch would disambiguate an otherwise reusable name into `__2`.
pub fn assign_names(chains: &[Chain<'_>]) -> Result<Vec<GeneratedName>, Diagnostic> {
    let mut order: Vec<(String, usize)> = chains
        .iter()
        .enumerate()
        .map(|(i, c)| (chain_key(c), i))
        .collect();
    order.sort();

    let mut names: Vec<String> = vec![String::new(); chains.len()];
    let mut paths: Vec<String> = vec![String::new(); chains.len()];
    let mut used: BTreeSet<String> = BTreeSet::new();

    let mut start = 0usize;
    while start < order.len() {
        let mut end = start + 1;
        while end < order.len() && order[end].0 == order[start].0 {
            end += 1;
        }
        let idx = order[start].1;
        let name = fresh_name(
            chains.get(idx).ok_or_else(|| {
                Diagnostic::new(Code::NameCollisionUnresolved, "内部错误：链下标越界")
            })?,
            &used,
        )?;
        let path = render_path(&chains[idx]);
        used.insert(name.clone());
        for &(_, i) in &order[start..end] {
            names[i] = name.clone();
            paths[i] = path.clone();
        }
        start = end;
    }

    Ok(names
        .into_iter()
        .zip(paths)
        .map(|(fn_name, js_path)| GeneratedName { fn_name, js_path })
        .collect())
}

/// The deduplication key: base + base nullability + each segment's shape, optional flag
/// and type.
///
/// The type must be part of the key: `item.a.b` generates a different return type under
/// `b: Option<T>` and `b: T` (`Option<&T>` vs `&T`), so the two cannot share a name.
fn chain_key(chain: &Chain<'_>) -> String {
    // 基座种类必须进键：`Base::Local("item")` 与 `Base::Item` 的 `name()` 都是 "item"，
    // 但前者是局部绑定、后者是行数据，签名与 js_path 都不同，不能当成同一条链去重。
    let mut out = String::new();
    match chain.base {
        Base::Item => out.push_str("I:"),
        Base::Params => out.push_str("P:"),
        Base::Local(name) => {
            out.push_str("L:");
            out.push_str(&format!("{}:", name.len()));
            out.push_str(name);
            out.push(':');
        }
    }
    out.push_str(if chain.base_ty.is_nullable() {
        "opt"
    } else {
        "req"
    });
    // 基座类型进键：`item.a` 在基座为 Map / 普通 struct 时诊断与生成语义不同。
    push_type_key(&mut out, chain.base_ty);
    for seg in chain.segs {
        out.push('|');
        if seg.optional {
            out.push('?');
        }
        push_type_key(&mut out, seg.ty);
        match seg.kind {
            SegKind::Field(name) => {
                out.push('.');
                // 长度前缀：字段名可能含 `|` 等分隔符，裸拼接会让两条不同链撞键
                // （`Field("a|r.b")` 与 `Field("a")+Field("b")` 曾同键）。
                out.push_str(&format!("{}:", name.len()));
                out.push_str(name);
            }
            SegKind::ConstIndex(k) => {
                out.push('#');
                out.push_str(&format!("{k}"));
            }
            SegKind::VarIndex { name, ty } => {
                out.push('$');
                out.push_str(&format!("{}:", name.len()));
                out.push_str(name);
                out.push(':');
                out.push_str(ty.key());
            }
        }
    }
    out
}

/// A compact type representation for the dedup key: `r` / `o` / `u` / `m(T)` /
/// `M(T)` (nullable dictionary).
fn push_type_key(out: &mut String, ty: SegType<'_>) {
    match ty {
        SegType::Present => out.push('r'),
        SegType::Optional => out.push('o'),
        SegType::Unknown => out.push('u'),
        SegType::Map(value) => push_map_key(out, 'm', value),
        SegType::OptMap(value) => push_map_key(out, 'M', value),
    }
}

/// A dictionary key: `m(T)` non-nullable, `M(T)` nullable, with the value type
/// length-prefixed.
fn push_map_key(out: &mut String, tag: char, value: &str) {
    out.push(tag);
    out.push('(');
    // 值类型名同样要长度前缀：它来自 JSDoc，可含 `)`、`|` 等分隔符，
    // 裸拼接能注入后面的段键，使两条不同链同键同名。
    out.push_str(&format!("{}:", value.len()));
    out.push_str(value);
    out.push(')');
}

fn fresh_name(chain: &Chain<'_>, used: &BTreeSet<String>) -> Result<String, Diagnostic> {
    let mut base = base_name(chain);
    if reserved(&base) {
        base.push_str("_v");
    }
    if !used.contains(&base) {
        return Ok(base);
    }
    for n in 2..=6u32 {
        let candidate = format!("{base}__{n}");
        if !used.contains(&candidate) {
            return Ok(candidate);
        }
    }
    Err(Diagnostic::new(
        Code::NameCollisionUnresolved,
        format!("`{base}` 的命名冲突已消歧到 `__6`，请人工指定函数名"),
    ))
}

fn base_name(chain: &Chain<'_>) -> String {
    if chain.segs.is_empty() {
        // 空段链也要规范化：`.some(_ => _)` 这类回调形参作基座时，
        // `_`/`$`/`1bad`/空串都是非法 Rust 标识符（保留字由 fresh_name 加后缀）。
        let raw = chain.base.name();
        let mut out = snake(raw);
        if out.is_empty() || out == "_" || out.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            out.insert_str(0, "f_");
        }
        return out;
    }
    let mut out = String::new();
    for (i, seg) in chain.segs.iter().enumerate() {
        if i > 0 {
            out.push('_');
        }
        match seg.kind {
            SegKind::Field(name) => out.push_str(&snake(name)),
            // 只有真实数组下标才进名字：`1e300 as u64` 会饱和成 u64::MAX，
            // 与 `[18446744073709551615]` 撞名；超出上界与负数统一记 `i_invalid`
            // （与 `plan` 折叠成常量 undefined 用同一个判定）。
            SegKind::ConstIndex(k) if !noncanonical_index(k) => {
                out.push_str(&format!("i{}", k as u64));
            }
            SegKind::ConstIndex(_) => out.push_str("i_invalid"),
            SegKind::VarIndex { .. } => out.push_str("at"),
        }
    }
    // `_` 在 Rust 2024 是保留标识符（`fn _() {}` 编译失败）；单个非 ASCII 字符
    // 经 `snake` 折成 `_` 同理。统一加前缀。
    if out.is_empty() || out == "_" || out.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        out.insert_str(0, "f_");
    }
    out
}

/// camelCase / PascalCase / all-caps acronyms to snake_case; non-identifier characters
/// fold into `_`.
///
/// An underscore is inserted only when the previous letter is lowercase or a digit, or when
/// an uppercase letter is followed by a lowercase one (an acronym boundary), so `fooBAR`
/// becomes `foo_bar` and `XMLHttpRequest` becomes `xml_http_request`.
fn snake(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1).copied();
            let boundary = i > 0
                && (prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                    || (prev.is_some_and(|p| p.is_ascii_uppercase())
                        && next.is_some_and(|n| n.is_ascii_lowercase())));
            if boundary {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    out
}

/// Reserved words and derived method names: a hit gets `_v` so it cannot clash with
/// something like `Clone::clone`.
fn reserved(name: &str) -> bool {
    const RESERVED: &[&str] = &[
        // Rust 关键字
        "as",
        "async",
        "await",
        "break",
        "const",
        "continue",
        "crate",
        "dyn",
        "else",
        "enum",
        "extern",
        "false",
        "fn",
        "for",
        "if",
        "impl",
        "in",
        "let",
        "loop",
        "match",
        "mod",
        "move",
        "mut",
        "pub",
        "ref",
        "return",
        "self",
        "static",
        "struct",
        "super",
        "trait",
        "true",
        "type",
        "unsafe",
        "use",
        "where",
        "while",
        "yield",
        // 派生 trait 方法
        "clone",
        "eq",
        "ne",
        "cmp",
        "partial_cmp",
        "hash",
        "fmt",
        "default",
        // 常见固有方法名
        "new",
        "from",
        "into",
        "try_from",
        "borrow",
        "deref",
        "index",
        "get",
        "iter",
        "len",
        "is_empty",
        "to_string",
        "serialize",
        "deserialize",
        // Rust 2018/2021 的未来保留字与 edition 2024 新增保留字：
        // 这些名字不能作为 fn 名，漏掉会让 codegen 生成的代码编译失败
        "Self",
        "abstract",
        "become",
        "box",
        "do",
        "final",
        "macro",
        "override",
        "priv",
        "typeof",
        "unsized",
        "virtual",
        "try",
        "gen",
    ];
    RESERVED.contains(&name)
}

/// Whitelisted methods (spec 2.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WhitelistedMethod {
    /// `.includes(x)`
    Includes,
    /// `.indexOf(x)`
    IndexOf,
    /// `.some(x => ...)`
    Some,
    /// `.startsWith(x)`
    StartsWith,
    /// `.endsWith(x)`
    EndsWith,
    /// `.length` (a property, not a call; judged through the whitelist entry here for
    /// uniformity)
    Length,
}

/// Classifies a method call and, when it is not whitelisted, returns a
/// [`Code::ChainHasCall`] diagnostic directly.
///
/// Codegen usually just needs `if let Ok(m) = check_method(name) { ... } else { report }`.
pub fn check_method(name: &str) -> Result<WhitelistedMethod, Diagnostic> {
    whitelisted_method(name).ok_or_else(|| {
        Diagnostic::new(
            Code::ChainHasCall,
            format!("方法 `{name}` 不在白名单内，链上只允许纯读取方法"),
        )
        .with_suggestion(
            "改用白名单方法（includes/indexOf/some/startsWith/endsWith），或把这部分移到业务层",
        )
    })
}

/// Whether a method name is whitelisted.
///
/// A non-whitelisted method should produce `E_CHAIN_HAS_CALL` rather than a best-effort
/// translation: methods that allocate, or that depend on case/locale semantics, break both
/// the performance model and the semantic model.
pub fn whitelisted_method(name: &str) -> Option<WhitelistedMethod> {
    Some(match name {
        "includes" => WhitelistedMethod::Includes,
        "indexOf" => WhitelistedMethod::IndexOf,
        "some" => WhitelistedMethod::Some,
        "startsWith" => WhitelistedMethod::StartsWith,
        "endsWith" => WhitelistedMethod::EndsWith,
        "length" => WhitelistedMethod::Length,
        _ => return None,
    })
}

/// The parse result of `Object.<string, T>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapType<'s> {
    value: &'s str,
    nullable: bool,
}

impl<'s> MapType<'s> {
    /// The element type as written.
    pub fn value(&self) -> &'s str {
        self.value
    }

    /// Whether the dictionary itself may be null (`Object.<string, T>|null`).
    pub fn is_nullable(&self) -> bool {
        self.nullable
    }

    /// Converts to a segment type: [`SegType::OptMap`] for a nullable dictionary,
    /// otherwise [`SegType::Map`].
    pub fn seg_type(&self) -> SegType<'s> {
        if self.nullable {
            SegType::OptMap(self.value)
        } else {
            SegType::Map(self.value)
        }
    }
}

/// Recognizes a dictionary type in a JSDoc type string (spec 4.3).
///
/// These spellings are accepted:
///
/// - `Object.<string, string>`
/// - `Object<string, number>` (no space, no dot)
/// - `{[k: string]: Foo}`
/// - any of the above plus a top-level `| null` / `| undefined` / `| void` (which makes it
///   a nullable dictionary)
///
/// Returns:
///
/// - `Ok(None)`: not a dictionary (the key is not `string`, it is not an object type, or it
///   is unioned with something else);
/// - `Ok(Some(..))`: a dictionary with a unique element type;
/// - `Err(..)`: a dictionary with mixed element types (`E_MAP_VALUE_MIXED`).
///
/// Note that a spelling like `Object.<string, string>|null` **must not** be judged before
/// the `>` is stripped: the text ends with `null`, not `>`, so `strip_suffix('>')` fails
/// silently and takes `string>|null` as the element type (nullability lost, value type
/// turned into garbage). The top-level `|` union is therefore split first.
pub fn jsdoc_map(jsdoc: &str) -> Result<Option<MapType<'_>>, Diagnostic> {
    let (t, nullable) = strip_wrappers_and_union(jsdoc.trim());

    let (key, value) = if let Some(rest) = object_generic(t) {
        // 联合成员已剥离，这里的结尾必须是 `>`；不是就说明类型串本身残缺，
        // 与其猜一个值类型，不如判成"不是字典"。
        let Some(rest) = rest.strip_suffix('>') else {
            return Ok(None);
        };
        match split_top_level(rest) {
            Some((k, v)) => (k, v),
            None => return Ok(None),
        }
    } else if let Some(rest) = t.strip_prefix('[') {
        // `[k: string]: V`
        let Some((head, tail)) = rest.split_once(']') else {
            return Ok(None);
        };
        let Some((_, key_ty)) = head.split_once(':') else {
            return Ok(None);
        };
        let tail = tail.strip_prefix(':').map_or("", str::trim);
        (key_ty, tail)
    } else {
        return Ok(None);
    };

    if !key.trim().eq_ignore_ascii_case("string") {
        return Ok(None);
    }
    let value = peel_parens(value.trim());
    if value.is_empty() || !brackets_balanced(value) {
        return Ok(None);
    }
    // `Object.<string, null>` / `undefined` 没有可生成的元素类型，判成"不是字典"
    if matches!(
        value.to_ascii_lowercase().as_str(),
        "null" | "undefined" | "void"
    ) {
        return Ok(None);
    }
    // 元素类型自身的顶层 `|`（`Object.<string, A|B>`）是唯一的 T，必须报错；
    // 这里不能先拆联合，否则会把 `A|B` 的 `|` 当成"可空"处理。
    // 括号会遮蔽这个 `|`（`Object.<string, (A|B)>`），所以先剥括号再判。
    if has_top_level_separator(value) {
        return Err(mixed(value));
    }
    Ok(Some(MapType { value, nullable }))
}

/// Peels off `{...}` wrappers and top-level `| null` / `| undefined` / `| void` layer by
/// layer.
///
/// The two kinds of wrapping obscure each other (`{Object.<string,T>|null}`), so it
/// iterates at most three rounds.
fn strip_wrappers_and_union(mut t: &str) -> (&str, bool) {
    let mut nullable = false;
    for _ in 0..3 {
        let inner = strip_outer_braces(t);
        let stripped = inner != t;
        t = inner;
        let (ty, nul) = split_nullable_union(t);
        let unioned = !std::ptr::eq(ty, t);
        if unioned {
            nullable |= nul;
            t = ty;
        }
        if !stripped && !unioned {
            break;
        }
    }
    (t, nullable)
}

/// Peels one layer when the text starts and ends with matching `{}` or `()`.
///
/// Parenthesized unions are common in JSDoc: `{(Object.<string, string>|null)}`.
fn strip_outer_braces(s: &str) -> &str {
    for (open, close) in [('{', '}'), ('(', ')')] {
        if let Some(inner) = s.strip_prefix(open).and_then(|x| x.strip_suffix(close)) {
            // `{a} | {b}` 的首 `{` 与尾 `}` 并不配对，剥了会破坏结构
            let mut depth = 0i32;
            for c in inner.chars() {
                if c == open {
                    depth += 1;
                } else if c == close {
                    depth -= 1;
                    if depth < 0 {
                        return s;
                    }
                }
            }
            if depth == 0 {
                return inner.trim();
            }
        }
    }
    s
}

/// Splits a top-level `|` union: returns `(the member, true)` when only one non-empty
/// member remains, otherwise the text unchanged.
fn split_nullable_union(s: &str) -> (&str, bool) {
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut members: Vec<&str> = Vec::new();
    for (i, c) in s.char_indices() {
        match c {
            '{' | '[' | '(' | '<' => depth += 1,
            '}' | ']' | ')' | '>' => depth -= 1,
            '|' if depth == 0 => {
                members.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if members.is_empty() {
        return (s, false);
    }
    members.push(s[start..].trim());
    let mut non_null = members.iter().copied().filter(|m| {
        !matches!(
            m.to_ascii_lowercase().as_str(),
            "null" | "undefined" | "void"
        )
    });
    let (Some(only), None) = (non_null.next(), non_null.next()) else {
        // 多个非空成员（`Object.<string,A>|Object.<string,B>`）不是单一字典
        return (s, false);
    };
    if only.is_empty() {
        return (s, false);
    }
    (only, true)
}

fn object_generic(s: &str) -> Option<&str> {
    ["Object.<", "Object<", "object.<", "object<"]
        .iter()
        .find_map(|p| s.strip_prefix(p))
}

/// Whether `<>` are balanced and the depth never goes negative.
fn brackets_balanced(s: &str) -> bool {
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn mixed(value: &str) -> Diagnostic {
    Diagnostic::new(
        Code::MapValueMixed,
        format!("`Object.<string, {value}>` 的元素类型不唯一，`Map<String, T>` 要求单一 T"),
    )
    .with_suggestion("拆成两个字段，或把元素类型收窄成具体类型")
}

/// Peels matching wrapping parentheses (only `()`; `{}` is an object literal and must
/// stay).
fn peel_parens(mut s: &str) -> &str {
    loop {
        let inner = strip_outer_braces(s);
        // strip_outer_braces 也可能剥 `{}`；这里只接受剥掉括号的结果
        if inner != s && s.starts_with('(') && s.ends_with(')') {
            s = inner;
        } else {
            return s;
        }
    }
}

/// Splits at a top-level comma (respecting `{}`/`[]`/`()`/`<>` nesting).
fn split_top_level(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '{' | '[' | '(' | '<' => depth += 1,
            '}' | ']' | ')' | '>' => depth -= 1,
            ',' if depth == 0 => return Some((&s[..i], &s[i + 1..])),
            _ => {}
        }
    }
    None
}

/// Whether a top-level `|` or `,` is present (a mixed type or a tuple).
fn has_top_level_separator(s: &str) -> bool {
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '{' | '[' | '(' | '<' => depth += 1,
            '}' | ']' | ')' | '>' => depth -= 1,
            '|' | ',' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// Whether the `Map` element type text is mixed (shared with `plan`).
fn mixed_map_value(value: &str) -> Option<Diagnostic> {
    if has_top_level_separator(value) {
        Some(mixed(value))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(name: &'static str, ty: SegType<'static>, optional: bool) -> Segment<'static> {
        Segment::field(name, ty, optional)
    }

    #[test]
    fn present_chain_needs_no_option() {
        let segs = [
            seg("status", SegType::Present, false),
            seg("status_id", SegType::Present, false),
        ];
        let c = Chain::item(&segs);
        let p = plan(&c);
        assert_eq!(
            p.steps(),
            &[Step::Field("status"), Step::Field("status_id")]
        );
        assert!(!p.returns_option());
        assert!(p.diagnostics().is_empty());
    }

    #[test]
    fn optional_middle_requires_chain_operator() {
        let segs = [
            seg("detail", SegType::Optional, false),
            seg("info", SegType::Present, false),
        ];
        let p = plan(&Chain::item(&segs));
        assert_eq!(p.diagnostics().len(), 1);
        assert_eq!(p.diagnostics()[0].code(), Code::NonOptOnOptional);
        // `?.` 属于"被访问的那一段"，所以错误报在 info 上
        assert_eq!(p.diagnostics()[0].segment(), Some(1));
        assert!(
            p.diagnostics()[0]
                .suggestion()
                .is_some_and(|s| s.contains("item.detail?.info"))
        );
    }

    #[test]
    fn optional_middle_with_operator_is_fine() {
        let segs = [
            seg("detail", SegType::Optional, false),
            seg("info", SegType::Present, true),
        ];
        let p = plan(&Chain::item(&segs));
        assert_eq!(p.steps(), &[Step::OptField("detail"), Step::Field("info")]);
        assert!(p.returns_option());
        assert!(p.diagnostics().is_empty());
    }

    #[test]
    fn optional_leaf_is_allowed_without_operator() {
        let segs = [seg("code", SegType::Optional, false)];
        let p = plan(&Chain::item(&segs));
        assert!(p.returns_option());
        assert!(p.diagnostics().is_empty(), "叶段可空是正常形态");
    }

    #[test]
    fn redundant_operator_is_a_warning() {
        let segs = [
            seg("status", SegType::Present, false),
            seg("status_id", SegType::Present, true),
        ];
        let p = plan(&Chain::item(&segs));
        assert_eq!(p.diagnostics()[0].code(), Code::RedundantOptionalChain);
        assert_eq!(p.diagnostics()[0].severity(), Severity::Warning);
        assert!(!p.has_errors());
    }

    #[test]
    fn nullable_base_requires_operator_on_first_segment() {
        let segs = [seg("code", SegType::Present, false)];
        let p = plan(&Chain::params(true, &segs));
        assert_eq!(p.diagnostics()[0].code(), Code::NonOptOnOptional);
        assert!(
            p.diagnostics()[0]
                .suggestion()
                .is_some_and(|s| s.contains("params?.code"))
        );
    }

    #[test]
    fn negative_and_fractional_const_index_fold_to_undefined() {
        let neg = [Segment::const_index(-1.0, SegType::Present, true)];
        let p = plan(&Chain::item(&neg));
        assert!(p.is_constant_undefined());
        assert!(p.steps().is_empty());

        let frac = [Segment::const_index(1.5, SegType::Present, false)];
        assert!(plan(&Chain::item(&frac)).is_constant_undefined());

        let ok = [Segment::const_index(3.0, SegType::Present, false)];
        let p = plan(&Chain::item(&ok));
        assert_eq!(p.steps(), &[Step::Index(3)]);

        // 超出 JS 数组下标上界：不能饱和成 usize::MAX
        let huge = [Segment::const_index(1e300, SegType::Present, false)];
        let p = plan(&Chain::item(&huge));
        assert!(p.is_constant_undefined());
        assert!(p.steps().is_empty());
    }

    #[test]
    fn map_noncanonical_numeric_key_is_an_error_not_undefined() {
        for k in [-1.0, 1.5, 1e300] {
            let segs = [
                seg("tags", SegType::Map("string"), false),
                Segment::const_index(k, SegType::Present, false),
            ];
            let p = plan(&Chain::item(&segs));
            assert!(!p.is_constant_undefined(), "map key {k}");
            assert!(p.has_errors(), "map key {k}");
            assert_eq!(
                p.diagnostics()[0].code(),
                Code::MapNonCanonicalIndex,
                "map key {k}"
            );
        }
        // 规范数字键仍走 Index
        let ok = [
            seg("tags", SegType::Map("string"), false),
            Segment::const_index(2.0, SegType::Present, false),
        ];
        let p = plan(&Chain::item(&ok));
        assert!(!p.has_errors());
        assert_eq!(p.steps()[1], Step::Index(2));
    }

    #[test]
    fn dynamic_key_on_struct_is_error_but_on_map_is_fine() {
        let map_segs = [
            seg("tags", SegType::Map("string"), false),
            Segment::var_index("k", IndexTy::I64, SegType::Present, false),
        ];
        let p = plan(&Chain::item(&map_segs));
        assert!(p.diagnostics().is_empty());
        assert_eq!(p.steps()[1], Step::VarIndex(IndexTy::I64));

        let struct_segs = [
            seg("detail", SegType::Present, false),
            Segment::var_index("k", IndexTy::I64, SegType::Present, false),
        ];
        let p = plan(&Chain::item(&struct_segs));
        assert_eq!(p.diagnostics()[0].code(), Code::DynamicKeyOnStruct);
    }

    #[test]
    fn map_value_mixed_is_reported() {
        let segs = [
            seg("m", SegType::Map("string | number"), false),
            Segment::var_index("k", IndexTy::I64, SegType::Present, false),
        ];
        let p = plan(&Chain::item(&segs));
        assert_eq!(p.diagnostics()[0].code(), Code::MapValueMixed);
    }

    #[test]
    fn names_are_deterministic_and_deduped() {
        let a1 = [
            seg("a", SegType::Present, false),
            seg("b", SegType::Present, false),
        ];
        let a2 = [seg("a_b", SegType::Present, false)];
        let dup = [
            seg("a", SegType::Present, false),
            seg("b", SegType::Present, false),
        ];
        let chains = [Chain::item(&a1), Chain::item(&a2), Chain::item(&dup)];
        let names = assign_names(&chains).unwrap();
        // 排序按去重键字典序：段名带长度前缀后，`a.b`（`1:a|1:b`）排在
        // `a_b`（`3:a_b`）之前，前者先拿到基本名
        assert_eq!(names[0].fn_name(), "a_b");
        assert_eq!(names[1].fn_name(), "a_b__2");
        // 完全相同的链共享一个函数
        assert_eq!(names[2].fn_name(), names[0].fn_name());
        assert_eq!(names[0].js_path(), "item.a.b");
    }

    #[test]
    fn reserved_names_get_suffix() {
        let segs = [seg("type", SegType::Present, false)];
        let names = assign_names(&[Chain::item(&segs)]).unwrap();
        assert_eq!(names[0].fn_name(), "type_v");

        let clone_segs = [seg("clone", SegType::Present, false)];
        let names = assign_names(&[Chain::item(&clone_segs)]).unwrap();
        assert_eq!(names[0].fn_name(), "clone_v");
    }

    #[test]
    fn camel_case_becomes_snake() {
        for (field, want) in [
            ("orderProductName", "order_product_name"),
            ("fooBAR", "foo_bar"),
            ("XMLHttpRequest", "xml_http_request"),
            ("a_b", "a_b"),
        ] {
            let segs = [seg(field, SegType::Present, false)];
            let names = assign_names(&[Chain::item(&segs)]).unwrap();
            assert_eq!(names[0].fn_name(), want, "字段 {field}");
        }
    }

    #[test]
    fn underscore_and_non_identifier_fields_get_prefix() {
        for field in ["_", "$", "α", "€", ""] {
            let segs = [seg(field, SegType::Present, false)];
            let names = assign_names(&[Chain::item(&segs)]).unwrap();
            let name = names[0].fn_name();
            assert_ne!(name, "_", "字段 {field}");
            // 生成名必须是 Rust 合法标识符：非空、非 `_`、首字符非数字
            assert!(
                name.starts_with('f') || name.starts_with('_'),
                "字段 {field} → {name}"
            );
            assert!(name.len() > 1, "字段 {field}");
        }
    }

    #[test]
    fn distinct_field_names_do_not_share_name_key() {
        // `Field("a|r.b")` 与两段 `a` `b` 旧实现撞键，共享函数名
        let piped = [seg("a|r.b", SegType::Present, false)];
        let two = [
            seg("a", SegType::Present, false),
            seg("b", SegType::Present, false),
        ];
        let names = assign_names(&[Chain::item(&piped), Chain::item(&two)]).unwrap();
        assert_ne!(names[0].fn_name(), names[1].fn_name());
    }

    #[test]
    fn rust_2024_reserved_names_get_suffix() {
        for field in ["gen", "try", "box", "typeof", "do", "macro"] {
            let segs = [seg(field, SegType::Present, false)];
            let names = assign_names(&[Chain::item(&segs)]).unwrap();
            assert_eq!(names[0].fn_name(), format!("{field}_v"), "字段 {field}");
        }
    }

    #[test]
    fn var_index_is_named_at() {
        let segs = [Segment::var_index(
            "i",
            IndexTy::I64,
            SegType::Present,
            false,
        )];
        let names = assign_names(&[Chain::item(&segs)]).unwrap();
        assert_eq!(names[0].fn_name(), "at");
        assert_eq!(names[0].js_path(), "item[i]");
    }

    #[test]
    fn nullability_is_part_of_the_name_key() {
        // `b` 可空与不可空生成的返回类型不同，不能共用一个名字
        let opt = [
            seg("a", SegType::Present, false),
            seg("b", SegType::Optional, false),
        ];
        let req = [
            seg("a", SegType::Present, false),
            seg("b", SegType::Present, false),
        ];
        let names = assign_names(&[Chain::item(&opt), Chain::item(&req)]).unwrap();
        assert_ne!(names[0].fn_name(), names[1].fn_name());

        // 段名、可选标记、类型都相同才算同一条链
        let dup = [
            seg("a", SegType::Present, false),
            seg("b", SegType::Optional, false),
        ];
        let names = assign_names(&[Chain::item(&opt), Chain::item(&dup)]).unwrap();
        assert_eq!(names[0].fn_name(), names[1].fn_name());
    }

    #[test]
    fn mixed_bases_never_share_a_name() {
        let segs = [seg("a", SegType::Present, false)];
        let chains = [
            Chain::item(&segs),
            Chain::params(true, &segs),
            Chain::local("x", false, &segs),
        ];
        let names = assign_names(&chains).unwrap();
        assert_ne!(names[0].fn_name(), names[1].fn_name());
        assert_ne!(names[1].fn_name(), names[2].fn_name());
        assert_eq!(names[2].js_path(), "x.a");
    }

    #[test]
    fn empty_chain_follows_base_nullability() {
        let empty: &[Segment<'_>] = &[];
        assert!(!plan(&Chain::item(empty)).returns_option());
        assert!(plan(&Chain::params(true, empty)).returns_option());
        assert!(plan(&Chain::local("x", true, empty)).returns_option());
    }

    #[test]
    fn method_check_returns_a_diagnostic() {
        assert_eq!(check_method("includes"), Ok(WhitelistedMethod::Includes));
        let err = check_method("toUpperCase").unwrap_err();
        assert_eq!(err.code(), Code::ChainHasCall);
        assert_eq!(err.code_str(), "E_CHAIN_HAS_CALL");
        assert!(err.suggestion().is_some());
    }

    #[test]
    fn local_base_renders_its_variable_name() {
        let segs = [
            seg("a", SegType::Optional, false),
            seg("b", SegType::Present, false),
        ];
        let chain = Chain::local("row", false, &segs);
        assert_eq!(render_path(&chain), "row.a.b");
        assert_eq!(
            plan(&chain).diagnostics()[0].suggestion(),
            Some("改为 row.a?.b")
        );
        assert_eq!(assign_names(&[chain]).unwrap()[0].fn_name(), "a_b");
    }

    #[test]
    fn jsdoc_map_forms() {
        assert_eq!(
            jsdoc_map("Object.<string, string>")
                .unwrap()
                .map(|m| m.value()),
            Some("string")
        );
        assert_eq!(
            jsdoc_map("{Object<string, number>}")
                .unwrap()
                .map(|m| m.value()),
            Some("number")
        );
        assert_eq!(
            jsdoc_map("{[k: string]: Foo}").unwrap().map(|m| m.value()),
            Some("Foo")
        );
        // 键不是 string：不当作字典
        assert!(jsdoc_map("Object.<number, string>").unwrap().is_none());
        // 元素类型混合：报错
        let e = jsdoc_map("Object.<string, string|number>").unwrap_err();
        assert_eq!(e.code(), Code::MapValueMixed);
        // 嵌套的逗号不算混合
        assert_eq!(
            jsdoc_map("Object.<string, {a: number, b: string}>")
                .unwrap()
                .map(|m| m.value()),
            Some("{a: number, b: string}")
        );
    }

    #[test]
    fn whitelist_entries() {
        assert_eq!(
            whitelisted_method("includes"),
            Some(WhitelistedMethod::Includes)
        );
        assert_eq!(whitelisted_method("toLowerCase"), None);
        // 未知方法调用应报 E_CHAIN_HAS_CALL
        assert_eq!(Code::ChainHasCall.as_str(), "E_CHAIN_HAS_CALL");
    }

    #[test]
    fn render_path_marks_optional_segments() {
        let segs = [
            seg("detail", SegType::Optional, false),
            Segment::const_index(0.0, SegType::Present, true),
            seg("name", SegType::Present, false),
        ];
        assert_eq!(render_path(&Chain::item(&segs)), "item.detail?.[0].name");
    }

    #[test]
    fn local_base_collisions_and_invalid_names() {
        // Base::Local("item") 与 Base::Item 的 name() 相同，去重键必须区分来源
        let segs = [seg("foo", SegType::Present, false)];
        let names =
            assign_names(&[Chain::item(&segs), Chain::local("item", false, &segs)]).unwrap();
        assert_ne!(names[0].fn_name(), names[1].fn_name());

        // 空段链的 Local 名也要走标识符规范化（`.some(_ => _)` 的回调形参）
        for (raw, want) in [("_", "f__"), ("$", "f__"), ("1bad", "f_1bad"), ("", "f_")] {
            let empty = [];
            let got = assign_names(&[Chain::local(raw, false, &empty)]).unwrap();
            assert_eq!(got[0].fn_name(), want, "local({raw:?})");
        }
    }

    #[test]
    fn map_noncanonical_index_truncates_steps() {
        // 非规范键只保留诊断，不能生成饱和的 Step::Index
        let segs = [
            seg("m", SegType::Map("string"), false),
            Segment::const_index(1e300, SegType::Present, false),
        ];
        let p = plan(&Chain::item(&segs));
        assert!(p.has_errors());
        assert_eq!(p.steps(), &[Step::Field("m")]);
    }

    #[test]
    fn field_on_map_returns_option() {
        let segs = [
            seg("tags", SegType::Map("string"), false),
            seg("foo", SegType::Present, false),
        ];
        let p = plan(&Chain::item(&segs));
        assert_eq!(p.steps()[1], Step::MapField("foo"));
        assert!(p.steps()[1].is_option());
        assert!(p.returns_option());
    }

    #[test]
    fn folded_index_does_not_hide_optional_type_error() {
        // `item.detail[-1]`：detail 可空却没写 `?.`，JS 会抛 TypeError。
        // 折叠成常量 undefined 不能把这个错误吞掉，所以可空性判定排在折叠之前。
        let segs = [
            seg("detail", SegType::Optional, false),
            Segment::const_index(-1.0, SegType::Present, false),
        ];
        let p = plan(&Chain::item(&segs));
        assert!(p.is_constant_undefined());
        assert!(p.has_errors());
        assert_eq!(p.diagnostics()[0].code(), Code::NonOptOnOptional);

        // 写了 `?.` 就没有 TypeError，折叠后也不再报"`?.` 多余"
        let ok = [
            seg("detail", SegType::Optional, false),
            Segment::const_index(-1.0, SegType::Present, true),
        ];
        let p = plan(&Chain::item(&ok));
        assert!(p.is_constant_undefined());
        assert!(!p.has_warnings());
        assert!(p.diagnostics().is_empty());
    }

    #[test]
    fn index_names_use_real_array_bounds() {
        // `1e300 as u64` 饱和成 u64::MAX，会与 `[18446744073709551615]` 撞名
        let big = [Segment::const_index(1e300, SegType::Present, false)];
        let real = [Segment::const_index(
            18446744073709551615.0,
            SegType::Present,
            false,
        )];
        let names = assign_names(&[Chain::item(&big), Chain::item(&real)]).unwrap();
        assert_eq!(names[0].fn_name(), "i_invalid");
        assert_eq!(names[1].fn_name(), "i_invalid__2");

        let zero = [Segment::const_index(0.0, SegType::Present, false)];
        assert_eq!(
            assign_names(&[Chain::item(&zero)]).unwrap()[0].fn_name(),
            "i0"
        );
        let top = [Segment::const_index(
            MAX_ARRAY_INDEX,
            SegType::Present,
            false,
        )];
        assert_eq!(
            assign_names(&[Chain::item(&top)]).unwrap()[0].fn_name(),
            "i_invalid"
        );
    }

    #[test]
    fn map_value_name_cannot_inject_dedup_key() {
        // JSDoc 值类型可含 `)`/`|`，裸拼接会让两条不同链撞键、同名
        let a_segs = [seg("y)", SegType::Present, false)];
        let b_segs: [Segment; 0] = [];
        let a = Chain {
            base: Base::Item,
            base_ty: SegType::Map("x"),
            segs: &a_segs,
        };
        let b = Chain {
            base: Base::Item,
            base_ty: SegType::Map("x)|r.2:y"),
            segs: &b_segs,
        };
        let names = assign_names(&[a, b]).unwrap();
        assert_ne!(names[0].fn_name(), names[1].fn_name());
    }

    #[test]
    fn mixed_map_value_is_diagnosed_for_every_access_shape() {
        for segs in [
            vec![
                seg("m", SegType::Map("string | number"), false),
                seg("foo", SegType::Present, false),
            ],
            vec![
                seg("m", SegType::Map("string | number"), false),
                Segment::const_index(0.0, SegType::Present, false),
            ],
            vec![
                seg("m", SegType::Map("string | number"), false),
                Segment::var_index("k", IndexTy::I64, SegType::Present, false),
            ],
        ] {
            let p = plan(&Chain::item(&segs));
            assert!(
                p.diagnostics()
                    .iter()
                    .any(|d| d.code() == Code::MapValueMixed),
                "{segs:?}"
            );
        }
    }
}
