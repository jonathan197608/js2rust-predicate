//! The `Date` built-in: numeric instant semantics only (epoch milliseconds).
//!
//! Since 0.1.17 the string-parsing grammar and calendar arithmetic are **consolidated into
//! [`js2rust_jsrt::date`](https://docs.rs/js2rust-jsrt)** (`parse_strict`; with
//! `default-features = false` it is pure integer arithmetic with no transitive
//! dependencies). This module keeps only deployment policy and `Val` bridging:
//!
//! - [`TZ_OFFSET_SEC`]: the deployment time zone, fixed to `+08:00` (in seconds); the
//!   container time zone is always that value and is not configurable.
//! - [`now_ms`]: reads the real clock (it stays here because of the "no I/O" red line of
//!   `js2rust-jsrt`).
//! - [`clip`]: `TimeClip` on `f64` (`Val::Date` holds `f64` milliseconds).
//!
//! The contract (matching the strict variant of `jsrt::date`, carried by `parse_strict`):
//!
//! - representation: `Val::Num(f64)` in milliseconds — no object, no calendar fields, no
//!   formatting;
//! - construction: `new Date()` / `new Date(str)` / `new Date(num)`;
//! - parsing: `YYYY-M-D[ T]HH:MM[:SS[.mmm]][Z|±HH[:MM]]` (month and day take 1–2 digits; the
//!   date-only legacy form matches quickjs); a date-time without a zone suffix uses
//!   [`TZ_OFFSET_SEC`], while a **date-only string is UTC** (the ECMAScript Date-only form;
//!   this is not a typo — it matches `new Date('2024-01-01')` in V8/quickjs);
//!   `24:00:00.000` rolls to the next midnight;
//! - unparsable input (including the empty string and invalid calendar dates such as
//!   `02-30`) → `NaN`, after which every comparison is `false`;
//! - `Date.now()` reads the real clock and returns a **number** (not a Date object);
//!   `.getTime()` holds only for real Date values, so `Date.now().getTime()` — a TypeError
//!   in JS — is an error at evaluation time here as well.
//!
//! Values are represented as `Val::Date(ms)` instead of a bare number: a Date is an object,
//! always truthy, `===` compares references and `==`/stringification go through the Date
//! `ToPrimitive`; only arithmetic, relational comparison and `Math.floor` convert it to a
//! number through the time value.

/// The deployment time zone, fixed to `+08:00` (in seconds); the container time zone is
/// always this value and is not configurable.
pub(crate) const TZ_OFFSET_SEC: i64 = 28_800;

/// The ECMAScript `TimeClip` bound: a time with `|t| > 8.64e15` is an Invalid Date.
const MAX_TIME_MS: f64 = 8.64e15;

/// The current time in epoch milliseconds, as an integer.
///
/// JS `Date.now()` returns integer milliseconds; `SystemTime` has nanosecond precision, so
/// multiplying by 1000 directly would give fractional milliseconds (making
/// `Math.floor(Date.now()) === Date.now()` false). The value is truncated to milliseconds
/// here, matching the ECMAScript time value.
///
/// If the system clock is unavailable (a clock earlier than 1970) this falls back to `NaN`:
/// every comparison with `NaN` is `false`, matching an Invalid Date, so "time unknown" is
/// never mistaken for "time matches".
pub(crate) fn now_ms() -> f64 {
    match std::time::SystemTime::now().duration_since(std::time::SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as f64,
        Err(_) => f64::NAN,
    }
}

/// `TimeClip`: truncate via `ToIntegerOrInfinity` (toward zero) first, then check the bound;
/// `-0` becomes `+0`.
///
/// The order matters: `8.64e15 + 0.4` truncates to the upper bound and is a valid instant,
/// whereas checking the bound first would wrongly produce NaN.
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

/// A date string to epoch milliseconds; unparsable input yields `NaN`.
///
/// Grammar, calendar validation and time-zone policy all live in
/// `js2rust_jsrt::date::parse_strict` (the single implementation); this wrapper only adds
/// this crate's failure mapping (`None → NaN`) and `TimeClip` on `f64`.
pub(crate) fn parse(src: &str) -> f64 {
    js2rust_jsrt::date::parse_strict(src, TZ_OFFSET_SEC).map_or(f64::NAN, |ms| clip(ms as f64))
}

#[cfg(test)]
mod tests {
    use super::{TZ_OFFSET_SEC, parse};

    /// `2024-01-01T08:00:00+08:00` is 1704067200000.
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
