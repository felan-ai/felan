use felan_extension::config::{ConfigDefinition, ConfigField, FieldType};
use serde_json::Value;
use std::sync::Arc;

pub(crate) fn definition() -> ConfigDefinition {
    let source = felan_json::parse(include_str!("config.json")).expect("recorded config JSON");
    let fields = source["fields"]
        .as_object()
        .expect("recorded fields")
        .iter()
        .map(|(name, f)| {
            let kind = match f["type"].as_str() {
                Some("string") => FieldType::String,
                Some("number") => FieldType::Number,
                Some("boolean") => FieldType::Boolean,
                _ => unreachable!("recorded field type"),
            };
            let mut field = ConfigField::new(
                kind,
                f["default"].clone(),
                f["description"].as_str().unwrap(),
            );
            field.label = f["label"].as_str().map(String::from);
            field.values = f["values"]
                .as_array()
                .map(|v| v.iter().map(|s| s.as_str().unwrap().to_owned()).collect());
            if name == "minContextTokens" {
                field.validate = Some(Arc::new(|v: &Value| {
                    (!v.as_f64()
                        .is_some_and(|n| n.is_finite() && n >= 0. && n.fract() == 0.))
                    .then(|| "Must be a finite integer greater than or equal to 0".into())
                }));
            }
            (name.clone(), field)
        })
        .collect();
    ConfigDefinition {
        id: source["id"].as_str().unwrap().into(),
        title: source["title"].as_str().unwrap().into(),
        fields,
    }
}
