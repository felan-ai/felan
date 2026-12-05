use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalHint {
    AskUser,
    Prewalk,
    Context,
    Memory,
    Insights,
    Savings,
    FusionPicker,
    FusionReview,
    Tasks,
    Processes,
    PromptHistory,
}

pub fn terminal_hint(hint: &Value) -> Option<TerminalHint> {
    use TerminalHint::*;
    match (hint["id"].as_str()?, hint["version"].as_str()?) {
        ("ask-user.wizard", "2") => Some(AskUser),
        ("prewalk.plan-review", "1") => Some(Prewalk),
        ("felan.context-report", "1") => Some(Context),
        ("felan.memory-history", "1") => Some(Memory),
        ("felan.insights-report", "2") => Some(Insights),
        ("felan.savings-dashboard", "1") => Some(Savings),
        ("fusion.model-picker", "1") => Some(FusionPicker),
        ("fusion.review", "1") => Some(FusionReview),
        ("felan.tasks", "1") => Some(Tasks),
        ("felan.processes", "1") => Some(Processes),
        ("felan.prompt-history", "1") => Some(PromptHistory),
        _ => None,
    }
}

pub fn presentation_cli_options() -> &'static Value {
    static OPTIONS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        felan_json::parse(include_str!("../cases/presentation-cli-options.json"))
            .expect("bundled presentation CLI options")
    });
    &OPTIONS
}
