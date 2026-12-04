use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    #[default]
    Minimal,
    Powerline,
    Capsule,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Charset {
    #[default]
    Text,
    Unicode,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    pub style: Style,
    pub charset: Charset,
    pub auto_wrap: bool,
    #[serde(deserialize_with = "padding")]
    pub padding: usize,
}

fn padding<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
    let value = f64::deserialize(deserializer)?;
    if !(0.0..=4096.0).contains(&value) {
        return Err(serde::de::Error::custom("padding must be from 0 to 4096"));
    }
    Ok(value as usize)
}

impl Default for Display {
    fn default() -> Self {
        Self {
            style: Style::Minimal,
            charset: Charset::Text,
            auto_wrap: true,
            padding: 1,
        }
    }
}

pub(super) const NAMES: &[&str] = &[
    "directory",
    "git",
    "model",
    "session",
    "subscription",
    "savings",
    "context",
    "status",
    "version",
];
const COLORS: &[&str] = &[
    "warning",
    "critical",
    "muted",
    "extensionStatus1",
    "extensionStatus2",
    "extensionStatus3",
    "extensionStatus4",
];
const OPTIONS: &[(&str, &[&str])] = &[
    ("align", &["left", "right"]),
    ("style", &["full", "fish", "basename"]),
    ("type", &["cost", "tokens", "both", "breakdown"]),
    (
        "displayStyle",
        &["text", "bar", "blocks", "blocks-line", "dots"],
    ),
];
const FLAGS: &[&str] = &[
    "showSha",
    "showTag",
    "showTimeSinceCommit",
    "showUpstream",
    "showRepoName",
    "showPercentageOnly",
    "showTokensOnly",
    "showProviderName",
    "showReset",
    "showPercentage",
];
const NUMBERS: &[&str] = &["width", "warningThreshold", "criticalThreshold"];

#[derive(Clone, Debug)]
pub struct Config {
    pub display: Display,
    pub(super) lines: Vec<Vec<(String, Value)>>,
}

impl Config {
    pub fn new(display: Display, lines: &Value) -> Result<Self, String> {
        let lines = lines
            .as_array()
            .filter(|lines| lines.len() <= 32)
            .ok_or("must be an array of at most 32 lines")?;
        let mut result = Vec::with_capacity(lines.len());
        for (index, line) in lines.iter().enumerate() {
            let path = format!("lines[{index}]");
            if !line.is_object() {
                return Err(format!("{path} must be an object"));
            }
            let segments = line["segments"]
                .as_object()
                .ok_or_else(|| format!("{path}.segments must be an object"))?;
            let mut list = Vec::with_capacity(segments.len());
            for (name, value) in segments {
                if !NAMES.contains(&name.as_str()) {
                    return Err(format!("{path}.segments contains unknown segment: {name}"));
                }
                validate(value, &format!("{path}.segments.{name}"))?;
                list.push((name.clone(), value.clone()));
            }
            result.push(list);
        }
        Ok(Self {
            display,
            lines: result,
        })
    }
}

impl Default for Config {
    fn default() -> Self {
        use serde_json::json;
        Self {
            display: Display::default(),
            lines: vec![
                vec![
                    ("directory".into(), json!({"style": "fish"})),
                    ("git".into(), json!({"showSha": false})),
                    ("savings".into(), json!({"align": "right"})),
                ],
                vec![
                    (
                        "context".into(),
                        json!({"displayStyle": "text", "showTokensOnly": true}),
                    ),
                    ("session".into(), json!({"type": "cost"})),
                    (
                        "subscription".into(),
                        json!({"showProviderName": false, "showReset": true}),
                    ),
                    ("model".into(), json!({"align": "right"})),
                ],
                vec![("status".into(), json!({}))],
            ],
        }
    }
}

fn validate(value: &Value, path: &str) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("{path} must be an object"))?;
    for key in object.keys().map(String::as_str) {
        if !matches!(key, "colorKey" | "enabled")
            && !OPTIONS.iter().any(|(option, _)| *option == key)
            && !FLAGS.contains(&key)
            && !NUMBERS.contains(&key)
        {
            return Err(format!("{path} contains unknown field: {key}"));
        }
    }
    if let Some(color) = value.get("colorKey")
        && !color
            .as_str()
            .is_some_and(|c| NAMES.contains(&c) || COLORS.contains(&c))
    {
        return Err(format!("{path}.colorKey is invalid"));
    }
    if value.get("enabled").is_some_and(|v| !v.is_boolean()) {
        return Err(format!("{path}.enabled must be a boolean"));
    }
    for (field, choices) in OPTIONS {
        if value
            .get(field)
            .is_some_and(|v| !v.as_str().is_some_and(|s| choices.contains(&s)))
        {
            return Err(format!("{path}.{field} is invalid"));
        }
    }
    for field in FLAGS {
        if value.get(field).is_some_and(|v| !v.is_boolean()) {
            return Err(format!("{path}.{field} must be a boolean"));
        }
    }
    for field in NUMBERS {
        if value
            .get(field)
            .is_some_and(|v| !v.as_f64().is_some_and(f64::is_finite))
        {
            return Err(format!("{path}.{field} must be a finite number"));
        }
    }
    if value["width"]
        .as_f64()
        .is_some_and(|n| !(0.0..=4096.0).contains(&n))
    {
        return Err(format!("{path}.width must be from 0 to 4096"));
    }
    Ok(())
}
