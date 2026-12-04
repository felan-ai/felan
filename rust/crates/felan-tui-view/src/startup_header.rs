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
    if quiet == StartupQuiet::All {
        return String::new();
    }
    let title = [
        theme.fg(ThemeColor::Accent, &format!("◉  Felan Code v{version}")),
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
