# js2rust-predicate

Compile small, side-effect-free JavaScript predicates (the kind embedded in GraphQL
directives such as `@filter(js: "...")`) into a pure-Rust evaluator: no JS engine,
no runtime dependencies, no allocation per row.

zero dependencies · no features · `#![forbid(unsafe_code)]` · edition 2024 · MSRV 1.85

---

## 定位

把一段**无副作用的 JS 表达式**在启动期（或首次使用时）编译成 Rust 内部节点树，
之后对每一行数据求值只做指针遍历与整数/字符串比较，不做解析、不做 JSON 序列化、
不做内存分配。

它只回答一个问题：`item` 和 `params` 满足这段 JS 条件吗？

**它不做的事**：不实现 JS 引擎、不支持函数声明/循环/正则/`Date`/`Math`/赋值、
不自带缓存、不解析 JSON、不感知 async-graphql 或任何具体数据类型。

## 与 `js2rust` 的关系

两者同名但不是同一件事，本 crate **不依赖** `js2rust`：

| | `js2rust` (0.4.x) | `js2rust-predicate` |
|---|---|---|
| 定位 | 构建期 codegen 工具，把 JS 翻译成 Rust/Rhai 源码 | 运行期谓词求值库 |
| 依赖 | 带 `rhai-rt` 等 feature，含多个 `translate_*` 二进制 | 运行时零依赖、无 feature |
| 产出 | `.rs` 源文件 | 编译好的 `Program` 内存结构 |
| 失败处理 | 生成的代码编译失败 | 编译期 `Error`，带 `offset` |

## 用法

`Program` 是不可变、`Send + Sync` 的，可 `Arc` 共享；缓存由调用方负责。

```rust,ignore
use js2rust_predicate::{compile, Data, Kind};

// 启动期一次
let program = compile("item.status.status_id !== 0 && params?.codes?.includes(item.code)")?;

// 求值期每行一次
let hit: bool = program.eval(row, Some(params))?;
```

### 一个适配器覆盖两种数据来源

行数据和 `params` 往往来自不同库（`async_graphql::Value` 与 `serde_json::Value`），
而 `eval` 只接受**一个** `D`，所以适配层要定义一个覆盖两者的枚举：

```rust,ignore
#[derive(Clone, Copy)]
pub enum AnyVal<'a> {
    Gql(&'a async_graphql::Value),
    Json(&'a serde_json::Value),
}

impl<'a> Data<'a> for AnyVal<'a> {
    fn kind(&self) -> Kind { /* 分支各自映射 */ }
    fn get(&self, key: &str) -> Option<Self> { /* 分支各自取键，返回 AnyVal */ }
    fn at(&self, i: usize) -> Option<Self> { /* ... */ }
    fn len(&self) -> usize { /* ... */ }
    fn as_str(&self) -> Option<&'a str> { /* 直接借用底层字符串，零拷贝 */ }
    fn as_f64(&self) -> Option<f64> { /* ... */ }
    fn as_bool(&self) -> Option<bool> { /* ... */ }
}
```

`Data<'a>` 带生命周期是为了让 `as_str` 直接返回底层 `&'a str`——这是"求值零分配"的前提；
如果只返回 `&str`（绑在 `&self` 上），游标一旦被重新赋值（路径下钻时必然发生），
借出的字符串就活不过下一次赋值。

写这个 impl 时要用**协变形态**，这样"短借用的 `Program`"也能配"长生命周期的数据"：

```rust,ignore
impl<'a, 'x: 'a> Data<'a> for AnyVal<'x> { /* ... */ }
```

## 语法契约

**支持**（覆盖业务语料的全部形态）：

| 类别 | 内容 |
|---|---|
| 字面量 | 数字（含负数）、字符串（单/双引号）、`true`/`false`/`null`、数组字面量 |
| 标识符 | `item`、`params` |
| 成员访问 | `.name`、`?.name`、`["name"]`、`[0]` |
| 比较 | `===` `!==` `==` `!=` `>` `>=` `<` `<=` |
| 逻辑 | `&&` `\|\|` `!` |
| 语句 | `const`/`let`/`var x = expr;` 多条，末条表达式为结果 |
| 调用白名单 | `.includes(x)`、`.some(c => expr)`、`.indexOf(x)`、`Array.isArray(x)`、`parseInt(x)` |
| 数组字面量 | 元素为字符串或数字（同类型），只能作为 `.includes` 的接收者 |
| 属性 | `.length` |
| 模板字面量 | 反引号 + `${expr}`；**仅支持常量片段**，非常量片段回 `Unsupported`（语料里表达式内没有真模板，动态拼接应在调用方静态化） |

**明确不支持**，编译期返回 `ErrorKind::Unsupported` 并给 `offset`：

正则、循环、函数声明、赋值语句、`new`、`Date`、`Math`、`typeof`、可选调用 `f?.()`、
`map`/`filter`/`reduce`、白名单之外的任何方法、对象字面量、`instanceof`、`in`、
前导零数字（legacy octal，如 `0123`）、孤立代理 `\uXXXX`、除法 `/`。

数字字面量支持 `.5` / `0.` / 十进制与指数形式；字符串转义支持 `\n` `\r` `\t` `\b` `\f` `\0`
`\\` `\'` `\"` \`\\\` `\/` `\$`、`\xHH`、`\uXXXX`、`\u{...}` 与代理对（如 `\uD83D\uDE00`）。

## 语义表

逐条都有单测（`src/semantics.rs`）。

| 项 | 规则 |
|---|---|
| 缺失键 | `undefined`，**不等于** `null` |
| `undefined !== 0` | `true`（类型不同） |
| `undefined === undefined` | `true` |
| `null == undefined` | `true`；`null === undefined` 为 `false` |
| 表达式结果 | **必须是布尔**；完成值是 `undefined`/数字/字符串等时报 `ErrorKind::Runtime`（与生产端 rquickjs 的 `eval::<bool>` 严格转换一致，**不做 truthiness 兜底**） |
| `params` 缺省 | 等价于 `{}`（空对象），不是 `undefined`——生产端是 `JSON.parse("{}")` |
| `===` | 先比类型，类型不同直接 false；数字按 f64（>2^53 有精度失真） |
| `==` / `!=` | 仅覆盖原始类型：`null`/`undefined` 互等、数字↔字符串、布尔→数字 |
| 数组/对象参与 `==` 或 `===` | 恒为 false（游标无法表达引用身份） |
| `.includes` | 字符串 → 子串；数组 → 逐元素 `SameValueZero`（`NaN` 命中自身、`±0` 互通，与 `===` 的差别只在这里） |
| `.indexOf` | 字符串 → UTF-16 下标；数组 → 元素下标；未找到 `-1` |
| `.length` | 字符串按 UTF-16 码元（emoji 计 2），数组按元素数 |
| `.some` | 回调参数进独立槽位，不污染外层绑定 |
| `parseInt` | 跳过前导空白、可选正负号、取连续十进制前缀；数值实参先按 `String(n)` 转换（`parseInt(1e21)` → `1`）；无数字 → `NaN` |
| `?.` | 一旦某段基座为 `null`/`undefined`，**整条链的后续访问全部短路**成 `undefined`（含 `.length`、`[i]`、`.includes`/`.some` 等）；键缺失只产生 `undefined`，后续段继续按 JS 抛错 |
| 字符串比较 `a < b` | 按 UTF-16 码元序（ASCII 快路径），与 JS 一致 |
| 非 BMP 字符串中间下标 | `"😀"[1]` 在 JS 返回孤立代理码元，Rust `str` 无法表达；返回 `ErrorKind::Unsupported`，不做 `undefined` 兜底 |
| 数字转字符串 | 与 `String(n)` 一致：十进制指数 ≥21 或 ≤-7 用指数记法（`1e+21`、`1e-7`），`-0` 输出 `"0"`；极窄等距 tie 边界除外（`771558860699787.3` → `.3`，Node 为 `.2`，见 CHANGELOG「已知边界」） |
| 空基座解引用 | `undefined.includes(x)`、`item.a.b` 在 `a` 缺失时 → `ErrorKind::Runtime`（复刻 JS TypeError）；`?.` 触发的短路不报错 |
| 回调参数遮蔽 | `.some(item => item.id === 2)` 的 `item` 是元素，遮蔽行数据；保留字/字面量（`null`/`undefined`/`true` 等）不能作形参名（Node 报 SyntaxError） |
| 对象下标与 length | 数字下标先按 `String(n)` 转键（`obj[0]` ≡ `obj["0"]`）；对象自有 `length` 字段优先于"对象无 length"兜底；`'abc'['1']` ≡ `'abc'[1]` |
| 形状不符 | `.some` 用于字符串、数组下标给非整数 → `ErrorKind::Type`；对象无自有 `length` 取 `undefined`（与 JS 一致） |

## 上限与错误

- 节点数 ≤ 1024、嵌套深度 ≤ 32、槽位 ≤ 16（含 `const` 绑定与 `.some` 回调参数），
  超出返回 `ErrorKind::Limit`；模板插值共享主解析器的深度与节点预算，不能靠嵌套重置计数。
- 库内没有 panic 路径：槽位/记号访问全部走 `get`，越界返回 `Err` 而不是中止进程。
- `Error` 分类：`Syntax`（写错）、`Unsupported`（契约外）、`Type`（类型不符）、
  `Runtime`（复刻 JS 抛错）、`Limit`（超限）。
- 求值期返回 `Err` 时，**是否 fail-closed 由调用方决定**，本 crate 不替调用方选择。

## 性能定位

设计目标：**150–400 ns / 行**（同类数据规模下），相对"每行拼 JS 源码 + 引擎解析执行"的
微秒级是 1–2 个数量级。

冒烟实测（Apple Silicon，`cargo run --release --example bench`，4 条子句 + 一次
`.includes` + 一次 `?.` 链，200k 行）：

| 项 | 实测 |
|---|---|
| 4 子句混合谓词 | **135 ns/行** |
| 单个 `.includes`（3 / 25 / 40 元素） | **26–33 ns/行** |
| 热路径堆分配 | **0 次**（200k 行，计数 allocator 实测） |
| `compile` 冷编译 | **14–29 µs/次**（`examples/bench.rs` 单次编译实测；仓库内无稳态预热测量，不再引用旧数字） |

基准用标准库自带的程序（`examples/bench.rs`）而非 criterion——本 crate 的
dev-dependencies 只有 `serde_json`，只为适配示例服务，不进运行时。

关键点：

1. 编译一次，按行只做求值与树遍历；
2. `enum Node` + `match`，不用 `Box<dyn Fn>`（后者 2–5 ns/节点且无法内联）；
3. 常量折叠、路径预绑定、字面量数组预建常量表（≤31 元素排序二分、≥32 哈希）；
4. 求值零分配：字符串借用、绑定进固定槽位数组。

## 编译期检查 API（供 codegen 复用）

本 crate 除了运行期求值，还把《js2rust 定型 struct 链式访问翻译规范》里的**编译期检查**
做成了两个可复用模块——js2rust 侧直接 `use`，不必自己复刻一遍规则：

| 模块 | 作用 |
|---|---|
| `chain` | 段序列 → 生成计划（哪几段要判空）、诊断（可选链与类型不一致）、确定性命名、JSDoc 字典识别、方法白名单 |
| `nulls` | 用本 crate 的词法器扫描 `=== null` / `=== undefined` / `typeof … === "undefined"` / `void 0`，合并模型下报 `E_NULL_STRICT` |

```rust
use js2rust_predicate::chain::{self, Chain, SegType, Segment, Step};

let segs = [
    Segment::field("detail", SegType::Optional, false),          // detail: Option<Detail>
    Segment::field("logistics_company", SegType::Optional, true), // 访问处写了 ?.
];
let plan = chain::plan(&Chain::item(&segs));
assert_eq!(plan.steps()[0], Step::OptField("detail"));
assert!(plan.returns_option());
assert!(!plan.has_errors());
```

`check_method(name)` 直接给 `E_CHAIN_HAS_CALL`；`Chain::local("row", …)` 让局部绑定的诊断显示真实变量名。
命名键含类型与可选标记——只有「生成签名一致」的链才共享函数名。

诊断码与文档逐条对应：`E_NONOPT_ON_OPTIONAL`（可空容器没写 `?.`，附"改成什么"的建议）、
`E_DYN_KEY_ON_STRUCT`（变量键打在定型 struct）、`E_MAP_VALUE_MIXED`、
`W_REDUNDANT_CHAIN`（非空容器多写 `?.`）、`E_NAME_UNRESOLVED`（消歧到 `__6` 仍冲突）。
负下标与非整数下标在编译期折成常量 `undefined`；`Object.<string, T>` 由 `chain::jsdoc_map` 解析
（`Object.<number, T>` 不认，元素类型混合直接报错）。

`Step` 只描述"这一段取到什么值"：`Field` 非空、`OptField` 可空、`Index`/`VarIndex` 取自数组或字典
（恒 `Option`）。`?` 出现在**下一步**的开头，codegen 顺序渲染时按 `Step::is_option()` 记账即可。
完整可运行示例见 `examples/chain_check.rs`（`cargo run --example chain_check`）。

命名是确定性的：按段序列排序发放，同一条链（含可选标记）共享一个函数名，
`item.a.b` 与 `item.a_b` 这类同形冲突自动加 `__2`，保留字/派生方法名加 `_v`。

## 审计

对外发布前要求：本地业务语料（**不入库**）全量零差异。语料与 harness 放在
`audit/`（`publish = false`，`audit/corpus/`、`audit/reports/` 已 gitignore），
比对的是"值 + 错误类别"双对齐，而不是只比值。

```bash
cargo run -p audit --release -- extract --repo <znpt 仓库> --out audit/corpus
cargo run -p audit --release -- compare --repo <znpt 仓库>
```

`compare` 用 **rquickjs 0.6.2**（生产 pin 的版本）复刻 `directive.rs` 的拼接与逐行
`eval::<bool>`，对同一批派生行（字段值域扫描 + 字段对组合）逐行比结果。

当前结果：语料 124 条 → 可编译 107、不可编译 17（全是待静态化的动态站点）；
对拍 30 808 组 → **零差异**。

## 路线图

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M0 | 仓库骨架、CI、LICENSE、`forbid(unsafe_code)` | 完成 |
| M1 | 值模型 `Kind`/`Data`、`Error`、语义层 + 单测 | 完成 |
| M2 | lexer + Pratt parser + 语法契约（支持/拒绝两类各一组测试） | 完成 |
| M3 | 编译期优化（常量折叠/路径预绑定/字面量数组特化）+ `Program::eval` | 完成 |
| M4 | 数字字面量数组、两档常量表、分层基准、零分配计数、`examples/serde_json_adapter.rs` | 完成 |
| M5 | 审计闭环（业务语料零差异） | 完成 |
| M6 | 发布 crates.io | 待发布（本地 `cargo publish`，等通知） |

## License

MIT
