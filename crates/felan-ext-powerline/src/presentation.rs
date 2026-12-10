use felan_extension::{
    Result,
    ui::{ElementHandle, ExtensionUi, PresentOptions},
};
use felan_runtime::CancellationToken;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};
static ANSI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b(?:[@-Z\\-_]|\[[0-?]*[ -/]*[@-~])").unwrap());
fn plain(s: &str) -> String {
    ANSI.replace_all(s, "")
        .replace(|c: char| c.is_control(), " ")
}
fn sanitize(v: &mut Value) {
    match v {
        Value::String(s) => *s = plain(s),
        Value::Array(a) => a.iter_mut().for_each(sanitize),
        Value::Object(o) => o.values_mut().for_each(sanitize),
        _ => {}
    }
}
pub(crate) fn segment(name: &str, mut values: Value) -> Value {
    sanitize(&mut values);
    let color = if name == "subscription" && values["error"].is_object() {
        "warning"
    } else {
        name
    };
    json!({"name":name,"colorKey":color,"values":values})
}
fn hint() -> Value {
    json!({"id":"felan.powerline","version":"3.0.0"})
}
fn view(segments: &[Value], revision: u64) -> Result<Value> {
    crate::data::validate(&json!({"segments":segments}))?;
    let mut items = vec![];
    for s in segments {
        let data = felan_json::to_string(&s["values"]);
        let name = &s["name"];
        items.push(json!({"id":name,"values":{"segment":name,"data":data,"color":s["colorKey"]},"fallback":format!("{} values",name.as_str().unwrap_or(""))}));
    }
    Ok(
        json!({"id":"powerline-data","kind":"view","revision":revision,"title":"Powerline","hint":hint(),"fields":[{"id":"segment","label":"Segment","valueKind":"text"},{"id":"data","label":"Values","valueKind":"text"},{"id":"color","label":"Color role","valueKind":"text"}],"items":items,"actions":[],"fallback":"Powerline segment values"}),
    )
}
fn statuses(session: &Value, context: &Value) -> Vec<Value> {
    let mut statuses = vec![];
    for (key, label, v, kind) in [
        ("session-input", "Input", &session["input"], "tokens"),
        ("session-output", "Output", &session["output"], "tokens"),
        (
            "session-cache-read",
            "Cache read",
            &session["cacheRead"],
            "tokens",
        ),
        (
            "session-cache-write",
            "Cache write",
            &session["cacheWrite"],
            "tokens",
        ),
        ("session-cost", "Session cost", &session["cost"], "money"),
        ("context-tokens", "Context", &context["tokens"], "tokens"),
        (
            "context-window",
            "Context window",
            &context["contextWindow"],
            "tokens",
        ),
        (
            "context-percent",
            "Context used",
            &context["percent"],
            "percent",
        ),
    ] {
        let Some(n) = v.as_f64() else { continue };
        if !(0. ..=9_007_199_254_740_991.).contains(&n)
            || kind == "percent" && n > 100.
            || kind == "tokens" && n.fract() != 0.
        {
            continue;
        }
        let id = format!("powerline-{key}");
        let mut value = json!({"kind":kind,"value":v});
        if kind == "tokens" {
            value["value"] = json!(n as u64);
        }
        if kind == "money" {
            value["currency"] = json!("USD")
        }
        statuses.push(json!({"id":id,"kind":"status","key":id,"hint":hint(),"value":value,"fallback":format!("{label}: {}{}",felan_json::to_string(v),match kind{"money"=>" USD","percent"=>"%",_=>" tokens"})}));
    }
    statuses
}
#[derive(Default)]
pub(crate) struct Presentation {
    rev: u64,
    signature: Option<Value>,
    handle: Option<Arc<dyn ElementHandle>>,
    ids: Vec<String>,
}
impl Presentation {
    pub(crate) async fn publish_view(
        &mut self,
        ui: &dyn ExtensionUi,
        segments: Vec<Value>,
        session: Value,
        context: Value,
        signal: &CancellationToken,
    ) -> Result<Option<Vec<Value>>> {
        let signature = json!([segments, session, context]);
        if self.signature.as_ref() == Some(&signature) || signal.is_cancelled() {
            return Ok(None);
        }
        self.rev += 1;
        let element = view(&segments, self.rev)?;
        let err = |_| String::from("Powerline data publication failed.");
        if let Some(h) = &self.handle {
            h.update_wire(element).await.map_err(err)?
        } else {
            self.handle = Some(
                ui.present_wire(
                    element,
                    PresentOptions {
                        signal: Some(signal.clone()),
                        on_action: None,
                    },
                )
                .await
                .map_err(err)?,
            )
        }
        self.signature = Some(signature);
        Ok(Some(statuses(&session, &context)))
    }

    pub(crate) async fn publish_status(
        &mut self,
        ui: &dyn ExtensionUi,
        status: Value,
    ) -> Result<()> {
        let id = status["id"].as_str().unwrap().to_owned();
        if !self.ids.contains(&id) {
            self.ids.push(id);
        }
        ui.status(serde_json::from_value(status).map_err(|e| e.to_string())?)
            .await
            .map_err(|_| "Powerline data publication failed.".into())
    }

    pub(crate) async fn publish_statuses(
        &mut self,
        ui: &dyn ExtensionUi,
        statuses: Vec<Value>,
        published: usize,
        signal: &CancellationToken,
    ) -> Result<()> {
        let next = statuses
            .iter()
            .map(|status| status["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        for status in statuses.into_iter().skip(published) {
            if signal.is_cancelled() {
                return Ok(());
            }
            self.publish_status(ui, status).await?;
        }
        for id in &self.ids {
            if !next.contains(id) {
                ui.remove_status(id)
                    .await
                    .map_err(|_| "Powerline data publication failed.")?;
            }
        }
        self.ids = next;
        Ok(())
    }
    pub(crate) async fn clear(&mut self, ui: &dyn ExtensionUi) -> Result<()> {
        let mut failed = false;
        if let Some(h) = self.handle.take() {
            failed = h.close().await.is_err()
        }
        for id in self.ids.drain(..) {
            failed |= ui.remove_status(&id).await.is_err()
        }
        if failed {
            Err("Powerline data cleanup failed.".into())
        } else {
            Ok(())
        }
    }
}
