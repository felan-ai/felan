use felan_extension::ui::UiForm;
use serde_json::{Value, json};

/// The form the TypeScript daemon sent in the recorded ask-user scenario.
fn recorded_form() -> Value {
    include_str!("../../../session-cases/reference/s04/server-frames.jsonl")
        .lines()
        .filter_map(|line| felan_json::parse(line).ok())
        .find_map(|row| {
            let form = &row["frame"]["change"]["interaction"]["request"]["form"];
            form.is_object().then(|| form.clone())
        })
        .expect("the recording holds a form")
}

#[test]
fn keeps_the_authors_key_order_and_exposes_typed_fields() {
    let recorded = recorded_form();
    let wire = felan_protocol::wire::parse_ui_form(&recorded).expect("form is valid");
    let form: UiForm = serde_json::from_value(wire).expect("form converts");
    assert_eq!(form.title, "Answer question");
    assert_eq!(
        felan_json::serialize(&form).expect("serializes"),
        felan_json::to_string(&recorded)
    );
    assert!(felan_json::to_string(form.wire()).starts_with(r#"{"hint":"#));
}

#[test]
fn rejects_a_value_the_typed_model_does_not_accept() {
    assert!(UiForm::from_wire(json!({ "title": 1 })).is_err());
}
