//! 适配示例：把"两种数据来源"收敛成同一个 `Data` 类型。
//!
//! 这是 znpt_graphql 落地时可以直接照搬的形态：
//!
//! - 行数据来自 `async_graphql::Value`（这里用 [`GqlValue`] 模拟）；
//! - `params` 来自 `serde_json::Value`（客户端传的 `$params: String`）。
//!
//! `Data<'a>` 带生命周期，两个独立类型没法同时满足同一个 `'a`，所以必须写成
//! **一个枚举 + 协变 impl**：`impl<'a, 'x: 'a> Data<'a> for AnyVal<'x>`。
//!
//! 跑法：`cargo run --example serde_json_adapter`

use std::collections::BTreeMap;

use js2rust_predicate::{Data, Kind, compile};

/// 模拟 `async_graphql::Value` 的形状。
#[derive(Clone, Debug)]
#[allow(dead_code)]
enum GqlValue {
    Null,
    Number(f64),
    String(String),
    Boolean(bool),
    List(Vec<GqlValue>),
    Object(BTreeMap<String, GqlValue>),
}

/// 统一游标：行来自 GraphQL 侧，参数来自 JSON 侧。
#[derive(Clone, Copy)]
enum AnyVal<'a> {
    Gql(&'a GqlValue),
    Json(&'a serde_json::Value),
}

// 关键：`'x: 'a`，让"数据活得比 Program 久"这个事实写进签名里
impl<'a, 'x: 'a> Data<'a> for AnyVal<'x> {
    fn kind(&self) -> Kind {
        match self {
            AnyVal::Gql(v) => match v {
                GqlValue::Null => Kind::Null,
                GqlValue::Number(_) => Kind::Number,
                GqlValue::String(_) => Kind::String,
                GqlValue::Boolean(_) => Kind::Bool,
                GqlValue::List(_) => Kind::Array,
                GqlValue::Object(_) => Kind::Object,
            },
            AnyVal::Json(v) => match v {
                serde_json::Value::Null => Kind::Null,
                serde_json::Value::Number(_) => Kind::Number,
                serde_json::Value::String(_) => Kind::String,
                serde_json::Value::Bool(_) => Kind::Bool,
                serde_json::Value::Array(_) => Kind::Array,
                serde_json::Value::Object(_) => Kind::Object,
            },
        }
    }

    fn get(&self, key: &str) -> Option<Self> {
        match self {
            AnyVal::Gql(GqlValue::Object(m)) => m.get(key).map(AnyVal::Gql),
            AnyVal::Json(serde_json::Value::Object(m)) => m.get(key).map(AnyVal::Json),
            _ => None,
        }
    }

    fn at(&self, index: usize) -> Option<Self> {
        match self {
            AnyVal::Gql(GqlValue::List(items)) => items.get(index).map(AnyVal::Gql),
            AnyVal::Json(serde_json::Value::Array(items)) => items.get(index).map(AnyVal::Json),
            _ => None,
        }
    }

    fn len(&self) -> usize {
        match self {
            AnyVal::Gql(GqlValue::List(items)) => items.len(),
            AnyVal::Gql(GqlValue::String(s)) => s.chars().map(char::len_utf16).sum(),
            AnyVal::Json(serde_json::Value::Array(items)) => items.len(),
            AnyVal::Json(serde_json::Value::String(s)) => s.chars().map(char::len_utf16).sum(),
            _ => 0,
        }
    }

    fn as_str(&self) -> Option<&'a str> {
        match self {
            AnyVal::Gql(GqlValue::String(s)) => Some(s.as_str()),
            AnyVal::Json(serde_json::Value::String(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            AnyVal::Gql(GqlValue::Number(n)) => Some(*n),
            AnyVal::Json(serde_json::Value::Number(n)) => n.as_f64(),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            AnyVal::Gql(GqlValue::Boolean(b)) => Some(*b),
            AnyVal::Json(serde_json::Value::Bool(b)) => Some(*b),
            _ => None,
        }
    }
}

fn gql_obj(pairs: &[(&str, GqlValue)]) -> GqlValue {
    let mut m = BTreeMap::new();
    for (k, v) in pairs {
        m.insert((*k).to_string(), v.clone());
    }
    GqlValue::Object(m)
}

fn main() {
    // 行（GraphQL 侧）：status.status_id = 30，code = "营业停复机"
    let status = gql_obj(&[("status_id", GqlValue::Number(30.0))]);
    let row = gql_obj(&[
        ("status", status),
        ("code", GqlValue::String("营业停复机".into())),
    ]);

    // 参数（JSON 侧）：客户端传的 $params 字符串解析出来的值
    let params: serde_json::Value =
        serde_json::from_str(r#"{"codes":["营业停复机","托收签约"]}"#).unwrap();

    // 表达式同时引用两侧：数字字面量数组 + params 里的数组
    let expr = "item.status.status_id !== 0 && params.codes.includes(item.code)";
    let p = compile(expr).expect("compile");

    let hit = p
        .eval(AnyVal::Gql(&row), Some(AnyVal::Json(&params)))
        .expect("eval");
    println!("表达式: {expr}");
    println!("命中:   {hit}");

    // 换一个不匹配的行，确认是否定分支也走通
    let status2 = gql_obj(&[("status_id", GqlValue::Number(0.0))]);
    let row2 = gql_obj(&[
        ("status", status2),
        ("code", GqlValue::String("托收签约".into())),
    ]);
    let miss = p
        .eval(AnyVal::Gql(&row2), Some(AnyVal::Json(&params)))
        .expect("eval");
    println!("未命中: {miss}");
}
