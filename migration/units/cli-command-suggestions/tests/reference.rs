#[path = "../../reference_tests.rs"]
mod reference_tests;

use cli_command_suggestions_rs::port::*;
use serde_json::{Value, json};

#[test]
fn matches_typescript_recording() {
    reference_tests::replay(include_str!("../cases.jsonl"), |name, args| match name {
        "suggestCommand" => suggest_command(args[0].clone(), args[1].clone())
            .map(|v| v.unwrap_or_else(|| json!({"$undefined":true}))),
        "suggestTopLevelCommand" => suggest_top_level_command(args[0].clone())
            .map(|v| v.map_or_else(|| json!({"$undefined":true}), Value::from)),
        _ => panic!("unknown recorded function: {name}"),
    });
}
