use crate::Result;
use futures::future::BoxFuture;
use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
pub type Config = Map<String, Value>;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Boolean,
    Number,
    String,
    Json,
}
#[derive(Clone, Default)]
pub enum CliName {
    #[default]
    Derived,
    Named(String),
    Disabled,
}
pub type Validate = Arc<dyn Fn(&Value) -> Option<String> + Send + Sync>;
#[derive(Clone)]
pub struct ConfigField {
    pub kind: FieldType,
    pub default: Option<Value>,
    pub optional: bool,
    pub description: String,
    pub label: Option<String>,
    pub values: Option<Vec<String>>,
    pub cli_name: CliName,
    pub sensitive: bool,
    pub deprecated: Option<String>,
    pub validate: Option<Validate>,
}
impl ConfigField {
    pub fn new(kind: FieldType, default: Value, description: impl Into<String>) -> Self {
        Self {
            kind,
            default: Some(default),
            optional: false,
            description: description.into(),
            label: None,
            values: None,
            cli_name: CliName::Derived,
            sensitive: false,
            deprecated: None,
            validate: None,
        }
    }
}
#[derive(Clone)]
pub struct ConfigDefinition {
    pub id: String,
    pub title: String,
    pub fields: IndexMap<String, ConfigField>,
}
#[derive(Clone, Debug)]
pub struct ConfigOverride {
    pub extension_id: String,
    pub values: Config,
    pub source: String,
}
fn depth(v: &Value, path: &str, n: usize) -> Result<()> {
    if n > 100 {
        return Err(format!("{path} exceeds the maximum nesting depth of 100"));
    }
    match v {
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                depth(x, &format!("{path}[{i}]"), n + 1)?;
            }
        }
        Value::Object(a) => {
            for (k, x) in a {
                depth(x, &format!("{path}.{k}"), n + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
impl ConfigField {
    fn check(&self, v: Option<&Value>, src: &str) -> Result<()> {
        let kind = match self.kind {
            FieldType::Boolean => "boolean",
            FieldType::Number => "number",
            FieldType::String => "string",
            FieldType::Json => "json",
        };
        let ok = match self.kind {
            FieldType::Boolean => v.is_some_and(Value::is_boolean),
            FieldType::Number => v.is_some_and(Value::is_number),
            FieldType::String => v.is_some_and(Value::is_string),
            FieldType::Json => {
                let v =
                    v.ok_or_else(|| format!("{src} must be valid JSON: $ contains undefined"))?;
                depth(v, "$", 0).map_err(|s| format!("{src} must be valid JSON: {s}"))?;
                true
            }
        };
        if !ok {
            return Err(format!("{src} must be a {kind}"));
        }
        let v = v.unwrap();
        if let Some(values) = &self.values
            && !values.iter().any(|a| v == a)
        {
            return Err(format!("{src} must be one of: {}", values.join(", ")));
        }
        if let Some(s) = self.validate.as_ref().and_then(|f| f(v))
            && !s.is_empty()
        {
            return Err(format!("{src} {s}"));
        }
        Ok(())
    }
}
impl ConfigDefinition {
    pub fn validate(&self) -> Result<()> {
        let id = &self.id;
        if !valid_name(id, true) {
            return Err(format!("Invalid extension configuration id: {id}"));
        }
        if crate::js_trim(&self.title).is_empty() {
            return Err(format!("Extension configuration {id} must have a title"));
        }
        if self.fields.is_empty() {
            return Err(format!("Extension configuration {id} must define fields"));
        }
        for (name, f) in &self.fields {
            if !valid_name(name, false) {
                return Err(format!(
                    "Invalid extension configuration field: {id}.{name}"
                ));
            }
            if crate::js_trim(&f.description).is_empty() {
                return Err(format!(
                    "Extension configuration field {id}.{name} must have a description"
                ));
            }
            if f.values.as_ref().is_some_and(Vec::is_empty) {
                return Err(format!(
                    "Extension configuration field {id}.{name} must not have empty values"
                ));
            }
            if !f.optional || f.default.is_some() {
                f.check(f.default.as_ref(), &format!("default for {id}.{name}"))?;
            }
        }
        Ok(())
    }
    pub fn validate_value(&self, field: &str, value: &Value, source: &str) -> Result<Value> {
        self.fields
            .get(field)
            .ok_or_else(|| format!("{source} refers to unknown field: {}.{field}", self.id))?
            .check(Some(value), source)?;
        Ok(value.clone())
    }
}
fn valid_name(s: &str, dash: bool) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || (dash && c == b'-'))
}
fn definitions_by_id(defs: &[ConfigDefinition]) -> Result<IndexMap<&str, &ConfigDefinition>> {
    let mut map = IndexMap::new();
    for d in defs {
        d.validate()?;
        if map.insert(d.id.as_str(), d).is_some() {
            return Err(format!("Duplicate extension configuration id: {}", d.id));
        }
    }
    Ok(map)
}
pub fn overrides_from_object(
    defs: &[ConfigDefinition],
    value: Option<&Value>,
    source: &str,
) -> Result<Vec<ConfigOverride>> {
    let Some(v) = value else { return Ok(vec![]) };
    let v = v
        .as_object()
        .ok_or_else(|| format!("{source} must be an object"))?;
    let defs = definitions_by_id(defs)?;
    v.iter()
        .map(|(id, fields)| {
            if !defs.contains_key(id.as_str()) {
                return Err(format!("{source} contains unknown extension: {id}"));
            }
            let values = fields
                .as_object()
                .ok_or_else(|| format!("{source}.{id} must be an object"))?
                .clone();
            Ok(ConfigOverride {
                extension_id: id.clone(),
                values,
                source: format!("{source}.{id}"),
            })
        })
        .collect()
}
pub fn resolve_configs(
    defs: &[ConfigDefinition],
    overrides: &[ConfigOverride],
) -> Result<IndexMap<String, Config>> {
    let defs = definitions_by_id(defs)?;
    let mut result = IndexMap::new();
    for d in defs.values() {
        let mut c = Config::new();
        for (k, f) in &d.fields {
            if let Some(v) = &f.default {
                f.check(Some(v), &format!("default for {}.{k}", d.id))?;
                c.insert(k.clone(), v.clone());
            }
        }
        result.insert(d.id.clone(), c);
    }
    for o in overrides {
        let d = defs.get(o.extension_id.as_str()).ok_or_else(|| {
            format!(
                "{} configures unknown extension: {}",
                o.source, o.extension_id
            )
        })?;
        for (k, v) in &o.values {
            let f = d
                .fields
                .get(k)
                .ok_or_else(|| format!("{} contains unknown field: {}.{k}", o.source, d.id))?;
            f.check(Some(v), &format!("{}.{k}", o.source))?;
            result[&d.id].insert(k.clone(), v.clone());
        }
    }
    Ok(result)
}
pub struct CliOption<'a> {
    pub name: String,
    pub definition: &'a ConfigDefinition,
    pub field: &'a str,
}
pub fn cli_options(defs: &[ConfigDefinition]) -> Result<Vec<CliOption<'_>>> {
    definitions_by_id(defs)?;
    let mut seen = HashSet::new();
    let mut out = vec![];
    for d in defs {
        for (k, f) in &d.fields {
            if f.sensitive {
                continue;
            }
            let name = match &f.cli_name {
                CliName::Disabled => continue,
                CliName::Named(s) => s.clone(),
                CliName::Derived => format!("{}-{}", kebab(&d.id), kebab(k)),
            };
            if !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(format!("Invalid CLI name for {}.{k}: {name}", d.id));
            }
            if !seen.insert(name.clone()) {
                return Err(format!(
                    "Duplicate extension configuration CLI option: --{name}"
                ));
            }
            out.push(CliOption {
                name,
                definition: d,
                field: k,
            });
        }
    }
    Ok(out)
}
fn kebab(s: &str) -> String {
    let mut prev = false;
    let mut o = String::new();
    for c in s.chars() {
        if prev && c.is_ascii_uppercase() {
            o.push('-');
        }
        o.push(if c == '_' {
            '-'
        } else {
            c.to_ascii_lowercase()
        });
        prev = c.is_ascii_lowercase() || c.is_ascii_digit();
    }
    o
}
fn js_number(s: &str) -> Option<f64> {
    let lower = s.to_ascii_lowercase();
    let Some((digits, width)) = [("0x", 4), ("0o", 3), ("0b", 1)]
        .into_iter()
        .find_map(|(prefix, width)| lower.strip_prefix(prefix).map(|d| (d, width)))
    else {
        return s.parse::<f64>().ok();
    };
    if digits.is_empty() {
        return None;
    }
    // Round the discarded bits once. Accumulating into f64 one digit at a time rounds twice.
    let mut bits = 0usize;
    let mut leading = 0u64;
    let mut round = false;
    let mut sticky = false;
    for digit in digits.chars() {
        let n = digit.to_digit(1 << width)?;
        for shift in (0..width).rev() {
            let bit = (n >> shift) & 1;
            if bit == 0 && bits == 0 {
                continue;
            }
            bits += 1;
            match bits {
                1..=53 => leading = leading * 2 + u64::from(bit),
                54 => round = bit != 0,
                _ => sticky |= bit != 0,
            }
        }
    }
    if bits > 1024 {
        return None;
    }
    if round && (sticky || !leading.is_multiple_of(2)) {
        leading += 1;
    }
    Some(leading as f64 * 2f64.powi(bits.saturating_sub(53) as i32))
}
impl CliOption<'_> {
    pub fn parse(&self, v: &Value) -> Result<Value> {
        let f = self.definition.fields.get(self.field).ok_or_else(|| {
            format!(
                "--{} refers to unknown field: {}.{}",
                self.name, self.definition.id, self.field
            )
        })?;
        let s = v.as_str();
        let opt = format!("--{}", self.name);
        let parsed = match f.kind {
            FieldType::Boolean => match (v.as_bool(), s) {
                (Some(b), _) => Value::Bool(b),
                (_, Some("true")) => Value::Bool(true),
                (_, Some("false")) => Value::Bool(false),
                _ => return Err(format!("{opt} must be true or false")),
            },
            FieldType::Json => felan_json::parse(s.ok_or_else(|| format!("{opt} requires JSON"))?)
                .map_err(|e| format!("{opt} must be valid JSON: {e}"))?,
            FieldType::Number => {
                let n = s
                    .map(crate::js_trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| format!("{opt} requires a number"))?;
                js_number(n)
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .ok_or_else(|| format!("{opt} must be a number"))?
            }
            FieldType::String => {
                Value::String(s.ok_or_else(|| format!("{opt} requires a value"))?.into())
            }
        };
        self.definition.validate_value(self.field, &parsed, &opt)
    }
}
pub type ConfigWriter = Arc<dyn Fn(String, Config) -> BoxFuture<'static, Result<()>> + Send + Sync>;
#[derive(Clone, Default)]
pub struct ConfigActivations {
    generation: Arc<AtomicU64>,
    queue: Arc<tokio::sync::Mutex<()>>,
}
#[derive(Clone)]
pub struct ConfigBinding {
    activations: ConfigActivations,
    id: u64,
    package: String,
    definition: Option<Arc<ConfigDefinition>>,
    writer: Option<ConfigWriter>,
}
impl ConfigActivations {
    pub fn activate(
        &self,
        package: String,
        definition: Option<Arc<ConfigDefinition>>,
        writer: Option<ConfigWriter>,
    ) -> ConfigBinding {
        ConfigBinding {
            activations: self.clone(),
            id: self.generation.fetch_add(1, Ordering::SeqCst) + 1,
            package,
            definition,
            writer,
        }
    }
}
impl ConfigBinding {
    pub fn revoke(&self) {
        let _ = self.activations.generation.compare_exchange(
            self.id,
            self.id + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
    fn active(&self) -> Result<()> {
        if self.activations.generation.load(Ordering::SeqCst) == self.id {
            Ok(())
        } else {
            Err("Extension configuration binding is no longer active.".into())
        }
    }
    pub async fn update(&self, patch: Config) -> Result<()> {
        self.active()?;
        let writer = self.writer.as_ref().ok_or(
            "Extension configuration persistence is unsupported without a configured writer.",
        )?;
        let d = self
            .definition
            .as_deref()
            .ok_or("This extension does not declare a configuration definition.")?;
        for k in patch.keys() {
            if d.fields
                .get(k)
                .ok_or("Unknown extension configuration field.")?
                .sensitive
            {
                return Err(
                    "Sensitive extension configuration fields cannot be updated through this API."
                        .into(),
                );
            }
        }
        resolve_configs(
            std::slice::from_ref(d),
            &[ConfigOverride {
                extension_id: d.id.clone(),
                values: patch.clone(),
                source: "extension configuration update".into(),
            }],
        )?;
        let _guard = self.activations.queue.lock().await;
        self.active()?;
        writer(self.package.clone(), patch).await?;
        self.active()
    }
}
