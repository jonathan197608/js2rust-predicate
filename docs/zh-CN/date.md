# src/date.rs

> 这里是 `src/date.rs` 源码文档注释的中文原文。源码内的文档注释已改为英文，docs.rs 渲染的是英文版；两份内容逐条对应，中文版用于内部阅读与检索。

## 模块说明

`Date` 内置对象：只保留「时刻」的数值语义（epoch 毫秒）。

自 0.1.17 起，字符串解析的语法与日历算术**统一收敛到
[`js2rust_jsrt::date`](https://docs.rs/js2rust-jsrt)**（`parse_strict`，取
`default-features = false` 时纯整数运算、无传递依赖）；本模块只剩部署策略与
`Val` 桥接：

- [`TZ_OFFSET_SEC`]：部署时区固定 `+08:00`（秒）。容器时区恒为该值，不做配置化。
- [`now_ms`]：读真实时钟（`js2rust-jsrt` 的「无 I/O」红线所以不搬）。
- [`clip`]：`f64` 上的 `TimeClip`（`Val::Date` 是 `f64` 毫秒）。

契约（对齐 `jsrt::date` 的严格版，由 `parse_strict` 承载）：

- 值域：`Val::Num(f64)`，单位毫秒——不建对象、不做日历字段、不做格式化；
- 构造：`new Date()` / `new Date(str)` / `new Date(num)`；
- 解析：`YYYY-M-D[ T]HH:MM[:SS[.mmm]][Z|±HH[:MM]]`（月/日 1–2 位，date-only
  legacy 对齐 quickjs）；带时间无时区后缀按 [`TZ_OFFSET_SEC`]，
  **纯日期按 UTC**（ECMAScript 的 Date-only 形式；这不是笔误，与 `new Date('2024-01-01')`
  在 V8/quickjs 里的结果一致）；`24:00:00.000` 滚动次日零点；
- 不可解析（含空串、非法日历日如 `02-30`）→ `NaN`，比较恒 `false`；
- `Date.now()` 取真实时钟，返回**数字**（不是 Date 对象）；
  `.getTime()` 只对真正的 Date 值成立，`Date.now().getTime()` 在 JS 里是
  TypeError，本 crate 求值期同样报错。

值在求值器里用 `Val::Date(ms)` 表示，而不是裸数字：Date 是对象，真值恒真、
`===` 比引用、`==`/字符串化走 Date 的 ToPrimitive；只有算术/关系比较/
`Math.floor` 才按 time value 转数字。

## 条目

### `pub(crate) const TZ_OFFSET_SEC: i64 = 28_800;`

部署时区固定为 `+08:00`（秒）。容器时区恒为该值，不做配置化。

### `const MAX_TIME_MS: f64 = 8.64e15;`

ECMAScript `TimeClip` 的界：`|t| > 8.64e15` 的日期是 Invalid Date。

### `pub(crate) fn now_ms() -> f64`

现在（epoch 毫秒，整数）。

JS `Date.now()` 返回整数毫秒；`SystemTime` 带纳秒精度，直接乘 1000 会得到
小数毫秒（`Math.floor(Date.now()) === Date.now()` 会变成 false）。这里按
毫秒截断，和 ECMAScript 的 time value 对齐。

取不到系统时间（时钟早于 1970）时退回 `NaN`：`NaN` 的所有比较都是 `false`，
与 Invalid Date 一致，不会把「时间未知」误判成「时间符合」。

### `pub(crate) fn clip(ms: f64) -> f64`

`TimeClip`：先按 `ToIntegerOrInfinity` 截断（向零），再判界；`-0` 归零。

顺序不能反：`8.64e15 + 0.4` 截断后等于上界，是合法时刻；先判界会误判 NaN。

### `pub(crate) fn parse(src: &str) -> f64`

日期字符串 → epoch 毫秒；不可解析返回 `NaN`。

语法、日历校验与时区策略全部在 `js2rust_jsrt::date::parse_strict`（单一实现），
这里只补本 crate 的失败值映射（`None → NaN`）与 `f64` 上的 `TimeClip`。

### `const ANCHOR: f64 = 1_704_067_200_000.0;`

`2024-01-01T08:00:00+08:00` 是 1704067200000。
