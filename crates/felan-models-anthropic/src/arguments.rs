pub(crate) use felan_models::arguments::repair;

pub(crate) fn format_syntax_error(text: &str, e: &serde_json::Error) -> String {
    let line = e.line();
    let col = e.column();
    let prefix = text
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .collect::<String>();
    let rest = &text[prefix.len()..];
    let bytes = if e.is_eof() {
        rest.len()
    } else {
        col.saturating_sub(1).min(rest.len())
    };
    let bytes = rest.floor_char_boundary(bytes);
    let local = rest[..bytes].encode_utf16().count();
    let pos = prefix.encode_utf16().count() + local;
    let code = e.to_string();
    let what = if code.starts_with("key must be a string") {
        if text[..prefix.len() + bytes].trim_end().ends_with(',') {
            "Expected double-quoted property name in JSON"
        } else {
            "Expected property name or '}' in JSON"
        }
    } else if code.contains("parsing a string") {
        "Unterminated string in JSON"
    } else if code.starts_with("trailing characters") {
        "Unexpected non-whitespace character after JSON"
    } else if code.contains("parsing an object") && text.trim_end().ends_with('{') {
        "Expected property name or '}' in JSON"
    } else if code.contains("parsing an object") || code.starts_with("expected `,` or `}`") {
        "Expected ',' or '}' after property value in JSON"
    } else if code.contains("parsing a list") || code.starts_with("expected `,` or `]`") {
        "Expected ',' or ']' after array element in JSON"
    } else if code.starts_with("expected `:`") {
        "Expected ':' after property name in JSON"
    } else if e.is_eof() {
        return "Unexpected end of JSON input".into();
    } else if code.starts_with("expected ident")
        || code.starts_with("expected value")
        || code.starts_with("trailing comma")
    {
        if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
            return format!("\"{text}\" is not valid JSON");
        }
        let units = text.encode_utf16().collect::<Vec<_>>();
        let len = units.len();
        let (from, to) = if len <= 20 {
            (0, len)
        } else {
            (pos.saturating_sub(10), len.min(pos + 10))
        };
        let snippet = String::from_utf16_lossy(&units[from..to]);
        let token = rest[bytes..].chars().next().unwrap_or_default();
        return format!(
            "Unexpected token '{token}', {}\"{snippet}\"{} is not valid JSON",
            if from == 0 { "" } else { "..." },
            if to == len { "" } else { "..." }
        );
    } else {
        return code;
    };
    format!(
        "{what} at position {pos} (line {line} column {})",
        local + 1
    )
}
