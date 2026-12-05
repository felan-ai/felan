use serde_json::Value;

pub(crate) const DEFAULT_GATEWAY: &str = "https://radius.pi.dev";

pub(crate) fn normalize_gateway(gateway: &str) -> String {
    let gateway = gateway.trim_end_matches('/');
    if gateway.to_ascii_lowercase().starts_with("https://")
        || gateway.to_ascii_lowercase().starts_with("http://")
    {
        gateway.into()
    } else {
        format!("https://{gateway}")
    }
}

pub(crate) fn models(provider: &str, config: &Value, extra_types: bool) -> Option<Vec<Value>> {
    let base_url = config["baseUrl"].as_str()?;
    let chat = config["models"].as_array()?;
    let read = |rows: &[Value], kind: &str, api: &str| {
        rows.iter()
            .filter_map(|row| {
                row["id"].as_str()?;
                row["name"].as_str()?;
                row["input"].as_array()?;
                row["cost"].as_object()?;
                if kind == "image" {
                    if !row["output"].as_array()?.iter().any(|v| v == "image") {
                        return None;
                    }
                } else {
                    row["contextWindow"].as_f64()?;
                }
                if kind == "chat" {
                    row["reasoning"].as_bool()?;
                    row["maxTokens"].as_f64()?;
                }
                let mut model = row.clone();
                if kind == "image" {
                    for key in ["input", "output"] {
                        model[key]
                            .as_array_mut()?
                            .retain(|v| v == "text" || v == "image");
                    }
                }
                if kind != "chat" {
                    model["type"] = kind.into();
                }
                model["api"] = api.into();
                model["provider"] = provider.into();
                model["baseUrl"] = base_url.into();
                Some(model)
            })
            .collect::<Vec<_>>()
    };
    let mut models = read(chat, "chat", "pi-messages");
    if extra_types {
        for (field, kind, api) in [
            ("decision", "classifier", "pi-decision"),
            ("images", "image", "pi-image"),
        ] {
            if let Some(rows) = config[field].as_array() {
                models.extend(read(rows, kind, api));
            }
        }
    }
    Some(models)
}
