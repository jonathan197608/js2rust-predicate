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
- 编译器：路径预绑定（`item.myself.code` → 段列表）、字面量数组特化（`[...].includes(x)` → 预建切片）、
  常量折叠（`!true`、`true && x`、常量 `===`）、模板常量拼接。
- 求值器：`Program::eval(&'a self, row, params)`，零分配、无虚表；`&&`/`||` 返回操作数、
  `?.` 短路、`==`/`===`/关系比较、`.length`（UTF-16 码元）、`.includes`/`.indexOf`/`.some`、
  `parseInt`/`Array.isArray`，线性槽位数组承载 `const` 绑定。
- 示例 `examples/bench.rs`：冒烟基准，200k 行 / 4 条子句实测 **189 ns/行**，`compile` 稳态 **2.2 µs/次**。
- 测试：28 条（语义层 12 + 集成 16），含可选链短路、缺失键、`!= null`、UTF-16 长度、类型敏感相等。

### Notes

- 模板字面量目前只支持常量片段；运行期片段（`` `code_${item.id}` ``）回 `Unsupported`，M4 补 arena。
- 字面量数组用线性比较而非 `HashSet`（语料中这类数组通常 2–6 个元素，比 SipHash 快）。
- `Data<'a>` 与 `eval(&'a self)` 是为零分配借用字符串而加的生命周期，适配器需写成协变态 `impl<'a, 'x: 'a>`。
