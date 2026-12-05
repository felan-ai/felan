use crate::fixed;

pub fn format_count(value: f64) -> String {
    let abs = value.abs();
    if abs < 1000.0 {
        return integer(value);
    }
    let units = ["", "K", "M", "B", "T"];
    let mut i = [1e3, 1e6, 1e9, 1e12]
        .iter()
        .take_while(|n| abs >= **n)
        .count();
    let mut digits = rounded_decimal(abs, 1 - 3 * i as i32);
    if digits == "10000" && i + 1 < units.len() {
        i += 1;
        digits = "10".into();
    }
    let text = decimal_group(&digits, 1);
    format!(
        "{}{}{}",
        if value < 0.0 { "-" } else { "" },
        text.strip_suffix(".0").unwrap_or(&text),
        units[i]
    )
}

pub fn integer(value: f64) -> String {
    let digits = rounded_decimal(value.abs(), 0);
    format!(
        "{}{}",
        if value.is_sign_negative() { "-" } else { "" },
        decimal_group(&digits, 0)
    )
}

pub(crate) fn rounded_decimal(abs: f64, power: i32) -> String {
    let s = felan_json::number_to_string(abs);
    let (mantissa, exp) = s.split_once('e').map_or((s.as_str(), 0), |(m, e)| {
        (m, e.parse::<i32>().unwrap_or_default())
    });
    let point = mantissa.find('.').unwrap_or(mantissa.len()) as i32 + exp + power;
    if point < 0 {
        return "0".into();
    }
    let digits = mantissa.replace('.', "");
    let point = point as usize;
    let mut rounded = digits.as_bytes()[..point.min(digits.len())].to_vec();
    rounded.resize(point, b'0');
    if digits.as_bytes().get(point).is_some_and(|d| *d >= b'5') {
        let carry = rounded.iter_mut().rev().all(|d| {
            if *d == b'9' {
                *d = b'0';
                true
            } else {
                *d += 1;
                false
            }
        });
        if carry {
            rounded.insert(0, b'1');
        }
    }
    let result = String::from_utf8_lossy(&rounded);
    let trimmed = result.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}

pub(crate) fn decimal_group(digits: &str, decimals: usize) -> String {
    let padded = format!("{digits:0>width$}", width = decimals + 1);
    let (whole, fraction) = padded.split_at(padded.len() - decimals);
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if decimals != 0 {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

pub fn money(n: f64) -> String {
    if n == 0.0 {
        return "$0.00".into();
    }
    let digits = if n.abs() >= 1.0 {
        2
    } else if n.abs() >= 0.01 {
        3
    } else {
        6
    };
    format!(
        "{}${}",
        if n < 0.0 { "−" } else { "" },
        fixed(n.abs(), digits)
    )
}

pub fn minutes(n: f64) -> String {
    let rounded = (n + 0.5).floor() as i64;
    if rounded < 60 {
        format!("{rounded}m")
    } else if rounded % 60 == 0 {
        format!("{}h", rounded / 60)
    } else {
        format!("{}h {}m", rounded / 60, rounded % 60)
    }
}

pub fn percent(ratio: f64) -> String {
    format!(
        "{}%",
        fixed(
            if ratio.is_finite() {
                ratio * 100.0
            } else {
                0.0
            },
            1
        )
    )
}

pub fn bar(n: f64, maximum: f64, width: usize) -> String {
    const EIGHTHS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    if maximum <= 0.0 || n <= 0.0 {
        return " ".repeat(width);
    }
    let eighths = ((n / maximum).min(1.0) * width as f64 * 8.0).round() as usize;
    let (full, rest) = (eighths / 8, eighths % 8);
    format!(
        "{}{}{}",
        "█".repeat(full),
        EIGHTHS[rest],
        " ".repeat(width - full - usize::from(rest > 0))
    )
}

pub fn sparkline(values: &[f64], width: usize) -> String {
    const SPARKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let max = values.iter().copied().fold(0.0, f64::max);
    let at = |n: f64| {
        SPARKS[if max > 0.0 {
            (n / max * 7.0).round() as usize
        } else {
            0
        }]
    };
    if values.len() <= width {
        values.iter().map(|n| at(*n)).collect()
    } else {
        (0..width)
            .map(|i| {
                at(
                    values[i * values.len() / width..(i + 1) * values.len() / width]
                        .iter()
                        .copied()
                        .fold(0.0, f64::max),
                )
            })
            .collect()
    }
}

pub fn heat(sessions: f64) -> &'static str {
    if sessions <= 0.0 {
        "·"
    } else if sessions <= 2.0 {
        "░"
    } else if sessions <= 5.0 {
        "▒"
    } else if sessions <= 10.0 {
        "▓"
    } else {
        "█"
    }
}

pub fn hour_labels(width: usize) -> String {
    let mut cells = vec![' '; width];
    for (i, label) in ["00", "06", "12", "18"].iter().enumerate() {
        let position = (i * width + 2) / 4;
        for (i, c) in label.chars().enumerate() {
            if let Some(cell) = cells.get_mut(position + i) {
                *cell = c;
            }
        }
    }
    cells.into_iter().collect()
}
