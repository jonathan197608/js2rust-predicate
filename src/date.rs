//! `Date` 内置对象：只保留「时刻」的数值语义（epoch 毫秒）。
//!
//! 契约（对齐 js2rust 的 `jsrt::date`，并修正两处差异）：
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
//! 与 js2rust 的两处差异（回灌时应向本实现对齐）：
//! 不可解析取 `NaN`（非 `0`）；时区后缀真实生效（非忽略后缀按墙钟）。
//!
//! 值在求值器里用 `Val::Date(ms)` 表示，而不是裸数字：Date 是对象，真值恒真、
//! `===` 比引用、`==`/字符串化走 Date 的 ToPrimitive；只有算术/关系比较/
//! `Math.floor` 才按 time value 转数字。

/// 部署时区固定为 `+08:00`（秒）。容器时区恒为该值，不做配置化。
pub(crate) const TZ_OFFSET_SEC: i64 = 28_800;

/// ECMAScript `TimeClip` 的界：`|t| > 8.64e15` 的日期是 Invalid Date。
const MAX_TIME_MS: f64 = 8.64e15;

const MS_PER_SEC: i64 = 1_000;
const MS_PER_MIN: i64 = 60_000;
const MS_PER_HOUR: i64 = 3_600_000;
const MS_PER_DAY: i64 = 86_400_000;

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
pub(crate) fn parse(src: &str) -> f64 {
    parse_parts(src).map_or(f64::NAN, clip)
}

/// 解析主流程：`YYYY-M-D[ T]HH:MM[:SS[.mmm]][Z|±HH[:MM]]`。
///
/// 对齐 quickjs/V8 的 date-only legacy 解析：月/日接受 1–2 位（`2024-1-5` 与
/// `2024-01-05` 等价）；年固定 4 位。时间部分保持 ISO 严格（`2024-1-1T…` 带时间的
/// 非零填充 quickjs 同样拒绝）。`24:00:00`（仅分秒全零）按规范滚动到次日零点。
/// 不认 `YYYY-MM`、自然语言、负年份/两位年份、`MM/DD/YYYY`、单值年份——这些在
/// V8 里落进实现相关的 legacy 解析，语义不稳定，取 `NaN`（差分数值口径见 audit）。
fn parse_parts(src: &str) -> Option<f64> {
    let s = src.trim();
    let b = s.as_bytes();
    let year = digits(b, 0, 4)? as i64;
    if b.get(4) != Some(&b'-') {
        return None;
    }
    // 月/日各 1–2 位（date-only legacy 对齐），分隔符必须是 `-`；记录是否严格 2 位。
    // 带时间的非零填充（`2024-1-1T00:00:00`）quickjs/Node 一律拒绝，见下方校验。
    let (month, p1) = digits_len(b, 5, 2)?;
    let month = month as i64;
    if b.get(p1) != Some(&b'-') {
        return None;
    }
    let (day, mut i) = digits_len(b, p1 + 1, 2)?;
    let day = day as i64;
    let padded_date = p1 == 7 && i == 10;

    let mut hour = 0i64;
    let mut min = 0i64;
    let mut sec = 0i64;
    let mut milli = 0i64;
    let mut zone: Option<i64> = None;
    let mut has_time = false;

    if i < b.len() {
        has_time = true;
        match b[i] {
            b'T' | b't' | b' ' => i += 1,
            _ => return None,
        }
        // 带 ISO 时间时日期部分必须严格零填充（`2024-1-1T00:00:00` quickjs 为 NaN）
        if !padded_date {
            return None;
        }
        // 时间部分保持严格 2 位（`00`），与 quickjs 带 ISO 时间的行为一致
        hour = digits(b, i, 2)? as i64;
        i += 2;
        if i >= b.len() || b[i] != b':' {
            return None;
        }
        i += 1;
        min = digits(b, i, 2)? as i64;
        i += 2;
        if i < b.len() && b[i] == b':' {
            i += 1;
            sec = digits(b, i, 2)? as i64;
            i += 2;
            if i < b.len() && b[i] == b'.' {
                i += 1;
                let start = i;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                let n = i - start;
                // JS 接受任意位数的小数秒，只保留毫秒（其余截断）
                if n == 0 {
                    return None;
                }
                let mut frac = 0i64;
                for k in 0..3 {
                    frac = frac * 10 + i64::from(if k < n { b[start + k] - b'0' } else { 0 });
                }
                milli = frac;
            }
        }
        if i < b.len() {
            match b[i] {
                b'Z' | b'z' => {
                    zone = Some(0);
                    i += 1;
                }
                b'+' | b'-' => {
                    let neg = b[i] == b'-';
                    i += 1;
                    let zh = digits(b, i, 2)? as i64;
                    i += 2;
                    if i < b.len() && b[i] == b':' {
                        i += 1;
                    }
                    let zm = digits(b, i, 2)? as i64;
                    i += 2;
                    if zh > 23 || zm > 59 {
                        return None;
                    }
                    let off = zh * 3_600 + zm * 60;
                    zone = Some(if neg { -off } else { off });
                }
                _ => return None,
            }
        }
    }
    if i != b.len() {
        return None;
    }

    if !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    // `24:00:00[.000]` 是唯一的合法 24 点形态：exact 次日零点（Node/quickjs 实测
    // `24:00:00.000` 也滚动）；`24:01`、`24:00:01` 等仍拒绝
    let midnight_rollover = hour == 24 && min == 0 && sec == 0 && milli == 0;
    if !midnight_rollover && (hour > 23 || min > 59 || sec > 59) {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let total = if midnight_rollover {
        (days + 1) * MS_PER_DAY
    } else {
        days * MS_PER_DAY + hour * MS_PER_HOUR + min * MS_PER_MIN + sec * MS_PER_SEC + milli
    };
    // 无时区后缀的时区判定（对齐 quickjs 的三种路径）：
    // - 标准 ISO（零填充 date-only）按 UTC（ECMAScript Date-only 形式）；
    // - **非零填充 date-only**（`2024-1-1`）走 legacy 路径，按**部署时区** +08:00
    //   （quickjs/Node 实测 `2024-1-01` = 1704038400000 = UTC 午夜 - 8h）；
    // - 带时间按部署时区 +08:00（但日期部分必须零填充，见上）。
    let tz = zone.unwrap_or(if has_time || !padded_date {
        TZ_OFFSET_SEC
    } else {
        0
    });
    Some((total - tz * MS_PER_SEC) as f64)
}

/// 从 `b[at..]` 读 1–`max` 位十进制数，返回值与消费后的位置；无数字返回 `None`。
fn digits_len(b: &[u8], at: usize, max: usize) -> Option<(u32, usize)> {
    let mut i = at;
    let mut v = 0u32;
    let mut n = 0usize;
    while i < b.len() && n < max && b[i].is_ascii_digit() {
        v = v * 10 + u32::from(b[i] - b'0');
        i += 1;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    Some((v, i))
}

/// 从 `b[at..at+n]` 读 `n` 位十进制数；越界或含非数字返回 `None`。
fn digits(b: &[u8], at: usize, n: usize) -> Option<u32> {
    let end = at.checked_add(n)?;
    let slice = b.get(at..end)?;
    let mut v = 0u32;
    for &c in slice {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + u32::from(c - b'0');
    }
    Some(v)
}

/// 该年该月的天数（`month` 已校验在 1..=12）。
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(year) => 29,
        _ => 28,
    }
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 公历日期 → 1970-01-01 起的天数（Howard Hinnant 的 `days_from_civil`）。
///
/// 纯整数运算，不依赖标准库的日历 API，也不分配。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = (month + 9) % 12; // 3 月为 0
    let doy = (153 * mp + 2) / 5 + day - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe - 719_468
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
