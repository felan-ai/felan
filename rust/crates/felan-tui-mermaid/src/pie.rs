use crate::{
    Art, Role,
    canvas::Canvas,
    graph::MAX_NODES,
    labels::{clean_label, fit_label, trim, words},
    statements::first_word,
    string_width,
};

const BAR_WIDTH: usize = 20;
const EIGHTHS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];

pub(crate) fn render(statements: &[&str]) -> Option<Art> {
    let header: Vec<_> = words(statements[0]).collect();
    let show_data = header.iter().any(|w| w.eq_ignore_ascii_case("showdata"));
    let mut title = header
        .iter()
        .position(|w| w.eq_ignore_ascii_case("title"))
        .map(|i| header[i + 1..].join(" "))
        .filter(|s| !s.is_empty());
    let mut slices = Vec::new();
    let mut warnings = Vec::new();
    for &st in &statements[1..] {
        let first = first_word(st);
        if first.eq_ignore_ascii_case("title") {
            let text = trim(&st[first.len()..]);
            title = (!text.is_empty()).then(|| text.into());
            continue;
        }
        if let Some(slice) = parse_slice(st) {
            if slices.len() >= MAX_NODES {
                warnings.push(format!(
                    "diagram truncated: slice cap ({MAX_NODES}) reached"
                ));
                break;
            }
            slices.push(slice);
        } else {
            warnings.push(format!("dropped, unreadable statement: \"{st}\""));
        }
    }
    let label_w = slices.iter().map(|(s, _)| string_width(s)).max()?;
    let total: f64 = slices.iter().map(|(_, v)| v).sum();
    let rows: Vec<_> = slices
        .into_iter()
        .map(|(label, value)| {
            let share = if total == 0.0 { 0.0 } else { value / total };
            let pct = format!("{}%", (share * 100.0).round() as u32);
            let data = if show_data {
                format!("  ({})", felan_json::number_to_string(value))
            } else {
                String::new()
            };
            (label, value, share, format!("{pct:>4}{data}"))
        })
        .collect();
    let bar_x = label_w + 2;
    let suffix_x = bar_x + BAR_WIDTH + 1;
    let w = suffix_x + rows.iter().map(|r| string_width(&r.3)).max()?;
    let top = usize::from(title.is_some());
    let mut canvas = Canvas::new(w, top + rows.len());
    if let Some(title) = title {
        canvas.text(
            &title,
            w.saturating_sub(string_width(&title)) / 2,
            0,
            Role::Title,
        );
    }
    for (i, (label, value, share, suffix)) in rows.into_iter().enumerate() {
        let y = top + i;
        canvas.text(&label, 0, y, Role::Text);
        let eighths = (share * BAR_WIDTH as f64 * 8.0).round() as usize;
        let mut bar = "█".repeat(eighths / 8);
        bar.push_str(EIGHTHS[eighths % 8]);
        if bar.is_empty() && value > 0.0 {
            bar.push('▏');
        }
        let bar_w = string_width(&bar);
        canvas.text(&bar, bar_x, y, Role::Edge);
        canvas.text(
            &"░".repeat(BAR_WIDTH - bar_w),
            bar_x + bar_w,
            y,
            Role::Border,
        );
        canvas.text(&suffix, suffix_x, y, Role::EdgeLabel);
    }
    let mut art = canvas.into_art();
    art.warnings = warnings;
    Some(art)
}

fn parse_slice(st: &str) -> Option<(String, f64)> {
    let mut quoted = false;
    let colon = st.char_indices().find_map(|(i, c)| {
        if c == '"' {
            quoted = !quoted;
        }
        (!quoted && c == ':').then_some(i)
    })?;
    let label = fit_label(&clean_label(&st[..colon]), 24).into_owned();
    let value = number(trim(&st[colon + 1..]))?;
    (!label.is_empty() && value.is_finite() && value >= 0.0).then_some((label, value))
}

fn number(s: &str) -> Option<f64> {
    if s.is_empty() {
        return Some(0.0);
    }
    for (prefix, radix) in [(['x', 'X'], 16), (['o', 'O'], 8), (['b', 'B'], 2)] {
        if let Some(digits) = s
            .strip_prefix('0')
            .and_then(|tail| tail.strip_prefix(prefix))
        {
            if digits.is_empty() {
                return None;
            }
            return radix_number(digits, radix);
        }
    }
    s.parse().ok()
}

fn radix_number(digits: &str, radix: u32) -> Option<f64> {
    let mut significant = 0u64;
    let mut bits = 0i32;
    let mut round_bit = false;
    let mut remainder = false;
    for digit in digits.chars() {
        let digit = digit.to_digit(radix)?;
        for shift in (0..radix.trailing_zeros()).rev() {
            let bit = digit >> shift & 1;
            if bits == 0 && bit == 0 {
                continue;
            }
            bits = bits.saturating_add(1);
            match bits {
                1..=53 => significant = (significant << 1) | u64::from(bit),
                54 => round_bit = bit != 0,
                _ => remainder |= bit != 0,
            }
        }
    }
    if round_bit && (remainder || significant & 1 != 0) {
        significant += 1;
    }
    Some(significant as f64 * 2f64.powi((bits - 53).max(0)))
}
