# src/compile.rs

> 这里是 `src/compile.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

编译：语法树 → 节点树。

编译期做的事：

1. **路径预绑定**：`item.profile.code` 折成 `[item, "profile", "code"]`，求值不再切字符串；
2. **字面量数组特化**：`["a","b"].includes(x)` → 编译期排序常量表（≤31 元素二分、≥32 哈希）；
3. **常量折叠**：`!true`、`true && x` 之类直接折掉；
4. **模板字面量**：仅当全部片段为常量时折叠为常量字符串；运行期片段按契约返回 `Unsupported`。

编译失败的表达式不会进 `Program`，因此求值路径可以假设结构合法。

## 条目

### `pub(crate) enum ConstVal`

编译期常量。

### `Undefined,`

`undefined`

### `Null,`

`null`

### `Bool(bool),`

布尔

### `Num(f64),`

数字

### `Str(Box<str>),`

字符串

### `pub(crate) enum PathBase`

路径根。

### `Item,`

`item`

### `Params,`

`params`

### `Local(u16),`

槽位

### `pub(crate) struct PathSeg`

路径上的一段。

### `pub name: Box<str>,`

属性名

### `pub optional: bool,`

该段是否为 `?.`

### `pub(crate) enum ArithOp`

算术运算符。

### `Sub,`

`-`

### `Mul,`

`*`

### `Div,`

`/`

### `pub(crate) enum RelOp`

关系运算符。

### `Lt,`

`<`

### `Le,`

`<=`

### `Gt,`

`>`

### `Ge,`

`>=`

### `pub(crate) enum Node`

节点树。求值只走这棵树，零分配。

### `Const(ConstVal),`

常量

### `Item,`

`item`

### `Params,`

`params`

### `Local(u16),`

槽位

### `Path`

预绑定路径

### `Member`

动态基座上的成员访问

### `Length { base: Box<Node>, optional: bool },`

`.length`

### `Index`

下标访问

### `Call`

`.includes(x)` / `.indexOf(x)`

### `ConstIncludes { set: ConstSet, hay: Box<Node> },`

字面量数组上的 `.includes`

### `Some`

`.some(x => expr)`

### `ParseInt`

`parseInt(x[, radix])`；参数缺省时对齐 JS（`parseInt()` = NaN）

### `IsArray(Box<Node>),`

`Array.isArray(x)`

### `Group(Box<Node>),`

括号边界：求值期把内部的可选链短路哨兵归一成 `undefined`

### `Not(Box<Node>),`

`!x`

### `And(Box<Node>, Box<Node>),`

`&&`

### `Or(Box<Node>, Box<Node>),`

`||`

### `Nullish(Box<Node>, Box<Node>),`

`??`：左值 null/undefined 时求右值，其余情况返回左值

### `StrictEq(Box<Node>, Box<Node>),`

`===`

### `LooseEq(Box<Node>, Box<Node>),`

`==`

### `DateNew(Option<Box<Node>>),`

`new Date()` / `new Date(x)`

### `DateNow,`

`Date.now()`

### `GetTime { base: Box<Node>, optional: bool },`

`.getTime()`：求值期要求基座是真正的 Date 对象，`?.` 可短路

### `MathFloor(Box<Node>),`

`Math.floor(x)`

### `Arith`

算术：`-` `*` `/`（数值域）

### `Rel`

关系比较

### `Set { slot: u16, value: Box<Node> },`

绑定语句

### `If`

条件语句：条件取 JS 真值，只执行命中的那一支。

两支都是语句序列（赋值 / 嵌套 `if`），不含表达式求值结果——
谓词结果始终是 `Program::result`，`if` 不产生值。

### `pub struct Program`

编译产物。

### `pub fn compile(src: &str) -> Result<Program, Error>`

编译入口。

### `fn date_slots(stmts: &[AstStmt], slots: u16) -> Vec<bool>`

哪些槽位可能装的是 Date。

槽位是扁平且可复用的，赋值还可能发生在任意分支里，所以这里做一次保守的不动点：
只要某个槽位在**任何一条**语句里被赋过 Date（或别名指向已知 Date 槽位），就标记它。
标记只用于拒绝 `===`/`!==`，不会影响其它运算——多标一个槽位最多让一条本就可疑的
写法在编译期报错，不会放过真正的差异。

### `fn is_date_like(e: &Expr, mark: &[bool]) -> bool`

表达式的值是否可能为 Date：字面 `new Date(…)`、括号包裹、指向已标记槽位的别名，
以及逻辑运算的结果——JS 的 `&&`/`||`/`??` 返回**操作数本身**而不是布尔值，
`var a = 1 && new Date(0)` 里 `a` 就是 Date；漏掉这条就会被 `a === b` 逃到求值期。

### `fn reject_date_identity_stmts(stmts: &[AstStmt], mark: &[bool]) -> Result<(), Error>`

语句里的表达式逐条做 Date 严格比较检查（含分支与条件）。

### `fn reject_date_identity(e: &Expr, mark: &[bool]) -> Result<(), Error>`

表达式树里 `Date` 参与 `===`/`!==` 一律编译期拒绝。

与 `build` 里对字面 `new Date(…)` 的检查同源，这里补上"经槽位逃逸"的那条路：
`var a = new Date(x); a === b` 在 AST 上看不到 `DateNew`，但值模型同样会把引用
比较降成时刻比较。拒绝发生在编译期，调用方在启动阶段就能发现，而不是等到某一行
求值时才报错。

### `fn compile_stmts(stmts: &[AstStmt]) -> Result<Vec<Node>, Error>`

语句序列 → 步骤序列。分支体递归编译，保持与源码同样的执行顺序。

### `fn path_of(e: &Expr) -> Option<(PathBase, Vec<PathSeg>)>`

把成员链折成 `(根, 段列表)`；根不是 `item`/`params`/局部变量时返回 `None`。

### `pub(crate) fn format_num(n: f64) -> String`

JS 数字转字符串（`String(n)`）。

复刻 ECMAScript 的两条边界：十进制指数 `>= 21` 或 `<= -7` 时用指数记法
（`1e+21` / `1e-7`），其余用普通的定点记法；`-0` 输出 `"0"`。

最短往返的十进制尾数直接取自 Rust 的 `{:e}`。

已知极窄边界：当 f64 精确值恰好落在两个最短十进制表示的中点时
（如 `771558860699787.3` 的真实值是 `.25`），ECMAScript 取偶数尾数（`.2`），
Rust 取较大的（`.3`）。这类值在 20000 个随机 f64 中约 5 个，且只影响
数字的字符串展示；真实谓词通常不含模板常量数字比较，故不引入
高精度的等距判定（那会牺牲零依赖与热路径开销）。

### `fn plain_from_scientific(mant: &str, exp: i32) -> String`

把 `1.5e3` 形态的尾数展开成定点记法（只在 `-6 <= exp <= 20` 时调用）。

### `fn const_set(items: &[Expr]) -> Result<ConstSet, Error>`

字面量数组 → 常量集合。元素必须同类型（全字符串或全数字）。
