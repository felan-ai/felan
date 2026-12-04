use felan_client::ui::ui_text;
use felan_tui_core::{Component, Lines, lines};
use felan_tui_input::{Key, KeybindingsManager, TUI_KEYBINDINGS, matches_key};
use felan_tui_widgets::Text;

use crate::keybindings::client_keybinding_label;

pub struct SlashCommand<'a> {
    pub name: &'a str,
    pub description: Option<&'a str>,
}

fn display_key(key: &str) -> String {
    key.split('+')
        .map(|part| match part {
            "alt" => "Option".into(),
            "ctrl" => "Ctrl".into(),
            "super" => "Cmd".into(),
            "shift" => "Shift".into(),
            "pageUp" => "PageUp".into(),
            "pageDown" => "PageDown".into(),
            "escape" => "Esc".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            _ => part.chars().next().map_or_else(String::new, |first| {
                first
                    .to_uppercase()
                    .chain(part[first.len_utf8()..].chars())
                    .collect()
            }),
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub fn command_help(keys: &KeybindingsManager, commands: &[SlashCommand<'_>]) -> String {
    const CONTEXTS: [&str; 5] = [
        "Global / editor",
        "Session navigator",
        "Tree navigator",
        "Model picker",
        "Thinking picker",
    ];
    let mut shortcuts = Vec::new();
    let resolved = keys.get_resolved_bindings();
    for (action, binding) in resolved
        .iter()
        .filter(|(action, _)| action.starts_with("app."))
        .chain(
            resolved
                .iter()
                .filter(|(action, _)| !action.starts_with("app.")),
        )
    {
        let label = client_keybinding_label(action).or_else(|| {
            TUI_KEYBINDINGS
                .get(action)
                .and_then(|def| def.description.as_deref())
        });
        if let Some(label) = label
            && !binding.as_slice().is_empty()
        {
            let context = if action.starts_with("app.tree.") {
                2
            } else if action.starts_with("app.session.") {
                1
            } else if action == "app.models.save" {
                3
            } else if action == "app.thinking.save" {
                4
            } else {
                0
            };
            shortcuts.push((
                binding
                    .as_slice()
                    .iter()
                    .map(|key| display_key(key))
                    .collect::<Vec<_>>()
                    .join(" / "),
                label,
                context,
            ));
        }
    }
    shortcuts.extend([
        (String::from("/"), "Slash commands", 0),
        ("!".into(), "Shell command", 0),
        ("!!".into(), "Shell command without context", 0),
    ]);
    let width = shortcuts
        .iter()
        .map(|(key, _, _)| key.encode_utf16().count())
        .max()
        .unwrap_or_default();
    let mut output = vec!["Keyboard Shortcuts".to_owned()];
    for (index, context) in CONTEXTS.into_iter().enumerate() {
        output.extend([String::new(), context.into()]);
        output.extend(
            shortcuts
                .iter()
                .filter(|row| row.2 == index)
                .map(|(key, label, _)| {
                    let pad = " ".repeat(width - key.encode_utf16().count());
                    format!("{key}{pad} │ {label}")
                }),
        );
    }
    output.extend([String::new(), "Commands".into()]);
    output.extend(commands.iter().map(|command| {
        format!(
            "/{} — {}",
            command.name,
            command.description.unwrap_or_default()
        )
    }));
    output.join("\n")
}

pub struct CommandHelp {
    text: Text,
    offset: usize,
    request_render: Box<dyn Fn()>,
    close: Box<dyn Fn()>,
}

impl CommandHelp {
    pub fn new(text: &str, request_render: Box<dyn Fn()>, close: Box<dyn Fn()>) -> Self {
        Self {
            text: Text::new(ui_text(text), 1, 1, None),
            offset: 0,
            request_render,
            close,
        }
    }
}

impl Component for CommandHelp {
    fn render(&mut self, width: usize) -> Lines {
        let text = self.text.render(width);
        self.offset = self.offset.min(text.len().saturating_sub(18));
        lines(
            std::iter::once("Help · ↑↓ scroll · PgUp/PgDn page · Esc close".into())
                .chain(text.iter().skip(self.offset).take(18).cloned()),
        )
    }
    fn handle_input(&mut self, data: &str) {
        let data = data.as_bytes();
        if matches_key(data, Key::ESCAPE) {
            (self.close)();
            return;
        }
        for (key, delta) in [
            (Key::UP, -1),
            (Key::DOWN, 1),
            (Key::PAGE_UP, -16),
            (Key::PAGE_DOWN, 16),
        ] {
            if matches_key(data, key) {
                self.offset = self.offset.saturating_add_signed(delta);
            }
        }
        (self.request_render)();
    }
    fn handles_input(&self) -> bool {
        true
    }
}
