use std::fmt::Write as _;

use crate::{
    Art, ClassDefs, Role,
    css_colors::NAMED_COLORS,
    labels::{trim, whitespace},
};

const OSC8: &str = "\x1b]8;;";
const ST: &str = "\x1b\\";

#[derive(Clone, Copy)]
pub struct AnsiTheme<'a> {
    pub border: Option<&'a str>,
    pub text: Option<&'a str>,
    pub edge: Option<&'a str>,
    pub edge_label: Option<&'a str>,
    pub title: Option<&'a str>,
    pub none: Option<&'a str>,
}

pub const DEFAULT_THEME: AnsiTheme<'static> = AnsiTheme {
    border: Some("2"),
    text: None,
    edge: Some("36"),
    edge_label: Some("2;36"),
    title: Some("1"),
    none: None,
};

#[derive(Default)]
struct ClassStyle {
    fill: Option<u32>,
    stroke: Option<u32>,
    color: Option<u32>,
    bold: bool,
}

fn normalize_color(v: &str) -> Option<u32> {
    let s = trim(v).to_lowercase();
    if let Some(hex) = s.strip_prefix('#')
        && hex.bytes().all(|c| c.is_ascii_hexdigit())
    {
        let rgb = u32::from_str_radix(hex, 16).ok()?;
        match hex.len() {
            3 => {
                return Some(
                    (((rgb >> 8) * 17) << 16) | ((((rgb >> 4) & 15) * 17) << 8) | ((rgb & 15) * 17),
                );
            }
            6 => return Some(rgb),
            _ => (),
        }
    }
    if let Some(rgb) = s.strip_prefix("rgb(").or_else(|| s.strip_prefix("rgba("))
        && let Some(color) = rgb_channels(rgb)
    {
        return Some(color);
    }
    NAMED_COLORS
        .binary_search_by_key(&s.as_str(), |&(name, _)| name)
        .ok()
        .map(|i| NAMED_COLORS[i].1)
}

fn rgb_channels(mut rest: &str) -> Option<u32> {
    let mut color = 0;
    for i in 0..3 {
        rest = rest.trim_start_matches(whitespace);
        let len = rest.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 {
            return None;
        }
        let component = rest[..len].parse::<u32>().unwrap_or(u32::MAX).min(255);
        color = (color << 8) | component;
        if i < 2 {
            rest = rest[len..]
                .trim_start_matches(whitespace)
                .strip_prefix(',')?;
        }
    }
    Some(color)
}

fn class_style(classes: &[String], defs: &ClassDefs) -> ClassStyle {
    let mut style = ClassStyle::default();
    for name in classes {
        if let Some(props) = defs.get(name) {
            for (key, value) in props {
                let slot = match key.as_str() {
                    "fill" => &mut style.fill,
                    "stroke" => &mut style.stroke,
                    "color" => &mut style.color,
                    "font-weight" => {
                        style.bold = matches!(trim(value), "bold" | "bolder");
                        continue;
                    }
                    _ => continue,
                };
                if let Some(color) = normalize_color(value) {
                    *slot = Some(color);
                }
            }
        }
    }
    style
}

fn rgb(color: u32) -> (u32, u32, u32) {
    (color >> 16, (color >> 8) & 255, color & 255)
}

fn contrast_on(fill: u32) -> u32 {
    let (r, g, b) = rgb(fill);
    if r * 299 + g * 587 + b * 114 >= 128_000 {
        0
    } else {
        0xffffff
    }
}

fn class_sgr(st: &ClassStyle, role: Role, fallback: Option<&str>, out: &mut String) {
    if st.bold {
        out.push('1');
    }
    let fg = match role {
        Role::Border => st.stroke.or(st.color),
        Role::Edge => None,
        _ => st.color,
    };
    let backed = fg.or_else(|| st.fill.map(contrast_on));
    if backed.is_none() && st.fill.is_none() {
        if let Some(fallback) = fallback {
            if !out.is_empty() {
                out.push(';');
            }
            out.push_str(fallback);
        }
        return;
    }
    for (code, color) in [(38, backed), (48, st.fill)] {
        if let Some(color) = color {
            if !out.is_empty() {
                out.push(';');
            }
            let (r, g, b) = rgb(color);
            let _ = write!(out, "{code};2;{r};{g};{b}");
        }
    }
}

pub fn to_ansi(art: &Art, theme: AnsiTheme<'_>) -> Vec<String> {
    ansi_with_links(art, theme, |_| true)
}

pub(crate) fn ansi_with_links(
    art: &Art,
    theme: AnsiTheme<'_>,
    link: impl Fn(Role) -> bool,
) -> Vec<String> {
    let mut styles = std::collections::HashMap::<&[String], ClassStyle>::new();
    let mut params = String::new();
    art.styled
        .iter()
        .map(|row| {
            let mut out = String::new();
            for span in row {
                let fallback = match span.role {
                    Role::Border => theme.border,
                    Role::Text => theme.text,
                    Role::Edge => theme.edge,
                    Role::EdgeLabel => theme.edge_label,
                    Role::Title => theme.title,
                    Role::None => theme.none,
                };
                params.clear();
                if let Some(classes) = span.classes.as_deref() {
                    let style = styles
                        .entry(classes)
                        .or_insert_with(|| class_style(classes, &art.class_defs));
                    class_sgr(style, span.role, fallback, &mut params);
                } else if let Some(fallback) = fallback {
                    params.push_str(fallback);
                }
                let href = span
                    .href
                    .as_deref()
                    .filter(|href| link(span.role) && !href.contains(char::is_control));
                if let Some(href) = href {
                    let _ = write!(out, "{OSC8}{href}{ST}");
                }
                if !params.is_empty() || fallback == Some("") {
                    let _ = write!(out, "\x1b[{params}m{}\x1b[0m", span.text);
                } else {
                    out.push_str(&span.text);
                }
                if href.is_some() {
                    let _ = write!(out, "{OSC8}{ST}");
                }
            }
            out
        })
        .collect()
}
