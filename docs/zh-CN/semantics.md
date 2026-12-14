# src/semantics.rs

> 这里是 `src/semantics.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

JS 语义层：真值、相等、比较、字符串长度、整数解析。

这里集中了所有"看起来简单但边界极多"的规则，单独成模块以便逐条测试。

## 条目

### `pub(crate) fn truthy<'a, D: Data<'a>>(v: &Val<'a, D>) -> bool`

JS 真值判断。

### `pub(crate) fn same_value_zero<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> bool`

`SameValueZero`：`===` 的差别只在 NaN 与自身相等（`Array.prototype.includes` 用它）。

### `pub(crate) fn strict_eq<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> bool`

严格相等 `===`：类型不同即 false，数字按 `f64` 比较。

数组/对象是引用语义，游标无法表达引用身份：本函数对它们返回 false，
但调用方（`eval::Node::StrictEq`、数组 `.includes`/`.indexOf`）在引用参与时
会先报 `Unsupported`，不让这个占位结果流到用户面前。

### `pub(crate) fn loose_eq<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> bool`

抽象相等 `==`：只覆盖原始类型。

数组/对象参与比较时一律返回 false（JS 会走 ToPrimitive，真实谓词中不存在该用法；
审计阶段的 goldens 会捕捉任何偏离）。

### `pub(crate) fn compare<'a, D: Data<'a>>(a: &Val<'a, D>, b: &Val<'a, D>) -> Option<Ordering>`

抽象关系比较（`<` `<=` `>` `>=` 的共同基础）。

两侧都是字符串时按 **UTF-16 码元序**（ECMAScript 的规则；BMP 之外与 Rust 的
码点序不同，如 `"😀" < "\u{FFFD}"` 在 JS 为 true、按码点序为 false）；
否则都转成数字（NaN 参与则返回 `None`）。

### `fn str_cmp_utf16(a: &str, b: &str) -> Ordering`

按 UTF-16 码元比较两个 JS 字符串。

纯 ASCII 时 UTF-8 字节序与 UTF-16 码元序一致，走一次 `is_ascii` 快路径
（日期、编号、状态码这类热路径字段都是 ASCII）。

### `pub(crate) fn to_number<'a, D: Data<'a>>(v: &Val<'a, D>) -> Option<f64>`

抽象数值转换（`ToNumber`）。

### `pub(crate) fn is_js_space(c: char) -> bool`

ECMAScript `WhiteSpace` + `LineTerminator` 全集。

不能用 `char::is_whitespace`：它多算了 U+0085(NEL)，JS 不把它当空白
（`"\\u00851" == 1` 为 false）。按规范逐个列出 Zs/制表/换行/BOM。

### `pub(crate) fn str_to_number(s: &str) -> f64`

JS `Number(string)`：去首尾空白、空串为 0、`0x`/`0o`/`0b` 前缀、`Infinity`。

Rust 的 `parse::<f64>` 额外接受 `inf`/`infinity`/`nan` 等 JS 不认的写法，
所以先校验字面量形状，再做解析。

### `fn strip_radix<'s>(s: &'s str, prefix: &str) -> Option<&'s str>`

去掉 `0x`/`0o`/`0b` 前缀（大小写不敏感），返回剩余数字串。

### `fn radix_value(digits: &str, radix: u32) -> f64`

按进制累加（JS 允许超出 f64 精度的长串，按浮点近似即可）。

### `fn is_decimal_literal(s: &str) -> bool`

是否是合法的十进制数字面量形状：`[+-]? (digits [. digits?]? | .digits) ([eE][+-]?digits)?`

### `pub(crate) fn utf16_len(s: &str) -> usize`

JS 字符串长度：按 UTF-16 码元计（emoji 占 2）。

### `pub(crate) fn parse_int_radix(s: &str, radix: Option<f64>) -> f64`

JS `parseInt(str, radix)` 的完整形态（ES2020 §18.2.5）：

- radix 经数字转换后取整（`'16'` → 16、`['16']` → 16；NaN/±Inf 与缺省同为 0 → 自动模式）；
- `r == 0`（自动）：`0x` 前缀走十六进制，否则取十进制前缀；
- `r < 2 || r > 36`（含 1、负数、37）：恒 `NaN`；
- `r == 16`：允许剥离可选的 `0x`/`0X` 前缀（`parseInt('0x10', 16)` = 16，
  `parseInt('ff', 16)` = 255）；其余进制按该进制取连续合法数字前缀；
- 符号在进位制剥离**之前**处理（`parseInt('-0x10', 16)` = -16）；
- 空白、正负号之后无合法数字 → `NaN`。
