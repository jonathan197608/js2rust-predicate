# Changelog

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循语义化版本。

## [Unreleased]

### Added

- 仓库骨架：`Cargo.toml`（edition 2024、MSRV 1.85、运行时零依赖、无 feature）、
  CI（fmt / clippy `-D warnings` / test / doc）、MIT LICENSE、`.gitignore`、
  `audit/`（`publish = false`，语料目录不入库）。
- 值模型：`Kind`（Null/Bool/Number/String/Array/Object）、
  `Data<'a>` 只读 Copy 游标（`kind`/`get`/`at`/`len`/`as_str`/`as_f64`/`as_bool`）。
- 错误模型：`Error`、`ErrorKind`（Syntax/Unsupported/Type/Runtime/Limit），带源码偏移。
- 语义层：`truthy`、`strict_eq`、`loose_eq`、`compare`、`to_number`、
  `utf16_len`、`parse_int`，逐条单测覆盖（真值 / 严格相等 / 抽象相等 / 定序 / 长度 / 解析）。
- 词法器：数字/字符串（含转义）/模板字面量/标识符/运算符，正则、`@`、单 `&`/`|` 直接回 `Unsupported`。
- Pratt 解析器：`&&`/`||` 短路、`===`/`!==`/`==`/`!=`、关系比较、`!`、负数字面量、成员/下标/白名单调用、
  `const/let/var` 多语句、`.some(x => expr)` 回调、`Array.isArray`、`parseInt`；
  契约外语法（正则、循环、函数、`new`、`Date`/`Math`、`typeof`、`map/filter/reduce`、对象字面量、
  `instanceof`/`in`、三元、赋值、算术）全部在编译期报错并带源码偏移；节点数上限 1024、嵌套 32、槽位 16。
- 编译器：路径预绑定（`item.myself.code` → 段列表）、字面量数组特化（`[...].includes(x)` → 预建常量表）、
  常量折叠（`!true`、`true && x`、常量 `===`）、模板常量拼接。
- 求值器：`Program::eval(&'a self, row, params)`，零分配、无虚表；`&&`/`||` 返回操作数、
  `?.` 短路、`==`/`===`/关系比较、`.length`（UTF-16 码元）、`.includes`/`.indexOf`/`.some`、
  `parseInt`/`Array.isArray`，线性槽位数组承载 `const` 绑定。
- `M4` 字面量数组两档常量表（`src/set.rs`）：元素支持**字符串与数字**（同类型），≤31 元素编译期排序 + 二分，
  ≥32 元素转哈希（自实现 FxHasher，绕开 SipHash）；整数走 `i64` 比较，避免十位以上数字的 `f64` 精度问题。
  唯一判等语义：类型敏感严格相等（`[22].includes("22")` 为 false）。
- `M4` 分层基准 `examples/bench.rs`：4 子句混合 **160–190 ns/行**、单 `.includes`（3/25/40 元素）**22–34 ns/行**，
  计数 allocator 实测 200k 行**热路径 0 次分配**。
- `M5` 审计闭环（`audit/`，`publish = false`）：从仓库提取 124 条 `@filter` 语料；
  用 **rquickjs 0.6.2**（生产 pin）复刻 `directive.rs` 的拼接与逐行 `eval::<bool>` 做 goldens；
  派生行生成器按字段值域扫描 + 字段对组合，每表达式最多 160 行、12 组 params。
  结果：107 条可编译 × 30 808 组对拍 → **零差异**（硬差异 0 / 放宽 0）。
- `M4` 适配示例 `examples/serde_json_adapter.rs`：两种数据源收敛为 `enum AnyVal` + 协变 impl，可直接照搬到调用方。
- 测试：28 条（语义层 12 + 集成 16），含可选链短路、缺失键、`!= null`、UTF-16 长度、类型敏感相等。

### Changed

- 移除源码里 8 处 `dead_code` 豁免（6 个 crate 级 `#![allow(dead_code)]` + 2 个条目级），
  改为让编译器真正守门；顺带删掉 4 个从未被调用的内部项（`Tok::Question`、
  `PathBase::to_node`、`Val::kind`、`ConstSet::len`）。`Program.slots` 改为在
  `eval` 里 `debug_assert!` 校验上限，把"字段没人读"变成"字段守一条约束"。

### Fixed（M5 审计发现，均为对齐生产语义）

- **`params` 缺省是空对象，不是 `undefined`**：生产端先 `JSON.parse("{}")`，
  所以 `params.service_operation` 得到 `undefined` 而不是抛 TypeError。此前实现会报
  `Runtime`，导致 `item?.a.b === params.b` 这类表达式在参数缺省时行为不一致（审计命中 33 组）。
- **表达式结果必须是布尔**：生产的 `ctx.eval::<bool>` 对 `undefined`/数字/字符串
  抛转换错误，不做 truthiness 兜底。此前实现在结果为 `undefined` 时返回 `false`
  （审计命中 314 组）；现在与生产一致报 `ErrorKind::Runtime`。
- **`parseInt(布尔)` 应为 `NaN`**：先转字符串 `"true"`/`"false"`，无数字前缀。
  此前返回 1/0，使 `parseInt(x) <= 100` 在布尔字段上反转（审计命中 2 组）。

### Notes

- 模板字面量只支持常量片段，运行期片段（`` `code_${item.id}` ``）回 `Unsupported`——**不做 arena 补丁**：
  实测 124 条业务语料里表达式内 0 处真模板，动态拼接应在调用方静态化（值搬 `params`）。
- 字面量数组**不做**「展开成 N 个 `x === "a" || x === "b"`」：展开会把被比较的路径求值 N 次，
  而 `item.status.status_id` 这类多段路径每段的键比较都不便宜。判据是「1 次路径 + N 次值比较」优于「N 次路径」。
- 阈值 32 来自 `N·log₂N` 与 SipHash/FxHash 的固定开销估算，未做系统性扫描；语料中最大数组 25 元素，
  因此二分档是当前唯一被真实覆盖的路径。
- `Data<'a>` 与 `eval(&'a self)` 是为零分配借用字符串而加的生命周期，适配器需写成协变态 `impl<'a, 'x: 'a>`。
