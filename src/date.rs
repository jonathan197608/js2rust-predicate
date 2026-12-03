//! `Date` 内置对象：只保留「时刻」的数值语义（epoch 毫秒）。
//!
//! 自 0.1.17 起，字符串解析的语法与日历算术**统一收敛到
//! [`js2rust_jsrt::date`](https://docs.rs/js2rust-jsrt)**（`parse_strict`，取
//! `default-features = false` 时纯整数运算、无传递依赖）；本模块只剩部署策略与
//! `Val` 桥接：
//!
//! - [`TZ_OFFSET_SEC`]：部署时区固定 `+08:00`（秒）。容器时区恒为该值，不做配置化。
//! - [`now_ms`]：读真实时钟（`js2rust-jsrt` 的「无 I/O」红线所以不搬）。
//! - [`clip`]：`f64` 上的 `TimeClip`（`Val::Date` 是 `f64` 毫秒）。
//!
//! 契约（对齐 `jsrt::date` 的严格版，由 `parse_strict` 承载）：
//!
//! - 值域：`Val::Num(f64)`，单位毫秒——不建对象、不做日历字段、不做格式化；
//! - 构造：`new Date()` / `new Date(str)` / `new Date(num)`；
//! - 解析：`YYYY-M-D[ T]HH:MM[:SS[.mmm]][Z|±HH[:MM]]`（月/日 1–2 位，date-only
//!   legacy 对齐 quickjs）；带时间无时区后缀按 [`TZ_OFFSET_SEC`]，
//!   **纯日期按 UTC**（ECMAScript 的 Date-only 形式；这不是笔误，与 `new Date('2024-01-01')`
//!   在 V8/quickjs 里的结果一致）；`24:00:00.000` 滚动次日零点；
//! - 不可解析（含空串、非法日历日如 `02-30`）→ `NaN`，比较恒 `false`；
//! - `Date.now()` 取真实时钟，返回**数字**（不是 Date 对象）；
//!   `.getTime()` 只对真正的 Date 值成立，`Date.now().getTime()` 在 JS 里是
//!   TypeError，本 crate 求值期同样报错。
//!
//! 值在求值器里用 `Val::Date(ms)` 表示，而不是裸数字：Date 是对象，真值恒真、
//! `===` 比引用、`==`/字符串化走 Date 的 ToPrimitive；只有算术/关系比较/
//! `Math.floor` 才按 time value 转数字。

/// 部署时区固定为 `+08:00`（秒）。容器时区恒为该值，不做配置化。
pub(crate) const TZ_OFFSET_SEC: i64 = 28_800;

/// ECMAScript `TimeClip` 的界：`|t| > 8.64e15` 的日期是 Invalid Date。
const MAX_TIME_MS: f64 = 8.64e15;

/// 现在（epoch 毫秒，整数）。
///
/// JS `Date.now()` 返回整数毫秒；`SystemTime` 带纳秒精度，直接乘 1000 会得到
/// 小数毫秒（`Math.floor(Date.now()) === Date.now()` 会变成 false）。这里按
/// 毫秒截断，和 ECMAScript 的 time value 对齐。
///
/// 取不到系统时间（时钟早于 1970）时退回 `NaN`：`NaN` 的所有比较都是 `false`，
/// 与 Invalid Date 一致，不会把「时间未知」误判成「时间符合」。
pub(crate) fn now_ms() -> f64 {
    match std::time::SystemTime::now().duration_since(std::time::SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as f64,
        Err(_) => f64::NAN,
    }
}

/// `TimeClip`：先按 `ToIntegerOrInfinity` 截断（向零），再判界；`-0` 归零。
///
/// 顺序不能反：`8.64e15 + 0.4` 截断后等于上界，是合法时刻；先判界会误判 NaN。
pub(crate) fn clip(ms: f64) -> f64 {
    if !ms.is_finite() {
        return f64::NAN;
    }
    let t = ms.trunc();
    if t.abs() > MAX_TIME_MS {
        return f64::NAN;
    }
    if t == 0.0 { 0.0 } else { t }
}

/// 日期字符串 → epoch 毫秒；不可解析返回 `NaN`。
///
/// 语法、日历校验与时区策略全部在 `js2rust_jsrt::date::parse_strict`（单一实现），
/// 这里只补本 crate 的失败值映射（`None → NaN`）与 `f64` 上的 `TimeClip`。
pub(crate) fn parse(src: &str) -> f64 {
    js2rust_jsrt::date::parse_strict(src, TZ_OFFSET_SEC).map_or(f64::NAN, |ms| clip(ms as f64))
}

#[cfg(test)]
mod tests {
    use super::{TZ_OFFSET_SEC, parse};

    /// `2024-01-01T08:00:00+08:00` 是 1704067200000。
    const ANCHOR: f64 = 1_704_067_200_000.0;

    #[test]
    fn parses_iso_forms() {
        assert_eq!(parse("2024-01-01T08:00:00+08:00"), ANCHOR);
        assert_eq!(parse("2024-01-01T00:00:00Z"), ANCHOR);
        assert_eq!(parse("2024-01-01 08:00:00"), ANCHOR);
        assert_eq!(parse("2024-01-01T08:00"), ANCHOR);
        assert_eq!(parse("  2024-01-01T08:00:00  "), ANCHOR);
        // 纯日期按 UTC（ECMAScript Date-only），带时间才按 +08:00
        assert_eq!(parse("2024-01-01"), ANCHOR);
        assert_eq!(parse("2024-01-01T00:00:00"), ANCHOR - 8.0 * 3_600_000.0);
        assert_eq!(parse("2023-12-31T16:00:00Z"), parse("2024-01-01T00:00:00"));
        assert_eq!(
            parse("2024-01-01T08:00:00.123+08:00") - parse("2024-01-01T08:00:00+08:00"),
            123.0
        );
    }

    #[test]
    fn rejects_invalid_and_non_iso() {
        for src in [
            "",
            "   ",
            "abc",
            "2024-02-30",
            "2023-02-29",
            "2024-13-01",
            "2024-00-01",
            "2024-01-00",
            // 24 点只允许分秒全零（滚动次日），25 点与 24:01 拒绝
            "2024-01-01T25:00:00",
            "2024-01-01T24:01:00",
            "2024-01-01T08:60:00",
            "2024-01-01T08:00:60",
            "2024-01-01T08",
            // 带时间的非零填充拒绝（quickjs 一致）；date-only 的 1–2 位接受
            "2024-1-1T00:00:00",
            "01/02/2024",
            "2024/01/01",
            "Jan 1 2024",
            "2001",
            "1",
            "2024-01",
            "2024-01-01T08:00:00+8:00",
            "2024-01-01T08:00:00Zx",
            "1704067200000",
        ] {
            assert!(parse(src).is_nan(), "{src}");
        }
    }

    #[test]
    fn date_only_accepts_one_or_two_digit_month_day() {
        // quickjs/V8 的非零填充 date-only 走 legacy 路径，按部署时区 +08:00 解释
        // （零填充按 UTC）：2024-01-01 UTC 午夜是 1704067200000，
        // 减 8 小时即 1704038400000。带时间则严格 2 位。
        assert_eq!(parse("2024-1-01"), 1704038400000.0);
        assert_eq!(parse("2024-01-1"), 1704038400000.0);
        assert_eq!(parse("2024-1-1"), 1704038400000.0);
        assert_eq!(parse("2024-02-9"), parse("2024-02-09") - 28_800_000.0);
        // 非法值仍拒绝
        assert!(parse("2024-13-1").is_nan());
        assert!(parse("2024-1-32").is_nan());
        assert!(parse("2024--1-1").is_nan());
        assert!(parse("2024-123-1").is_nan());
    }

    #[test]
    fn midnight_2400_rolls_to_next_day() {
        assert_eq!(parse("2024-01-01T24:00:00"), parse("2024-01-02T00:00:00"));
        assert_eq!(parse("2024-01-01T24:00:00Z"), parse("2024-01-02T00:00:00Z"));
        assert_eq!(parse("2023-12-31T24:00:00"), parse("2024-01-01T00:00:00"));
        // 带毫秒的 24:00:00.000 同样滚动（Node/quickjs 实测一致）
        assert_eq!(
            parse("2024-01-01T24:00:00.000"),
            parse("2024-01-02T00:00:00")
        );
    }

    #[test]
    fn leap_day_and_month_ends() {
        assert!(parse("2024-02-29").is_finite());
        assert!(parse("2000-02-29").is_finite());
        assert!(parse("1900-02-29").is_nan());
        assert!(parse("2024-04-30").is_finite());
        assert!(parse("2024-04-31").is_nan());
        assert!(parse("2024-12-31").is_finite());
    }

    #[test]
    fn offset_sign_is_applied() {
        // 同一墙钟，-05:00 的绝对时刻比 +08:00 晚 13 小时
        let east = parse("2024-01-01T08:00:00+08:00");
        let west = parse("2024-01-01T08:00:00-05:00");
        assert_eq!(west - east, 13.0 * 3_600_000.0);
        assert_eq!(TZ_OFFSET_SEC, 28_800);
    }
}
