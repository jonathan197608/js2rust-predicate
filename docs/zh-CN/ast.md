# src/ast.rs

> 这里是 `src/ast.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

语法树。只在编译期存在，求值不触碰它。

## 条目

### `pub(crate) struct Program`

编译产物：若干语句（绑定 / 赋值 / 条件）+ 末条表达式。

### `pub steps: Vec<Stmt>,`

语句列表，按顺序执行。

### `pub result: Expr,`

末条表达式即谓词结果。

### `pub slots: u16,`

槽位总数（绑定 + `.some` 回调参数）。

### `pub(crate) enum Stmt`

一条语句。

语法面刻意只有三种：声明、对已声明变量的赋值、`if`。`while` / `for` / `return`
仍在解析期回 `Unsupported`——谓词必须是可终止的纯表达式，环与提前返回无法
保证单行求值的预算。

### `Bind(Binding),`

`const` / `let` / `var` 声明

### `Assign { slot: u16, value: Expr },`

对已声明的 `var` / `let` 重新赋值（`const` 在解析期就拒绝）

### `If`

`if (cond) { … } else { … }`；`else` 缺省时 `otherwise` 为空。

### `pub(crate) struct Binding`

一条 `const/let/var` 绑定。

### `pub slot: u16,`

目标槽位

### `pub value: Expr,`

取值表达式

### `pub(crate) enum BinOp`

二元运算符。

### `Nullish,`

`??`：左值为 null/undefined 时取右值，其余情况原样返回左值

### `Sub,`

`-`：只在数值域成立（日期算术靠它）

### `Mul,`

`*`

### `Div,`

`/`

### `pub(crate) enum Method`

白名单方法调用。

### `StartsWith,`

`.startsWith(x)`：纯前缀比较，只支持一个参数

### `EndsWith,`

`.endsWith(x)`：纯后缀比较，只支持一个参数

### `GetTime,`

`.getTime()`：日期表达式的恒等取数，无参数

### `pub(crate) enum Global`

白名单全局函数。

### `pub(crate) enum Expr`

表达式。

### `Undefined,`

`undefined`

### `Null,`

`null`

### `Bool(bool),`

布尔字面量

### `Num(f64),`

数字字面量

### `Str(String),`

字符串字面量（编译期已解码转义）

### `Array(Vec<Expr>),`

数组字面量

### `Local(u16),`

槽位引用

### `Item,`

`item`

### `Params,`

`params`

### `Member`

`.name` / `?.name` / `.length`

### `Index`

`[expr]` / `?.[expr]`

### `Call`

白名单方法调用

### `GlobalCall { global: Global, args: Vec<Expr> },`

白名单全局函数调用

### `Group(Box<Expr>),`

括号包裹的子表达式。

JS 的可选链短路只在**同一条连续链**内传播；括号会打断链：
`(item?.a).length` 在 `item` 为 null 时抛 TypeError，而 `item?.a.length` 短路。
因此括号需要显式成节点，编译后在求值期归一短路哨兵。

### `Not(Box<Expr>),`

`!x`

### `Binary`

二元运算

### `Template(Vec<Expr>),`

模板字面量：字符串片段与插值片段拼接

### `Arrow { slot: u16, body: Box<Expr> },`

`.some` 的回调参数与函数体

### `DateNew(Option<Box<Expr>>),`

`new Date()` / `new Date(x)`：字面量参数，`None` 取当前时刻

### `DateNow,`

`Date.now()`

### `MathFloor(Box<Expr>),`

`Math.floor(x)`
