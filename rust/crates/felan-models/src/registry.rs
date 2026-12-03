use crate::{
    AssistantMessageEventStream, Context, Model, ModelReference, OpenAiCompletions, StreamFn,
    StreamOptions,
    compat::{arr, entries, s},
};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestAuth {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    pub headers: IndexMap<String, String>,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    pub env: IndexMap<String, String>,
}

impl crate::EventSender {
    pub fn fail(&self, model: &Model, error: String, aborted: bool) {
        crate::response::Response::new(model, self).error(error, aborted);
    }
}
pub struct ModelRegistry {
    agent_dir: PathBuf,
    providers: Value,
    models: Vec<Model>,
    credentials: std::sync::Mutex<Value>,
    diagnostics: Vec<String>,
}
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if c == '"' {
            quoted = !quoted;
            out.push(c);
        } else if quoted && c == '\\' {
            out.push(c);
            if let Some(c) = chars.next() {
                out.push(c);
            }
        } else if !quoted && c == '/' && chars.peek() == Some(&'/') {
            out.push_str("  ");
            chars.next();
            for c in chars.by_ref() {
                if c == '\n' || c == '\r' {
                    out.push(c);
                    break;
                }
                out.push(' ');
            }
        } else if !quoted && c == '/' && chars.peek() == Some(&'*') {
            out.push_str("  ");
            chars.next();
            while let Some(c) = chars.next() {
                if c == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    out.push_str("  ");
                    break;
                }
                out.push(if c.is_whitespace() { c } else { ' ' });
            }
        } else {
            out.push(c);
        }
    }
    out
}
fn config(path: &Path, comments: bool) -> Result<Option<Value>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "Failed to load {}: {e}\n\nFile: {}",
                if comments { "models.json" } else { "auth.json" },
                path.display()
            ));
        }
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let text = if comments {
        strip_comments(text)
    } else {
        text.to_owned()
    };
    felan_json::parse(&text).map(Some).map_err(|_| {
        format!(
            "Failed to parse {}\n\nFile: {}",
            if comments { "models.json" } else { "auth.json" },
            path.display()
        )
    })
}
fn schema() -> Result<&'static jsonschema::Validator, String> {
    static SCHEMA: OnceLock<Result<jsonschema::Validator, String>> = OnceLock::new();
    SCHEMA
        .get_or_init(|| {
            jsonschema::validator_for(
                &felan_json::parse(include_str!("models.schema.json"))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}
fn merge_fields(base: &Value, patch: &Value, nested: &[&str]) -> Value {
    let mut result = base.clone();
    if !result.is_object() {
        result = json!({});
    }
    for (key, value) in entries(patch) {
        result[key] = if value.is_object() && nested.contains(&key.as_str()) {
            merge_fields(&base[key], value, &[])
        } else {
            value.clone()
        };
    }
    result
}
fn apply(m: &mut Value, v: &Value) {
    for k in [
        "name",
        "reasoning",
        "thinkingLevelMap",
        "input",
        "inputLimits",
        "cost",
        "promptCache",
        "contextWindow",
        "maxTokens",
        "samplingParams",
        "samplingParamsByThinkingLevel",
        "compat",
    ] {
        let Some(value) = v.get(k) else { continue };
        m[k] = if !value.is_object() {
            value.clone()
        } else {
            match k {
                "compat" => merge_fields(
                    &m[k],
                    value,
                    &[
                        "openRouterRouting",
                        "vercelGatewayRouting",
                        "chatTemplateKwargs",
                        "chatTemplateArgs",
                    ],
                ),
                "inputLimits" => {
                    let mut limits = merge_fields(&m[k], value, &[]);
                    if let Some(images) = value.get("images") {
                        limits["images"] = merge_fields(&m[k]["images"], images, &["resize"]);
                    }
                    limits
                }
                "samplingParamsByThinkingLevel" => merge_fields(
                    &m[k],
                    value,
                    &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
                ),
                _ => merge_fields(&m[k], value, &[]),
            }
        };
    }
}
fn compose(provider: &str, config: &Value) -> Result<Vec<Model>, String> {
    let mut models: IndexMap<&str, Value> = IndexMap::new();
    for d in arr(&config["models"]) {
        let id = s(&d["id"]);
        let api = d["api"].as_str().or(config["api"].as_str());
        let default = models
            .get(id)
            .or_else(|| models.values().find(|m| m["api"].as_str() == api))
            .or_else(|| models.values().find(|m| m["api"] == "openai-completions"))
            .or_else(|| models.values().next());
        let api = api.or_else(|| default.and_then(|m|m["api"].as_str())).ok_or_else(|| {
            format!("Provider {provider}, model {id}: no \"api\" specified. Set at provider or model level.")
        })?;
        let url = d["baseUrl"]
            .as_str()
            .or(config["baseUrl"].as_str())
            .or_else(|| default.and_then(|m| m["baseUrl"].as_str()))
            .ok_or_else(|| {
                format!("Provider {provider}: \"baseUrl\" is required when defining custom models.")
            })?;
        let mut m = json!({
            "id":id,"name":id,"api":api,"provider":provider,"baseUrl":url,
            "reasoning":false,"input":["text"],
            "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0},
            "contextWindow":128000,"maxTokens":16384
        });
        if let Some(c) = config.get("compat") {
            m["compat"] = c.clone();
        }
        apply(&mut m, d);
        models.insert(id, m);
    }
    models
        .into_iter()
        .map(|(id, mut m)| {
            apply(&mut m, &config["modelOverrides"][id]);
            serde_json::from_value(m).map_err(|e| e.to_string())
        })
        .collect()
}
fn var(name: &str, env: &IndexMap<String, String>) -> Option<String> {
    env.get(name)
        .filter(|v| !v.is_empty())
        .cloned()
        .or_else(|| std::env::var(name).ok().filter(|v| !v.is_empty()))
}
fn ident(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || i != 0 && b.is_ascii_digit())
}
fn resolve(value: &str, desc: &str, env: &IndexMap<String, String>) -> Result<String, String> {
    if value.starts_with('!') {
        return Err(format!("Shell commands are not supported for {desc}"));
    }
    let mut out = String::new();
    let mut missing = vec![];
    let mut rest = value;
    while let Some((before, after)) = rest.split_once('$') {
        out.push_str(before);
        rest = after;
        let name = if rest.starts_with(['!', '$']) {
            out.push(rest.as_bytes()[0] as char);
            rest = &rest[1..];
            continue;
        } else if let Some(braces) = rest.strip_prefix('{') {
            let Some((name, end)) = braces.split_once('}') else {
                out.push('$');
                continue;
            };
            rest = end;
            if !ident(name) {
                out.push_str(&format!("${{{name}}}"));
                continue;
            }
            name
        } else {
            let n = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            let name = &rest[..n];
            if !ident(name) {
                out.push('$');
                continue;
            }
            rest = &rest[n..];
            name
        };
        if let Some(v) = var(name, env) {
            out.push_str(&v);
        } else if !missing.contains(&name) {
            missing.push(name);
        }
    }
    out.push_str(rest);
    if !missing.is_empty() {
        return Err(format!(
            "Failed to resolve {desc} from environment variable{}: {}",
            if missing.len() > 1 { "s" } else { "" },
            missing.join(", ")
        ));
    }
    Ok(out)
}
fn insert<T>(map: &mut IndexMap<String, T>, name: &str, value: T) {
    map.retain(|k, _| !k.eq_ignore_ascii_case(name));
    map.insert(name.into(), value);
}
impl ModelRegistry {
    pub fn load(agent_dir: impl AsRef<Path>) -> Self {
        let mut reg = Self {
            agent_dir: agent_dir.as_ref().to_owned(),
            providers: json!({}),
            models: vec![],
            credentials: std::sync::Mutex::new(json!({})),
            diagnostics: vec![],
        };
        reg.reload();
        reg
    }
    pub fn reload(&mut self) {
        self.diagnostics.clear();
        self.models.clear();
        self.providers = json!({});
        self.refresh_credentials();
        let path = self.agent_dir.join("models.json");
        let cfg = match config(&path, true) {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(e) => {
                self.diagnostics.push(e);
                return;
            }
        };
        let schema = match schema() {
            Ok(s) => s,
            Err(e) => {
                self.diagnostics.push(e);
                return;
            }
        };
        if let Err(e) = schema.validate(&cfg) {
            self.diagnostics.push(format!(
                "Invalid models.json schema:\n  - {}: {}\n\nFile: {}",
                e.instance_path(),
                e.schema_path(),
                path.display()
            ));
            return;
        }
        self.providers = cfg["providers"].clone();
        for (id, cfg) in entries(&self.providers) {
            match compose(id, cfg) {
                Ok(v) => self.models.extend(v),
                Err(e) => self.diagnostics.push(e),
            }
        }
    }
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }
    pub fn get_all(&self) -> &[Model] {
        &self.models
    }
    pub fn find(&self, provider: &str, id: &str) -> Option<&Model> {
        self.models
            .iter()
            .find(|m| m.provider == provider && m.id == id)
    }
    pub fn get(&self, reference: &ModelReference) -> Option<&Model> {
        self.find(&reference.provider, &reference.id)
    }
    pub fn resolve_reference(&self, text: &str) -> Option<&Model> {
        let text = text.trim().to_lowercase();
        let named = self
            .models
            .iter()
            .filter_map(|m| {
                let provider = m.provider.trim().to_lowercase();
                let (p, id) = text.get(..provider.len()).zip(text.get(provider.len()..))?;
                let rest = id.trim_start().strip_prefix('/')?.trim();
                (p == provider && (rest == m.id.to_lowercase() || text == m.id.to_lowercase()))
                    .then_some(m)
            })
            .max_by_key(|m| m.provider.len());
        let others = self
            .models
            .iter()
            .filter(|m| m.id.to_lowercase() == text && !named.is_some_and(|n| std::ptr::eq(n, *m)))
            .collect::<Vec<_>>();
        if others.is_empty() || named.is_some_and(|n| self.configured(n)) {
            return named;
        }
        if others.len() == 1 && named.is_none() {
            return Some(others[0]);
        }
        let mut usable = others.into_iter().filter(|m| self.configured(m));
        match (usable.next(), usable.next()) {
            (Some(m), None) => Some(m),
            (None, None) => named,
            _ => None,
        }
    }
    fn refresh_credentials(&self) {
        let mut current = self
            .credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Ok(value) = config(&self.agent_dir.join("auth.json"), false) {
            *current = value.unwrap_or_else(|| json!({}));
        }
    }
    fn credential(&self, id: &str) -> Value {
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[id]
            .clone()
    }
    fn configured(&self, m: &Model) -> bool {
        let c = self.credential(&m.provider);
        if c["type"] == "api_key" && !s(&c["key"]).is_empty() {
            return true;
        }
        self.providers[&m.provider]["apiKey"]
            .as_str()
            .is_some_and(|k| k.starts_with('!') || resolve(k, "key", &IndexMap::new()).is_ok())
    }
    pub fn get_available(&self) -> impl Iterator<Item = &Model> {
        self.models.iter().filter(|m| self.configured(m))
    }
    pub fn get_api_key_and_headers(
        &self,
        m: &Model,
        o: &StreamOptions,
    ) -> Result<RequestAuth, String> {
        let p = &m.provider;
        let cfg = self
            .providers
            .get(p)
            .ok_or_else(|| format!("Unknown provider: {p}"))?;
        self.refresh_credentials();
        let credential = self.credential(p);
        let mut auth = RequestAuth::default();
        if o.api_key.is_none() && credential["type"] == "api_key" {
            for (k, v) in entries(&credential["env"]) {
                if let Some(v) = v.as_str() {
                    auth.env.insert(k.clone(), v.into());
                }
            }
        }
        let stored_env = auth.env.clone();
        auth.env.extend(o.env.clone());
        let label = format!("API key for provider \"{p}\"");
        auth.api_key = if let Some(key) = &o.api_key {
            Some(key.clone())
        } else if credential["type"] == "api_key" {
            credential["key"]
                .as_str()
                .and_then(|k| resolve(k, &label, &stored_env).ok())
                .filter(|k| !k.is_empty())
        } else if credential.is_null() {
            cfg["apiKey"]
                .as_str()
                .map(|k| resolve(k, &label, &auth.env))
                .transpose()?
        } else {
            None
        };
        if cfg["authHeader"] == true && auth.api_key.as_deref().is_none_or(str::is_empty) {
            return Err(format!("No API key found for \"{p}\""));
        }
        for (k, v) in entries(&cfg["headers"]) {
            insert(
                &mut auth.headers,
                k,
                resolve(s(v), &format!("provider \"{p}\" header \"{k}\""), &auth.env)?,
            );
        }
        if cfg["authHeader"] == true
            && let Some(key) = &auth.api_key
        {
            insert(&mut auth.headers, "Authorization", format!("Bearer {key}"));
        }
        for (k, v) in m.headers.iter().flatten() {
            insert(&mut auth.headers, k, v.clone());
        }
        let def = arr(&cfg["models"]).iter().find(|d| d["id"] == m.id);
        let raw_headers = merge_fields(
            &cfg["modelOverrides"][&m.id]["headers"],
            def.map(|d| &d["headers"]).unwrap_or(&Value::Null),
            &[],
        );
        for (k, v) in entries(&raw_headers) {
            insert(
                &mut auth.headers,
                k,
                resolve(
                    s(v),
                    &format!("model \"{p}/{}\" header \"{k}\"", m.id),
                    &auth.env,
                )?,
            );
        }
        Ok(auth)
    }
}
impl StreamFn for ModelRegistry {
    fn stream(
        &self,
        m: &Model,
        ctx: &Context,
        mut o: StreamOptions,
    ) -> Result<AssistantMessageEventStream, String> {
        let signal = o.signal.clone();
        let prepared = (|| {
            if signal.is_cancelled() {
                return Err("This operation was aborted".into());
            }
            let auth = self.get_api_key_and_headers(m, &o).map_err(|why| {
                if why.starts_with("Failed to resolve API key")
                    || why.starts_with("Failed to resolve provider")
                {
                    format!("API key auth failed for provider {}", m.provider)
                } else {
                    why
                }
            })?;

            if auth.api_key.is_none() {
                return Err(format!("Provider is not configured: {}", m.provider));
            }
            o.api_key = auth.api_key;
            o.env = auth.env;
            let mut headers: IndexMap<String, Option<String>> = auth
                .headers
                .into_iter()
                .map(|(k, v)| (k, Some(v)))
                .collect();
            if (matches!(m.provider.as_str(), "opencode" | "opencode-go")
                || reqwest::Url::parse(&m.base_url)
                    .ok()
                    .is_some_and(|u| u.host_str() == Some("opencode.ai")))
                && let Some(sid) = o.session_id.as_ref().filter(|s| !s.is_empty())
                && !headers
                    .keys()
                    .any(|k: &String| k.eq_ignore_ascii_case("x-opencode-session"))
            {
                headers.insert("x-opencode-session".into(), Some(sid.clone()));
            }
            for (k, v) in o.headers {
                insert(&mut headers, &k, v);
            }
            o.headers = headers;
            OpenAiCompletions.stream(m, ctx, o)
        })();
        Ok(prepared.unwrap_or_else(|e| {
            let (sender, stream) = AssistantMessageEventStream::channel();
            crate::response::Response::new(m, &sender).error(e, signal.is_cancelled());
            stream
        }))
    }
}
