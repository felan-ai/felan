use serde_json::Value;

const OPTIONS: &str = "// @options:";
const FIELDS: &str = "`max_output_tokens` and `timeout_ms`";
const MAX_TIMEOUT: u64 = 2_147_483_647;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
pub(crate) const DEFAULT_OUTPUT_TOKENS: u64 = 10_000;

pub(crate) struct Source<'a> {
    pub code: &'a str,
    pub timeout_ms: Option<u64>,
    pub max_output_tokens: u64,
}

fn blank(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn integer(value: &Value) -> Option<u64> {
    let n = value.as_f64()?;
    (n >= 0. && n <= MAX_SAFE_INTEGER as f64 && n.fract() == 0.).then_some(n as u64)
}

pub(crate) fn parse(input: &str) -> Result<Source<'_>, String> {
    if input.trim_matches(blank).is_empty() {
        return Err("Expected JavaScript source text (non-empty). Provide JS only, optionally with a first line `// @options: {\"max_output_tokens\": 1000}`.".into());
    }
    let mut lines = input.split('\n');
    let first = lines.next().unwrap_or_default().trim_start_matches(blank);
    if let Some(line) = lines.position(|line| line.trim_start_matches(blank).starts_with(OPTIONS)) {
        return Err(format!(
            "The {OPTIONS} line must be the first line of the input; found one on line {}",
            line + 2
        ));
    }
    let mut source = Source {
        code: input,
        timeout_ms: None,
        max_output_tokens: DEFAULT_OUTPUT_TOKENS,
    };
    let Some(options) = first.strip_prefix(OPTIONS) else {
        return Ok(source);
    };
    source.code = input.find('\n').map_or("", |p| &input[p..]);
    if source.code.trim_matches(blank).is_empty() {
        return Err(
            "The @options line must be followed by JavaScript source on subsequent lines".into(),
        );
    }
    let options = options.trim_matches(blank);
    let object_error = || format!("@options must be a JSON object with supported fields {FIELDS}");
    if options.is_empty() {
        return Err(object_error());
    }
    let json = felan_json::parse(options).map_err(|error| {
        format!("@options must be valid JSON with supported fields {FIELDS}: {error}")
    })?;
    let object = json.as_object().ok_or_else(object_error)?;
    for key in object.keys() {
        if !matches!(key.as_str(), "max_output_tokens" | "timeout_ms") {
            return Err(format!("@options only supports {FIELDS}; got `{key}`"));
        }
    }
    if let Some(value) = object.get("max_output_tokens") {
        source.max_output_tokens = integer(value)
            .ok_or("@options field `max_output_tokens` must be a non-negative safe integer")?;
    }
    if let Some(value) = object.get("timeout_ms") {
        source.timeout_ms = Some(
            integer(value)
                .filter(|n| (1..=MAX_TIMEOUT).contains(n))
                .ok_or_else(|| {
                    format!(
                        "@options field `timeout_ms` must be a positive integer up to {MAX_TIMEOUT}"
                    )
                })?,
        );
    }
    Ok(source)
}
