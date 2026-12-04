//! Dialogs, settings and navigators for the Felan TUI.

pub mod command_help;
pub mod dialogs;
pub mod keybindings;
pub mod settings_menu;
pub mod setup_ui;
pub mod theme_picker;

fn js_whitespace(c: char) -> bool {
    felan_tui_core::utils::is_whitespace_char(c.encode_utf8(&mut [0; 4]))
}
pub mod session_navigator;
pub mod tree_navigator;
