use crate::{
    models::{Choice, safe},
    review::{pages, string},
};
use felan_extension::{ExtensionApi, ExtensionContext, Result, ui::*};
use felan_models::CancellationToken;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;
static UI: LazyLock<Value> = LazyLock::new(|| felan_json::parse(include_str!("ui.json")).unwrap());
pub(super) fn template(k: &str) -> Value {
    UI[k].clone()
}
fn action(id: &str, label: &str) -> Value {
    json!({"id":id,"label":label,"target":"element","outcome":"submit"})
}
fn check(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        Err("Fusion was cancelled.".into())
    } else {
        Ok(())
    }
}
pub(super) async fn form(
    api: &ExtensionApi,
    form: Value,
    signal: &CancellationToken,
) -> Result<Option<Value>> {
    check(signal)?;
    let parsed = UiForm::from_wire(form.clone()).map_err(|e| e.to_string())?;
    let result = api
        .ui
        .request(
            parsed,
            RequestOptions {
                signal: Some(signal.clone()),
                ..Default::default()
            },
        )
        .await?;
    check(signal)?;
    match result {
        UiRequestResult::Deferred { interaction_id } => {
            api.ui.notify(UiStatusSeverity::Info,&format!("Fusion is waiting for interaction {interaction_id}; no model requests were started.")).await?;
            Ok(None)
        }
        UiRequestResult::Cancelled { .. } => Ok(None),
        UiRequestResult::Answered { answer } => {
            let a = felan_protocol::wire::validate_ui_form_answer(&form, &json!(answer))
                .map_err(|e| e.to_string())?;
            Ok((a["outcome"] != "cancel").then_some(a))
        }
    }
}
pub(super) struct Event {
    pub req: Value,
    pub signal: CancellationToken,
    pub reply: oneshot::Sender<Result<()>>,
}
pub(super) struct View {
    handle: Arc<dyn ElementHandle>,
    pub value: Value,
    inbox: mpsc::Receiver<Event>,
}
impl View {
    pub async fn open(
        api: &ExtensionApi,
        mut v: Value,
        signal: &CancellationToken,
    ) -> Result<Self> {
        let (tx, inbox) = mpsc::channel::<Event>(8);
        v["id"] = format!("fusion-{}", Uuid::now_v7()).into();
        v["revision"] = 1.into();
        check(signal)?;
        let handle = api
            .ui
            .present_wire(
                v.clone(),
                PresentOptions {
                    signal: Some(signal.clone()),
                    on_action: Some(Arc::new(move |r, c| {
                        let tx = tx.clone();
                        Box::pin(async move {
                            check(&c.signal)?;
                            let (reply, rx) = oneshot::channel();
                            tx.send(Event {
                                req: json!(r),
                                signal: c.signal,
                                reply,
                            })
                            .await
                            .map_err(|_| "Fusion presentation is closed.")?;
                            rx.await.map_err(|_| "Fusion presentation is closed.")?
                        })
                    })),
                },
            )
            .await?;
        Ok(Self {
            handle,
            value: v,
            inbox,
        })
    }
    pub async fn next(&mut self, signal: &CancellationToken) -> Option<Event> {
        loop {
            let event =
                tokio::select! {biased;_=signal.cancelled()=>return None,r=self.inbox.recv()=>r?};
            match check(&event.signal).and_then(|_| {
                felan_protocol::wire::validate_ui_action(&self.value, &event.req)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }) {
                Ok(()) => return Some(event),
                Err(e) => {
                    let _ = event.reply.send(Err(e));
                }
            }
        }
    }
    pub async fn update(&mut self, mut v: Value) -> Result<()> {
        v["id"] = self.value["id"].clone();
        v["revision"] = (self.value["revision"].as_u64().unwrap() + 1).into();
        self.handle.update_wire(v.clone()).await?;
        self.value = v;
        Ok(())
    }
    pub async fn close(self) -> Result<()> {
        drop(self.inbox);
        self.handle.close().await
    }
}
pub(super) async fn progress(
    api: &ExtensionApi,
    label: &str,
    parent: &CancellationToken,
) -> Result<(Arc<dyn ElementHandle>, CancellationToken)> {
    let signal = parent.child_token();
    let mut value = template("progress");
    value["id"] = format!("fusion-{}", Uuid::now_v7()).into();
    value["revision"] = 1.into();
    value["label"] = label.into();
    value["fallback"] =
        format!("{label}. Cancellation is best effort; provider charges may still apply.").into();
    let control = signal.clone();
    let source = value.clone();
    let handle = api
        .ui
        .present_wire(
            value,
            PresentOptions {
                signal: Some(parent.clone()),
                on_action: Some(Arc::new(move |r, c| {
                    let result = check(&c.signal).and_then(|_| {
                        felan_protocol::wire::validate_ui_action(&source, &json!(r))
                            .map_err(|e| e.to_string())
                            .map(|_| control.cancel())
                    });
                    Box::pin(async move { result })
                })),
            },
        )
        .await?;
    Ok((handle, signal))
}
pub(super) struct Picker {
    choices: Vec<(String, String, bool)>,
    participants: Vec<String>,
    comparison: String,
    query: String,
    page: usize,
}
impl Picker {
    pub fn new(available: &[Choice], lineup: &Value, ctx: &ExtensionContext) -> Result<Self> {
        if available.len() < 2 {
            return Err("Fusion requires at least two available authenticated text models.".into());
        }
        let participants: Vec<String> =
            serde_json::from_value(lineup["participants"].clone()).map_err(|e| e.to_string())?;
        let comparison = if lineup["fusionModel"] == "inherit" {
            ctx.model
                .as_ref()
                .map(|m| format!("{}/{}", m.provider, m.id))
                .unwrap_or("inherit".into())
        } else {
            string(&lineup["fusionModel"]).into()
        };
        let mut choices = vec![];
        for reference in participants.iter().chain([&comparison]) {
            if !reference.is_empty()
                && !available.iter().any(|c| &c.reference == reference)
                && !choices.iter().any(|(r, _, _)| r == reference)
            {
                choices.push((
                    reference.clone(),
                    format!("Unavailable: {reference}"),
                    false,
                ));
            }
        }
        choices.extend(
            available
                .iter()
                .map(|c| (c.reference.clone(), c.label.clone(), true)),
        );
        Ok(Self {
            choices,
            participants,
            comparison,
            query: String::new(),
            page: 0,
        })
    }
    fn known(&self, r: &str) -> bool {
        self.choices.iter().any(|(s, _, known)| s == r && *known)
    }
    pub fn render(&mut self) -> Value {
        let mut v = template("picker");
        let q = self.query.to_lowercase();
        let filtered: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, (r, l, _))| format!("{r} {l}").to_lowercase().contains(&q))
            .collect();
        let pages = filtered.len().div_ceil(40).max(1);
        self.page = self.page.min(pages - 1);
        let missing = self.participants.iter().any(|r| !self.known(r));
        let other = !self.comparison.is_empty() && !self.known(&self.comparison);
        let mut lines = vec![];
        if missing || other {
            lines.push("Unavailable saved model choices must be replaced before saving.".into());
        }
        if missing {
            lines.push("Remove or replace unavailable participants.".into());
        }
        if other {
            lines.push("Choose an available comparison / fusion model.".into());
        }
        lines.push(format!(
            "Participants: {}",
            if self.participants.is_empty() {
                "none".into()
            } else {
                self.participants.join(", ")
            }
        ));
        lines.push(format!(
            "Comparison: {}",
            if self.comparison.is_empty() {
                "none"
            } else {
                &self.comparison
            }
        ));
        lines.push(format!("Page {}/{pages}. Select two to eight participants and a comparison model, then save explicitly.",self.page+1));
        v["fallback"] = lines.join("\n").into();
        v["items"]=filtered.into_iter().skip(self.page*40).take(40).map(|(i,(r,l,_))|json!({"id":format!("model-{i}"),"values":{"model":l,"participant":self.participants.contains(r),"comparison":*r==self.comparison},"fallback":r})).collect();
        v["query"]["values"]["query"] = self.query.clone().into();
        let mut paging = json!({});
        let actions = v["actions"].as_array_mut().unwrap();
        let mut i = 3;
        if self.page > 0 {
            actions.insert(i, action("previous", "Previous models"));
            paging["previousActionId"] = "previous".into();
            i += 1;
        }
        if self.page + 1 < pages {
            actions.insert(i, action("next", "Next models"));
            paging["nextActionId"] = "next".into();
        }
        if pages > 1 {
            v["paging"] = paging;
        }
        v
    }
    pub async fn choose(
        mut self,
        api: &ExtensionApi,
        ctx: &dyn crate::Session,
        signal: &CancellationToken,
    ) -> Result<Option<Value>> {
        let mut view = View::open(api, self.render(), signal).await?;
        let mut selected = None;
        while let Some(event) = view.next(signal).await {
            let id = string(&event.req["actionId"]);
            let res = async {
                match id {
                    "save" => {
                        if !(2..=8).contains(&self.participants.len()) || self.participants.iter().any(|r|!self.known(r)) || !self.known(&self.comparison) {
                            return Err("Select two to eight available participants and one comparison model before saving.".into());
                        }
                        let v = json!({"participants": self.participants, "fusionModel": self.comparison});
                        ctx.append("felan.fusion-lineup.v1", v.clone())?;
                        if let Err(err) = api.config_binding.update(v.as_object().unwrap().clone()).await {
                            check(signal)?;
                            check(&event.signal)?;
                            let msg = format!("Fusion lineup is saved for this session, but global settings persistence failed: {}", safe(&err, 400));
                            api.ui.notify(UiStatusSeverity::Error, &msg).await?;
                            return Err(msg);
                        }
                        check(signal)?;
                        check(&event.signal)?;
                        selected = Some(v);
                        return Ok(true);
                    }
                    "cancel" => return Ok(true),
                    "next" => self.page += 1,
                    "previous" => self.page = self.page.saturating_sub(1),
                    "clear" => { self.participants.clear(); self.comparison.clear(); }
                    "search" => {self.query=string(&event.req["values"]["query"]).into(); self.page=0;}
                    _ => {
                        let (r, _, known) = string(&event.req["itemId"]).strip_prefix("model-").and_then(|n| n.parse::<usize>().ok()).and_then(|i|self.choices.get(i)).ok_or("Unknown Fusion model choice.")?;
                        if id == "comparison" {
                            if !*known {return Err("Choose an available comparison / fusion model.".into());}
                            self.comparison = r.clone();
                        } else if let Some(i) = self.participants.iter().position(|v| v == r) {
                            self.participants.remove(i);
                        } else {
                            if !*known {return Err("Remove or replace unavailable participants.".into());}
                            if self.participants.len() >= 8 {return Err("Fusion supports at most eight participants.".into());}
                            self.participants.push(r.clone());
                        }
                    }
                }
                view.update(self.render()).await?;
                Ok(false)
            }.await;
            let done = res == Ok(true);
            let _ = event.reply.send(res.map(|_| ()));
            if done {
                break;
            }
        }
        view.close().await?;
        Ok(selected)
    }
}
pub(super) fn document(r: &Value, page: &mut usize, busy: bool, retry: bool) -> Value {
    let mut v = template("document");
    let pages = pages(r);
    *page = (*page).min(pages.len() - 1);
    v["title"] = format!("Fusion review ({}/{})", *page + 1, pages.len()).into();
    v["markdown"] = pages[*page].clone().into();
    let original = v["actions"].as_array().unwrap();
    let mut actions = vec![];
    if !busy {
        if *page > 0 {
            actions.push(action("previous", "Previous page"));
        }
        if *page + 1 < pages.len() {
            actions.push(action("next", "Next page"));
        }
        if r["failures"].as_array().is_some_and(|a| !a.is_empty()) {
            actions.push(action(
                "retry-participants",
                "Retry failed participants and compare",
            ));
        }
        if r["answers"].as_array().unwrap().len() >= 2 {
            actions.push(original[0].clone());
        }
        if r.get("comparison").is_some() {
            actions.push(original[1].clone());
            if retry {
                actions.push(action("retry-synthesis", "Retry synthesis"));
            }
        }
        actions.push(original[2].clone());
    }
    v["actions"] = actions.into();
    v
}
