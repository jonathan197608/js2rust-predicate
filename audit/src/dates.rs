//! Date 差分：11 个站点形态 + 边界，与 rquickjs（生产同款 0.6.2）逐行对拍。
//!
//! 必须在 `TZ=Asia/Shanghai` 下运行：原生侧把「无时区后缀」按 `+08:00` 解释，
//! 而 quickjs 取进程本地时区。跑法：
//!
//! ```text
//! TZ=Asia/Shanghai cargo run -p audit --release -- dates
//! ```

use serde_json::json;

use js2rust_predicate::compile;

use crate::adapt::Json;
use crate::legacy::{Legacy, Outcome};

/// quickjs 的 ISO 解析会接受非法日历日并向后溢出（`2024-02-30` → 3 月 1 日），
/// 原生侧按 `NaN` 处理（fail-closed，比较恒 false）。这类行单独计数，不算硬差异。
/// quickjs 接受而本 crate 契约外取 NaN 的字符串（单列软计数，不算硬差异）：
/// - 非法日历日：quickjs 向后溢出滚动（`2024-02-30` → 3 月 1 日）；
/// - 斜杠/单值年份/自然语言：实现相关 legacy 解析（`2024/01/01`、`1`、`Jan 1 2024`），
///   语义不稳定，契约明确取 NaN（见 README「日期与算术」）。
const LENIENT_DATES: &[&str] = &[
    "2024-02-30",
    "2023-02-29",
    "2024/01/01",
    "01/02/2024",
    "1",
    "2001",
    "Jan 1 2024",
];

const EXPRS: &[&str] = &[
    // 站点形态：绝对阈值
    "new Date(item.t) >= new Date('2024-01-01')",
    "new Date(item.t) < new Date(params.end)",
    "new Date('2024-01-01') <= new Date(item.t)",
    // 站点形态：相对窗口（30 天）
    "(new Date() - new Date(item.t)) / 1000 <= 30 * 24 * 60 * 60",
    "Math.floor((new Date() - new Date(item.t)) / 86400000) <= 30",
    "Math.floor((new Date(item.t) - new Date(params.begin)) / 1000) > 0",
    // 取数
    "new Date(item.t).getTime() > 0",
    "Date.now() > 1700000000000",
    "new Date(item.t) >= Date.now()",
    // 时区后缀与小数秒
    "new Date(item.t).getTime() === new Date('2024-01-01T00:00:00Z').getTime()",
    "new Date(item.t) > new Date('2024-01-01T00:00:00.123Z')",
    // 非法/缺失
    "new Date(item.t) > 0",
    "new Date(item.t) <= 0",
    "new Date(item.t) - new Date(item.u) === 0",
    // 与其它条件组合
    "item.code !== '' && new Date(item.t) >= new Date(params.begin)",
    "new Date(item.t) >= new Date(params.begin) && new Date(item.t) <= new Date(params.end)",
    // 第十一轮审计补强：Date 是对象（ToPrimitive 走字符串 hint），不能降成毫秒数
    "new Date(item.t) == 0",
    "new Date(item.t) == null",
    "!!new Date(item.t)",
    "new Date(item.t).getTime() === new Date(item.t).getTime()",
    "const d = new Date(item.t); d === 0",
    "const d = new Date(item.t); d.getTime() >= 1700000000000",
    "new Date(item.t) - new Date(item.t) === 0",
    // 第十二轮：全局数值常量与引用参数 ToPrimitive
    "item.n !== NaN",
    "item.n === NaN",
    "1 / 0 === Infinity",
    "0 - 1 / 0 === -Infinity",
    "Infinity > 1700000000000",
    "new Date(item.s).getTime() > 0",
    // TimeClip：小数毫秒向零取整、-0 归一、越界为 NaN
    "new Date(1.5).getTime() === 1",
    "new Date(-0.5) < 0",
    "new Date(8640000000000001) > 0",
    "Math.floor(new Date(item.t).getTime() / 1000) > 1",
];

fn is_lenient(row: &serde_json::Value) -> bool {
    row.get("t")
        .and_then(|t| t.as_str())
        .is_some_and(|t| LENIENT_DATES.contains(&t))
}

fn rows() -> Vec<serde_json::Value> {
    vec![
        json!({}),
        json!({ "t": null }),
        json!({ "t": "" }),
        json!({ "t": "abc" }),
        json!({ "t": "2024-01-01" }),
        json!({ "t": "2024-01-01T00:00:00" }),
        json!({ "t": "2024-01-01 00:00:00" }),
        json!({ "t": "2024-01-01T00:00" }),
        json!({ "t": "2024-01-01T00:00:00Z" }),
        json!({ "t": "2024-01-01T08:00:00+08:00" }),
        json!({ "t": "2024-01-01T00:00:00-05:00" }),
        json!({ "t": "2024-01-01T00:00:00.1234Z" }),
        json!({ "t": "2024-02-29" }),
        json!({ "t": "2024-02-30" }),
        json!({ "t": "2023-02-29" }),
        json!({ "t": "2023-12-31T16:00:00Z" }),
        json!({ "t": "2024-01-01", "code": "" }),
        json!({ "t": 0 }),
        json!({ "t": 1704067200000u64 }),
        json!({ "t": 1.5 }),
        json!({ "t": -0.5 }),
        json!({ "t": 8640000000000001u64 }),
        json!({ "t": true }),
        json!({ "t": "2024-01-01", "u": "2024-01-01" }),
        json!({ "t": "2024-01-01", "u": "2024-01-02" }),
        json!({ "t": "2024-01-01", "code": "c1" }),
        // 第十二轮：date-only 非零填充 / T24 滚动 / legacy 宽容清单形态
        json!({ "t": "2024-1-01" }),
        json!({ "t": "2024-01-1" }),
        json!({ "t": "2024-1-1" }),
        json!({ "t": "2024-1-1T00:00:00" }),
        json!({ "t": "2024-01-01T24:00:00" }),
        json!({ "t": "2024-01-01T24:01:00" }),
        json!({ "t": "2024/01/01" }),
        json!({ "t": "01/02/2024" }),
        json!({ "t": "Jan 1 2024" }),
        json!({ "t": 1.5 }),
        json!({ "n": 1, "s": "2024-01-01" }),
        json!({ "n": null, "s": "" }),
        json!({ "n": 0, "s": "abc" }),
    ]
}

pub fn run() -> i32 {
    let rows = rows();
    let legacy = Legacy::new();
    let mut cases = 0usize;
    let mut hard = 0usize;
    let mut soft = 0usize;
    let mut refused = 0usize;

    // 参数侧固定两组：有无 params 都要覆盖
    let param_sets: [Option<&str>; 2] =
        [None, Some(r#"{"begin":"2024-01-01","end":"2024-12-31"}"#)];

    for js in EXPRS {
        let prog = match compile(js) {
            Ok(p) => p,
            Err(e) => {
                println!("编译失败：{js}\n  {e}");
                hard += 1;
                continue;
            }
        };
        for params in param_sets {
            let parsed: Option<serde_json::Value> =
                params.and_then(|s| serde_json::from_str(s).ok());
            let old = legacy.run(js, params, &rows);
            for (i, row) in rows.iter().enumerate() {
                cases += 1;
                let mine = prog.eval(Json(row), parsed.as_ref().map(Json));
                match (&old[i], &mine) {
                    (Outcome::Bool(a), Ok(b)) if a == b => {}
                    // 两侧同时报错：契约分层不同（JS 抛 TypeError / 原生显式拒绝），单独计数
                    (Outcome::Error, Err(_)) => refused += 1,
                    _ if is_lenient(row) => soft += 1,
                    _ => {
                        hard += 1;
                        println!(
                            "差异：{js}\n  params={params:?} 行 {i}: rquickjs={:?} 原生={:?}\n  数据 {row}",
                            old[i],
                            mine.map_err(|e| e.to_string())
                        );
                    }
                }
            }
        }
    }

    println!(
        "Date 差分：{} 条表达式 × {} 行 × 2 组 params = {cases} 组，硬差异 {hard}（两侧同时报错 {refused}，已知宽容差异 {soft}）",
        EXPRS.len(),
        rows.len()
    );
    if soft > 0 {
        println!("已知宽容差异：quickjs 接受非法日历日（{LENIENT_DATES:?}），原生侧取 NaN。");
    }
    if hard > 0 {
        println!("提示：本组差分要求 TZ=Asia/Shanghai（无后缀时间按 +08:00 解释）。");
    }
    i32::from(hard > 0)
}

#[cfg(test)]
mod probe {
    use super::Legacy;

    /// 记录 quickjs 对几种 ISO 形态的解析结果，作为原生侧规则的手工依据。
    /// 只在需要复核解析规则时跑：`cargo test -p audit -- --nocapture quickjs_date_forms`。
    #[test]
    fn quickjs_date_forms() {
        let l = Legacy::new();
        for src in [
            "new Date('2024-01-01').getTime()",
            "new Date('2024-01-01T00:00:00').getTime()",
            "new Date('2024-01-01T00:00:00Z').getTime()",
            "new Date('2024-01-01T00:00:00.1234Z').getTime()",
            "new Date('2024-01-01 00:00:00').getTime()",
            "new Date('2024-02-30').getTime()",
        ] {
            println!("{src} => {:?}", l.probe_num(src));
        }
    }
}
