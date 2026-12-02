//! 旧实现复刻：rquickjs 0.6.2（生产 pin 的版本）+ `pgorm/src/models/directive.rs` 的
//! 拼接方式，逐行 `ctx.eval::<bool>`。
//!
//! 与生产三处必须一致：
//!
//! 1. 每条指令一个 `Context::full`，先 `var item; const params=JSON.parse("…")`；
//! 2. 逐行 `item=JSON.parse("…"); { <js> }`，JSON 与 js 都走 `escape_default`；
//! 3. 结果是 **`bool` 严格转换**——非布尔完成值会抛转换错误（不是 truthiness）。

pub struct Legacy {
    rt: rquickjs::Runtime,
}

/// 单行结果。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Bool(bool),
    Error,
}

impl Legacy {
    /// 探针：直接取一段表达式的数值结果（审计用，生产的 `eval::<bool>` 不受影响）。
    #[cfg(test)]
    pub fn probe_num(&self, code: &str) -> Result<f64, String> {
        let Ok(ctx) = rquickjs::Context::full(&self.rt) else {
            return Err("context".into());
        };
        let mut out = Err("empty".to_string());
        ctx.with(|ctx| match ctx.eval::<f64, _>(code.as_bytes()) {
            Ok(n) => out = Ok(n),
            Err(e) => out = Err(format!("{e}")),
        });
        out
    }

    pub fn new() -> Self {
        let rt = rquickjs::Runtime::new().expect("runtime");
        Self { rt }
    }

    /// 按生产的拼接方式跑一批行。
    pub fn run(&self, js: &str, params: Option<&str>, rows: &[serde_json::Value]) -> Vec<Outcome> {
        let params = params.unwrap_or("{}");
        let Ok(run_ctx) = rquickjs::Context::full(&self.rt) else {
            return vec![Outcome::Error; rows.len()];
        };
        let preamble = format!(
            r#"var item;
const params=JSON.parse("{}");
"#,
            params.escape_default()
        );
        let mut preamble_failed = false;
        run_ctx.with(|ctx| {
            if ctx.eval::<(), _>(preamble.as_bytes()).is_err() {
                preamble_failed = true;
            }
        });
        if preamble_failed {
            return vec![Outcome::Error; rows.len()];
        }

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let xx = serde_json::to_string(row).unwrap_or_else(|_| "{}".into());
            let code = format!(
                r#"item=JSON.parse("{}");
{{ {} }}
"#,
                xx.escape_default(),
                js
            );
            let mut res = Outcome::Error;
            run_ctx.with(|ctx| match ctx.eval::<bool, _>(code.as_bytes()) {
                Ok(b) => res = Outcome::Bool(b),
                Err(_) => res = Outcome::Error,
            });
            out.push(res);
        }
        out
    }
}
