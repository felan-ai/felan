use std::{collections::HashMap, process::Stdio, time::Duration};

use felan_tui_core::terminal_image::{
    TerminalCapabilities, TerminalEnvironment, detect_capabilities,
};
use tokio::{process::Command, time::timeout};

const TERMINAL_VARIABLES: [&str; 17] = [
    "TERM",
    "TERM_PROGRAM",
    "TERMINAL_EMULATOR",
    "COLORTERM",
    "PI_HYPERLINKS",
    "PI_IMAGE_PROTOCOL",
    "PI_TRUE_COLOR",
    "TMUX",
    "ORCA_IMAGE_PROTOCOL",
    "KITTY_WINDOW_ID",
    "WEZTERM_PANE",
    "WARP_SESSION_ID",
    "WARP_TERMINAL_SESSION_UUID",
    "ALACRITTY_WINDOW_ID",
    "GHOSTTY_RESOURCES_DIR",
    "WT_SESSION",
    "ITERM_SESSION_ID",
];

#[derive(Default)]
struct Environment {
    values: HashMap<&'static str, String>,
    tmux_hyperlinks: bool,
}

impl Environment {
    fn needs_tmux_probe(&self) -> bool {
        !matches!(self.env("PI_HYPERLINKS"), Some("0" | "1"))
            && (self.env("TMUX").is_some_and(|value| !value.is_empty())
                || self
                    .env("TERM")
                    .is_some_and(|value| value.to_ascii_lowercase().starts_with("tmux")))
    }
}

impl TerminalEnvironment for Environment {
    fn env(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    fn is_windows(&self) -> bool {
        false
    }

    fn tmux_forwards_hyperlinks(&self) -> bool {
        self.tmux_hyperlinks
    }
}

pub(super) async fn terminal_capabilities() -> TerminalCapabilities {
    let mut environment = Environment {
        values: TERMINAL_VARIABLES
            .into_iter()
            .filter_map(|name| std::env::var(name).ok().map(|value| (name, value)))
            .collect(),
        ..Default::default()
    };
    if environment.needs_tmux_probe() {
        let output = Command::new("tmux")
            .args(["display-message", "-p", "#{client_termfeatures}"])
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        environment.tmux_hyperlinks =
            timeout(Duration::from_millis(250), output)
                .await
                .is_ok_and(|result| {
                    result.is_ok_and(|output| {
                        output.status.success()
                            && String::from_utf8_lossy(&output.stdout)
                                .split(',')
                                .any(|feature| feature.trim() == "hyperlinks")
                    })
                });
    }
    detect_capabilities(&environment)
}

#[cfg(test)]
mod tests {
    use felan_tui_core::{
        colors::TerminalColorMode,
        terminal_image::{ImageProtocol, get_terminal_color_mode},
    };
    use serde_json::json;

    use super::*;

    #[test]
    fn terminal_startup_capabilities_match_pi() {
        let mut count = 0;
        for line in include_str!("../cases/capabilities.jsonl").lines() {
            let case = felan_json::parse(line).unwrap();
            let environment = Environment {
                values: TERMINAL_VARIABLES
                    .into_iter()
                    .filter_map(|name| {
                        case["env"][name]
                            .as_str()
                            .map(|value| (name, value.to_owned()))
                    })
                    .collect(),
                tmux_hyperlinks: case["forwards"] == true,
            };
            assert_eq!(
                environment.values.len(),
                case["env"].as_object().unwrap().len()
            );
            let caps = detect_capabilities(&environment);
            let images = caps.images.map(|protocol| match protocol {
                ImageProtocol::Kitty => "kitty",
                ImageProtocol::ITerm2 => "iterm2",
            });
            let color_mode = match get_terminal_color_mode(caps) {
                TerminalColorMode::TrueColor => "truecolor",
                TerminalColorMode::Ansi256 => "256color",
            };
            let actual = json!({
                "caps": {"images": images, "trueColor": caps.true_color, "hyperlinks": caps.hyperlinks},
                "probes": usize::from(environment.needs_tmux_probe()),
                "colorMode": color_mode,
            });
            assert_eq!(
                felan_json::to_string(&actual),
                felan_json::to_string(&case["expected"]),
                "{}",
                case["name"]
            );
            count += 1;
        }
        assert_eq!(count, 11);
        eprintln!("{count} terminal startup cases matched.");
    }
}
