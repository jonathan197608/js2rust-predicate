# src/nulls.rs

> 这里是 `src/nulls.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

空值判别的编译期扫描（合并 / 区分两种空值模型）。

定型的 Rust 类型里 `Option<T>` 只有一个 `None`，而 JS 有 `undefined` 与 `null`
两个值。默认模型把它们**合并**，此时源码里出现的严格判别
（`=== null`、`!== undefined`、`typeof x === "undefined"`、`=== void 0`）
就是"翻译会悄悄改语义"的信号，必须在编译期拦下来。

本模块用 crate 内的词法器扫描源码（不会把字符串字面量里的 `=== null` 误判），
给出带字节偏移的判别清单；是否阻断由调用方按配置决定：

已知边界：`${...}` 模板片段里的比较看不到（词法器把模板整体当一个记号）；
真实谓词里没有这种写法，js2rust 若遇到请先在上游把模板常量折叠掉。

```text
scan(src)  ->  Vec<NullCompare>          // 纯事实，位置 + 形态
check(src, NullMode::Merge) -> Vec<Diagnostic>   // 合并模式下严格判别即 E_NULL_STRICT
```

## 条目

### `pub enum NullForm`

空值判别的形态。

### `LooseNull,`

`== null`

### `LooseUndefined,`

`== undefined`

### `StrictNull,`

`=== null`

### `StrictUndefined,`

`=== undefined`

### `TypeofUndefined,`

`typeof x === "undefined"`

### `VoidZero,`

`=== void 0`

### `pub fn is_strict(self) -> bool`

是否"严格"判别（只在区分模型下才有意义）。

### `pub fn as_str(self) -> &'static str`

源码里对应的写法（诊断文案用）。

### `pub struct NullCompare`

一次空值判别。

### `pub fn offset(&self) -> usize`

比较运算符在源码中的字节偏移。

### `pub fn form(&self) -> NullForm`

判别形态。

### `pub enum NullMode`

空值模型。

### `Merge,`

`undefined` 与 `null` 都折成 `None`（默认）

### `Distinct,`

两者区分（`Option<Option<T>>` 或带哨兵的类型），严格判别合法

### `pub fn scan(src: &str) -> Result<Vec<NullCompare>, Error>`

扫描源码里所有的空值判别。

输入应当是**谓词表达式**（契约内语法）。正则不在契约内：词法器会把它拆成
`/` 除法记号，可能产生误报；调用方应在传入前筛掉非契约源码。模板插值里的
比较也看不到（词法器把模板整体当一个记号）。

### `pub fn check(src: &str, mode: NullMode) -> Result<Vec<Diagnostic>, Error>`

按空值模型检查：合并模式下，严格判别一律报 [`Code::NullStrict`]。

区分模式下本函数不产生诊断——此时哪些路径真能区分由调用方按
`strict_paths` 配置逐条校验（库不替业务决定）。

### `fn skip_parens(tokens: &[crate::lexer::Token<'_>], mut j: usize) -> usize`

跳过 `void` 操作数外任意层括号：`void(0)` / `void (((0)))` 等价。

### `fn is_comparison_rhs(tokens: &[crate::lexer::Token<'_>], j: usize) -> bool`

`tokens[j]` 是否是紧邻前一条比较运算符的右操作数。

比较链 `a === null === b` 中，第二个 `===` 的左操作数 `null` 正是上一条比较的右值，
此时整条链的值已经是布尔，第二个比较不构成空值判别。

### `fn is_compare_operand(tokens: &[crate::lexer::Token<'_>], mut j: usize) -> bool`

`tokens[j]` 处的 `null`/`undefined` 是否紧邻某个比较符的右操作数
（允许隔着左括号：`a === (null)` 里的 `null` 由比较符分支负责记录）。

### `fn lhs_is_typeof(tokens: &[crate::lexer::Token<'_>], i: usize) -> bool`

比较符左侧是否以 `typeof` 开头（其结果恒为字符串，与 null/undefined 比较不判别）。

### `fn is_void_operand(tokens: &[crate::lexer::Token<'_>], j: usize) -> bool`

`void` 后面是否有操作数。`void <任意表达式>` 恒为 undefined，不限于 `void 0`。

### `fn is_undefined_rhs(tokens: &[crate::lexer::Token<'_>], j: usize) -> bool`

RHS 是否是 `"undefined"` 的等价形态：字符串字面量、单字面片段模板、
或括号包裹的上述形态。
