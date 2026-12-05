use felan_extension::Result;
use felan_runtime::{AgentRuntime, FileReadOptions, ListFilesOptions};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Definition {
    pub descriptor: Value,
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_profile: Option<String>,
}

fn whitespace(c: char) -> bool {
    matches!(c,'\u{9}'..='\u{d}'|' '|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}')
}
fn trim(s: &str) -> &str {
    s.trim_matches(whitespace)
}

pub(crate) fn describe(d: &Definition) -> String {
    let v = &d.descriptor;
    let mut details = vec![
        v["description"]
            .as_str()
            .unwrap_or_default()
            .split(whitespace)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    ];
    for key in ["model", "thinking"] {
        if let Some(value) = v[key].as_str() {
            details.push(format!("{key}: {value}"));
        }
    }
    format!(
        "{} ({})",
        v["id"].as_str().unwrap_or_default(),
        details.join("; ")
    )
}

pub(crate) async fn discover(
    runtime: &dyn AgentRuntime,
    agent_dir: &str,
) -> Result<Vec<Definition>> {
    let mut defs: Vec<Definition> = serde_json::from_value(
        felan_json::parse(include_str!("bundled.json")).expect("bundled definitions"),
    )
    .expect("valid bundled definitions");
    let mut directories = Vec::new();
    if let Some(home) = runtime.user_home() {
        directories.push(home.join(".agents/agents"));
    }
    directories.extend([
        PathBuf::from(agent_dir).join("agents"),
        ".agents/agents".into(),
        ".felan/agents".into(),
    ]);
    let mut seen = HashSet::new();
    let options = ListFilesOptions {
        pattern: Some("*.md".into()),
        ..Default::default()
    };
    for dir in directories {
        if !seen.insert(dir.clone()) {
            continue;
        }
        let files = match runtime.list_files(&dir, &options).await {
            Ok(v) => v,
            Err(felan_runtime::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                continue;
            }
            Err(e) if e.code().as_deref() == Some("ENOENT") => continue,
            Err(e) => return Err(e.to_string()),
        };
        for file in files {
            let mut parts = file.components();
            if !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() {
                return Err(format!("Invalid agent filename: {}", file.display()));
            }
            let bytes = runtime
                .read_file(&dir.join(&file), &FileReadOptions::default())
                .await
                .map_err(|e| e.to_string())?;
            let source = String::from_utf8_lossy(&bytes);
            let source = source.strip_prefix('\u{feff}').unwrap_or(&source);
            let d = parse_definition(&file, source)?;
            if let Some(prev) = defs
                .iter_mut()
                .find(|e| e.descriptor["id"] == d.descriptor["id"])
            {
                *prev = d;
            } else {
                defs.push(d);
            }
        }
    }
    Ok(defs)
}

fn parse_definition(file: &Path, source: &str) -> Result<Definition> {
    let file = file.to_string_lossy();
    let mut fields = HashMap::new();
    let mut body = source;
    if let Some((header, rest)) = source
        .strip_prefix("---\n")
        .and_then(|v| v.split_once("\n---\n"))
    {
        body = rest;
        for (k, v) in header
            .lines()
            .filter_map(|s| s.split_once(':'))
            .filter(|(k, _)| !k.is_empty())
        {
            fields.insert(trim(k), trim(v));
        }
    }
    let id = fields
        .get("id")
        .copied()
        .unwrap_or_else(|| file.strip_suffix(".md").unwrap_or(&file));
    let valid = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    if !id.bytes().next().is_some_and(valid)
        || !id.bytes().all(|c| valid(c) || matches!(c, b'_' | b'-'))
    {
        return Err(format!("Invalid Felan Code agent id in {file}"));
    }
    let description = fields
        .get("description")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Felan Code agent {file} requires a description"))?;
    let prompt = trim(body);
    if prompt.is_empty() {
        return Err(format!("Felan Code agent {file} requires a prompt body"));
    }
    let mut d = json!({"id":id,"description":description,"allowNesting":fields.get("allow_nesting")==Some(&"true")});
    if let Some(model) = fields.get("model") {
        d["model"] = json!(model);
    }
    if let Some(&v) = fields.get("thinking").filter(|s| !s.is_empty()) {
        if !matches!(v, "off" | "low" | "medium" | "high" | "xhigh" | "max") {
            return Err(format!("Felan Code agent {file} has invalid thinking"));
        }
        d["thinking"] = json!(v);
    }
    for (field, key) in [
        ("max_turns", "defaultMaxTurns"),
        ("timeout_seconds", "defaultTimeoutSeconds"),
    ] {
        if let Some(v) = fields.get(field) {
            let n = positive_integer(v)
                .ok_or_else(|| format!("Felan Code agent {file} has invalid {field}"))?;
            d[key] = json!(n);
        }
    }
    Ok(Definition {
        descriptor: d,
        prompt: prompt.to_owned(),
        tool_profile: None,
    })
}
fn positive_integer(v: &str) -> Option<f64> {
    let radix = match v.as_bytes() {
        [b'0', b'x' | b'X', ..] => Some(16),
        [b'0', b'o' | b'O', ..] => Some(8),
        [b'0', b'b' | b'B', ..] => Some(2),
        _ => None,
    };
    let n = if let Some(r) = radix {
        v[2..].chars().try_fold(0., |acc, c| {
            Some(acc * f64::from(r) + f64::from(c.to_digit(r)?))
        })?
    } else {
        v.parse().ok()?
    };
    (n.is_finite() && n >= 1. && n.fract() == 0.).then_some(n)
}
