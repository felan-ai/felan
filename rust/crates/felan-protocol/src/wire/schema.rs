use super::*;
use fancy_regex::Regex;
use indexmap::IndexMap;
use serde::Deserialize;
use std::sync::{Arc, LazyLock};

#[derive(Default, Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Schema {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "enum")]
    choices: Option<Vec<Value>>,
    #[serde(rename = "const")]
    #[serde(deserialize_with = "present_literal")]
    literal: Option<Value>,
    any_of: Option<Vec<Arc<Schema>>>,
    properties: IndexMap<String, Arc<Schema>>,
    required: Vec<String>,
    pattern_properties: IndexMap<Pattern, Arc<Schema>>,
    additional_properties: Option<Extra>,
    items: Option<Arc<Schema>>,
    not: Option<Arc<Schema>>,
    min_length: Option<usize>,
    max_length: Option<usize>,
    pattern: Option<Pattern>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    min_items: Option<usize>,
    max_items: Option<usize>,
    unique_items: bool,
    #[serde(rename = "x-maxBytes")]
    max_bytes: Option<usize>,
    #[serde(rename = "x-maxEncodedBytes")]
    max_encoded_bytes: Option<usize>,
    #[serde(rename = "x-jsonValue")]
    json_value: bool,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Extra {
    Flag(bool),
    Schema(Arc<Schema>),
}

pub fn assert_json(value: &Value, max_bytes: Option<f64>) -> Result<()> {
    fn visit(v: &Value, depth: usize) -> Result<()> {
        if depth > limits::DEPTH {
            return Err(invalid("JSON nesting limit exceeded"));
        }
        if let Some(obj) = v.as_object() {
            crate::json_writer::visit_fields(obj, |k, v| {
                if k == "__proto__" {
                    return Err(invalid("Unsafe JSON property"));
                }
                visit(v, depth + 1)
            })?;
        }
        if let Some(a) = v.as_array() {
            for v in a {
                visit(v, depth + 1)?;
            }
        }
        Ok(())
    }
    visit(value, 0)?;
    if max_bytes.is_some_and(|max| to_string(value).len() as f64 > max) {
        return Err(invalid("Encoded data limit exceeded"));
    }
    Ok(())
}

fn present_literal<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "String")]
struct Pattern {
    source: String,
    regex: Regex,
}
impl std::hash::Hash for Pattern {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.source.hash(h)
    }
}
impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}
impl Eq for Pattern {}
impl TryFrom<String> for Pattern {
    type Error = String;
    fn try_from(source: String) -> std::result::Result<Self, String> {
        let mut converted = String::new();
        let mut class = false;
        let mut chars = source.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('d') => converted.push_str(if class { "0-9" } else { "[0-9]" }),
                    Some('s') => {
                        if !class {
                            converted.push('[')
                        }
                        converted.push_str(r"\x09-\x0d\x20\x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}");
                        if !class {
                            converted.push(']')
                        }
                    }
                    other => {
                        converted.push(c);
                        converted.extend(other)
                    }
                },
                '[' => {
                    class = true;
                    converted.push(c)
                }
                ']' => {
                    class = false;
                    converted.push(c)
                }
                '.' if !class => converted.push_str(r"[^\n\r\x{2028}\x{2029}]"),
                _ => converted.push(c),
            }
        }
        let regex = Regex::new(&converted).map_err(|e| e.to_string())?;
        Ok(Self { source, regex })
    }
}
impl From<&str> for Pattern {
    fn from(s: &str) -> Self {
        Self::try_from(s.to_owned()).expect("valid built-in protocol pattern")
    }
}
impl Pattern {
    fn matches(&self, s: &str) -> bool {
        self.regex.is_match(s).unwrap_or(false)
    }
}
impl Schema {
    fn child(&self, key: &str) -> Option<&Schema> {
        self.pattern_properties
            .iter()
            .find(|(p, _)| p.matches(key))
            .map(|(_, s)| s.as_ref())
            .or_else(|| self.properties.get(key).map(Arc::as_ref))
    }
    fn check_property(&self, key: &str, v: &Value) -> bool {
        let declared = self.properties.get(key);
        if declared.is_some_and(|s| !s.check(v)) {
            return false;
        }
        let mut matched = declared.is_some();
        for (pattern, schema) in &self.pattern_properties {
            if pattern.matches(key) {
                matched = true;
                if !schema.check(v) {
                    return false;
                }
            }
        }
        matched
            || match &self.additional_properties {
                Some(Extra::Flag(b)) => *b,
                Some(Extra::Schema(s)) => s.check(v),
                None => true,
            }
    }
    fn check(&self, v: &Value) -> bool {
        if self
            .literal
            .as_ref()
            .is_some_and(|val| val != v && !(val.is_number() && n(val) == n(v)))
            || self.choices.as_ref().is_some_and(|c| !c.contains(v))
            || self.not.as_ref().is_some_and(|s| s.check(v))
            || self
                .any_of
                .as_ref()
                .is_some_and(|a| !a.iter().any(|s| s.check(v)))
        {
            return false;
        }
        match self.kind.as_str() {
            "string" => v.as_str().is_some_and(|t| {
                let len = t.chars().count();
                self.min_length.is_none_or(|m| len >= m)
                    && self.max_length.is_none_or(|m| len <= m)
                    && self.pattern.as_ref().is_none_or(|p| p.matches(t))
            }),
            "integer" | "number" => v.as_f64().is_some_and(|x| {
                (self.kind != "integer" || x.fract() == 0.)
                    && self.minimum.is_none_or(|m| x >= m)
                    && self.maximum.is_none_or(|m| x <= m)
            }),
            "array" => v.as_array().is_some_and(|a| {
                self.min_items.is_none_or(|m| a.len() >= m)
                    && self.max_items.is_none_or(|m| a.len() <= m)
                    && self
                        .items
                        .as_ref()
                        .is_none_or(|s| a.iter().all(|v| s.check(v)))
                    && (!self.unique_items || unique_items::check(a))
            }),
            "object" => v.as_object().is_some_and(|o| {
                self.required.iter().all(|k| o.contains_key(k))
                    && o.iter().all(|(k, v)| self.check_property(k, v))
            }),
            "boolean" => v.is_boolean(),
            "null" => v.is_null(),
            "" => true,
            _ => false,
        }
    }
    fn normalize(&self, v: &Value) -> Result<Value> {
        if self.max_bytes.is_some_and(|m| s(v).len() > m) {
            return Err(invalid("UTF-8 field limit exceeded"));
        }
        if self
            .max_encoded_bytes
            .is_some_and(|m| to_string(v).len() > m)
        {
            return Err(invalid("Encoded field limit exceeded"));
        }
        if self.json_value {
            return Ok(clone_json(v));
        }
        if let Some(a) = &self.any_of {
            return a
                .iter()
                .find(|s| s.check(v))
                .ok_or_else(schema_error)?
                .normalize(v);
        }
        if let (Some(a), Some(s)) = (v.as_array(), &self.items) {
            return Ok(Value::Array(
                a.iter().map(|v| s.normalize(v)).collect::<Result<_>>()?,
            ));
        }
        if self.kind == "object"
            && let Some(obj) = v.as_object()
        {
            let mut out = serde_json::Map::new();
            crate::json_writer::visit_fields(obj, |k, v| {
                let child = if let Some(s) = self.child(k) {
                    s.normalize(v)?
                } else {
                    match &self.additional_properties {
                        Some(Extra::Flag(true)) => clone_json(v),
                        Some(Extra::Schema(s)) => s.normalize(v)?,
                        _ => return Ok(()),
                    }
                };
                out.insert(k.clone(), child);
                Ok(())
            })?;
            return Ok(Value::Object(out));
        }
        if self.kind == "integer" && (0.0..=9_007_199_254_740_991.).contains(&n(v)) {
            return Ok(json!(n(v) as u64));
        }
        Ok(v.clone())
    }
}
fn clone_json(value: &Value) -> Value {
    let mut v = value.clone();
    fn positive_zero(v: &mut Value) {
        match v {
            Value::Number(n) if n.as_f64() == Some(0.) => *v = json!(0),
            Value::Array(a) => a.iter_mut().for_each(positive_zero),
            Value::Object(o) => o.values_mut().for_each(positive_zero),
            _ => {}
        }
    }
    positive_zero(&mut v);
    felan_json::order_keys(&mut v);
    v
}
fn schema_error() -> ProtocolValidationError {
    invalid("Schema validation failed")
}
pub fn parse_schema(schema: &Schema, v: &Value) -> Result<Value> {
    assert_json(v, None)?;
    if !schema.check(v) {
        return Err(schema_error());
    }
    schema.normalize(v)
}
pub fn parse_named(name: &str, v: &Value) -> Result<Value> {
    parse_schema(schema_by_name(name).ok_or_else(schema_error)?, v)
}
pub fn text(bytes: &Value, min: Option<&Value>) -> Value {
    json!({"type":"string","minLength":min.cloned().unwrap_or(json!(0)),"maxLength":bytes,"x-maxBytes":bytes})
}
pub fn unbounded_text(min: Option<&Value>) -> Value {
    json!({"type":"string","minLength":min.cloned().unwrap_or(json!(0))})
}
pub fn enum_of(v: &Value) -> Result<Value> {
    if let Some(text) = v.as_str() {
        return Ok(json!({"enum":text.chars().map(|c|c.to_string()).collect::<Vec<_>>()}));
    }
    let values = v
        .as_array()
        .ok_or_else(|| type_error("values is not iterable"))?;
    Ok(json!({"enum":values}))
}
mod definitions;
mod unique_items;
pub use definitions::schema_by_name;
