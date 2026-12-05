use std::rc::Rc;

use felan_tui_core::{
    Component,
    colors::TerminalColorMode,
    terminal_colors::{RgbColor, TerminalColors},
};
use felan_tui_markdown::Markdown;
use felan_tui_view::theme::{self, Appearance, Theme, ThemeBg, ThemeColor, ThemeOptions};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Rgb {
    r: f64,
    g: f64,
    b: f64,
}

impl From<Rgb> for RgbColor {
    fn from(Rgb { r, g, b }: Rgb) -> Self {
        Self { r, g, b }
    }
}

#[derive(Deserialize)]
struct Colors {
    foreground: Option<Rgb>,
    background: Option<Rgb>,
    palette: Option<[Rgb; 16]>,
}

fn assert_value(actual: &Value, expected: &Value) -> Result<(), String> {
    if actual.is_object() && expected.is_object() {
        let expected = expected.as_object().unwrap();
        for (field, expected) in expected {
            assert_value(&actual[field], expected).map_err(|error| format!("{field}: {error}"))?;
        }
        return Ok(());
    }
    if let (Some(actual), Some(expected)) = (actual.as_array(), expected.as_array())
        && actual.len() == expected.len()
    {
        for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert_value(actual, expected).map_err(|error| format!("{index}: {error}"))?;
        }
        return Ok(());
    }
    let actual_bytes = felan_json::to_string(actual);
    let expected_bytes = felan_json::to_string(expected);
    if actual_bytes == expected_bytes {
        Ok(())
    } else {
        Err(format!("left {actual_bytes}, right {expected_bytes}"))
    }
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
}

fn probe(theme: &Theme, row: &Value, expected: &Value) -> Value {
    json!({
        "name": theme.name(),
        "appearance": match theme.appearance(Appearance::Dark) { Appearance::Dark => "dark", Appearance::Light => "light" },
        "fg": expected["fg"].as_array().unwrap().iter().map(|entry| {
            let token = ThemeColor::from_name(entry[0].as_str().unwrap()).unwrap();
            json!([token.name(), theme.fg_ansi(token), theme.fg(token, "表")])
        }).collect::<Vec<_>>(),
        "bg": expected["bg"].as_array().unwrap().iter().map(|entry| {
            let token = ThemeBg::from_name(entry[0].as_str().unwrap()).unwrap();
            json!([token.name(), theme.bg_ansi(token), theme.bg(token, "表")])
        }).collect::<Vec<_>>(),
        "attributes": strings(&row["demos"]).map(|text| [theme.bold(text), theme.italic(text), theme.underline(text), theme.strikethrough(text), theme.inverse(text)]).collect::<Vec<_>>(),
        "writes": strings(&row["writes"]).map(|text| theme.terminal_write(text)).collect::<Vec<_>>(),
    })
}

fn replay(row: &Value) -> Result<(), String> {
    let name = row["name"].as_str().unwrap();
    let expected = &row["expected"];
    let mode = if row["options"]["mode"] == "truecolor" {
        TerminalColorMode::TrueColor
    } else {
        TerminalColorMode::Ansi256
    };
    let options = ThemeOptions {
        mode,
        attributes: row["options"]["attributes"] == true,
    };
    if name.starts_with("invalid/") {
        let raw = row["raw"].as_str().map_or_else(
            || " ".repeat(row["spaces"].as_u64().unwrap() as usize),
            str::to_owned,
        );
        let error =
            theme::parse_client_theme(&raw, row["expectedName"].as_str(), options).expect_err(name);
        return assert_value(&json!(error), &row["error"]);
    }
    if matches!(name, "themeName" | "themeSetting") {
        let value = row["value"].as_str().unwrap();
        let validation = if name == "themeName" {
            theme::theme_name(value)
        } else {
            theme::theme_setting(value)
        };
        return match validation {
            Ok(value) => assert_value(&json!(value), expected),
            Err(error) => assert_value(&json!(error), &row["error"]),
        };
    }
    if name == "keys" {
        return assert_value(
            &json!(theme::format_key_text(
                row["raw"].as_str().unwrap(),
                row["darwin"] == true
            )),
            expected,
        );
    }
    let input = &row["input"];
    let theme = if let Some(name) = input["bundled"].as_str() {
        theme::bundled_client_themes(options)?.remove(name).unwrap()
    } else if let Some(raw) = input["raw"].as_str() {
        Rc::new(theme::parse_client_theme(raw, None, options)?)
    } else {
        let Colors {
            foreground,
            background,
            palette,
        } = serde_json::from_value(input["colors"].clone()).unwrap();
        let colors = TerminalColors {
            foreground: foreground.map(Into::into),
            background: background.map(Into::into),
            palette: palette.map(|palette| palette.map(Into::into)),
        };
        let appearance = if input["appearance"] == "light" {
            Appearance::Light
        } else {
            Appearance::Dark
        };
        Rc::new(theme::system_client_theme(&colors, appearance, options))
    };
    if let Some(markdown) = row["markdown"].as_str() {
        let theme = Rc::new(theme::client_markdown_theme(move || theme.clone()));
        let mut markdown = Markdown::new(markdown, 1, 0, theme, None, Default::default());
        let lines = markdown.render(row["width"].as_u64().unwrap() as usize);
        return assert_value(
            &json!(lines.iter().map(AsRef::as_ref).collect::<Vec<&str>>()),
            expected,
        );
    }
    assert_value(&probe(&theme, row, expected), expected)
}

#[test]
fn theme_recordings_match() {
    let mut total = 0;
    let mut failures = Vec::new();
    for (i, line) in include_str!("../cases/theme.jsonl").lines().enumerate() {
        let row = felan_json::parse(line).unwrap();
        if let Err(error) = replay(&row) {
            failures.push(format!(
                "{} {} ({}): {error}",
                i + 1,
                row["name"],
                row["options"]
            ));
        }
        total += 1;
    }
    eprintln!("{}/{} theme cases matched.", total - failures.len(), total);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
