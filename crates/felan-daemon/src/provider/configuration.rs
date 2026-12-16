use super::*;
use felan_extension::config::{ConfigDefinition, FieldType};
use std::sync::LazyLock;
static BUILTINS: LazyLock<Value> =
    LazyLock::new(|| felan_json::parse(include_str!("builtin_names.json")).unwrap());
pub(super) fn packages(allow: Vec<String>, settings: &Value) -> Result<Vec<String>> {
    let Some(enabled) = settings.get("builtinExtensions") else {
        return Ok(allow);
    };
    let enabled = enabled
        .as_object()
        .ok_or_else(|| fail("builtinExtensions must be an object"))?;
    let mut disabled = IndexSet::new();
    for (k, v) in enabled {
        if k == "codebaseMemory" {
            continue;
        }
        let name = BUILTINS
            .get(k)
            .ok_or_else(|| fail(format!("Unknown built-in extension: {k}")))?;
        if !v
            .as_bool()
            .ok_or_else(|| fail(format!("Built-in extension {k} must be a boolean")))?
        {
            disabled.insert(name.as_str().unwrap());
        }
    }
    Ok(allow
        .into_iter()
        .filter(|p| !disabled.contains(p.as_str()))
        .collect())
}
pub(super) struct ResolvedConfig {
    pub values: Value,
    pub overrides: Vec<Value>,
    pub warnings: Vec<Value>,
}
pub(super) fn schema(def: &ConfigDefinition) -> Value {
    let fields = def
        .fields
        .iter()
        .map(|(key, field)| {
            let kind = match field.kind {
                FieldType::Boolean => "boolean",
                FieldType::Number => "number",
                FieldType::String => "string",
                FieldType::Json => "json",
            };
            let mut data = json!({"type":kind,"description":field.description});
            if let Some(default) = &field.default {
                data["default"] = default.clone();
            }
            if let Some(label) = &field.label {
                data["label"] = json!(label);
            }
            if let Some(values) = &field.values {
                data["values"] = json!(values);
            }
            if field.sensitive {
                data["sensitive"] = true.into();
            }
            if field.deprecated.is_some() {
                data["deprecated"] = true.into();
            }
            (key.clone(), data)
        })
        .collect::<serde_json::Map<_, _>>();
    json!({"id":def.id,"title":def.title,"fields":fields})
}

fn validate(
    configs: &IndexMap<String, ConfigDefinition>,
    def: &Value,
    key: &str,
    v: &Value,
    source: &str,
) -> Result<()> {
    let id = def["id"].as_str().unwrap();
    let field = def["fields"]
        .get(key)
        .ok_or_else(|| fail(format!("{source} contains unknown field: {id}.{key}")))?;
    let kind = field["type"].as_str().unwrap();
    if !match kind {
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "string" => v.is_string(),
        "json" => true,
        _ => false,
    } {
        return Err(fail(format!("{source}.{key} must be a {kind}")));
    }
    if let Some(choices) = field["values"].as_array()
        && !choices.contains(v)
    {
        let choices = choices
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(fail(format!("{source}.{key} must be one of: {choices}")));
    }
    if let Some(reason) = configs
        .values()
        .find(|def| def.id == id)
        .and_then(|def| def.fields.get(key))
        .and_then(|field| field.validate.as_ref())
        .and_then(|validate| validate(v))
        .filter(|reason| !reason.is_empty())
    {
        return Err(fail(format!("{source}.{key} {reason}")));
    }
    if id == "outputStyle"
        && key == "instructionsFile"
        && v.as_str().is_some_and(|s| s.contains('\0'))
    {
        return Err(fail(format!("{source}.{key} must not contain NUL bytes")));
    }
    if id == "prewalk"
        && key == "targetModel"
        && v.as_str().is_some_and(|s| {
            !matches!(
                felan_engine::prompt::trim(s),
                "low" | "medium" | "high" | "xhigh"
            ) && felan_engine::tiers::parse_reference(s).is_none()
        })
    {
        return Err(fail(format!(
            "{source}.{key} must be a model tier or provider/model-id"
        )));
    }
    if id == "powerline"
        && let Some(max) = match key {
            "periodDays" => Some(3650),
            "maxWindows" => Some(8),
            _ => None,
        }
        && v.as_f64()
            .is_some_and(|n| n.fract() != 0.0 || !(1.0..=f64::from(max)).contains(&n))
    {
        return Err(fail(format!(
            "{source}.{key} must be an integer from 1 to {max}"
        )));
    }
    if id == "backgroundBash"
        && key == "foregroundTimeoutSeconds"
        && v.as_f64().is_some_and(|n| n < 0.)
    {
        return Err(fail(format!(
            "{source}.{key} must be a finite non-negative number"
        )));
    }
    if id == "sessionCompaction"
        && key == "minContextTokens"
        && !v
            .as_f64()
            .is_some_and(|n| n.is_finite() && n >= 0. && n.fract() == 0.)
    {
        return Err(fail(format!(
            "{source} Must be a finite integer greater than or equal to 0"
        )));
    }
    if id == "fusion" {
        validate_fusion(key, v).map_err(|why| fail(format!("{source}.{key} {why}")))?;
    }
    Ok(())
}

fn validate_fusion(key: &str, value: &Value) -> std::result::Result<(), String> {
    let reference = |value: &str| {
        felan_engine::prompt::trim(value)
            .split_once('/')
            .is_some_and(|(provider, model)| {
                !provider.is_empty()
                    && !provider
                        .chars()
                        .any(|c| felan_engine::prompt::trim(c.encode_utf8(&mut [0; 4])).is_empty())
                    && !model.is_empty()
                    && !model.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
            })
    };
    if key == "participants" {
        let Some(items) = value
            .as_array()
            .filter(|items| items.len() <= 8 && items.iter().all(Value::is_string))
        else {
            return Err(
                "Participant models must be an array of at most eight provider/model references."
                    .into(),
            );
        };
        let items: Vec<_> = items.iter().filter_map(Value::as_str).collect();
        if items.iter().collect::<IndexSet<_>>().len() != items.len() {
            return Err("Participant models must be unique.".into());
        }
        if !items.into_iter().all(reference) {
            return Err("Each participant must use provider/model format.".into());
        }
    }
    if key == "fusionModel"
        && value
            .as_str()
            .is_some_and(|v| v != "inherit" && !reference(v))
    {
        return Err("Fusion model must be inherit or use provider/model format.".into());
    }
    if let Some((min, max)) = match key {
        "concurrency" => Some((1, 8)),
        "timeoutSeconds" => Some((10, 600)),
        "maxOutputChars" => Some((1000, 50000)),
        _ => None,
    } && !value
        .as_f64()
        .is_some_and(|n| n.fract() == 0. && (f64::from(min)..=f64::from(max)).contains(&n))
    {
        return Err(format!("Value must be an integer between {min} and {max}."));
    }
    Ok(())
}
fn execution_fields<'a>(
    id: &str,
    fields: &'a serde_json::Map<String, Value>,
) -> std::borrow::Cow<'a, serde_json::Map<String, Value>> {
    if id != "powerline" {
        return std::borrow::Cow::Borrowed(fields);
    }
    let mut fields = fields.clone();
    let lines = fields.shift_remove("lines");
    if let Some(lines) = lines.as_ref().and_then(Value::as_array) {
        for (field, segment) in [
            ("showWorkingTree", "git"),
            ("showStashCount", "git"),
            ("periodDays", "savings"),
            ("maxWindows", "subscription"),
        ] {
            if fields.contains_key(field) {
                continue;
            }
            let segment = lines
                .iter()
                .find_map(|line| line["segments"][segment].as_object());
            if let Some(segment) = segment {
                if let Some(value) = segment.get(field) {
                    fields.insert(field.into(), value.clone());
                } else if field == "showWorkingTree" {
                    fields.insert(field.into(), false.into());
                }
            }
        }
    }
    for key in ["style", "charset", "autoWrap", "padding"] {
        fields.shift_remove(key);
    }
    std::borrow::Cow::Owned(fields)
}

pub(super) fn resolve(
    defs: &[Value],
    configs: &IndexMap<String, ConfigDefinition>,
    settings: &Value,
    overrides: &[Value],
) -> Result<ResolvedConfig> {
    let mut out = ResolvedConfig {
        values: json!({}),
        overrides: vec![],
        warnings: vec![],
    };
    let warn = |s: String| json!({"type":"warning","message":s});
    let stored = settings.get("extensionConfig");
    if stored.is_some_and(|v| !v.is_object()) {
        out.warnings.push(warn(
            "settings.json.extensionConfig must be an object; using extension defaults.".into(),
        ));
    }
    for d in defs {
        let id = d["id"].as_str().unwrap();
        let mut values = json!({});
        for (k, f) in d["fields"].as_object().unwrap() {
            if let Some(v) = f.get("default") {
                values[k] = v.clone();
            }
        }
        out.values[id] = values;
        if let Some(raw) = stored.and_then(|v| v.get(id)) {
            let source = format!("settings.json.extensionConfig.{id}");
            let Some(props) = raw.as_object() else {
                out.warnings.push(warn(format!(
                    "{source} must be an object; using extension defaults."
                )));
                continue;
            };
            let mut values = serde_json::Map::new();
            for (k, v) in execution_fields(id, props).iter() {
                match validate(configs, d, k, v, &source) {
                    Ok(()) => {
                        values.insert(k.clone(), v.clone());
                    }
                    Err(e) => {
                        let tail = if d["fields"].get(k).is_some() {
                            "; using the default value."
                        } else {
                            "; ignoring it."
                        };
                        out.warnings.push(warn(e.message + tail));
                    }
                }
            }
            if !values.is_empty() {
                out.overrides
                    .push(json!({"extensionId":id,"values":values,"source":source}));
            }
        }
    }
    out.overrides.extend_from_slice(overrides);
    for row in &out.overrides {
        let id = row["extensionId"].as_str().unwrap_or("undefined");
        let source = row["source"].as_str().unwrap_or("undefined");
        let d = defs
            .iter()
            .find(|d| d["id"] == id)
            .ok_or_else(|| fail(format!("{source} configures unknown extension: {id}")))?;
        let values = row["values"]
            .as_object()
            .ok_or_else(|| fail(format!("{source} must provide an object for {id}")))?;
        for (k, v) in values {
            validate(configs, d, k, v, source)?;
            out.values[id][k] = v.clone();
        }
    }
    Ok(out)
}

pub(super) struct HostConfiguration {
    pub input: Arc<HostServicesRequest>,
    pub configs: Arc<IndexMap<String, ConfigDefinition>>,
}
pub(super) async fn access_settings(
    input: &HostServicesRequest,
    update: Option<impl FnOnce(&mut Value) -> Result<()> + Send>,
) -> Result<Value> {
    input.owner.assert_current()?;
    let path = input
        .owner
        .assert_owns_path(&input.agent_dir.join("settings.json"))?;
    let read = || -> Result<Value> {
        match std::fs::read_to_string(&path) {
            Ok(raw) => felan_json::parse(&raw).map_err(|e| fail(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
            Err(e) => Err(e.into()),
        }
    };
    #[cfg(unix)]
    let settings = crate::lock::with_local_file_lock(
        &input.target,
        &path,
        crate::lock::LockOptions {
            realpath: false,
            retries: Some(crate::lock::Retries {
                count: 10,
                min: std::time::Duration::from_millis(20),
                max: std::time::Duration::from_millis(50),
                ..Default::default()
            }),
            ..Default::default()
        },
        async |lock| {
            input.owner.assert_owns_path(&path)?;
            let mut settings = read()?;
            if !settings.is_object() {
                return Err(fail("settings.json must contain an object"));
            }
            if let Some(update) = update {
                update(&mut settings)?;
                use std::{io::Write, os::unix::fs::OpenOptionsExt};
                let tmp = path.with_added_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)?;
                let result: Result<()> = (|| {
                    writeln!(file, "{}", felan_json::to_string_pretty(&settings))?;
                    input.owner.assert_owns_path(&path)?;
                    lock.assert_current()?;
                    std::fs::rename(&tmp, &path)?;
                    Ok(())
                })();
                if result.is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
                result?;
            }
            Ok(settings)
        },
    )
    .await?;
    #[cfg(not(unix))]
    let settings = read()?;
    #[cfg(not(unix))]
    let _ = update;
    Ok(settings)
}

#[async_trait]
impl ServicePort for HostConfiguration {
    async fn call(&self, op: &str, params: Value, signal: CancellationToken) -> Result<Value> {
        if signal.is_cancelled() {
            return Err(fail("Operation cancelled."));
        }
        if matches!(op, "prepare" | "set") {
            self.input.owner.assert_current()?;
            if params["scope"] != "global" {
                if params["values"].get("voice").is_some() {
                    return Err(fail("Voice uses global configuration."));
                }
                return Err(fail(
                    "This configuration scope is read-only; session model and thinking use their dedicated operations.",
                ));
            }
            validate_update(&self.input.definitions, &self.configs, &params["values"])?;
            if op == "prepare" {
                return Ok(json!({}));
            }
        } else if op != "get" {
            return Err(fail("Operation unavailable or rejected."));
        }
        let settings = access_settings(
            &self.input,
            (op == "set").then_some(|settings: &mut Value| merge(settings, &params["values"])),
        )
        .await?;
        if op == "set" {
            return Ok(json!({}));
        }
        if !settings.is_object() {
            return Err(fail("settings.json must contain an object"));
        }
        for key in [
            "extensionConfig",
            "codemode",
            "compaction",
            "images",
            "felanClassifier",
        ] {
            if settings.get(key).is_some_and(|v| !v.is_object()) {
                return Err(fail(format!("{key} must be an object")));
            }
        }
        let mut extension_config = json!({});
        let mut extensions = Vec::new();
        for d in &self.input.definitions {
            let id = d["id"]
                .as_str()
                .ok_or_else(|| fail("Invalid configuration definition."))?;
            let stored = settings["extensionConfig"].get(id);
            if stored.is_some_and(|v| !v.is_object()) {
                return Err(fail(format!("extensionConfig.{id} must be an object")));
            }
            let stored = stored
                .and_then(Value::as_object)
                .map(|props| execution_fields(id, props));
            let mut values = json!({});
            let mut fields = Vec::new();
            for (k, f) in d["fields"]
                .as_object()
                .ok_or_else(|| fail("Invalid configuration definition."))?
            {
                if f["deprecated"] == true {
                    continue;
                }
                let mut field = json!({"id":k,"label":f.get("label").unwrap_or(&json!(k)),"description":f["description"],"type":f["type"]});
                if f["sensitive"] == true {
                    field["sensitive"] = true.into();
                } else {
                    if let Some(v) = stored.as_ref().and_then(|v| v.get(k)).or(f.get("default")) {
                        validate(&self.configs, d, k, v, "daemon configuration")?;
                        values[k] = v.clone();
                    }
                    if let Some(v) = f.get("values") {
                        field["values"] = v.clone();
                    }
                }
                fields.push(field);
            }
            extension_config[id] = values;
            if !fields.is_empty() {
                extensions.push(json!({"id":id,"title":d["title"],"fields":fields}));
            }
        }
        let mut values = json!({"extensionConfig":extension_config,
            "codemode":settings["codemode"].get("mode").unwrap_or(&json!("on")),
            "autoCompact":settings["compaction"].get("enabled").unwrap_or(&json!(true)),
            "cacheWarming":settings.get("cacheWarming").unwrap_or(&json!("off")),
            "skillCommands":settings.get("enableSkillCommands").unwrap_or(&json!(true)),
            "steeringMode":settings.get("steeringMode").unwrap_or(&json!("one-at-a-time")),
            "followUpMode":settings.get("followUpMode").unwrap_or(&json!("one-at-a-time")),
            "transport":settings.get("transport").unwrap_or(&json!("auto")),
            "httpIdleTimeoutMs":settings.get("httpIdleTimeoutMs").unwrap_or(&json!(300000)),
            "modelThinkingLevels":settings.get("modelThinkingLevels").unwrap_or(&json!({}))});
        for (key, path) in [
            ("imageAutoResize", "/images/autoResize"),
            ("blockImages", "/images/blockImages"),
            ("scopedModels", "/enabledModels"),
            ("voice", "/voice"),
        ] {
            if let Some(v) = settings.pointer(path) {
                values[key] = v.clone();
            }
        }
        if settings
            .get("defaultProvider")
            .or(settings.get("defaultModel"))
            .is_some()
        {
            let (Some(p), Some(id)) = (
                settings["defaultProvider"].as_str(),
                settings["defaultModel"].as_str(),
            ) else {
                return Err(fail("Incomplete configured default model."));
            };
            values["defaultModel"] = format!("{p}/{id}").into();
        }
        if let Some(v) = params
            .get("model")
            .and_then(|m| {
                values["modelThinkingLevels"].get(format!(
                    "{}/{}",
                    m["provider"].as_str()?,
                    m["id"].as_str()?
                ))
            })
            .or(settings.get("defaultThinkingLevel"))
        {
            values["defaultThinking"] = v.clone();
        }
        if let Some(v) = settings.pointer("/felanClassifier/model") {
            values["classifierModel"] = v.clone();
        }
        packages(vec![], &settings)?;
        let mut builtins = json!({});
        for k in BUILTINS.as_object().unwrap().keys() {
            builtins[k] = settings["builtinExtensions"]
                .get(k)
                .cloned()
                .unwrap_or(true.into());
        }
        values["builtinExtensions"] = builtins;
        self.input.owner.assert_current()?;
        Ok(felan_protocol::wire::parse_operation_result(
            "config.get",
            &json!({"writable":params["scope"]=="global","values":values,"extensions":extensions}),
        )?)
    }
}

fn validate_update(
    defs: &[Value],
    configs: &IndexMap<String, ConfigDefinition>,
    values: &Value,
) -> Result<()> {
    felan_protocol::parse_named("ConfigValuesSchema", values)?;
    if values.as_object().is_none_or(|v| v.is_empty()) {
        return Err(fail("Empty configuration update."));
    }
    packages(vec![], values)?;
    if let Some(groups) = values["extensionConfig"].as_object() {
        for (id, fields) in groups {
            let d = defs
                .iter()
                .find(|d| d["id"] == *id)
                .ok_or_else(|| fail("Extension is not available in this daemon."))?;
            for (key, value) in fields
                .as_object()
                .ok_or_else(|| fail("Invalid extension configuration."))?
            {
                if d["fields"]
                    .get(key)
                    .is_none_or(|f| f["sensitive"] == true || f["deprecated"] == true)
                {
                    return Err(fail("Configuration field is unavailable."));
                }
                validate(configs, d, key, value, "daemon configuration")?;
            }
        }
    }
    let invalid = |v: &str| {
        v.bytes().any(|b| b.is_ascii_control()) || felan_engine::tiers::parse_reference(v).is_none()
    };
    if values["defaultModel"].as_str().is_some_and(invalid) {
        return Err(fail("Default model must be an exact provider/model-id."));
    }
    if values["scopedModels"].as_array().is_some_and(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .any(|s| s.bytes().any(|b| b.is_ascii_control()))
    }) {
        return Err(fail("Invalid configured model scope."));
    }
    Ok(())
}
fn merge(settings: &mut Value, values: &Value) -> Result<()> {
    if !settings.is_object() {
        return Err(fail("settings.json must contain an object"));
    }
    for (key, group, field) in [
        ("autoCompact", "compaction", "enabled"),
        ("imageAutoResize", "images", "autoResize"),
        ("blockImages", "images", "blockImages"),
        ("codemode", "codemode", "mode"),
        ("classifierModel", "felanClassifier", "model"),
    ] {
        if let Some(v) = values.get(key) {
            if settings.get(group).is_some_and(|o| !o.is_object()) {
                return Err(fail(format!("{group} must be an object")));
            }
            if key == "classifierModel"
                && v.as_str().is_none_or(|s| {
                    s.trim() != "auto" && felan_engine::tiers::parse_reference(s).is_none()
                })
            {
                return Err(fail(
                    "felanClassifier.model must be \"auto\" or an exact provider/model-id",
                ));
            }
            settings[group][field] = v.clone();
        }
    }
    for (key, field) in [
        ("skillCommands", "enableSkillCommands"),
        ("cacheWarming", "cacheWarming"),
        ("scopedModels", "enabledModels"),
        ("defaultThinking", "defaultThinkingLevel"),
        ("steeringMode", "steeringMode"),
        ("followUpMode", "followUpMode"),
        ("transport", "transport"),
        ("httpIdleTimeoutMs", "httpIdleTimeoutMs"),
        ("modelThinkingLevels", "modelThinkingLevels"),
    ] {
        if let Some(v) = values.get(key) {
            settings[field] = v.clone();
        }
    }
    if let Some(model) = values["defaultModel"]
        .as_str()
        .and_then(felan_engine::tiers::parse_reference)
    {
        settings["defaultProvider"] = model.provider.into();
        settings["defaultModel"] = model.id.into();
    }
    if let Some(voice) = values.get("voice") {
        if voice.as_object().is_some_and(|v| v.is_empty()) {
            settings.as_object_mut().unwrap().shift_remove("voice");
        } else {
            settings["voice"] = voice.clone();
        }
    }
    for group in ["extensionConfig", "builtinExtensions"] {
        if let Some(entries) = values[group].as_object() {
            if settings.get(group).is_some_and(|v| !v.is_object()) {
                return Err(fail(format!("{group} must be an object")));
            }
            for (k, v) in entries {
                if group == "extensionConfig" {
                    if settings[group].get(k).is_some_and(|v| !v.is_object()) {
                        return Err(fail(format!("extensionConfig.{k} must be an object")));
                    }
                    for (field, v) in v.as_object().unwrap() {
                        settings[group][k][field] = v.clone();
                    }
                } else {
                    settings[group][k] = v.clone();
                }
            }
        }
    }
    Ok(())
}
