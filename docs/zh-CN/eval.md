# src/eval.rs

> 这里是 `src/eval.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

求值：按节点树走一遍，零分配、无虚表。

约束：所有字符串都借用自数据或编译产物（`'a` 同时覆盖两者），
唯一可能分配的是 `Num` 参与字符串方法时的格式化（现有写法里不存在）。

## 条目

### `const MAX_SLOTS: usize = 16;`

与解析器的槽位上限保持一致。

### `pub fn eval<'a, D: Data<'a>>(&'a self, row: D, params: Option<D>) -> Result<bool, Error>`

对一行数据求值。

`row` 是 `item`，`params` 是 `params`（未传时为 `undefined`）。
两者必须是同一个类型——调用方用一个覆盖两种数据来源的枚举适配器即可。

返回 `Err` 时是否 fail-closed 由调用方决定。

### `fn exec<'a, D: Data<'a>>(`

执行一条语句。

绑定/赋值与条件共用这个入口：`if` 的条件按 JS 真值判定，并且**只执行命中的
那一支**——两支中没被选中的路径上任何会报错的求值（例如对 `undefined` 取属性）
都必须不发生，这是 JS `if` 与"先算两边再选"的本质区别。

### `fn truthy<'a, D: Data<'a>>(v: &Val<'a, D>) -> bool`

JS 的 ToBoolean，只用于 `if` 条件。

注意 `Date` 是对象，真值恒真（含 Invalid Date）；`NaN`、`0`、`""`、`null`、
`undefined` 为假；数组/对象（含空数组）为真。

### `fn type_err(msg: &str) -> Error`

类型不匹配（JS 里会得到 `undefined` 或抛 TypeError 的形态，这里显式报错）。

### `fn needs_to_primitive<'a, D: Data<'a>>(v: &Val<'a, D>) -> bool`

是否需要 JS ToPrimitive 才能比较（数组/对象）。严格比较不走这里——
`===` 对引用身份恒 false 是既有契约，与 ToPrimitive 无关。

### `fn to_primitive_number<'a, D: Data<'a>>(v: &Val<'a, D>) -> Result<f64, Error>`

数值域的 ToPrimitive（`-`/`*`/`/`、`Math.floor` 的参数转换）。

数组按 `Array#toString`（join 原始元素，复用 `parseInt`/`new Date` 的同一路径）：
`[]` → `""` → 0、`[1]` → 1、`[1,2]` → `"1,2"` → NaN；引用元素需要完整
ToString → `Unsupported`。对象是 `"[object Object]"`，恒非数字 → NaN
（数据侧字段值不可能携带自定义 `valueOf`，按 JS 普通对象处理）。
其余类型走 [`semantics::to_number`]（Date 是 time value）。

### `fn needs_identity<'a, D: Data<'a>>(v: &Val<'a, D>) -> bool`

值是否为 JS 引用类型。`Data` 是零分配游标，没有对象身份信息，
因此两个引用之间的 `===` / `.includes` / `.indexOf` 无法判定（同一引用
在 JS 为 true，不同引用为 false）。调用方必须显式报 `Unsupported`，
不能静默按 false 处理。

### `fn norm<'a, D: Data<'a>>(v: Val<'a, D>) -> Val<'a, D>`

把可选链短路哨兵归一成 `undefined`：只应在**消费值**的地方调用
（比较、真值判断、方法参数、最终结果），链式节点之间必须原样透传。

### `const OBJECT_PROTO: &[&str] = &[`

标准原型上的方法和属性名。

数据模型只保存自有字段；但 JS 里 `"abc".includes` / `[].map` / `({}).toString`
取到的是函数。游标没有函数值，若静默返回 `undefined`，漏写 `()` 会静默改变
谓词结果。这里列出常见原型成员，访问时显式 `Unsupported`；未知字段仍按
JS 的缺失属性返回 `undefined`。

### `fn slot_ref<'a, D: Data<'a>>(slots: &[Option<Val<'a, D>>], i: u16) -> Result<Val<'a, D>, Error>`

读槽位：越界或未初始化都回错误，绝不用下标 panic。

### `fn slot_set<'a, D: Data<'a>>(`

写槽位。

### `fn to_js_string<'a, D: Data<'a>>(v: &Val<'a, D>) -> Option<Cow<'a, str>>`

JS 字符串化，只在字符串方法/常量数组比较时用到。

### `fn array_to_js_string<'a, D: Data<'a>>(d: D) -> Result<String, Error>`

JS `Array.prototype.toString` 的扁平近似：逗号 join 原始元素。

`parseInt` 会先把参数转字符串，而 `[1]` 在 JS 里是 `"1"`。数组里一旦出现
引用元素（嵌套数组/对象），完整 ToString 需要递归与对象身份，超出契约，
这里显式 `Unsupported`，不能静默退回 NaN。

### `fn lookup<'a, D: Data<'a>>(v: Val<'a, D>, name: &str, optional: bool) -> Result<Val<'a, D>, Error>`

单段成员访问，`?.` 使基座为空时整链短路（返回哨兵）。

### `fn canonical_index(s: &str) -> Option<usize>`

数组的规范数字键：`"0"`/`"12"` 是下标，`"01"`/`"+1"`/`"-1"`/`"a"` 不是
（后者在数组上只是普通属性，取到 undefined）。

### `Char(&'a str),`

完整字符的借用切片。

### `Surrogate,`

落在代理对中间：JS 返回孤立代理，Rust `str` 无法表达。

### `None,`

越界。
