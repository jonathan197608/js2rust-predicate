# src/chain.rs

> 这里是 `src/chain.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

链式访问的编译期检查（供 codegen 复用）。

本模块**不碰数据、不做求值**：输入是一条链的段序列加上每段的静态类型，
输出是 codegen 需要的三样东西——

1. **需要判空的段**：据此决定生成 `as_ref()?` 还是裸字段访问；
2. **与 JS 写法不一致的段**：可空容器上的访问没写 `?.`、非空容器多写了 `?.`、
   变量键打在定型 struct 上……都是编译期就能拦下来的错误；
3. **这条链该叫什么名字**：确定性、可去重、命名冲突自动消解。

规则与《js2rust 定型 struct 链式访问翻译规范》一一对应，错误码沿用文档编号
（`E_NONOPT_ON_OPTIONAL`、`E_DYN_KEY_ON_STRUCT` 等）。

#### 例

```text
item.detail?.logistics_company     // detail: Option<Detail>

Chain {
    base: Base::Item,
    base_ty: SegType::Present,
    segs: [
        Segment::field("detail", SegType::Optional, false),
        Segment::field("logistics_company", SegType::Optional, true),
    ],
}

plan(&chain).steps == [OptField("detail"), OptField("logistics_company")]
plan(&chain).returns_option == true
plan(&chain).diagnostics == []       // 叶段是 Option 不需要 `?.`
```

注意 `?.` 的归属：`a?.b` 里的 `?.` 记在**被访问的那一段** `b` 上，检查时比对
的是它的容器（上一段的类型）。

同一条链去掉 `?.` 就会得到一条错误（`Option` 字段后面还要下钻却没写可选链）：

```text
plan(&chain).diagnostics[0].code_str() == "E_NONOPT_ON_OPTIONAL"
```

## 条目

### `const MAX_ARRAY_INDEX: f64 = 4_294_967_296.0;`

JS 数组下标上界（2^32）：达到或超过它就不是数组索引，取值为 `undefined`。
同时防止 `f64 as usize` 在巨大常量上饱和到 `usize::MAX`。

### `pub enum Base<'s>`

链的基座。

### `Item,`

`item`（当前行数据）

### `Params,`

`params`

### `Local(&'s str),`

局部绑定（`const`/`let`/`var` 的变量，或 `.some` 的回调参数），带上变量名，
诊断与 `/// js:` 注释里就能显示 `x.b` 而不是占位符

### `pub enum IndexTy`

变量下标的静态类型。

### `I64,`

整数型（`i64` 一类），转 `usize` 用 `try_from` 一次拦掉负值与溢出

### `F64,`

浮点型，必须额外做整性检查（`1.0` 是下标、`1.5` 是 undefined）

### `pub enum SegKind<'s>`

一个链段的形态。

### `Field(&'s str),`

`.name`，或 `["name"]` 这种静态键（调用方在建模时已折叠成同一种）

### `ConstIndex(f64),`

`[k]`，下标是字面量（已求值，保留浮点以便识别 `1.5` 这种非法下标）

### `VarIndex`

`[expr]`，下标是变量

### `name: &'s str,`

变量名，只用于诊断文案与命名

### `ty: IndexTy,`

变量的静态类型

### `pub enum SegType<'s>`

段取到的值的类型。

### `Present,`

一定有值（JSDoc 里非可选）

### `Optional,`

可空：数据里可能缺键，或显式 `null`

### `Map(&'s str),`

`Object.<string, T>` 字典，`&str` 是元素类型原文（用于检查是否混合类型）

### `OptMap(&'s str),`

可空字典 `Object.<string, T>|null`：访问语义同 [`SegType::Map`]，
但容器可空，后续非可选访问要以 `E_NONOPT_ON_OPTIONAL` 报错。
单独成态是因为 `Map` 的可空性不能丢：丢了就等于放过一次真实的 TypeError。

### `Unknown,`

推断不出：按"必有值"处理，且不因可空性报错

### `pub fn is_nullable(self) -> bool`

该段是否可能为 null/undefined。

### `pub fn map_value(self) -> Option<&'s str>`

若是字典（可空或非空），返回元素类型原文。

### `pub struct Segment<'s>`

链上的一段。

### `pub kind: SegKind<'s>,`

段的形态

### `pub optional: bool,`

JS 里是否写了 `?.`（静态键也可写成 `?.["...]`，同样记为 true）

### `pub ty: SegType<'s>,`

这一段取到的值的类型

### `pub fn field(name: &'s str, ty: SegType<'s>, optional: bool) -> Self`

字段段。

### `pub fn const_index(k: f64, ty: SegType<'s>, optional: bool) -> Self`

字面量下标段。

### `pub fn var_index(name: &'s str, index_ty: IndexTy, ty: SegType<'s>, optional: bool) -> Self`

变量下标段。

### `pub struct Chain<'s>`

一条链：基座 + 若干段。

### `pub base: Base<'s>,`

基座

### `pub base_ty: SegType<'s>,`

基座本身的类型（`params` 声明为可选时是 `Optional`）

### `pub segs: &'s [Segment<'s>],`

段序列，按 JS 源码顺序

### `pub fn item(segs: &'s [Segment<'s>]) -> Self`

以 `item` 为基座、不可空的链。

### `pub fn local(name: &'s str, nullable: bool, segs: &'s [Segment<'s>]) -> Self`

以局部绑定为基座（`const`/`let` 变量或 `.some` 的形参）。

### `pub fn params(nullable: bool, segs: &'s [Segment<'s>]) -> Self`

以 `params` 为基座，并显式给出它是否可空。

### `pub enum Severity`

诊断级别。

### `Error,`

阻断生成

### `Warning,`

不阻断，但应该清理

### `pub enum Code`

诊断码，与规范文档的编号一致。

### `NonOptOnOptional,`

`Option` 段作基座/中间段，但 JS 没写 `?.`（`E_NONOPT_ON_OPTIONAL`）

### `DynamicKeyOnStruct,`

变量键打在定型 struct 上（`E_DYN_KEY_ON_STRUCT`）

### `MapNonCanonicalIndex,`

Map 上的数字常量下标无法用十进制 usize 表达（`E_MAP_NONCANON_INDEX`）：
`-1` / `1.5` / 超大值在 JS 里是合法字符串键，但 `Step::Index` 会饱和/取整。

### `MapValueMixed,`

`Object.<string, T>` 的 `T` 不唯一（`E_MAP_VALUE_MIXED`）

### `ChainHasCall,`

链上出现非白名单调用（`E_CHAIN_HAS_CALL`）

### `NullStrict,`

合并模式下出现严格空值判别（`E_NULL_STRICT`）

### `NameCollisionUnresolved,`

命名消歧到上限仍冲突（`E_NAME_UNRESOLVED`）

### `RedundantOptionalChain,`

非空字段却写了 `?.`（`W_REDUNDANT_CHAIN`）

### `pub fn as_str(self) -> &'static str`

文档里的错误码字符串。

### `pub fn severity(self) -> Severity`

级别。

### `pub struct Diagnostic`

一条诊断。

### `pub fn new(code: Code, message: impl Into<String>) -> Self`

构造一条诊断。

### `pub fn with_segment(mut self, segment: usize) -> Self`

关联到链上的第几段。

### `pub fn with_offset(mut self, offset: usize) -> Self`

关联源码字节偏移（空值判别扫描用）。

### `pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self`

给出一条可直接贴给上游的整改建议。

### `pub fn code(&self) -> Code`

诊断码。

### `pub fn code_str(&self) -> &'static str`

诊断码字符串。

### `pub fn severity(&self) -> Severity`

级别。

### `pub fn segment(&self) -> Option<usize>`

链上第几段（空值判别的诊断是 `None`）。

### `pub fn offset(&self) -> Option<usize>`

源码字节偏移。

### `pub fn message(&self) -> &str`

人读的说明。

### `pub fn suggestion(&self) -> Option<&str>`

整改建议。

### `pub enum Step<'s>`

生成计划里的一步：描述"这一段取到什么类型的值"。

`?` 前缀不在这里表达——它由**上一步**是否为 Option 决定，codegen 顺序渲染时
记账即可（见 `examples/chain_check.rs`）。

### `Field(&'s str),`

非空字段：`self.name`。容器是 `Map` 时改用 [`Step::MapField`]。

### `OptField(&'s str),`

可空字段：`self.name.as_ref()`，取到 `Option<&T>`

### `MapField(&'s str),`

`Map` 容器上的静态键：`m.get("name")`，恒为 `Option<&T>`。
`Step::Field` 文档旧称"Map 上退化成 `m.get`"却仍报 `is_option() == false`，
与 `Index`/`VarIndex` 的 Option 语义冲突；单独成一步消除歧义。

### `Index(usize),`

常量下标：`self.arr.get(k)`，取到 `Option<&T>`；
容器是 `Map` 时按十进制字符串取键（`m["0"]`），由 codegen 按自身类型表决定

### `VarIndex(IndexTy),`

变量下标：`self.arr.get(idx)`，取到 `Option<&T>`

### `pub fn is_option(&self) -> bool`

这一步取到的值是否为 `Option`（决定下一步要不要加 `?`）。

### `pub struct ChainPlan<'s>`

一条链的生成计划。

### `pub fn steps(&self) -> &[Step<'s>]`

逐步的生成指令，与段序列一一对应（`constant_undefined` 时会截断）。

### `pub fn returns_option(&self) -> bool`

是否应生成 `Option<&T>` 返回类型（链上任一段被判空过）。

### `pub fn is_constant_undefined(&self) -> bool`

整条链在 JS 里恒为 `undefined`（负下标、非整数常量下标），codegen 可折成 `None`。

### `pub fn diagnostics(&self) -> &[Diagnostic]`

诊断列表（错误与告警混排，按段序）。

### `pub fn has_errors(&self) -> bool`

是否存在阻断级诊断。

### `pub fn has_warnings(&self) -> bool`

是否存在告警。

### `pub fn plan<'s>(chain: &Chain<'s>) -> ChainPlan<'s>`

给一条链出生成计划。

检查项（对应规范的章节）：

- 容器可空（基座可空，或上一段类型是 `Option`）却没写 `?.`（1.5、2.3）；
- 叶段是 `Option`：允许，但整条链返回 `Option`（1.5、3.2）；
- 非空段写了 `?.`：放行 + 告警（1.5）；
- 负下标 / 非整数常量下标：折成常量 `undefined`（4.1）；
- 变量键打在定型 struct 上：错误；打在 `Map` 上：放行（4.3）；
- `Map` 元素类型混合：错误（4.3）；
- 空链（只有基座）：`returns_option` 取基座可空性。

### `fn noncanonical_index(k: f64) -> bool`

常量下标是否落在"不是规范数组下标"的范围。

数组上这类键恒为 `undefined`（整条链可折叠）；字典上它们是合法的字符串键，
只是 `Step::Index(usize)` 表达不了，必须让调用方改写成字符串形式。
两处判定共用同一函数，避免"折了却没报 / 报了却没折"的错位。

### `pub fn render_path(chain: &Chain<'_>) -> String`

把一条链渲染成 JS 风格文本，用于诊断与 `/// js:` 文档注释。

### `fn render_path_opt(chain: &Chain<'_>, idx: usize) -> String`

同 [`render_path`]，但把第 `idx` 段当作可选（整改建议里展示"应该长什么样"）。

### `fn escape_doc(s: &str) -> String`

字段名来自 `Segment::field` / `Segment::var_index` 的公开入参，可能是任意
字符串（含换行、控制字符）。`js_path` 会被调用方写进生成文件的 `/// js:`
行注释，不转义就能注入新的代码行。这里统一折成可见转义序列。

### `pub struct GeneratedName`

一条链生成的 accessor 名。

### `pub fn_name: String,`

Rust 函数名

### `pub js_path: String,`

对应的 JS 路径（写进 `/// js:` 文档注释）

### `pub fn fn_name(&self) -> &str`

Rust 函数名。

### `pub fn js_path(&self) -> &str`

JS 路径。

### `pub fn assign_names(chains: &[Chain<'_>]) -> Result<Vec<GeneratedName>, Diagnostic>`

为一批链分配函数名：确定性、相同链去重、冲突自动消解。

规则（规范 6.3）：

1. 基本名 = 各段名 `_` 连接（字段转 snake_case，常量下标 `i{k}`，变量下标 `at`）；
2. 按"段序列"排序后依次发放，排前面的保留基本名；
3. 后到者追加 `__2`、`__3`…，最多到 `__6`，仍冲突则报 `E_NAME_UNRESOLVED`；
4. 命中保留字/派生方法名时先加 `_v` 后缀；
5. 段序列、可选标记与类型都相同（生成签名一致）的链共享同一个名字。

输出顺序与输入一致，可安全用于生成 `accessors/<biz>.rs`。

调用粒度是**一个 owner 类型一批**：不同 struct 上的同名 accessor 落在不同
`impl` 块里，彼此不冲突；把多个类型混在一批会把本可复用的名字消歧成 `__2`。

### `fn chain_key(chain: &Chain<'_>) -> String`

去重键：基座 + 基座可空性 + 每段的形态、可选标记与类型。

类型必须进键：`item.a.b` 在 `b: Option<T>` 与 `b: T` 下生成出来的函数
返回类型不同（`Option<&T>` vs `&T`），不能共用一个名字。

### `fn push_type_key(out: &mut String, ty: SegType<'_>)`

类型的紧凑表示（写进去重键）：`r` / `o` / `u` / `m(T)` / `M(T)`（可空字典）。

### `fn push_map_key(out: &mut String, tag: char, value: &str)`

字典键：`m(T)` 非空、`M(T)` 可空，值类型带长度前缀。

### `fn snake(s: &str) -> String`

camelCase / PascalCase / 全大写缩写 → snake_case；非标识符字符折成 `_`。

只有「上个字母是小写/数字」或「大写字母后跟小写字母（缩写边界）」才插下划线，
因此 `fooBAR` → `foo_bar`、`XMLHttpRequest` → `xml_http_request`。

### `fn reserved(name: &str) -> bool`

保留字与派生方法名：命中就加 `_v`，避免与 `Clone::clone` 之类撞上。

### `pub enum WhitelistedMethod`

白名单方法（规范 2.5）。

### `Includes,`

`.includes(x)`

### `IndexOf,`

`.indexOf(x)`

### `Some,`

`.some(x => ...)`

### `StartsWith,`

`.startsWith(x)`

### `EndsWith,`

`.endsWith(x)`

### `Length,`

`.length`（属性，不是调用；这里统一按白名单入口判定）

### `pub fn check_method(name: &str) -> Result<WhitelistedMethod, Diagnostic>`

判定方法调用，不在白名单时直接给出 [`Code::ChainHasCall`] 诊断。

codegen 侧通常只需要 `if let Ok(m) = check_method(name) { ... } else { 报错 }`。

### `pub fn whitelisted_method(name: &str) -> Option<WhitelistedMethod>`

判定一个方法名是否在白名单内。

不在白名单的方法应当生成 `E_CHAIN_HAS_CALL`，而不是"尽力翻译"——
有分配或大小写/本地化语义的方法会同时破坏性能模型与语义模型。

### `pub struct MapType<'s>`

`Object.<string, T>` 的解析结果。

### `pub fn value(&self) -> &'s str`

元素类型原文。

### `pub fn is_nullable(&self) -> bool`

字典本身是否可为 `null`（`Object.<string, T>|null`）。

### `pub fn seg_type(&self) -> SegType<'s>`

转成链段类型：可空字典给 [`SegType::OptMap`]，否则 [`SegType::Map`]。

### `pub fn jsdoc_map(jsdoc: &str) -> Result<Option<MapType<'_>>, Diagnostic>`

从 JSDoc 类型串里识别字典类型（规范 4.3）。

接受这些写法：

- `Object.<string, string>`
- `Object<string, number>`（无空格、无点）
- `{[k: string]: Foo}`
- 上面任意一种再加顶层 `| null` / `| undefined` / `| void`（判为可空字典）

返回：

- `Ok(None)`：不是字典（键不是 `string`，不是对象类型，或联合了别的类型）；
- `Ok(Some(..))`：字典，元素类型唯一；
- `Err(..)`：字典但元素类型混合（`E_MAP_VALUE_MIXED`）。

注意 `Object.<string, string>|null` 这类写法**不能**在剥 `>` 之前做判断：
结尾是 `null` 而不是 `>`，`strip_suffix('>')` 会静默失败，把 `string>|null`
当成元素类型（可空性丢失、值类型变成垃圾串）。所以先按顶层 `|` 拆联合。

### `fn strip_wrappers_and_union(mut t: &str) -> (&str, bool)`

逐层剥掉 `{...}` 包裹与顶层 `| null` / `| undefined` / `| void`。

两种包裹会互相遮挡（`{Object.<string,T>|null}`），所以最多迭代三轮。

### `fn strip_outer_braces(s: &str) -> &str`

首尾是成对的 `{}` 或 `()` 时剥一层。

JSDoc 里带括号的联合很常见：`{(Object.<string, string>|null)}`。

### `fn split_nullable_union(s: &str) -> (&str, bool)`

顶层 `|` 拆联合：只剩一个非空成员时返回 (该成员, true)，否则原样返回。

### `fn brackets_balanced(s: &str) -> bool`

`<>` 是否成对且不到负深度。

### `fn peel_parens(mut s: &str) -> &str`

剥掉成对的包裹括号（只剥 `()`，`{}` 是对象字面量，不能动）。

### `fn split_top_level(s: &str) -> Option<(&str, &str)>`

在顶层逗号处切分（尊重 `{}`/`[]`/`()`/`<>` 的嵌套）。

### `fn has_top_level_separator(s: &str) -> bool`

顶层是否有 `|` 或 `,`（混合类型或元组）。

### `fn mixed_map_value(value: &str) -> Option<Diagnostic>`

`Map` 元素类型文本是否混合（供 `plan` 复用）。
