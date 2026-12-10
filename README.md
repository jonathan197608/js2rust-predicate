# js2rust-predicate

把 GraphQL 指令里那种小型、无副作用的 JS 谓词（`@filter(js: "...")`）在编译期转成纯 Rust
求值器：无 JS 引擎、零传递依赖；常见谓词形态热路径零分配（见「性能」的限定）。

Date 解析自 0.1.17 起统一在 [`js2rust-jsrt`](https://crates.io/crates/js2rust-jsrt)（只收
`date` 模块，纯整数运算）；除此之外运行时不再有其它依赖。

zero transitive dependencies · no features · `#![forbid(unsafe_code)]` · edition 2024 · MSRV 1.96

## 它做什么

启动期把 JS 谓词（若干语句 + 末条表达式）编译成内部节点树，之后每行只做指针遍历和比较——不解析、不做 JSON
序列化、不分配内存。它只回答一个问题：`item` 和 `params` 满足条件吗？

不做：JS 引擎、函数/循环/正则、赋值表达式（语句级赋值只写已声明的局部变量）、缓存、JSON 解析、async-graphql 适配。本 crate **不依赖** `js2rust`——后者是构建期 codegen 工具（产出 `.rs` 源码），
本 crate 产出内存中的 `Program`。

## 仓库里的工具

`xcheck-core/`（lib `xcheck_core`）+ `xcheck/`（包名 `cargo-xcheck`），两个都
`publish = false`。扫描、去重、清单渲染、门禁只有一份实现，放在 `xcheck-core` 里，
两个入口共用：

```rust,ignore
// 消费方 build.rs：一句话把清单生成到 $OUT_DIR，再 include_str! 内联
fn main() {
    xcheck_core::build::emit();
}
```

```text
cargo install --path xcheck
cargo xcheck version                          # 确认装的工具与编译器是哪一版
cargo xcheck report --root <源码目录>          # 解析 / 动态文本 / 编译三项门禁
cargo xcheck manifest --out target/xxx.txt    # 需要留档时生成一份
```

清单是生成物：不进仓库、不做跨分支合并的基线。细节见 `xcheck-core/README.md`
与 `xcheck/README.md`。主 crate 运行时只剩 `js2rust-jsrt` 的零依赖 `date` 模块，
工具链依赖（含 `async-graphql-parser`）只在 `xcheck-core/` 里。

## 用法

`Program` 不可变、`Send + Sync`，可 `Arc` 共享；缓存由调用方负责。

```rust,ignore
use js2rust_predicate::{compile, Data, Kind};

let program = compile("item.status.status_id !== 0 && params?.codes?.includes(item.code)")?; // 启动期一次
let hit: bool = program.eval(row, Some(params))?;                                             // 每行一次
```

`eval` 只接受一个 `D`。行数据与 `params` 来自不同库时，用枚举覆盖两者并实现 `Data`：
`Data<'a>` 的生命周期让 `as_str` 直接借底层 `&'a str`（零拷贝）；impl 写成协变形态
`impl<'a, 'x: 'a> Data<'a> for AnyVal<'x>`，短借用 `Program` 才能配长生命周期数据。
完整实现见 `examples/serde_json_adapter.rs`。

## 语法契约

**支持**：数字（含 `.5`/`0.`/指数）、字符串、`true`/`false`/`null`、数组字面量；
`item`/`params`；`.name`/`?.name`/`["name"]`/`[0]`；比较 `=== !== == != > >= < <=`；
逻辑 `&& || !`、空值合并 `??`（只在左值为 `null`/`undefined` 时取右值，`0`/`''`/`false` 原样保留；与 `&&`/`||` 同层混用必须加括号，与 JS 一致）；`const`/`let`/`var` 多语句（末条为结果）；语句级 `if (cond) { … } else { … }`（`else if` 链、单语句分支可选花括号；条件按 JS 真值判定，只执行命中分支；**数组字面量不能作条件**——`if ([])` 虽在 JS 恒真，但数组字面量整体只允许作 `.includes` 接收者，行数据数组条件正常）；对已声明 `var`/`let` 的语句级赋值；白名单调用 `.includes`、
`.some(c => expr)`、`.indexOf`、`.startsWith`、`.endsWith`（后两者只收一个参数）、`Array.isArray`、`parseInt(str[, radix])`；`.length`；仅常量片段的
模板字面量。

**不支持**（编译期 `Unsupported` + `offset`）：正则、循环、函数声明、`if` 分支内的声明、`typeof`
（仅限谓词求值——`nulls` 编译期检查 API 反而要识别 `typeof x === "undefined"` 写法，见下文）、
`f?.()`、`map`/`filter`/`reduce`、白名单外方法、对象字面量、`instanceof`、`in`、
前导零八进制（含 `01.5`）、孤立代理 `\uXXXX`、除法以外的算术（`+`、`%`）、
`Date` 的年月日构造与 `Date.parse`、`Math` 除 `floor` 以外的方法、引号字符串内的原始换行
（模板字面量相反：支持原始换行，CRLF/CR 归一化为 LF）、
缺分号的多条声明。JS 合法但契约外的写法也会明确报错：
`0b`/`0o` 前缀、数字分隔符 `_`、嵌套模板字面量、行尾反斜杠续接。

数字支持 `.5`/`0.`/十进制/指数；字符串转义支持 `\n \r \t \v \b \f \0 \\ \' \" \/ \$`、
`\xHH`、`\uXXXX`、`\u{...}` 与代理对（如 `\uD83D\uDE00`）。

日期与算术（0.1.5 起；0.1.6 修正 Date 对象语义与 TimeClip；0.1.7 对齐 legacy 解析与全局常量）：

**支持**：`new Date()`、`new Date(str|num|Date|null|bool|数组)`、`Date.now()`、`.getTime()`、
`NaN`/`Infinity`/`-Infinity` 常量、
`Math.floor(x)`、加减乘除 `- * /`。**不支持**：`new Date(y,m,d)` 等多参形态、
`Date.parse`/`Date.UTC`/`Date.prototype`、`.getTime()` 之外的 Date 方法（`getFullYear` 等）、
`Math` 除 `floor` 之外的方法、`+`/`%`（时间窗口改用 `- * /` 表达）。`Math.floor` 的参数可省（= NaN）且忽略多余参数（与 `parseInt(str, radix)` 的单参白名单不同）。

`new Date(str)` 认 `YYYY-M-D[ T]HH:MM[:SS[.mmm]][Z|±HH[:MM]]`：**零填充纯日期**按
**UTC** 零点（ECMAScript Date-only 形式）；**非零填充纯日期**（`2024-1-1`）与
**带时间**且无时区后缀按 **`+08:00`**（对齐 quickjs legacy 路径）；`Z`/`±HH:MM`
生效；`24:00:00` 滚动次日零点；小数秒任意位数截断（只取前 3 位）。斜杠
（`2024/01/01`、`01/02/2024`）、单值年份、自然语言属实现相关 legacy 解析，
契约外取 `NaN`；空串、非法日历日（如 `2024-02-30`）→ `NaN`，此后比较恒
`false`（fail-closed）。

`NaN` / `Infinity` / `-Infinity` 全局数值常量可用（`item.x !== NaN`、`1/0 ===
Infinity`）；遮蔽它们（`const NaN = ...`）编译期拒绝。

`Date` 是**对象**，不是毫秒数字：

- 真值恒真（`!new Date(0)` 为 `false`）；
- `==` 与数字/布尔/null/undefined 比较恒 `false`（`new Date(0) == 0` 为 `false`）；
  与字符串或 Date 比较需要 `Date.prototype.toString` 或引用身份 → 求值期 `Unsupported`；
- `===` 两侧都是 Date 需要引用身份 → `Unsupported`（编译期拒绝；经局部变量、别名与 `&&`/`||`/`??` 传递的同样拦）。**注意**：与 JS 不同，`a === a`（同一变量自比较，
  JS 为 `true`）与 `const b = a; b === a`（别名比较，JS 为 `true`）也在拒绝之列——
  编译期无法廉价证明两个槽位指向同一个对象，宁可误拒也不静默判值；
  需要恒真结果时请直接写 `true`。不同 `new Date(...)` 之间的比较 JS 本就是 `false`，
  行为一致；Date 与原始值类型必不同，恒 `false`；
- 字符串方法参数/模板插值遇到 Date 一律 fail-closed（默认 ToString 是本地化时间串）；
  `parseInt(date)` 为 `NaN`；
- `Date.now()` 返回**整数**毫秒；`new Date(number)` 按 TimeClip 向零取整、`-0` 归一为
  `+0`，超出 ±8.64e15 视为非法日期。

`.getTime()` 的参数形态在编译期校验（不收参数），基座类型在求值期校验：只有真正的
Date 值可用，`Date.now().getTime()`、`(1).getTime()`、`item.a.getTime()` 求值抛
`Type`（JS 为 TypeError），不会静默返回数字；局部变量别名（`const d = new Date(0);
d.getTime()`）正常可用。

## 关键语义

| 项 | 规则 |
|---|---|
| 结果类型 | **必须布尔**；完成值是 `undefined`/数字/字符串 → `Runtime`，不做 truthiness 兜底（对齐 rquickjs `eval::<bool>`） |
| 缺失键 | `undefined`，不等于 `null`；`undefined !== 0` 为 true，`null == undefined` 为 true |
| `params` 缺省 | 等价于 `{}`，不是 `undefined` |
| `NaN`/`Infinity` | 全局数值常量；`x === NaN` 恒 false；引用元素数组的 `new Date`/`parseInt` 走 join 后按字符串处理 |
| `parseInt` | 第二参 radix 有真实语义：2–36 有效（16 允许 `0x` 前缀、`parseInt('ff', 16)` = 255），0/缺省自动模式，越界与 1 恒 NaN；radix 经 ToPrimitive（`'16'`/`['16']` 均可）；零参与尾逗号合法（`parseInt()` = NaN），第三参与 JS 一致忽略 |
| `===` / `==` | 先比类型；`==` 仅覆盖原始类型；数字按 f64（>2^53 精度失真）。引用之间 `===`（`item.o === item.o`）及数组方法的引用参数 → `Unsupported`（游标无身份信息）——**根部自比较同样拒绝**（`item === item` JS 为 `true`，静态可判定但按既有拒绝面统一处理，恒真请直接写 `true`）；行数据为 `null` 时 `item === item` 走原始值路径返回 `true`（与 JS 一致）；引用与原始值比较恒 false；引用参与 `==` / 关系比较 → `Unsupported`（需 ToPrimitive） |
| `.includes` / `.indexOf` | 字符串子串 / 数组 `SameValueZero`（`NaN` 命中自身、`±0` 互通）；`.indexOf` 未找到 `-1` |
| `.startsWith` / `.endsWith` | 只对字符串基座成立；参数按 ToString 收（`2026` → `"2026"`），空串恒真；`.startsWith(x, 2)` 这类第二参数在编译期报 `Unsupported` |
| `.some` | 回调参数遮蔽外层同名绑定；`null` 与 JS 保留字不能作形参（`undefined` 不是保留字，可以） |
| Date | 对象语义（内部存时刻值）：真值恒真；`==` 与数字/布尔/null/undefined 恒 false，其余 `==` 及 Date/Date `===` 需 ToString/引用身份 → `Unsupported`；`NaN` 参与任何比较均 false；`.getTime()` 只对真正的 Date 值成立（求值期校验） |
| 算术 | `- * /` 双侧走数值域 ToPrimitive（数组 join：`[1]-0` = 1、`[]` → 0；对象恒 NaN）后按 f64 算，`x/0` → `±Inf`、`0/0` → `NaN`；`+` 与 `%` 仍契约外；一元负号支持任意值（`-x` ≡ ToNumber 取负，`--x` 递减仍拒） |
| `?.` | 某段基座为空 → 整链后续访问全短路成 `undefined`；键缺失只产生 `undefined`，后续段按 JS 抛错；括号 `(item?.a).length` 会打断短路 |
| `if` | 条件按 JS ToBoolean（空数组/对象真、NaN/`0`/`''` 假、Date 恒真）；只执行命中分支；分支内只允许赋值与嵌套 `if`（声明在分支里拒绝——扁平槽位模型表达不了 `var` 提升与块级遮蔽，声明请写在 `if` 之前）；数组字面量不能作条件 |
| 下标 / length | 数字下标按 `String(n)` 转键（`obj[0]` ≡ `obj["0"]`）；`true`/`null`/`undefined` 键按 `ToPropertyKey` 转成字符串；对象自有 `length` 优先；行数据中的字符串与数组支持 `["length"]`（按 UTF-16 码元，emoji 计 2）——数组字面量仍只能作 `.includes` 接收者，`[1,2]["length"]` 不可编译 |
| 边界 | 非 BMP 码元下标（`"😀"[0]`、`"a😀b"[1]` 这类孤立代理）→ `Unsupported`；空基座解引用 → `Runtime`（复刻 TypeError）；极窄数字 tie（`771558860699787.3` → `.3`，Node 为 `.2`）见 CHANGELOG |

逐条单测在 `src/semantics.rs`。

## 上限与错误

节点 ≤1024（语句、条件与表达式共用）、深度 ≤32（`if` 嵌套与表达式嵌套共用）、槽位 ≤16（含绑定与 `.some` 参数），单条访问链 ≤64 段、
同层运算符链 ≤64 段，超限 → `Limit`；模板插值共享同一预算。库内无 panic 路径
（含工作线程的小栈场景：长链在解析期截断，不会让 `compile` 递归打穿栈）。`Error` 分类：`Syntax`/`Unsupported`/`Type`/
`Runtime`/`Limit`。求值出错时是否 fail-closed 由调用方决定。

## 性能

设计目标 150–400 ns/行。冒烟实测（Apple Silicon，20 万行，4 子句 + `.includes` + `?.`，
多次运行取常见区间）：4 子句混合 **120–350 ns/行**，单个 `.includes`（3/25/40 元素）
**20–75 ns/行**，热路径 **0 次堆分配**，`compile` 冷编译 **10–100 µs/次**（受首次
调入与系统负载影响，波动较大）。基准见 `examples/bench.rs`（标准库，无 criterion）。

零分配是**热路径**承诺，仅针对示例中的路径/比较/字符串子串形态；对象数字键查找、
`parseInt(数字)`、数字参与字符串方法等需要 `format_num` 的形态会在求值期分配，
编译期常量已折叠。

快的原因：编译一次、按行只遍历节点树；`enum Node` + `match` 可内联；常量折叠/路径预绑定/
字面量数组预建表；字符串借用 + 固定槽位数组。

## 编译期检查 API（供 codegen 复用）

`chain` 把段序列变成生成计划、诊断与确定性命名；`nulls` 用本 crate 词法器扫
`=== null` / `== null` / `=== undefined` / `typeof … === "undefined"` / `void 0`
（宽松与严格都记，报不报错由 `NullMode` 决定）。

```rust
use js2rust_predicate::chain::{self, Chain, SegType, Step, Segment};

let segs = [
    Segment::field("detail", SegType::Optional, false),
    Segment::field("logistics_company", SegType::Optional, true),
];
let plan = chain::plan(&Chain::item(&segs));
assert_eq!(plan.steps()[0], Step::OptField("detail"));
assert!(plan.returns_option());
```

`Step` 描述"这一段取到什么"：`Field` 非空、`OptField` 可空、`MapField` 字典取键、
`Index`/`VarIndex` 恒 `Option`；`?` 记在下一步开头，按 `Step::is_option()` 记账。
`chain::jsdoc_map` 识别 `Object.<string, T>` / `{[k: string]: T}`，并支持顶层
`| null` / `| undefined`（含 `{(...)}` 包裹），结果经 `MapType::seg_type()` 给出
`SegType::Map` 或可空的 `SegType::OptMap`。命名确定：同形链共享函数名，冲突加
`__2`，保留字加 `_v`。诊断码见 `E_*`/`W_*`；完整示例 `examples/chain_check.rs`。

## 审计

发布前要求本地回归集（不入库）全量零差异；harness 在 `audit/`（`publish = false`，
回归集与报告已 gitignore）：

```bash
cargo run -p audit --release -- extract --repo <目标仓库> --out audit/corpus
cargo run -p audit --release -- compare --repo <目标仓库>
```

`compare` 用 rquickjs（与生产同一版本）复刻指令拼接与逐行 `eval::<bool>`，
比对"值 + 错误类别"，数字以重跑为准。回归集目录已 gitignore，重抽前应清空，
避免陈旧文件使计数虚高。

## License

MIT
