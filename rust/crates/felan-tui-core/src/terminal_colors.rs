pub use crate::oklab::RgbColor;
use crate::utils::js_whitespace;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalColorScheme {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OscColorTarget {
    Foreground,
    Background,
    Palette(u16),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OscColorResponse {
    pub target: OscColorTarget,
    pub rgb: Option<RgbColor>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerminalColors {
    pub foreground: Option<RgbColor>,
    pub background: Option<RgbColor>,
    pub palette: Option<[RgbColor; 16]>,
}

fn osc_channel(channel: &str) -> Option<f64> {
    if channel.is_empty() || !channel.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = if channel.len() <= 16 {
        u64::from_str_radix(channel, 16).ok()? as f64
    } else {
        channel.chars().fold(0.0, |sum, c| {
            sum * 16.0 + f64::from(c.to_digit(16).unwrap_or_default())
        })
    };
    Some((value / (16_f64.powf(channel.len() as f64) - 1.0) * 255.0).round())
}

fn parse_osc_value(value: &str) -> Option<RgbColor> {
    let value = value.trim_matches(js_whitespace);
    if let Some(hex) = value.strip_prefix('#') {
        if !matches!(hex.len(), 6 | 12) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = hex.len() / 3;
        return Some(RgbColor {
            r: osc_channel(&hex[..n])?,
            g: osc_channel(&hex[n..2 * n])?,
            b: osc_channel(&hex[2 * n..])?,
        });
    }
    let value = if value
        .get(..4)
        .is_some_and(|s| s.eq_ignore_ascii_case("rgb:"))
    {
        &value[4..]
    } else if value
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("rgba:"))
    {
        &value[5..]
    } else {
        value
    };
    let mut channels = value.split('/');
    Some(RgbColor {
        r: osc_channel(channels.next()?)?,
        g: osc_channel(channels.next()?)?,
        b: osc_channel(channels.next()?)?,
    })
}

pub fn parse_osc_color_response(data: &str) -> Option<OscColorResponse> {
    let data = data.strip_prefix("\x1b]")?;
    let data = data
        .strip_suffix('\x07')
        .or_else(|| data.strip_suffix("\x1b\\"))?;
    let (selector, color) = data.split_once(';')?;
    let (target, color) = match selector {
        "10" => (OscColorTarget::Foreground, color),
        "11" => (OscColorTarget::Background, color),
        "4" => {
            let (index, color) = color.split_once(';')?;
            if !(1..=3).contains(&index.len()) || !index.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (OscColorTarget::Palette(index.parse().ok()?), color)
        }
        _ => return None,
    };
    if color.contains(['\x07', '\x1b']) {
        return None;
    }
    Some(OscColorResponse {
        target,
        rgb: parse_osc_value(color),
    })
}

pub fn parse_terminal_color_scheme_report(mut data: &str) -> Option<TerminalColorScheme> {
    let mut scheme = None;
    while !data.is_empty() {
        let rest = data.strip_prefix("\x1b[?997;")?;
        if let Some(next) = rest.strip_prefix("1n") {
            scheme = Some(TerminalColorScheme::Dark);
            data = next;
        } else {
            data = rest.strip_prefix("2n")?;
            scheme = Some(TerminalColorScheme::Light);
        }
    }
    scheme
}
