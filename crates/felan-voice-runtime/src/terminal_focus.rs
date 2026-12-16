pub const ENABLE_FOCUS_REPORTING: &str = "\x1b[?1004h";
pub const DISABLE_FOCUS_REPORTING: &str = "\x1b[?1004l";
pub fn terminal_focus(data: &str) -> Option<bool> {
    match data {
        "\x1b[I" => Some(true),
        "\x1b[O" => Some(false),
        _ => None,
    }
}
pub fn observe_terminal_focus(data: &str, on_focus: impl FnOnce(bool)) -> &str {
    if let Some(focused) = terminal_focus(data) {
        on_focus(focused);
    }
    data
}
