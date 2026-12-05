use std::{collections::HashMap, rc::Rc};
#[cfg(unix)]
use std::{process::Stdio, time::Duration};

#[cfg(any(unix, test))]
use felan_tui_core::terminal_image::{TerminalCapabilities, detect_capabilities};
use felan_tui_core::terminal_image::{TerminalEnvironment, TerminalImagesHandle};
use felan_tui_widgets::ImageContext;
#[cfg(unix)]
use tokio::{process::Command, time::timeout};

#[cfg(any(unix, test))]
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

#[cfg(any(unix, test))]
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
        cfg!(windows)
    }

    fn tmux_forwards_hyperlinks(&self) -> bool {
        self.tmux_hyperlinks
    }
}

pub(super) fn tool_images(images: &TerminalImagesHandle) -> Option<Rc<ImageContext>> {
    images.borrow().capabilities()?.images?;
    Some(Rc::new(ImageContext::new(
        images.clone(),
        Environment::default(),
        None,
    )))
}

#[cfg(unix)]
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

    #[test]
    fn mounted_tool_images_match_original() {
        use std::sync::{Arc, RwLock};

        use felan_tui_core::{Component, terminal_image::CellDimensions};
        use felan_tui_dialogs::keybindings::create_client_keybindings;
        use felan_tui_view::{
            subagents::{
                agent_transcript::AgentTranscript, transcript_components::TranscriptStyle,
            },
            theme::{ThemeOptions, client_markdown_theme, default_client_theme},
        };

        let recorded = felan_json::parse(include_str!("../cases/mounts.json")).unwrap();
        let cases = recorded["images"].as_array().unwrap();
        for case in cases {
            let protocol = match case["protocol"].as_str() {
                Some("kitty") => Some(ImageProtocol::Kitty),
                Some("iterm2") => Some(ImageProtocol::ITerm2),
                None => None,
                protocol => panic!("Unknown image protocol: {protocol:?}"),
            };
            let images = TerminalImagesHandle::default();
            images.borrow_mut().set_capabilities(TerminalCapabilities {
                images: protocol,
                ..Default::default()
            });
            images.borrow_mut().set_cell_dimensions(CellDimensions {
                width_px: 8,
                height_px: 16,
            });
            let theme = Rc::new(
                default_client_theme(ThemeOptions {
                    mode: TerminalColorMode::Ansi256,
                    attributes: true,
                })
                .unwrap(),
            );
            let style = TranscriptStyle {
                theme: Rc::new({
                    let theme = theme.clone();
                    move || theme.clone()
                }),
                markdown: Rc::new(client_markdown_theme(move || theme.clone())),
                padding: 1,
                mermaid: Default::default(),
                transform_mermaid: None,
            };
            let keys = Arc::new(RwLock::new(create_client_keybindings(Default::default())));
            let mut transcript =
                AgentTranscript::new(style, keys, false, Rc::new(|| {}), Rc::new(|_| None));
            transcript.set_images(tool_images(&images));
            let projection = serde_json::from_value(case["projection"].clone()).unwrap();
            transcript.show_projection(Rc::new(projection), 2.0);
            let lines = transcript.render(80);
            let cols = lines
                .iter()
                .filter_map(|line| {
                    if let Some((_, params)) = line.split_once("\x1b_G") {
                        return params
                            .split_once(';')?
                            .0
                            .split(',')
                            .find_map(|param| param.strip_prefix("c=")?.parse::<u64>().ok());
                    }
                    let (_, params) = line.split_once("\x1b]1337;File=")?;
                    params
                        .split_once(':')?
                        .0
                        .split(';')
                        .find_map(|param| param.strip_prefix("width=")?.parse::<u64>().ok())
                })
                .collect::<Vec<_>>();
            let placeholder = lines.iter().any(|line| line.contains("[Image: image/png]"));
            assert_eq!(
                json!(cols),
                case["cols"],
                "{protocol:?}: {}",
                case["projection"]["settings"]
            );
            assert_eq!(
                json!(placeholder),
                case["placeholder"],
                "{protocol:?}: {}",
                case["projection"]["settings"]
            );
        }
        println!("{} tool image cases matched", cases.len());
    }
}
