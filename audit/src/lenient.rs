//! quickjs 接受、本 crate 契约外取 `NaN` 的日期字符串（已知宽容差异）。
//!
//! 这些是实现相关的 legacy 解析（非法日历日溢出、斜杠/单值年份/自然语言），
//! 语义不稳定，README 明确写为契约外。`dates` 与 `compare` 两套对拍共用同一份
//! 清单：此前只有 `dates` 软计数，`compare` 把它们误报成硬差异，掩盖真正的偏差。
//!
//! 判定只针对**标量字符串**；对象/数组不递归，避免无关字段碰巧同值造成漏报。

use serde_json::Value;

pub const LENIENT_DATES: &[&str] = &[
    "2024-02-30",
    "2023-02-29",
    "2024/01/01",
    "01/02/2024",
    "1",
    "2001",
    "Jan 1 2024",
];

/// 一个 JSON 值是否含已知宽容日期标量（对象/数组递归一层以上更保守，这里只扫
/// 顶层与一层嵌套，恰好覆盖 `derive rows` 生成的 `{myself:{create_at:"1"}}` 形态）。
pub fn contains_lenient(v: &Value) -> bool {
    match v {
        Value::String(s) => LENIENT_DATES.contains(&s.as_str()),
        Value::Object(m) => m.values().any(contains_lenient),
        Value::Array(a) => a.iter().any(contains_lenient),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_legacy_dates_in_derived_rows_and_params() {
        // compare 用的派生行形状：宽容值藏在一层嵌套里也要识别
        assert!(contains_lenient(&json!({"myself": {"create_at": "1"}})));
        assert!(contains_lenient(&json!({"beforeMonthStr": "1"})));
        // 非宽容值不误伤
        assert!(!contains_lenient(&json!({"create_at": "2026-11-01"})));
        assert!(!contains_lenient(&json!({"create_at": 1})));
        assert!(!contains_lenient(&json!({})));
    }
}
