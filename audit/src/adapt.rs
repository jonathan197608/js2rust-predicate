//! `serde_json` 适配器：审计里行数据与 params 都来自同一棵 JSON 树。

use js2rust_predicate::{Data, Kind};

#[derive(Clone, Copy)]
pub struct Json<'a>(pub &'a serde_json::Value);

impl<'a, 'x: 'a> Data<'a> for Json<'x> {
    fn kind(&self) -> Kind {
        match self.0 {
            serde_json::Value::Null => Kind::Null,
            serde_json::Value::Bool(_) => Kind::Bool,
            serde_json::Value::Number(_) => Kind::Number,
            serde_json::Value::String(_) => Kind::String,
            serde_json::Value::Array(_) => Kind::Array,
            serde_json::Value::Object(_) => Kind::Object,
        }
    }

    fn get(&self, key: &str) -> Option<Self> {
        self.0.as_object()?.get(key).map(Json)
    }

    fn at(&self, index: usize) -> Option<Self> {
        self.0.as_array()?.get(index).map(Json)
    }

    fn len(&self) -> usize {
        match self.0 {
            serde_json::Value::Array(items) => items.len(),
            serde_json::Value::String(s) => s.chars().map(char::len_utf16).sum(),
            _ => 0,
        }
    }

    fn as_str(&self) -> Option<&'a str> {
        self.0.as_str()
    }

    fn as_f64(&self) -> Option<f64> {
        self.0.as_f64()
    }

    fn as_bool(&self) -> Option<bool> {
        self.0.as_bool()
    }
}
