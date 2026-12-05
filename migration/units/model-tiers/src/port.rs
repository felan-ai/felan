#![forbid(unsafe_code)]

use serde_json::{Value, json};

use crate::js::{string_units, utf16_string};

fn trim(value: &[u16]) -> &[u16] {
    let nonspace = |u: &u16| {
        !char::from_u32(u32::from(*u))
            .is_some_and(|c| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
    };
    let Some(start) = value.iter().position(nonspace) else {
        return &[];
    };
    &value[start..=value.iter().rposition(nonspace).unwrap_or(start)]
}

pub fn parse_model_reference(
    value: serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    let units =
        string_units(&value).ok_or_else(|| "TypeError: value.trim is not a function".to_owned())?;
    let Some(i) = units.iter().position(|u| *u == u16::from(b'/')) else {
        return Ok(None);
    };
    let (provider, id) = (trim(&units[..i]), trim(&units[i + 1..]));
    Ok((!provider.is_empty() && !id.is_empty())
        .then(|| json!({"provider":utf16_string(provider), "id":utf16_string(id)})))
}

fn nullish(value: Option<&Value>) -> Option<&'static str> {
    match value {
        None => Some("undefined"),
        Some(v) if crate::js::is_undefined(v) => Some("undefined"),
        Some(Value::Null) => Some("null"),
        _ => None,
    }
}

fn property<'a>(model: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    if let Some(kind) = nullish(Some(model)) {
        return Err(format!(
            "TypeError: Cannot read properties of {kind} (reading '{key}')"
        ));
    }
    Ok(model.get(key))
}

fn append_string(out: &mut Vec<u16>, value: Option<&Value>) -> Result<(), String> {
    if let Some(kind) = nullish(value) {
        out.extend(kind.encode_utf16());
    } else if let Some(s) = value.and_then(string_units) {
        out.extend(s);
    } else if let Some(n) = value.and_then(crate::js::as_number) {
        let text = if n.is_finite() {
            felan_json::number_to_string(n)
        } else {
            crate::js::number_to_string(n)
        };
        out.extend(text.encode_utf16());
    } else if let Some(Value::Array(items)) = value {
        for (i, v) in items.iter().enumerate() {
            if i != 0 {
                out.push(u16::from(b','));
            }
            if nullish(Some(v)).is_none() {
                append_string(out, Some(v))?;
            }
        }
    } else if let Some(Value::Bool(b)) = value {
        out.extend(b.to_string().encode_utf16());
    } else if value.and_then(|v| v.get("toString")).is_some() {
        return Err("TypeError: Cannot convert object to primitive value".into());
    } else {
        out.extend("[object Object]".encode_utf16());
    }
    Ok(())
}

pub fn format_model_reference(model: serde_json::Value) -> Result<serde_json::Value, String> {
    let mut out = Vec::new();
    append_string(&mut out, property(&model, "provider")?)?;
    out.push(u16::from(b'/'));
    append_string(&mut out, property(&model, "id")?)?;
    Ok(utf16_string(&out))
}

fn lowercase_units(units: Vec<u16>) -> Vec<u16> {
    let mut result = Vec::new();
    let mut chunk = String::new();
    for c in char::decode_utf16(units) {
        match c {
            Ok(c) => chunk.push(c),
            Err(e) => {
                result.extend(chunk.to_lowercase().encode_utf16());
                chunk.clear();
                result.push(e.unpaired_surrogate());
            }
        }
    }
    result.extend(chunk.to_lowercase().encode_utf16());
    result
}

fn lower(model: &Value, key: &str) -> Result<Vec<u16>, String> {
    let value = property(model, key)?;
    if let Some(kind) = nullish(value) {
        return if key == "name" {
            Ok(Vec::new())
        } else {
            Err(format!(
                "TypeError: Cannot read properties of {kind} (reading 'toLowerCase')"
            ))
        };
    }
    value
        .and_then(string_units)
        .map(lowercase_units)
        .ok_or_else(|| {
            format!(
                "TypeError: model.{key}{}.toLowerCase is not a function",
                if key == "name" { "?" } else { "" }
            )
        })
}

fn infer(text: &str) -> Option<&'static str> {
    if text.contains("claude") || text.contains("anthropic") {
        return Some("anthropic");
    }
    if text.contains("gpt")
        || text
            .split(['/', '_', '.', '-'])
            .any(|token| matches!(token, "o1" | "o3" | "o4"))
    {
        return Some("openai");
    }
    let families: &[(&str, &[&str])] = &[
        ("google", &["gemini", "gemma"]),
        ("deepseek", &["deepseek"]),
        ("qwen", &["qwen"]),
        ("kimi", &["kimi", "moonshot"]),
        ("zai", &["glm", "z-ai"]),
        (
            "mistral",
            &[
                "mistral",
                "mixtral",
                "codestral",
                "devstral",
                "magistral",
                "ministral",
            ],
        ),
        ("xai", &["grok", "x-ai"]),
        ("minimax", &["minimax"]),
        ("xiaomi", &["mimo", "xiaomi"]),
        ("meta", &["llama"]),
        ("amazon", &["nova", "amazon"]),
        ("nvidia", &["nemotron", "nvidia"]),
        ("cohere", &["command-r", "cohere"]),
    ];
    families
        .iter()
        .find(|(_, words)| words.iter().any(|w| text.contains(w)))
        .map(|(family, _)| *family)
}

pub fn get_model_family(model: serde_json::Value) -> Result<serde_json::Value, String> {
    let provider = lower(&model, "provider")?;
    let id = String::from_utf16_lossy(&lower(&model, "id")?);
    let name = String::from_utf16_lossy(&lower(&model, "name")?);
    let family = match String::from_utf16_lossy(&provider).as_str() {
        "anthropic" | "deepseek" | "google" | "minimax" | "mistral" | "openai" | "xai"
        | "xiaomi" | "zai" => return Ok(utf16_string(&provider)),
        "google-vertex" => "google",
        "kimi-coding" | "moonshotai" | "moonshotai-cn" => "kimi",
        "minimax-cn" => "minimax",
        "openai-codex" => "openai",
        "zai-coding-cn" => "zai",
        _ => {
            let id = id.strip_prefix('~').unwrap_or(&id);
            let Some(family) = infer(&format!("{id} {name}")) else {
                return Ok(utf16_string(&provider));
            };
            family
        }
    };
    Ok(family.into())
}
