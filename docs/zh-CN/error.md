# src/error.rs

> 这里是 `src/error.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

错误类型。

## 条目

### `pub enum ErrorKind`

错误分类。

### `Syntax,`

词法/语法错误。

### `Unsupported,`

语法或取值属于契约之外（正则、循环、函数、非 `Date` 的内置对象、
无法用 `str` 表达的孤立代理等）。

### `Type,`

类型不匹配，如对非数组调用 `.includes` 之外的情形。

### `Runtime,`

运行期异常：复刻 JS 抛错语义，由调用方决定 fail-open / fail-closed。

### `Limit,`

超出节点数或嵌套深度上限。

### `pub struct Error`

编译期与求值期共用的错误。

### `pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self`

构造一个不带位置的错误。

### `pub fn with_offset(mut self, offset: usize) -> Self`

附加源码字节偏移。

### `pub(crate) fn shift(self, base: usize) -> Self`

把偏移平移 `base`（模板插值子源码用它换算回原始位置）。

### `pub fn kind(&self) -> ErrorKind`

错误分类。

### `pub fn offset(&self) -> Option<usize>`

源码字节偏移（若已知）。
