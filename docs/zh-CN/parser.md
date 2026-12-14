# src/parser.rs

> 这里是 `src/parser.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

Pratt 解析器：把记号序列变成语法树，同时执行语法契约。

契约外的语法在这里就回 `Unsupported`（带偏移），不会留到求值期才发现。

## 条目

### `const MAX_NODES: usize = 1024;`

节点数上限，防止恶意表达式把编译期拖死。

### `const MAX_DEPTH: u32 = 32;`

嵌套深度上限。

### `const MAX_SLOTS: u16 = 16;`

槽位上限（`const` 绑定 + `.some` 回调参数）。

### `const MAX_CHAIN_SEGS: usize = 64;`

单条访问链的段数上限。

`postfix()` 用循环解析 `.a` / `[i]` / `?.a` 链，因此 `MAX_DEPTH` 管不到它；
但 `compile::build` 对左倾的 `Member`/`Index` 树是递归的。不给链长设上限，
1000 段链会在 2 MiB 栈的工作线程上直接栈溢出（abort，无法被 `catch_unwind`
捕获）。真实谓词的最长链远小于 64，超出即显式返回 `Limit`。

### `pub(crate) fn parse(src: &str) -> Result<Program, Error>`

解析入口。

### `locals: Vec<(String, u16)>,`

作用域栈：名字 → 槽位。查找从尾部开始，后进作用域遮蔽外层同名绑定。

### `var_slots: Vec<(String, u16)>,`

`var` 绑定名 → 槽位。`var` 重复声明复用同一槽位（函数级作用域）。

### `const_slots: Vec<u16>,`

`const` 占用的槽位：赋值语句打中它就是语法错误（`const` 不可写）。

### `next_slot: u16,`

已分配过的槽位总数（单调递增），即 `Program::slots`。

### `fn newline_before(&self) -> bool`

当前记号之前是否跨过物理换行（ASI 的判据）。

### `fn lookup(&self, name: &str) -> Option<u16>`

按名字找槽位：从作用域栈尾部向前，内层绑定遮蔽外层同名绑定。

### `fn starts_assignment(&self) -> bool`

下一个记号是不是「已声明名字 + `=`」的赋值语句开头。

### `fn assign_stmt(&mut self) -> Result<Stmt, Error>`

`x = expr`；分号或 ASI 结束。

### `fn if_stmt(&mut self) -> Result<Stmt, Error>`

`if (cond) <branch> [else <branch>]`。

### `fn branch(&mut self) -> Result<Vec<Stmt>, Error>`

分支体：`{ … }` 或单条语句（含 `else if` 链）。

### `fn branch_stmt(&mut self) -> Result<Stmt, Error>`

分支内允许的语句：赋值与嵌套 `if`。

声明在分支里拒绝：槽位是编译期一次性分配的，`var` 的变量提升 + 块级
`let` 遮蔽在扁平槽位模型里无法等义表达；宁可显式报错也不静默改语义。

### `fn end_stmt(&mut self) -> Result<(), Error>`

语句结尾：分号、`}` 之前或 ASI 换行都算结束。

### `fn date_builtin(&mut self) -> Result<Expr, Error>`

`Date.now()`。其它 `Date.*` 与 `Date['now']` 都是契约外。

### `fn math_builtin(&mut self) -> Result<Expr, Error>`

`Math.floor(x)`。其它 `Math.*` 不在契约内（`ceil`/`round` 由调用方预算成参数）。

### `fn floor_args(&mut self) -> Result<Expr, Error>`

`Math.floor` 的参数表：零参 → undefined → NaN，多余参数忽略（JS 语义）。

### `fn global_call_args(&mut self) -> Result<Vec<Expr>, Error>`

全局调用的参数表：支持零参、逗号分隔、尾逗号（JS 调用允许 `f(1,)`）。
每个参数独立计节点预算，保证超深表达式在解析期返回 `Limit`。

### `fn new_expr(&mut self) -> Result<Expr, Error>`

`new Date(...)`：0 参取当前时刻、1 参按契约解析，其余形态契约外。

### `fn sub_expr(&mut self, src: &'a str, offset: usize) -> Result<Expr, Error>`

把模板插值里的源码当独立表达式解析，偏移换算回原文。

### `fn bare_logical(e: &Expr) -> Option<BinOp>`

未被括号包裹的 `&&`/`||`/`??` 节点。

JS 的混用限制只针对**同一层**：`(a && b) ?? c` 合法，`a && b ?? c` 非法。
`Expr::Group` 是显式节点，正好用来区分这两种写法。

### `fn is_reserved_word(name: &str) -> bool`

JS 保留字与字面量不能作绑定名/形参名。

`undefined` 不是关键字（它是全局属性），JS 允许 `some(undefined => ...)`
和 `const undefined = 1`；这里不能误拒。
