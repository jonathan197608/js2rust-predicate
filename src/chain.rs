//! 链式访问的编译期检查（供 codegen 复用）。
//!
//! 本模块**不碰数据、不做求值**：输入是一条链的段序列加上每段的静态类型，
//! 输出是 codegen 需要的三样东西——
//!
//! 1. **需要判空的段**：据此决定生成 `as_ref()?` 还是裸字段访问；
//! 2. **与 JS 写法不一致的段**：可空容器上的访问没写 `?.`、非空容器多写了 `?.`、
//!    变量键打在定型 struct 上……都是编译期就能拦下来的错误；
//! 3. **这条链该叫什么名字**：确定性、可去重、命名冲突自动消解。
//!
//! 规则与《js2rust 定型 struct 链式访问翻译规范》一一对应，错误码沿用文档编号
//! （`E_NONOPT_ON_OPTIONAL`、`E_DYN_KEY_ON_STRUCT` 等）。
//!
//! # 例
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
//! plan(&chain).diagnostics == []       // 叶段是 Option 不需要 `?.`
//! ```
//!
//! 注意 `?.` 的归属：`a?.b` 里的 `?.` 记在**被访问的那一段** `b` 上，检查时比对
//! 的是它的容器（上一段的类型）。
//!
//! 同一条链去掉 `?.` 就会得到一条错误（`Option` 字段后面还要下钻却没写可选链）：
//!
//! ```text
//! plan(&chain).diagnostics[0].code_str() == "E_NONOPT_ON_OPTIONAL"
//! ```

use std::collections::BTreeSet;
use std::fmt;

/// JS 数组下标上界（2^32）：达到或超过它就不是数组索引，取值为 `undefined`。
/// 同时防止 `f64 as usize` 在巨大常量上饱和到 `usize::MAX`。
const MAX_ARRAY_INDEX: f64 = 4_294_967_296.0;

/// 链的基座。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Base<'s> {
    /// `item`（当前行数据）
    Item,
    /// `params`
    Params,
    /// 局部绑定（`const`/`let`/`var` 的变量，或 `.some` 的回调参数），带上变量名，
    /// 诊断与 `/// js:` 注释里就能显示 `x.b` 而不是占位符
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

/// 变量下标的静态类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IndexTy {
    /// 整数型（`i64` 一类），转 `usize` 用 `try_from` 一次拦掉负值与溢出
    I64,
    /// 浮点型，必须额外做整性检查（`1.0` 是下标、`1.5` 是 undefined）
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

/// 一个链段的形态。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SegKind<'s> {
    /// `.name`，或 `["name"]` 这种静态键（调用方在建模时已折叠成同一种）
    Field(&'s str),
    /// `[k]`，下标是字面量（已求值，保留浮点以便识别 `1.5` 这种非法下标）
    ConstIndex(f64),
    /// `[expr]`，下标是变量
    VarIndex {
        /// 变量名，只用于诊断文案与命名
        name: &'s str,
        /// 变量的静态类型
        ty: IndexTy,
    },
}

/// 段取到的值的类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegType<'s> {
    /// 一定有值（JSDoc 里非可选）
    Present,
    /// 可空：数据里可能缺键，或显式 `null`
    Optional,
    /// `Object.<string, T>` 字典，`&str` 是元素类型原文（用于检查是否混合类型）
    Map(&'s str),
    /// 可空字典 `Object.<string, T>|null`：访问语义同 [`SegType::Map`]，
    /// 但容器可空，后续非可选访问要以 `E_NONOPT_ON_OPTIONAL` 报错。
    /// 单独成态是因为 `Map` 的可空性不能丢：丢了就等于放过一次真实的 TypeError。
    OptMap(&'s str),
    /// 推断不出：按"必有值"处理，且不因可空性报错
    Unknown,
}

impl<'s> SegType<'s> {
    /// 该段是否可能为 null/undefined。
    pub fn is_nullable(self) -> bool {
        matches!(self, SegType::Optional | SegType::OptMap(_))
    }

    /// 若是字典（可空或非空），返回元素类型原文。
    pub fn map_value(self) -> Option<&'s str> {
        match self {
            SegType::Map(v) | SegType::OptMap(v) => Some(v),
            _ => None,
        }
    }
}

/// 链上的一段。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment<'s> {
    /// 段的形态
    pub kind: SegKind<'s>,
    /// JS 里是否写了 `?.`（静态键也可写成 `?.["...]`，同样记为 true）
    pub optional: bool,
    /// 这一段取到的值的类型
    pub ty: SegType<'s>,
}

impl<'s> Segment<'s> {
    /// 字段段。
    pub fn field(name: &'s str, ty: SegType<'s>, optional: bool) -> Self {
        Self {
            kind: SegKind::Field(name),
            optional,
            ty,
        }
    }

    /// 字面量下标段。
    pub fn const_index(k: f64, ty: SegType<'s>, optional: bool) -> Self {
        Self {
            kind: SegKind::ConstIndex(k),
            optional,
            ty,
        }
    }

    /// 变量下标段。
    pub fn var_index(name: &'s str, index_ty: IndexTy, ty: SegType<'s>, optional: bool) -> Self {
        Self {
            kind: SegKind::VarIndex { name, ty: index_ty },
            optional,
            ty,
        }
    }
}

/// 一条链：基座 + 若干段。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chain<'s> {
    /// 基座
    pub base: Base<'s>,
    /// 基座本身的类型（`params` 声明为可选时是 `Optional`）
    pub base_ty: SegType<'s>,
    /// 段序列，按 JS 源码顺序
    pub segs: &'s [Segment<'s>],
}

impl<'s> Chain<'s> {
    /// 以 `item` 为基座、不可空的链。
    pub fn item(segs: &'s [Segment<'s>]) -> Self {
        Self {
            base: Base::Item,
            base_ty: SegType::Present,
            segs,
        }
    }

    /// 以局部绑定为基座（`const`/`let` 变量或 `.some` 的形参）。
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

    /// 以 `params` 为基座，并显式给出它是否可空。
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

/// 诊断级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    /// 阻断生成
    Error,
    /// 不阻断，但应该清理
    Warning,
}

/// 诊断码，与规范文档的编号一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    /// `Option` 段作基座/中间段，但 JS 没写 `?.`（`E_NONOPT_ON_OPTIONAL`）
    NonOptOnOptional,
    /// 变量键打在定型 struct 上（`E_DYN_KEY_ON_STRUCT`）
    DynamicKeyOnStruct,
    /// Map 上的数字常量下标无法用十进制 usize 表达（`E_MAP_NONCANON_INDEX`）：
    /// `-1` / `1.5` / 超大值在 JS 里是合法字符串键，但 `Step::Index` 会饱和/取整。
    MapNonCanonicalIndex,
    /// `Object.<string, T>` 的 `T` 不唯一（`E_MAP_VALUE_MIXED`）
    MapValueMixed,
    /// 链上出现非白名单调用（`E_CHAIN_HAS_CALL`）
    ChainHasCall,
    /// 合并模式下出现严格空值判别（`E_NULL_STRICT`）
    NullStrict,
    /// 命名消歧到上限仍冲突（`E_NAME_UNRESOLVED`）
    NameCollisionUnresolved,
    /// 非空字段却写了 `?.`（`W_REDUNDANT_CHAIN`）
    RedundantOptionalChain,
}

impl Code {
    /// 文档里的错误码字符串。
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

    /// 级别。
    pub fn severity(self) -> Severity {
        match self {
            Code::RedundantOptionalChain => Severity::Warning,
            _ => Severity::Error,
        }
    }
}

/// 一条诊断。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    code: Code,
    segment: Option<usize>,
    offset: Option<usize>,
    message: String,
    suggestion: Option<String>,
}

impl Diagnostic {
    /// 构造一条诊断。
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            segment: None,
            offset: None,
            message: message.into(),
            suggestion: None,
        }
    }

    /// 关联到链上的第几段。
    #[must_use]
    pub fn with_segment(mut self, segment: usize) -> Self {
        self.segment = Some(segment);
        self
    }

    /// 关联源码字节偏移（空值判别扫描用）。
    #[must_use]
    pub fn with_offset(mut self, offset: usize) -> Self {
        self.offset = Some(offset);
        self
    }

    /// 给出一条可直接贴给上游的整改建议。
    #[must_use]
    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    /// 诊断码。
    pub fn code(&self) -> Code {
        self.code
    }

    /// 诊断码字符串。
    pub fn code_str(&self) -> &'static str {
        self.code.as_str()
    }

    /// 级别。
    pub fn severity(&self) -> Severity {
        self.code.severity()
    }

    /// 链上第几段（空值判别的诊断是 `None`）。
    pub fn segment(&self) -> Option<usize> {
        self.segment
    }

    /// 源码字节偏移。
    pub fn offset(&self) -> Option<usize> {
        self.offset
    }

    /// 人读的说明。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 整改建议。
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

/// 生成计划里的一步：描述"这一段取到什么类型的值"。
///
/// `?` 前缀不在这里表达——它由**上一步**是否为 Option 决定，codegen 顺序渲染时
/// 记账即可（见 `examples/chain_check.rs`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'s> {
    /// 非空字段：`self.name`。容器是 `Map` 时改用 [`Step::MapField`]。
    Field(&'s str),
    /// 可空字段：`self.name.as_ref()`，取到 `Option<&T>`
    OptField(&'s str),
    /// `Map` 容器上的静态键：`m.get("name")`，恒为 `Option<&T>`。
    /// `Step::Field` 文档旧称"Map 上退化成 `m.get`"却仍报 `is_option() == false`，
    /// 与 `Index`/`VarIndex` 的 Option 语义冲突；单独成一步消除歧义。
    MapField(&'s str),
    /// 常量下标：`self.arr.get(k)`，取到 `Option<&T>`；
    /// 容器是 `Map` 时按十进制字符串取键（`m["0"]`），由 codegen 按自身类型表决定
    Index(usize),
    /// 变量下标：`self.arr.get(idx)`，取到 `Option<&T>`
    VarIndex(IndexTy),
}

impl Step<'_> {
    /// 这一步取到的值是否为 `Option`（决定下一步要不要加 `?`）。
    pub fn is_option(&self) -> bool {
        !matches!(self, Step::Field(_))
    }
}

/// 一条链的生成计划。
#[derive(Clone, Debug, PartialEq)]
pub struct ChainPlan<'s> {
    steps: Vec<Step<'s>>,
    returns_option: bool,
    constant_undefined: bool,
    diagnostics: Vec<Diagnostic>,
}

impl<'s> ChainPlan<'s> {
    /// 逐步的生成指令，与段序列一一对应（`constant_undefined` 时会截断）。
    pub fn steps(&self) -> &[Step<'s>] {
        &self.steps
    }

    /// 是否应生成 `Option<&T>` 返回类型（链上任一段被判空过）。
    pub fn returns_option(&self) -> bool {
        self.returns_option
    }

    /// 整条链在 JS 里恒为 `undefined`（负下标、非整数常量下标），codegen 可折成 `None`。
    pub fn is_constant_undefined(&self) -> bool {
        self.constant_undefined
    }

    /// 诊断列表（错误与告警混排，按段序）。
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// 是否存在阻断级诊断。
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity() == Severity::Error)
    }

    /// 是否存在告警。
    pub fn has_warnings(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity() == Severity::Warning)
    }
}

/// 给一条链出生成计划。
///
/// 检查项（对应规范的章节）：
///
/// - 容器可空（基座可空，或上一段类型是 `Option`）却没写 `?.`（1.5、2.3）；
/// - 叶段是 `Option`：允许，但整条链返回 `Option`（1.5、3.2）；
/// - 非空段写了 `?.`：放行 + 告警（1.5）；
/// - 负下标 / 非整数常量下标：折成常量 `undefined`（4.1）；
/// - 变量键打在定型 struct 上：错误；打在 `Map` 上：放行（4.3）；
/// - `Map` 元素类型混合：错误（4.3）；
/// - 空链（只有基座）：`returns_option` 取基座可空性。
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
        if let Some(value) = container_ty.map_value() {
            if let Some(d) = mixed_map_value(value) {
                diagnostics.push(d.with_segment(i));
            }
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

/// 常量下标是否落在"不是规范数组下标"的范围。
///
/// 数组上这类键恒为 `undefined`（整条链可折叠）；字典上它们是合法的字符串键，
/// 只是 `Step::Index(usize)` 表达不了，必须让调用方改写成字符串形式。
/// 两处判定共用同一函数，避免"折了却没报 / 报了却没折"的错位。
fn noncanonical_index(k: f64) -> bool {
    k.is_nan() || k < 0.0 || k.fract() != 0.0 || k >= MAX_ARRAY_INDEX
}

/// 把一条链渲染成 JS 风格文本，用于诊断与 `/// js:` 文档注释。
pub fn render_path(chain: &Chain<'_>) -> String {
    render_path_inner(chain, None)
}

/// 同 [`render_path`]，但把第 `idx` 段当作可选（整改建议里展示"应该长什么样"）。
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

/// 字段名来自 `Segment::field` / `Segment::var_index` 的公开入参，可能是任意
/// 字符串（含换行、控制字符）。`js_path` 会被调用方写进生成文件的 `/// js:`
/// 行注释，不转义就能注入新的代码行。这里统一折成可见转义序列。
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

/// 一条链生成的 accessor 名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedName {
    /// Rust 函数名
    pub fn_name: String,
    /// 对应的 JS 路径（写进 `/// js:` 文档注释）
    pub js_path: String,
}

impl GeneratedName {
    /// Rust 函数名。
    pub fn fn_name(&self) -> &str {
        &self.fn_name
    }

    /// JS 路径。
    pub fn js_path(&self) -> &str {
        &self.js_path
    }
}

/// 为一批链分配函数名：确定性、相同链去重、冲突自动消解。
///
/// 规则（规范 6.3）：
///
/// 1. 基本名 = 各段名 `_` 连接（字段转 snake_case，常量下标 `i{k}`，变量下标 `at`）；
/// 2. 按"段序列"排序后依次发放，排前面的保留基本名；
/// 3. 后到者追加 `__2`、`__3`…，最多到 `__6`，仍冲突则报 `E_NAME_UNRESOLVED`；
/// 4. 命中保留字/派生方法名时先加 `_v` 后缀；
/// 5. 段序列、可选标记与类型都相同（生成签名一致）的链共享同一个名字。
///
/// 输出顺序与输入一致，可安全用于生成 `accessors/<biz>.rs`。
///
/// 调用粒度是**一个 owner 类型一批**：不同 struct 上的同名 accessor 落在不同
/// `impl` 块里，彼此不冲突；把多个类型混在一批会把本可复用的名字消歧成 `__2`。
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

/// 去重键：基座 + 基座可空性 + 每段的形态、可选标记与类型。
///
/// 类型必须进键：`item.a.b` 在 `b: Option<T>` 与 `b: T` 下生成出来的函数
/// 返回类型不同（`Option<&T>` vs `&T`），不能共用一个名字。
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

/// 类型的紧凑表示（写进去重键）：`r` / `o` / `u` / `m(T)` / `M(T)`（可空字典）。
fn push_type_key(out: &mut String, ty: SegType<'_>) {
    match ty {
        SegType::Present => out.push('r'),
        SegType::Optional => out.push('o'),
        SegType::Unknown => out.push('u'),
        SegType::Map(value) => push_map_key(out, 'm', value),
        SegType::OptMap(value) => push_map_key(out, 'M', value),
    }
}

/// 字典键：`m(T)` 非空、`M(T)` 可空，值类型带长度前缀。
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

/// camelCase / PascalCase / 全大写缩写 → snake_case；非标识符字符折成 `_`。
///
/// 只有「上个字母是小写/数字」或「大写字母后跟小写字母（缩写边界）」才插下划线，
/// 因此 `fooBAR` → `foo_bar`、`XMLHttpRequest` → `xml_http_request`。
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

/// 保留字与派生方法名：命中就加 `_v`，避免与 `Clone::clone` 之类撞上。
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

/// 白名单方法（规范 2.5）。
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
    /// `.length`（属性，不是调用；这里统一按白名单入口判定）
    Length,
}

/// 判定方法调用，不在白名单时直接给出 [`Code::ChainHasCall`] 诊断。
///
/// codegen 侧通常只需要 `if let Ok(m) = check_method(name) { ... } else { 报错 }`。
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

/// 判定一个方法名是否在白名单内。
///
/// 不在白名单的方法应当生成 `E_CHAIN_HAS_CALL`，而不是"尽力翻译"——
/// 有分配或大小写/本地化语义的方法会同时破坏性能模型与语义模型。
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

/// `Object.<string, T>` 的解析结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapType<'s> {
    value: &'s str,
    nullable: bool,
}

impl<'s> MapType<'s> {
    /// 元素类型原文。
    pub fn value(&self) -> &'s str {
        self.value
    }

    /// 字典本身是否可为 `null`（`Object.<string, T>|null`）。
    pub fn is_nullable(&self) -> bool {
        self.nullable
    }

    /// 转成链段类型：可空字典给 [`SegType::OptMap`]，否则 [`SegType::Map`]。
    pub fn seg_type(&self) -> SegType<'s> {
        if self.nullable {
            SegType::OptMap(self.value)
        } else {
            SegType::Map(self.value)
        }
    }
}

/// 从 JSDoc 类型串里识别字典类型（规范 4.3）。
///
/// 接受这些写法：
///
/// - `Object.<string, string>`
/// - `Object<string, number>`（无空格、无点）
/// - `{[k: string]: Foo}`
/// - 上面任意一种再加顶层 `| null` / `| undefined` / `| void`（判为可空字典）
///
/// 返回：
///
/// - `Ok(None)`：不是字典（键不是 `string`，不是对象类型，或联合了别的类型）；
/// - `Ok(Some(..))`：字典，元素类型唯一；
/// - `Err(..)`：字典但元素类型混合（`E_MAP_VALUE_MIXED`）。
///
/// 注意 `Object.<string, string>|null` 这类写法**不能**在剥 `>` 之前做判断：
/// 结尾是 `null` 而不是 `>`，`strip_suffix('>')` 会静默失败，把 `string>|null`
/// 当成元素类型（可空性丢失、值类型变成垃圾串）。所以先按顶层 `|` 拆联合。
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

/// 逐层剥掉 `{...}` 包裹与顶层 `| null` / `| undefined` / `| void`。
///
/// 两种包裹会互相遮挡（`{Object.<string,T>|null}`），所以最多迭代三轮。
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

/// 首尾是成对的 `{}` 或 `()` 时剥一层。
///
/// JSDoc 里带括号的联合很常见：`{(Object.<string, string>|null)}`。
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

/// 顶层 `|` 拆联合：只剩一个非空成员时返回 (该成员, true)，否则原样返回。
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

/// `<>` 是否成对且不到负深度。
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

/// 剥掉成对的包裹括号（只剥 `()`，`{}` 是对象字面量，不能动）。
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

/// 在顶层逗号处切分（尊重 `{}`/`[]`/`()`/`<>` 的嵌套）。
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

/// 顶层是否有 `|` 或 `,`（混合类型或元组）。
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

/// `Map` 元素类型文本是否混合（供 `plan` 复用）。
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
