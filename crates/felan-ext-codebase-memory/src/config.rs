use felan_extension::config::{ConfigDefinition, ConfigField, FieldType};
use serde_json::json;
use std::sync::Arc;

pub(crate) fn definition() -> ConfigDefinition {
    let mut mode = ConfigField::new(
        FieldType::String,
        json!("curated"),
        "Model-facing Codebase Memory tool surface",
    );
    mode.values = Some(["curated", "direct", "proxy"].map(str::to_string).to_vec());
    let mut path = ConfigField::new(
        FieldType::String,
        json!(""),
        "Absolute directory to index at session startup; empty uses the Git root or runtime cwd",
    );
    path.validate = Some(Arc::new(crate::auto_index_paths::validate_configured));
    let mut bytes = ConfigField::new(
        FieldType::Number,
        json!(0),
        "Maximum bytes retained by the Codebase Memory LRU cache; 0 uses the runtime default",
    );
    bytes.validate = Some(Arc::new(|v| {
        if v.as_f64()
            .is_some_and(|n| (0.0..=9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0)
        {
            None
        } else {
            Some("must be a non-negative integer".into())
        }
    }));
    ConfigDefinition {
        id: "codebaseMemory".into(),
        title: "Codebase Memory".into(),
        fields: [
            ("mode".into(), mode),
            ("autoIndexPath".into(), path),
            ("maxCacheBytes".into(), bytes),
        ]
        .into(),
    }
}
