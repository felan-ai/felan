use serde_json::{Value, json};

fn encode(v: &Value) -> String {
    felan_json::to_string(v).replace('<', "\\u003c")
}

fn preview(text: &str) -> String {
    let mut units = 0;
    let mut preview = text;
    let mut high = None;
    for (offset, ch) in text.char_indices() {
        if units + ch.len_utf16() > 40_000 {
            preview = &text[..offset];
            if units == 39_999 {
                high = Some(ch.encode_utf16(&mut [0; 2])[0]);
            }
            break;
        }
        units += ch.len_utf16();
    }
    let mut bounded = encode(&json!({"_felanTruncated":true,"preview":preview}));
    if let Some(unit) = high {
        // JSON.stringify escapes the unpaired high surrogate at the slice boundary.
        bounded.insert_str(bounded.len() - 2, &format!("\\u{unit:04x}"));
    }
    bounded
}

pub(crate) fn formatted(
    status: u16,
    data: Value,
    response_truncated: bool,
    key: &str,
) -> (String, bool) {
    let mut payload = json!({"status":status});
    payload["data"] = data;
    if response_truncated {
        payload["responseTruncated"] = Value::Bool(true);
    }
    let encoded = encode(&json!(key));
    let mut text = encode(&payload);
    for key in [key, &encoded[1..encoded.len() - 1]] {
        if text.contains(key) {
            text = text.replace(key, "[redacted]");
        }
    }
    let truncated = text.encode_utf16().take(50_001).count() > 50_000;
    let text = if truncated { preview(&text) } else { text };
    (
        format!(
            "<untrusted_felan_api_content encoding=\"json\">\n{text}\n</untrusted_felan_api_content>"
        ),
        truncated || response_truncated,
    )
}
