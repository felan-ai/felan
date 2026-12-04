use std::rc::Rc;

use felan_tui_core::colors::TerminalColorMode;
use felan_tui_view::{
    client::{
        hint_renderers::{ActivePresentation, UiHintRenderers},
        presenters::{
            Cancellation, Dialog, DialogAnswer, InteractionPresentation, prepare_interaction,
        },
    },
    presenters::terminal_hint,
    renderers::navigation::ElementNavigation,
    theme::{Appearance, ThemeOptions, config::ClientThemes},
};
use serde_json::{Value, json};

fn assert_bytes(actual: &Value, expected: &Value, name: &str) {
    assert_eq!(
        felan_json::to_string(actual),
        felan_json::to_string(expected),
        "{name}"
    );
}

fn replay_interaction(input: &Value) -> Value {
    let now = input["now"].as_f64().unwrap();
    let aborted = input["aborted"] == true;
    let evaluation = prepare_interaction(&input["interaction"], aborted, now).unwrap();
    let (seen, result) = match evaluation {
        Ok(evaluation) => {
            let (seen, answer) = match &evaluation.dialog {
                Dialog::Select { title, choices, .. } => (
                    json!([
                        "select",
                        title,
                        choices
                            .iter()
                            .map(|choice| &choice.label)
                            .collect::<Vec<_>>()
                    ]),
                    DialogAnswer::Selected(vec![choices[0].label.clone()]),
                ),
                Dialog::Confirm { title, message } => (
                    json!(["confirm", title, message]),
                    DialogAnswer::Confirmed(true),
                ),
                Dialog::Input {
                    title,
                    placeholder,
                    initial,
                } => (
                    json!(["input", title, placeholder, initial]),
                    DialogAnswer::Text("example".into()),
                ),
                Dialog::Editor { title, initial } => (
                    json!(["editor", title, initial]),
                    DialogAnswer::Text("example".into()),
                ),
                Dialog::Form(form) => {
                    let cancel = form["actions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|action| action["outcome"] == "cancel")
                        .unwrap();
                    (
                        json!(["form", form]),
                        DialogAnswer::Form(
                            json!({"kind":"form","actionId":cancel["id"],"outcome":cancel["outcome"],"values":{}}),
                        ),
                    )
                }
            };
            (vec![seen], evaluation.finish(answer, aborted, now).unwrap())
        }
        Err(result) => (Vec::new(), result),
    };
    let result = match result {
        InteractionPresentation::Answered(answer) => json!({"state":"answered","answer":answer}),
        InteractionPresentation::Cancelled(reason) => {
            json!({"state":"cancelled","reason":match reason {
                Cancellation::User => "user", Cancellation::Abort => "abort", Cancellation::Timeout => "timeout",
            }})
        }
        InteractionPresentation::Unsupported(message) => {
            json!({"state":"unsupported","message":message})
        }
    };
    json!({"seen":seen,"result":result})
}

fn replay_theme_config(input: &Value) -> Value {
    let theme_options = ThemeOptions {
        mode: TerminalColorMode::Ansi256,
        attributes: false,
    };
    let mut themes = ClientThemes::new(
        "felan-dark".into(),
        input["override"].as_str().map(str::to_owned),
        Appearance::Light,
        theme_options,
    )
    .unwrap();
    themes.load_files([]).unwrap();
    let snapshot = |themes: &ClientThemes| json!({"value": themes.value(),"names": themes.names(),"theme": themes.theme().name(),"warnings":themes.warnings()});
    let mut states = vec![snapshot(&themes)];
    themes.set_appearance(Appearance::Dark);
    states.push(snapshot(&themes));
    themes.preview(Some("light".into())).unwrap();
    states.push(snapshot(&themes));
    themes.preview(None).unwrap();
    states.push(snapshot(&themes));
    themes.set_saved("felan-light".into()).unwrap();
    states.push(snapshot(&themes));
    states.push(json!(themes.preview(Some("missing".into())).unwrap_err()));
    json!(states)
}

#[test]
fn presenter_recordings_match() {
    let mut cases = 0;
    for row in include_str!("../cases/presenters.jsonl")
        .lines()
        .map(|line| felan_json::parse(line).unwrap())
    {
        let input = &row["input"];
        let expected = &row["expected"];
        let actual = match row["kind"].as_str().unwrap() {
            "hint-route" => json!(terminal_hint(&input["hint"]).is_some()),
            "hint-registry" => {
                let mut hints = UiHintRenderers::default();
                let mut active = ActivePresentation::default();
                let hint = &input["hint"];
                let original = &input["original"];
                let registration = hints.register(hint, "renderer").unwrap();
                let duplicate = hints.register(hint, "second").err().unwrap();
                let before = active.current(original)["revision"].clone();
                let registered = hints.get(hint) == Some(&"renderer");
                let updated = hints.update(
                    &mut active,
                    Rc::new(input["next"].clone()),
                    false,
                    |_, _| true,
                );
                let after = active.current(original)["revision"].clone();
                let aborted =
                    hints.update(&mut active, Rc::new(original.clone()), true, |_, _| true);
                hints.unregister(&registration);
                let removed = hints.get(hint).is_none();
                json!({"duplicate":duplicate,"before":before,"registered":registered,"updated":updated,"after":after,"aborted":aborted,"removed":removed})
            }
            "theme-config" => replay_theme_config(input),
            "interaction" => replay_interaction(input),
            "navigation" => {
                let mut nav = ElementNavigation::default();
                for index in 0..input["count"].as_u64().unwrap() {
                    nav.set(format!("row-{index}"), index);
                }
                nav.set("row-2".into(), 20);
                nav.delete("row-5");
                nav.set("next".into(), 130);
                json!(
                    ["row-0", "row-1", "row-2", "row-3", "row-5", "next"].map(|id| json!([
                        id,
                        nav.has(id),
                        nav.get(id)
                    ]))
                )
            }
            other => panic!("unknown case {other}"),
        };
        assert_bytes(&actual, expected, row["name"].as_str().unwrap());
        cases += 1;
    }
    eprintln!("{cases}/{cases} presenter cases matched.");
}
