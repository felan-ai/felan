use std::fs;

use felan_tui::{
    preferences::ClientPreferences,
    remote::{COMPLETIONS, history_input},
};
use serde_json::{Value, json};

fn recording() -> Value {
    felan_json::parse(include_str!("../cases/application.json")).unwrap()
}

#[tokio::test]
async fn original_preferences() {
    let recording = recording();
    let cases = recording["cases"].as_array().unwrap();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("tui")).unwrap();
        for (field, path) in [("legacy", "settings.json"), ("stored", "tui/settings.json")] {
            if let Some(value) = case.get(field) {
                fs::write(root.path().join(path), felan_json::to_string(value)).unwrap();
            }
        }
        if let Some(text) = case["keybindingsFile"].as_str() {
            fs::write(root.path().join("keybindings.json"), text).unwrap();
        }
        let store = ClientPreferences::load(Some(root.path().to_owned()))
            .await
            .unwrap();
        assert_eq!(*store.values(), case["values"], "{name} values");
        assert_eq!(json!(store.warnings), case["warnings"], "{name} warnings");
        if let Some(patch) = case.get("patch") {
            store
                .update(Some(root.path().to_owned()), patch.clone())
                .await
                .unwrap();
            let persisted = fs::read_to_string(root.path().join("tui/settings.json")).unwrap();
            assert_eq!(
                persisted,
                case["persisted"].as_str().unwrap(),
                "{name} persisted bytes"
            );
        }
    }
    println!("{} preference cases matched", cases.len());
}

#[test]
fn original_remote_text() {
    let recording = recording();
    let remote = &recording["remote"];
    let history = remote["history"].as_array().unwrap();
    for row in history {
        let input = row[0].as_str().unwrap();
        assert_eq!(history_input(input), row[1].as_str().unwrap(), "{input:?}");
    }
    let completions = remote["completions"].as_array().unwrap();
    for row in completions {
        let prefix = row[0].as_str().unwrap();
        let options: Vec<_> = COMPLETIONS
            .iter()
            .filter(|value| value.starts_with(prefix))
            .map(|value| json!({"value":value,"label":value}))
            .collect();
        assert_eq!(Value::Array(options), row[1], "{prefix:?}");
    }
    println!(
        "{} remote text cases matched",
        history.len() + completions.len()
    );
}
