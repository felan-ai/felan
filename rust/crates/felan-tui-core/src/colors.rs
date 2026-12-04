use std::{f64::consts::PI, sync::LazyLock};

use regex::Regex;

pub use crate::oklab::{OkhslChannels, RgbColor};
use crate::oklab::{
    linear_srgb_to_rgb, normalized_hue, okhsl_to_rgb, oklab_to_linear_srgb, rgb_to_okhsl,
    rgb_to_oklab, v8_hypot,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    Indexed(u8),
    Rgb(RgbColor),
    Oklch(OklchChannels),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OklchChannels {
    pub l: f64,
    pub c: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalColorMode {
    Ansi256,
    TrueColor,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ColorMixSpace {
    #[default]
    Oklch,
    Srgb,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextStyle {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub attributes: TextAttributes,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TextAttributes {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub strikethrough: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum ColorInput<'a> {
    Number(f64),
    Text(&'a str),
}
impl From<f64> for ColorInput<'_> {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}
impl<'a> From<&'a str> for ColorInput<'a> {
    fn from(value: &'a str) -> Self {
        Self::Text(value)
    }
}

fn finite(value: f64, name: &str) -> Result<(), String> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(format!("{name} must be finite"))
    }
}

fn number(value: f64) -> String {
    if value.is_nan() {
        "NaN".into()
    } else if value == f64::INFINITY {
        "Infinity".into()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".into()
    } else {
        felan_json::number_to_string(value)
    }
}

fn within(value: f64, name: &str, max: u8) -> Result<(), String> {
    if !(0.0..=f64::from(max)).contains(&value) {
        return Err(format!(
            "{name} must be between 0 and {max}: {}",
            number(value)
        ));
    }
    Ok(())
}

pub fn indexed_color(index: f64) -> Result<Color, String> {
    if !index.is_finite() || index.trunc() != index || !(0.0..=255.0).contains(&index) {
        return Err(format!(
            "ANSI color index must be an integer from 0 to 255: {}",
            number(index)
        ));
    }
    Ok(Color::Indexed(index as u8))
}

pub fn rgb_color(r: f64, g: f64, b: f64) -> Result<Color, String> {
    for (name, value) in [("r", r), ("g", g), ("b", b)] {
        finite(value, name)?;
        within(value, name, 255)?;
    }
    Ok(Color::Rgb(RgbColor { r, g, b }))
}

pub fn oklch_color(l: f64, c: f64, h: f64) -> Result<Color, String> {
    finite(l, "l")?;
    finite(c, "c")?;
    finite(h, "h")?;
    within(l, "l", 1)?;
    if c < 0.0 {
        return Err(format!("c must not be negative: {}", number(c)));
    }
    Ok(Color::Oklch(OklchChannels {
        l,
        c,
        h: normalized_hue(h),
    }))
}

pub fn okhsl_color(h: f64, s: f64, l: f64) -> Result<Color, String> {
    finite(h, "h")?;
    finite(s, "s")?;
    finite(l, "l")?;
    within(s, "s", 1)?;
    within(l, "l", 1)?;
    let RgbColor { r, g, b } = okhsl_to_rgb(h, s, l);
    rgb_color(r, g, b)
}

const NUMBER: &str = r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:e[+-]?[0-9]+)?";
const SPACE: &str = r"[\x09-\x0d\x20\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";
static OKLCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^oklch\({SPACE}*({NUMBER})(%)?{SPACE}+({NUMBER}){SPACE}+({NUMBER})(?:deg)?{SPACE}*\)$"
    ))
    .expect("fixed OKLCH pattern")
});
static OKHSL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)^okhsl\({SPACE}*({NUMBER})(?:deg)?{SPACE}+({NUMBER})(%)?{SPACE}+({NUMBER})(%)?{SPACE}*\)$")).expect("fixed OKHSL pattern")
});

pub fn parse_color<'a>(input: impl Into<ColorInput<'a>>) -> Result<Color, String> {
    let value = match input.into() {
        ColorInput::Number(n) => return indexed_color(n),
        ColorInput::Text(s) => s,
    };
    if let Some(hex) = value.strip_prefix('#')
        && matches!(hex.len(), 3 | 6)
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let raw = u32::from_str_radix(hex, 16).expect("validated hexadecimal color");
        let [r, g, b] = if hex.len() == 3 {
            [raw >> 8, (raw >> 4) & 15, raw & 15].map(|n| n * 17)
        } else {
            [raw >> 16, (raw >> 8) & 255, raw & 255]
        };
        return rgb_color(r.into(), g.into(), b.into());
    }
    fn numeric(c: &regex::Captures<'_>, index: usize) -> f64 {
        c[index].parse().expect("validated decimal")
    }
    fn fractional(c: &regex::Captures<'_>, index: usize) -> f64 {
        numeric(c, index)
            / if c.get(index + 1).is_some() {
                100.0
            } else {
                1.0
            }
    }
    if let Some(c) = OKLCH.captures(value) {
        return oklch_color(fractional(&c, 1), numeric(&c, 3), numeric(&c, 4));
    }
    if let Some(c) = OKHSL.captures(value) {
        return okhsl_color(numeric(&c, 1), fractional(&c, 2), fractional(&c, 4));
    }
    Err(format!("Invalid color value: {value}"))
}

const BASIC_COLORS: [[u8; 3]; 16] = [
    [0, 0, 0],
    [128, 0, 0],
    [0, 128, 0],
    [128, 128, 0],
    [0, 0, 128],
    [128, 0, 128],
    [0, 128, 128],
    [192, 192, 192],
    [128, 128, 128],
    [255, 0, 0],
    [0, 255, 0],
    [255, 255, 0],
    [0, 0, 255],
    [255, 0, 255],
    [0, 255, 255],
    [255, 255, 255],
];
const CUBE: [f64; 6] = [0.0, 95.0, 135.0, 175.0, 215.0, 255.0];
const GRAY: [f64; 24] = [
    8.0, 18.0, 28.0, 38.0, 48.0, 58.0, 68.0, 78.0, 88.0, 98.0, 108.0, 118.0, 128.0, 138.0, 148.0,
    158.0, 168.0, 178.0, 188.0, 198.0, 208.0, 218.0, 228.0, 238.0,
];

fn rgb([r, g, b]: [f64; 3]) -> RgbColor {
    RgbColor { r, g, b }
}

pub fn color_to_rgb(color: Color) -> RgbColor {
    match color {
        Color::Indexed(i @ 0..=15) => rgb(BASIC_COLORS[i as usize].map(f64::from)),
        Color::Indexed(i @ 16..=231) => {
            let i = (i - 16) as usize;
            rgb([CUBE[i / 36], CUBE[i % 36 / 6], CUBE[i % 6]])
        }
        Color::Indexed(i) => rgb([GRAY[(i - 232) as usize]; 3]),
        Color::Rgb(color) => color,
        Color::Oklch(OklchChannels { l, c, h }) => {
            let angle = h * PI / 180.0;
            let (sin, cos) = (libm::sin(angle), libm::cos(angle));
            let linear = |c| oklab_to_linear_srgb([l, c * cos, c * sin]);
            let in_gamut =
                |channels: &[f64; 3]| channels.iter().all(|x| (-1e-7..=1.0 + 1e-7).contains(x));
            let direct = linear(c);
            if in_gamut(&direct) {
                return linear_srgb_to_rgb(direct);
            }
            let (mut low, mut high, mut result) = (0.0, c, linear(0.0));
            for _ in 0..20 {
                let c = (low + high) / 2.0;
                let candidate = linear(c);
                if in_gamut(&candidate) {
                    low = c;
                    result = candidate;
                } else {
                    high = c;
                }
            }
            linear_srgb_to_rgb(result)
        }
    }
}

pub fn color_to_oklch(color: Color) -> OklchChannels {
    if let Color::Oklch(c) = color {
        return c;
    }
    let [l, a, b] = rgb_to_oklab(color_to_rgb(color));
    OklchChannels {
        l,
        c: v8_hypot(a, b),
        h: (libm::atan2(b, a) * 180.0 / PI + 360.0) % 360.0,
    }
}

pub fn color_to_okhsl(color: Color) -> OkhslChannels {
    rgb_to_okhsl(color_to_rgb(color))
}

pub fn color_to_hex(color: Color) -> String {
    let RgbColor { r, g, b } = color_to_rgb(color);
    format!(
        "#{:02x}{:02x}{:02x}",
        r.round() as u8,
        g.round() as u8,
        b.round() as u8
    )
}

pub fn mix_colors(
    first: Color,
    second: Color,
    amount: f64,
    space: ColorMixSpace,
) -> Result<Color, String> {
    finite(amount, "amount")?;
    within(amount, "amount", 1)?;
    let mix = |a, b| a + (b - a) * amount;
    if space == ColorMixSpace::Srgb {
        let a = color_to_rgb(first);
        let b = color_to_rgb(second);
        return rgb_color(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b));
    }
    let a = color_to_oklch(first);
    let b = color_to_oklch(second);
    let h1 = if a.c < 1e-7 { b.h } else { a.h };
    let h2 = if b.c < 1e-7 { h1 } else { b.h };
    let delta = ((h2 - h1 + 540.0) % 360.0) - 180.0;
    oklch_color(mix(a.l, b.l), mix(a.c, b.c), h1 + delta * amount)
}

fn closest(values: &[f64], target: f64) -> usize {
    let (mut index, mut distance) = (0, f64::INFINITY);
    for (i, value) in values.iter().enumerate() {
        let new = (target - value).abs();
        if new < distance {
            index = i;
            distance = new;
        }
    }
    index
}

fn rgb_to_ansi256(RgbColor { r, g, b }: RgbColor) -> usize {
    let [ri, gi, bi] = [r, g, b].map(|val| closest(&CUBE, val));
    let gray_offset = closest(&GRAY, (0.299 * r + 0.587 * g + 0.114 * b).round());
    let gray_value = GRAY[gray_offset];
    let distance = |r2, g2, b2| {
        let (r, g, b) = (r - r2, g - g2, b - b2);
        r * r * 0.299 + g * g * 0.587 + b * b * 0.114
    };
    if r.max(g).max(b) - r.min(g).min(b) < 10.0
        && distance(gray_value, gray_value, gray_value) < distance(CUBE[ri], CUBE[gi], CUBE[bi])
    {
        232 + gray_offset
    } else {
        16 + 36 * ri + 6 * gi + bi
    }
}

fn color_ansi(color: Color, mode: TerminalColorMode, channel: u8) -> String {
    if let Color::Indexed(index) = color {
        return format!("\x1b[{channel};5;{index}m");
    }
    let rgb = color_to_rgb(color);
    if mode == TerminalColorMode::TrueColor {
        return format!(
            "\x1b[{channel};2;{};{};{}m",
            rgb.r.round() as u8,
            rgb.g.round() as u8,
            rgb.b.round() as u8
        );
    }
    format!("\x1b[{channel};5;{}m", rgb_to_ansi256(rgb))
}

pub fn foreground_ansi(color: Color, mode: TerminalColorMode) -> String {
    color_ansi(color, mode, 38)
}
pub fn background_ansi(color: Color, mode: TerminalColorMode) -> String {
    color_ansi(color, mode, 48)
}

pub fn style_text(text: &str, style: TextStyle, mode: TerminalColorMode) -> String {
    let fg = style.fg.map(|color| foreground_ansi(color, mode));
    let bg = style.bg.map(|color| background_ansi(color, mode));
    style_text_with_ansi(text, fg.as_deref(), bg.as_deref(), style.attributes)
}

pub fn style_text_with_ansi(
    text: &str,
    fg: Option<&str>,
    bg: Option<&str>,
    attrs: TextAttributes,
) -> String {
    let fg = fg.unwrap_or("");
    let bg = bg.unwrap_or("");
    let mut result = String::new();
    result.push_str(fg);
    result.push_str(bg);
    let codes = [
        (attrs.bold, "\x1b[1m", ""),
        (attrs.dim, "\x1b[2m", ""),
        (attrs.bold || attrs.dim, "", "\x1b[22m"),
        (attrs.italic, "\x1b[3m", "\x1b[23m"),
        (attrs.underline, "\x1b[4m", "\x1b[24m"),
        (attrs.inverse, "\x1b[7m", "\x1b[27m"),
        (attrs.strikethrough, "\x1b[9m", "\x1b[29m"),
    ];
    for (_, open, _) in codes.iter().filter(|(valid, _, _)| *valid) {
        result.push_str(open);
    }
    result.push_str(text);
    for (_, _, close) in codes.iter().rev().filter(|(valid, _, _)| *valid) {
        result.push_str(close);
    }
    if !bg.is_empty() {
        result.push_str("\x1b[49m");
    }
    if !fg.is_empty() {
        result.push_str("\x1b[39m");
    }
    result
}
