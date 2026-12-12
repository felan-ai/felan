use felan_tui_core::utils::truncate_to_width;
use felan_tui_input::KeybindingsManager;

use crate::theme::{Theme, ThemeColor};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartupQuiet {
    #[default]
    Off,
    Header,
    All,
}

pub fn startup_prompts(theme: &Theme, width: usize, quiet: StartupQuiet) -> Vec<String> {
    if quiet != StartupQuiet::Off || width == 0 {
        return Vec::new();
    }
    [
        format!(
            "  {}  explain how this project is built and tested",
            theme.fg(ThemeColor::Muted, "Try")
        ),
        "       find and fix the failing test".into(),
        format!(
            "       {}",
            theme.fg(ThemeColor::Muted, "/help for commands")
        ),
    ]
    .into_iter()
    .map(|line| truncate_to_width(&line, width, "…", false))
    .collect()
}

pub fn startup_header(
    theme: &Theme,
    keys: &KeybindingsManager,
    version: &str,
    expanded: bool,
    quiet: StartupQuiet,
) -> String {
    startup_header_with_trial_label(theme, keys, version, expanded, quiet, false)
}

pub fn startup_header_with_trial_label(
    theme: &Theme,
    keys: &KeybindingsManager,
    version: &str,
    expanded: bool,
    quiet: StartupQuiet,
    trial: bool,
) -> String {
    if quiet == StartupQuiet::All {
        return String::new();
    }
    let product = if trial { "Felan Code RS" } else { "Felan Code" };
    let title = [
        theme.fg(ThemeColor::Accent, &format!("◉  {product} v{version}")),
        theme.fg(ThemeColor::Dim, "   get the job done · waste less"),
    ]
    .join("\n");
    if quiet == StartupQuiet::Header {
        return title;
    }
    let key = |action| keys.get_keys(action).join("/");
    let hint = |binding: &str, label| {
        format!(
            "{} {}",
            theme.fg(ThemeColor::Muted, binding),
            theme.fg(ThemeColor::Dim, label)
        )
    };
    let mut hints = vec![
        hint(&key("app.interrupt"), "interrupt"),
        hint(
            &format!("{}/{}", key("app.clear"), key("app.exit")),
            "clear/exit",
        ),
        hint("/", "commands"),
        hint("!", "bash"),
        hint(
            &key("app.tools.expand"),
            if expanded { "collapse tools" } else { "more" },
        ),
    ];
    if expanded {
        hints.push(hint(&key("app.tools.inspect"), "full details"));
    }
    format!(
        "{title}\n\n{}",
        hints.join(&theme.fg(ThemeColor::Muted, " · "))
    )
}

#[cfg(test)]
mod tests {
    use felan_tui_core::{Component, colors::TerminalColorMode, utils::visible_width};
    use felan_tui_input::{KeybindingDefinition, KeybindingValue};
    use felan_tui_widgets::Text;
    use serde_json::Value;

    use super::*;
    use crate::theme::{ThemeOptions, bundled_client_themes, default_client_theme};

    #[test]
    fn recorded_startup_headers_and_prompts_match_original() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../cases/startup-header.json")).unwrap();
        let bindings: Value =
            serde_json::from_str(include_str!("../cases/keybindings.json")).unwrap();
        let definitions = bindings
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, values)| {
                (
                    key.clone(),
                    KeybindingDefinition {
                        default_keys: KeybindingValue::Many(
                            values
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|value| value.as_str().unwrap().to_owned())
                                .collect(),
                        ),
                        description: None,
                    },
                )
            })
            .collect();
        let keys = KeybindingsManager::new(definitions, Default::default());
        for case in cases {
            let mode = if case["mode"] == "truecolor" {
                TerminalColorMode::TrueColor
            } else {
                TerminalColorMode::Ansi256
            };
            let theme = bundled_client_themes(ThemeOptions {
                mode,
                attributes: true,
            })
            .unwrap()
            .remove(case["theme"].as_str().unwrap())
            .unwrap();
            let quiet = match &case["quiet"] {
                Value::Bool(true) => StartupQuiet::All,
                Value::String(_) => StartupQuiet::Header,
                _ => StartupQuiet::Off,
            };
            let actual = if case["kind"] == "header" {
                serde_json::json!(startup_header(
                    &theme,
                    &keys,
                    case["version"].as_str().unwrap(),
                    case["expanded"] == true,
                    quiet
                ))
            } else {
                serde_json::json!(startup_prompts(
                    &theme,
                    case["width"].as_u64().unwrap() as usize,
                    quiet
                ))
            };
            assert_eq!(actual, case["expected"], "{case}");
        }
    }

    #[test]
    fn trial_startup_header_uses_the_same_wrap_rules() {
        let theme = default_client_theme(ThemeOptions {
            mode: TerminalColorMode::TrueColor,
            attributes: false,
        })
        .unwrap();
        let keys = KeybindingsManager::new(Default::default(), Default::default());
        let mut standard = Text::new(
            startup_header(&theme, &keys, "0.42.0", false, StartupQuiet::Header),
            1,
            1,
            None,
        );
        let mut trial = Text::new(
            startup_header_with_trial_label(
                &theme,
                &keys,
                "0.42.0",
                false,
                StartupQuiet::Header,
                true,
            ),
            1,
            1,
            None,
        );

        assert!(standard.render(26)[1].contains("◉  Felan Code v0.42.0"));
        assert!(trial.render(26)[1].contains("◉  Felan Code RS v0.42.0"));
        assert!(standard.render(23)[1].contains("◉  Felan Code v0.42.0"));
        let narrow = trial.render(23);
        assert!(narrow[1].contains("◉  Felan Code RS"));
        assert!(narrow[2].contains("v0.42.0"));
        assert!(narrow.iter().all(|line| visible_width(line) == 23));
    }
}
