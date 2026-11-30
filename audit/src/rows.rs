//! 派生行生成：从表达式里抠出被引用的字段路径，按值域构造行与 params。
//!
//! 没有真实行数据（dev 库只有 schema、没有数据），所以这里构造**派生行**：
//! 对每个字段做单变量扫描（覆盖 `!==`/`===`/边界值）、再取字段对的组合。
//! 这比抽 100 条真实行更容易命中分支差异，代价是行本身不代表业务分布。

use serde_json::{Map, Value, json};

/// 路径根。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Root {
    Item,
    Params,
}

/// 一条被引用的字段路径，如 `item.status.status_id`。
#[derive(Clone, Debug)]
pub struct FieldPath {
    pub root: Root,
    pub segs: Vec<String>,
    /// 该路径被当作数组用（后接 `.includes` / `.some` / `.length` / `[i]`）
    pub array: bool,
}

impl FieldPath {
    fn key(&self) -> String {
        format!(
            "{}:{}",
            match self.root {
                Root::Item => "item",
                Root::Params => "params",
            },
            self.segs.join(".")
        )
    }
}

/// 抠出表达式里所有 `item` / `params` 开头的字段链。
pub fn paths(expr: &str) -> Vec<FieldPath> {
    let b = expr.as_bytes();
    let mut out: Vec<FieldPath> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let (root, word_len) = if starts_with(b, i, b"item") {
            (Root::Item, 4)
        } else if starts_with(b, i, b"params") {
            (Root::Params, 6)
        } else {
            i += 1;
            continue;
        };
        // 词边界：前面不能是标识符字符
        if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b'.') {
            i += word_len;
            continue;
        }
        let mut j = i + word_len;
        let mut segs = Vec::new();
        let mut array = false;
        loop {
            if j + 1 < b.len() && b[j] == b'?' && b[j + 1] == b'.' {
                j += 1;
            }
            if j < b.len() && b[j] == b'.' {
                j += 1;
                let start = j;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
                if start == j {
                    break;
                }
                let seg = &expr[start..j];
                if matches!(seg, "includes" | "indexOf" | "some" | "length") {
                    array = true;
                    break;
                }
                segs.push(seg.to_string());
            } else if j < b.len() && b[j] == b'[' {
                // 下标访问：不再往里挖，标记成数组
                array = true;
                break;
            } else {
                break;
            }
        }
        if segs.is_empty() {
            i += word_len;
            continue;
        }
        let fp = FieldPath { root, segs, array };
        if !out.iter().any(|p| p.key() == fp.key()) {
            out.push(fp);
        }
        i = j;
    }
    out
}

fn starts_with(b: &[u8], i: usize, pat: &[u8]) -> bool {
    i + pat.len() <= b.len() && &b[i..i + pat.len()] == pat
}

/// 单个字段的候选值。
fn pool(p: &FieldPath) -> Vec<Value> {
    if p.array {
        return vec![
            Value::Null,
            json!([]),
            json!([0, 1, 2]),
            json!([2, 30]),
            json!(["A", "托收"]),
            json!("AB"),
        ];
    }
    let name = p.segs.last().map(String::as_str).unwrap_or("");
    let numeric = [
        "id", "status", "num", "no", "count", "time", "date", "amount",
    ]
    .iter()
    .any(|k| name.to_ascii_lowercase().contains(k));
    if numeric {
        vec![
            json!(0),
            json!(1),
            json!(2),
            json!(3),
            json!(30),
            json!("2"),
            json!(""),
            Value::Null,
            json!(true),
        ]
    } else {
        vec![
            json!(""),
            json!("A"),
            json!("订单"),
            json!("1"),
            json!("2026-11-01"),
            json!(0),
            Value::Null,
            json!(true),
        ]
    }
}

/// 把路径写进 JSON 树。
fn set(root: &mut Map<String, Value>, p: &FieldPath, v: Value) {
    let mut cur = root;
    let (last, init) = p.segs.split_last().unwrap();
    for seg in init {
        let next = cur
            .entry(seg.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        match next {
            Value::Object(m) => cur = m,
            other => {
                *other = Value::Object(Map::new());
                let Value::Object(m) = other else {
                    unreachable!()
                };
                cur = m;
            }
        }
    }
    cur.insert(last.clone(), v);
}

fn build(assign: &[(&FieldPath, Value)]) -> Map<String, Value> {
    let mut m = Map::new();
    for (p, v) in assign {
        set(&mut m, p, v.clone());
    }
    m
}

/// 派生行：对每个字段扫值域，再取字段对组合。上限 [`MAX_ROWS`]。
pub const MAX_ROWS: usize = 160;

pub fn rows(expr: &str) -> Vec<Value> {
    let paths: Vec<FieldPath> = paths(expr)
        .into_iter()
        .filter(|p| p.root == Root::Item)
        .collect();
    if paths.is_empty() {
        return vec![Value::Object(Map::new())];
    }

    let pools: Vec<Vec<Value>> = paths.iter().map(pool).collect();
    let mut out: Vec<Value> = Vec::new();

    // 1) 基线：每个字段取池首
    let baseline: Vec<(&FieldPath, Value)> = paths
        .iter()
        .zip(pools.iter())
        .map(|(p, vals)| (p, vals[0].clone()))
        .collect();
    out.push(Value::Object(build(&baseline)));

    // 2) 单变量扫
    for (i, _) in paths.iter().enumerate() {
        for v in &pools[i] {
            let mut a: Vec<(&FieldPath, Value)> = paths
                .iter()
                .zip(pools.iter())
                .map(|(q, vals)| (q, vals[0].clone()))
                .collect();
            a[i].1 = v.clone();
            out.push(Value::Object(build(&a)));
            if out.len() >= MAX_ROWS {
                return out;
            }
        }
    }

    // 3) 字段对组合（只取前 4 个字段、每字段前 4 个值）
    let n = paths.len().min(4);
    for a in 0..n {
        for b in (a + 1)..n {
            for va in pools[a].iter().take(4) {
                for vb in pools[b].iter().take(4) {
                    let mut asg: Vec<(&FieldPath, Value)> = paths
                        .iter()
                        .zip(pools.iter())
                        .map(|(q, vals)| (q, vals[0].clone()))
                        .collect();
                    asg[a].1 = va.clone();
                    asg[b].1 = vb.clone();
                    out.push(Value::Object(build(&asg)));
                    if out.len() >= MAX_ROWS {
                        return out;
                    }
                }
            }
        }
    }
    out
}

/// params 取值：缺省、`null`（会让生产端 `JSON.parse` 得到 null）、以及对每个
/// `params` 字段的单变量扫描。
pub fn params(expr: &str) -> Vec<Option<Value>> {
    let paths: Vec<FieldPath> = paths(expr)
        .into_iter()
        .filter(|p| p.root == Root::Params)
        .collect();
    let mut out: Vec<Option<Value>> = vec![None, Some(json!({}))];
    if paths.is_empty() {
        return out;
    }
    for p in &paths {
        for v in pool(p) {
            let mut m = Map::new();
            set(&mut m, p, v);
            out.push(Some(Value::Object(m)));
        }
        if out.len() > 12 {
            break;
        }
    }
    out
}
