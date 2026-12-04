mod charts;
mod document;
pub mod insights;
pub mod plan_review;
pub mod powerline;
pub mod processes;
pub mod prompt_history;
pub mod savings;
pub mod tasks;

/// The first argument is the action id, or `None` for the action menu. The second is the item id.
pub type ActionSink = std::rc::Rc<dyn Fn(Option<&str>, Option<&str>)>;

fn text(value: &serde_json::Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn items(value: &serde_json::Value) -> &[serde_json::Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn fixed(value: f64, decimals: usize) -> String {
    let abs = value.abs();
    if !value.is_finite() || abs >= 1e21 {
        return felan_json::number_to_string(value);
    }
    // Round the exact binary value. Multiplying as f64 can create a decimal tie.
    let bits = abs.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let shift = biased.max(1) - 1023 - 52;
    let mantissa = (bits & ((1 << 52) - 1)) | if biased == 0 { 0 } else { 1 << 52 };
    let scale = 10_u128.pow(decimals as u32);
    let scaled = u128::from(mantissa) * scale;
    let rounded = match shift {
        0.. => scaled << shift,
        -127..=-1 => (scaled + (1 << (-shift - 1))) >> -shift,
        _ => 0,
    };
    let sign = if value < 0.0 { "-" } else { "" };
    if decimals == 0 {
        format!("{sign}{rounded}")
    } else {
        format!("{sign}{}.{:0decimals$}", rounded / scale, rounded % scale)
    }
}

fn key(data: &str, name: &str) -> bool {
    felan_tui_input::matches_key(data.as_bytes(), name)
}

fn clean(s: &str) -> String {
    felan_tui_core::utils::strip_terminal_sequences(s)
        .chars()
        .filter(|c| !matches!(c, '\x00'..='\x08' | '\x0b'..='\x1f' | '\x7f'..='\u{9f}'))
        .collect()
}

fn utf16_prefix(s: &str, max: usize) -> String {
    String::from_utf16_lossy(&s.encode_utf16().take(max).collect::<Vec<_>>())
}

fn clipped(s: &str, width: usize) -> String {
    if s.encode_utf16().count() > width {
        format!("{}…", utf16_prefix(s, width.saturating_sub(1)))
    } else {
        s.to_owned()
    }
}

fn cell(s: &str, width: usize) -> String {
    let mut s = clipped(s, width);
    s.extend(std::iter::repeat_n(
        ' ',
        width.saturating_sub(s.encode_utf16().count()),
    ));
    s
}

fn number(value: &serde_json::Value) -> f64 {
    value.as_f64().unwrap_or_default()
}

fn whitespace(c: char) -> bool {
    felan_tui_core::utils::is_whitespace_char(c.encode_utf8(&mut [0; 4]))
}

fn normalize_space(s: &str) -> String {
    s.split(whitespace)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
