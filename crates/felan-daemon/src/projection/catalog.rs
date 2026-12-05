use super::*;
#[derive(Default)]
pub struct CatalogInputs {
    pub tools: Vec<Value>,
    pub provenance: Vec<Value>,
    pub active: Vec<String>,
    pub commands: Vec<Value>,
    pub skills: Vec<Value>,
    pub disable_skill_commands: bool,
    pub available_models: Vec<Value>,
    pub scoped_models: Vec<Value>,
}
impl CatalogInputs {
    pub fn loaded_skills(&self) -> Vec<Value> {
        self.skills.iter().map(|v|json!({"name":v["name"],"description":v["description"],"filePath":v["filePath"],"scope":v["sourceInfo"]["scope"]})).collect()
    }
    pub fn catalog(&self, available: impl Fn(&str) -> bool) -> Result<Value> {
        let provenance: HashMap<_, _> =
            self.provenance.iter().map(|t| (s(&t["name"]), t)).collect();
        let tools=self.tools.iter().filter_map(|tool|{
            let name=&tool["name"];
            let source=provenance.get(s(name));
            let candidate=json!({
                "name": name,
                "label": name,
                "description":tool.get("description").filter(|v|!v.is_null()).cloned().unwrap_or(json!("")),
                "parameters":message::plain(&tool["parameters"],0),
                "provenance":source.and_then(|p|p["source"].as_str()).unwrap_or("external"),
                "source":bounded_text(source.and_then(|p|p["sourceId"].as_str()).unwrap_or("unknown"),128),
                "active":self.active.iter().any(|n|name==n)
            });
            wire::parse_named("ToolCatalogEntrySchema", &candidate).ok()
        }).collect::<Vec<_>>();
        let mut commands = vec![];
        for c in &self.commands {
            if !available(s(&c["name"])) {
                continue;
            }
            let mut item = json!({"name":c["name"],"description":c.get("description").filter(|v|!v.is_null()).cloned().unwrap_or(json!("")),"source":bounded_text(c["sourceInfo"]["path"].as_str().unwrap_or("extension"),128)});
            if let Some(scope) = c["sourceInfo"]["scope"].as_str().filter(|s| !s.is_empty()) {
                item["scope"] = json!(scope)
            }
            item["kind"] = json!("extension");
            commands.extend(wire::parse_named("CommandCatalogEntrySchema", &item).ok())
        }
        if !self.disable_skill_commands {
            for skill in &self.skills {
                let name = format!("skill:{}", s(&skill["name"]));
                if !commands.iter().any(|c| c["name"] == name) && available(&name) {
                    commands.extend(wire::parse_named("CommandCatalogEntrySchema",&json!({"name":name,"description":skill["description"],"source":bounded_text(s(&skill["filePath"]),128),"scope":skill["sourceInfo"]["scope"],"kind":"skill"})).ok());
                }
            }
        }
        let available = if self.scoped_models.is_empty() {
            &self.available_models
        } else {
            &self.scoped_models
        };
        let mut models = vec![];
        for m in available {
            let map = &m["thinkingLevelMap"];
            let thinking = if m["reasoning"] != true {
                vec!["off"]
            } else {
                ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
                    .into_iter()
                    .filter(|l| match map.get(*l) {
                        Some(v) => !v.is_null(),
                        None => !matches!(*l, "max" | "xhigh"),
                    })
                    .collect()
            };
            let item = json!({"provider":m["provider"],"id":m["id"],"label":m["name"],"thinking":thinking});
            if wire::parse_named(
                "CatalogSchema",
                &json!({"tools":[],"commands":[],"models":[item]}),
            )
            .is_ok()
            {
                models.push(item)
            }
        }
        Ok(wire::parse_named(
            "CatalogSchema",
            &json!({"tools":tools,"commands":commands,"models":models}),
        )?)
    }
}
pub fn profile_policy(session: &Value) -> Value {
    json!({"mode":session["policy"]["effective"],"generation":session["policy"]["generation"]})
}
