use felan_tui_input::KeybindingsManager;

use crate::theme::{Theme, ThemeColor};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartupQuiet {
    #[default]
    Off,
    Header,
    All,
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
    use felan_tui_widgets::Text;

    use super::*;
    use crate::theme::{ThemeOptions, default_client_theme};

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
