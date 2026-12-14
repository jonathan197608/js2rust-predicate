# src/set.rs

> 这里是 `src/set.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

字面量数组的常量容器。

按规模分两档（`HASH_THRESHOLD`）：

- **≤ 31 个元素**：编译期排序 + 二分查找。比较次数 log₂N ≈ 2–5 次，
  是内存连续、可内联的，优于任何哈希方案；
- **≥ 32 个元素**：哈希表。这里用自实现的 FxHash 作 hasher，不用标准库默认的
  SipHash——后者的固定开销（20–30 ns/次）在这个量级上比几次比较更贵。

元素类型决定比较方式：字符串按字节序、整数按 `i64`、非整数浮点按 `f64::total_cmp`。
浮点数组不做哈希（`f64` 的位模式相等与数值相等不一致，且真实谓词里没有这种形态）。

## 条目

### `pub(crate) const HASH_THRESHOLD: usize = 32;`

超过这个规模改用哈希表。

### `pub(crate) struct FxHasher`

FxHash 风格 Hasher：一卷一乘，短字符串上比 SipHash 快一个量级。

### `pub(crate) enum ConstSet`

编译期建好的常量集合。

### `StrSorted(Box<[Box<str>]>),`

字符串，排序后二分

### `StrHash(HashSet<Box<str>, FxBuild>),`

字符串，哈希

### `IntSorted(Box<[i64]>),`

整数，排序后二分

### `IntHash(HashSet<i64, FxBuild>),`

整数，哈希

### `NumSorted(Box<[f64]>),`

非整数浮点，排序后二分（不做哈希）

### `pub(crate) enum Probe<'a>`

待查值。只有这三种能与常量集合里的元素相等。

### `Str(&'a str),`

字符串

### `Num(f64),`

数字

### `Other,`

其余类型（对象、数组、布尔、null…）一律不命中

### `pub(crate) fn from_strs(mut items: Vec<Box<str>>) -> Self`

由字符串造集合，元素顺序无关。

### `pub(crate) fn from_ints(mut items: Vec<i64>) -> Self`

由整数造集合。

### `pub(crate) fn from_nums(mut items: Vec<f64>) -> Self`

由非整数浮点造集合。

### `pub(crate) fn contains(&self, probe: Probe<'_>) -> bool`

是否包含。语义等价于数组的 `.includes`：按严格相等（类型敏感）比较。

### `fn int_of(n: f64) -> Option<i64>`

`f64` → `i64`，仅当它是该范围内的整数值。

整数集合走 `i64` 比较而不是 `f64` 比较，避免大整数上 `f64` 精度丢失
（编号类字段经常是十位以上的数字，`f64` 存不下精确值）。
