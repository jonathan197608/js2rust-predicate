# src/lexer.rs

> 这里是 `src/lexer.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

词法器：把源码切成带偏移的记号。

只认契约内的记号；遇到正则、`@`、单 `&`/`|` 等直接回 `Unsupported`，
让错误在编译期暴露而不是留到求值期。

## 条目

### `pub(crate) enum Op`

运算符与标点。

### `Nullish,`

`??`（空值合并）：只在左值为 null/undefined 时取右值

### `pub(crate) enum Seg<'a>`

模板字面量的一个片段。

### `Lit(Cow<'a, str>),`

字面片段（转义已解码）

### `Src { src: &'a str, offset: usize },`

`${ ... }` 里的源码，交给解析器二次解析

### `pub(crate) enum Tok<'a>`

记号。

### `pub(crate) struct Token<'a>`

带偏移的记号。

### `pub newline_before: bool,`

本记号之前是否跨过物理换行（含块注释内部的换行）。

JS 的 ASI 只认换行，不认"语法上是否还能接下去"，所以声明结束的判定
必须能拿到这个事实；否则只能二选一：放过 `const a = 1 a === 1`（错），
或拒绝换行结尾的合法声明（不少真实谓词就是这么写的）。

### `fn skip_trivia(&mut self) -> Result<bool, Error>`

跳过空白与注释，返回是否跨过物理换行（注释内的换行同样算）。

空白集合跟 ECMAScript 对齐：ASCII 空白之外还包括 NBSP、BOM（U+FEFF）、
各类 Unicode 空格；U+2028/U+2029 按行终止符处理（同时结束 `//` 注释）。

### `fn eq_family(&mut self, b: u8) -> Tok<'a>`

`!` / `=` 家族：`!=` `!==` `==` `===` `=>` `=`，以及单独的 `!`。

两族的共同形状是"看后一位是否 `=`，再看后两位是否 `=`"，只在
双/三字符对应的运算符与"单字符回退是什么"上不同。

### `fn rel_family(&mut self, b: u8) -> Tok<'a>`

`<` / `>` 家族：带 `=` 时是 `<=` / `>=`，否则单字符。

### `fn logical_family(&mut self, b: u8, start: usize) -> Result<Tok<'a>, Error>`

`&&` / `||`：成对才是合法运算符，单个是位运算，直接拒绝。

### `fn lit(`

字面片段：有转义就解码成自有字符串，否则直接借用源码切片。

字符串字面量与模板片段共用这一处，避免"解码 / 借用"的分叉写两遍。

### `fn normalize_template_newlines(raw: &str) -> String`

模板字面量的 cooked value 会把原始 CRLF / CR 归一成 LF（转义的 `\r` 不变）。

### `fn punct_tok<'a>(b: u8) -> Option<Tok<'a>>`

单字符标点。

### `fn single_op(b: u8) -> Option<Op>`

单字符运算符。

### `fn decode_escapes(raw: &str, offset: usize, normalize_newlines: bool) -> Result<String, Error>`

解码字符串/模板里的转义序列。
