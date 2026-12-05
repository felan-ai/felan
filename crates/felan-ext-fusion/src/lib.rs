//! Compare independent answers and synthesize only after a review action.
mod config;
mod models;
mod review;
mod ui;
use async_trait::async_trait;
use felan_extension::{
    Command, Extension, ExtensionApi, ExtensionContext, Init, MessageOptions, Result,
    config::ConfigDefinition,
    hooks::{
        CustomMessage, SessionBeforeFork, SessionBeforeSwitch, SessionBeforeTree, SessionShutdown,
    },
    services::{MODELS_SERVICE, Requirements},
    ui::UiStatusSeverity,
};
use felan_models::{CancellationToken, InputContent};
use models::{Models, now, safe};
use review::{ENTRY, string};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;
use ui::{Picker, View, document, form, progress, template};

pub struct FusionExtension;
struct App {
    api: ExtensionApi,
    models: Option<Models>,
    life: Mutex<Life>,
    command: AsyncMutex<()>,
}
#[derive(Default)]
struct Life {
    token: CancellationToken,
    stopped: bool,
    stopping: bool,
}
struct Linked {
    signal: CancellationToken,
    watch: Option<tokio::task::JoinHandle<()>>,
}
impl Linked {
    fn new(parent: &CancellationToken, other: Option<&CancellationToken>) -> Self {
        let signal = parent.child_token();
        let watch = other.map(|s| {
            if s.is_cancelled() {
                signal.cancel();
            }
            let target = signal.clone();
            let source = s.clone();
            tokio::spawn(async move {
                source.cancelled().await;
                target.cancel();
            })
        });
        Self { signal, watch }
    }
}
impl Drop for Linked {
    fn drop(&mut self) {
        self.signal.cancel();
        if let Some(h) = &self.watch {
            h.abort();
        }
    }
}
trait Session: Send + Sync {
    fn context(&self) -> &ExtensionContext;
    fn idle(&self) -> Result<bool>;
    fn latest(&self, key: &str, valid: fn(&Value) -> bool) -> Result<Option<Value>>;
    fn append(&self, key: &str, data: Value) -> Result<()>;
}
impl Session for ExtensionContext {
    fn context(&self) -> &ExtensionContext {
        self
    }
    fn idle(&self) -> Result<bool> {
        self.session()?.is_idle()
    }
    fn append(&self, key: &str, data: Value) -> Result<()> {
        self.session()?.append_entry(key, Some(data))
    }
    fn latest(&self, key: &str, valid: fn(&Value) -> bool) -> Result<Option<Value>> {
        self.read_transcript(|t| {
            t.get_branch(None)
                .into_iter()
                .rev()
                .find(|e| e["type"] == "custom" && e["customType"] == key)
                .map(|e| &e["data"])
                .filter(|v| valid(v))
                .cloned()
        })
    }
}
fn persist(ctx: &dyn Session, r: &Value) -> Result<()> {
    if !review::valid(r) {
        return Err(
            "Fusion review exceeds the saved review limits or is invalid. It was not truncated."
                .into(),
        );
    }
    ctx.append(ENTRY, r.clone())
}
impl App {
    async fn stop(&self, permanent: bool) {
        {
            let mut life = self.life.lock().unwrap();
            life.token.cancel();
            life.stopped |= permanent;
            life.stopping = true;
        }
        let _wait = self.command.lock().await;
        let mut life = self.life.lock().unwrap();
        life.stopping = false;
        if !life.stopped {
            life.token = CancellationToken::new();
        }
    }
    async fn command(&self, raw: &str, ctx: &dyn Session, models_only: bool) -> Result<()> {
        let token = {
            let life = self.life.lock().unwrap();
            if life.stopped || life.stopping {
                return Err("Fusion is shutting down.".into());
            }
            life.token.clone()
        };
        let Some(models) = &self.models else {
            return self
                .api
                .ui
                .notify(
                    UiStatusSeverity::Warning,
                    "Fusion requires a configured Models service.",
                )
                .await;
        };
        let guard = self.command.try_lock();
        if guard.is_err() || !ctx.idle()? {
            return self
                .api
                .ui
                .notify(
                    UiStatusSeverity::Warning,
                    "Finish the active command or agent turn before opening Fusion.",
                )
                .await;
        }
        let linked = Linked::new(&token, ctx.context().signal.as_ref());
        let r = self
            .run(models, ctx, raw, models_only, &linked.signal)
            .await;
        if let Err(e) = r
            && !linked.signal.is_cancelled()
        {
            self.api
                .ui
                .notify(UiStatusSeverity::Error, &safe(&e, 400))
                .await?;
        }
        Ok(())
    }
    async fn choose(
        &self,
        models: &Models,
        ctx: &dyn Session,
        signal: &CancellationToken,
        lineup: &Value,
    ) -> Result<Option<Value>> {
        let catalogue = models.catalogue(signal).await?;
        Picker::new(&catalogue, lineup, ctx.context())?
            .choose(&self.api, ctx, signal)
            .await
    }
    async fn run(
        &self,
        models: &Models,
        ctx: &dyn Session,
        raw: &str,
        models_only: bool,
        signal: &CancellationToken,
    ) -> Result<()> {
        let mut lineup=ctx.latest("felan.fusion-lineup.v1",review::lineup)?.unwrap_or_else(||json!({"participants":self.api.config["participants"],"fusionModel":self.api.config["fusionModel"]}));
        if models_only {
            self.choose(models, ctx, signal, &lineup).await?;
            return Ok(());
        }
        let raw = raw.trim();
        let mut saved = if raw.is_empty() {
            ctx.latest(ENTRY, review::valid)?
                .filter(|v| v.get("fused").is_none())
        } else {
            None
        };
        if saved.is_none() {
            let prompt = if !raw.is_empty() {
                raw.to_owned()
            } else {
                let Some(a) = form(&self.api, template("prompt"), signal).await? else {
                    return Ok(());
                };
                string(&a["values"]["prompt"]).trim().into()
            };
            if prompt.is_empty() || review::len(&prompt) > 20000 {
                return Err(
                    "Fusion requires a nonempty prompt of at most 20000 characters.".into(),
                );
            }
            loop {
                let cat = models.catalogue(signal).await?;
                if lineup["fusionModel"] == "inherit"
                    && let Some(m) = &ctx.context().model
                {
                    lineup["fusionModel"] = format!("{}/{}", m.provider, m.id).into();
                }
                if !review::lineup(&lineup)
                    || std::iter::once(&lineup["fusionModel"])
                        .chain(lineup["participants"].as_array().into_iter().flatten())
                        .any(|r| !cat.iter().any(|c| r == &c.reference))
                {
                    let Some(new) = self.choose(models, ctx, signal, &lineup).await? else {
                        return Ok(());
                    };
                    lineup = new;
                }
                let names: Vec<String> = serde_json::from_value(lineup["participants"].clone())
                    .map_err(|e| e.to_string())?;
                let mut confirm = template("confirm");
                confirm["markdown"]=review::markdown(&format!("Participants: {}\nComparison model: {}\nThis makes {} model requests. Provider charges may apply. Comparison does not synthesize or run tools.",names.join(", "),string(&lineup["fusionModel"]),names.len()+1)).into();
                let Some(a) = form(&self.api, confirm, signal).await? else {
                    return Ok(());
                };
                if a["actionId"] == "compare" {
                    break;
                }
                let Some(new) = self.choose(models, ctx, signal, &lineup).await? else {
                    return Ok(());
                };
                lineup = new;
            }
            let names = serde_json::from_value::<Vec<String>>(lineup["participants"].clone())
                .map_err(|e| e.to_string())?;
            let mut r = json!({"prompt":prompt,"participants":lineup["participants"],"fusionModel":lineup["fusionModel"],"answers":[],"updatedAt":now()});
            let (handle, s) = progress(
                &self.api,
                "Asking participants and comparing answers",
                signal,
            )
            .await?;
            let result = async {
                validate_models(models, &r, &s).await?;
                let outcome = models.panel(&mut r, &names, &s).await;
                if !s.is_cancelled() {
                    persist(ctx, &r)?;
                    saved = Some(r);
                }
                outcome
            }
            .await;
            handle.close().await?;
            self.report(result, signal).await?;
        }
        if let Some(mut review) = saved
            && !signal.is_cancelled()
        {
            self.show(models, ctx, signal, &mut review).await?;
        }
        Ok(())
    }
    async fn report(&self, result: Result<()>, s: &CancellationToken) -> Result<()> {
        if let Err(err) = result
            && !s.is_cancelled()
            && err != "Fusion was cancelled."
        {
            self.api
                .ui
                .notify(UiStatusSeverity::Error, &safe(&err, 400))
                .await?;
        }
        Ok(())
    }
    async fn show(
        &self,
        models: &Models,
        ctx: &dyn Session,
        signal: &CancellationToken,
        r: &mut Value,
    ) -> Result<()> {
        let mut page = 0;
        let mut last = None;
        let mut view = View::open(&self.api, document(r, &mut page, false, false), signal).await?;
        while let Some(event) = view.next(signal).await {
            let id = string(&event.req["actionId"]);
            if id == "close" {
                let _ = event.reply.send(Ok(()));
                break;
            }
            let linked = Linked::new(signal, Some(&event.signal));
            let res = async {
                if id == "next" {
                    page += 1;
                } else if id == "previous" {
                    page = page.saturating_sub(1);
                } else {
                    let retry = id.starts_with("retry-") && id != "retry-synthesis";
                    if retry {
                        let obj = r.as_object_mut().unwrap();
                        obj.shift_remove("comparison");
                        obj.shift_remove("fused");
                        persist(ctx, r)?;
                    } else if id != "retry-synthesis" {
                        last = Some(event.req["values"].clone());
                    }
                    let (handle, s) = progress(
                        &self.api,
                        if retry {
                            "Retrying and comparing answers"
                        } else {
                            "Synthesizing reviewed answers"
                        },
                        &linked.signal,
                    )
                    .await?;
                    let res = async {
                        view.update(document(r, &mut page, true, last.is_some()))
                            .await?;
                        validate_models(models, r, &s).await?;
                        let mut next = r.clone();
                        let result = if id == "retry-participants" {
                            let targets = r["failures"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|f| string(&f["model"]).into())
                                .collect::<Vec<_>>();
                            models.panel(&mut next, &targets, &s).await
                        } else if id == "retry-comparison" {
                            models.compare(&mut next, &s).await
                        } else {
                            let args = last.as_ref().unwrap();
                            let target = args["model"]
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| string(&r["fusionModel"]));
                            let prompt = review::synthesize(
                                r,
                                args["instruction"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty()),
                            );
                            next["fused"] = models.request(target, &prompt, &s).await?;
                            next["updatedAt"] = now().into();
                            Ok(())
                        };
                        if event.signal.is_cancelled() || s.is_cancelled() {
                            return Err("Fusion was cancelled.".into());
                        }
                        if result.is_ok() || id == "retry-participants" {
                            persist(ctx, &next)?;
                            *r = next;
                        }
                        result?;
                        if !retry {
                            self.api.actions.send_message(
                                CustomMessage {
                                    custom_type: ENTRY.into(),
                                    content: InputContent::Text(string(&r["fused"]["text"]).into()),
                                    details: Some(json!({"model":r["fused"]["model"]})),
                                    display: true,
                                },
                                MessageOptions {
                                    trigger_turn: Some(false),
                                    ..Default::default()
                                },
                            )?;
                        }
                        Ok(())
                    }
                    .await;
                    handle.close().await?;
                    self.report(res, &linked.signal).await?;
                }
                if !signal.is_cancelled() {
                    view.update(document(r, &mut page, false, last.is_some()))
                        .await?;
                }
                if event.signal.is_cancelled() {
                    return Err("This operation was aborted".into());
                }
                Ok(())
            }
            .await;
            let _ = event.reply.send(res);
        }
        view.close().await
    }
}
async fn validate_models(models: &Models, r: &Value, s: &CancellationToken) -> Result<()> {
    let cat = models.catalogue(s).await?;
    for model in r["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .chain([&r["fusionModel"]])
    {
        if !cat.iter().any(|c| model == &c.reference) {
            return Err(format!(
                "Fusion model is no longer available: {}",
                string(model)
            ));
        }
    }
    Ok(())
}
#[async_trait]
impl Extension for FusionExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-fusion"
    }
    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![MODELS_SERVICE.key()],
            ..Default::default()
        }
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(config::definition())
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let models = init
            .api
            .services
            .get(&MODELS_SERVICE)?
            .map(|service| Models {
                service,
                config: init.api.config.clone(),
            });
        let app = Arc::new(App {
            api: init.api.clone(),
            models,
            life: Default::default(),
            command: Default::default(),
        });
        let reg = &init.api.registration;
        let defs = felan_json::parse(include_str!("declarations.json")).unwrap();
        for d in defs["commands"].as_array().unwrap() {
            let app = app.clone();
            let name = string(&d["name"]);
            let picker = name == "fusion-models";
            reg.register_command(
                name,
                Command {
                    description: Some(string(&d["description"]).into()),
                    handler: Arc::new(move |raw, ctx| {
                        let app = app.clone();
                        Box::pin(async move { app.command(raw, ctx, picker).await })
                    }),
                },
            )?;
        }
        macro_rules! stop {
            ($e:ty,$permanent:expr) => {{
                let app = app.clone();
                reg.on::<$e>(move |_, _| {
                    let app = app.clone();
                    Box::pin(async move {
                        app.stop($permanent).await;
                        Ok(None)
                    })
                })?;
            }};
        }
        stop!(SessionBeforeSwitch, false);
        stop!(SessionBeforeFork, false);
        stop!(SessionBeforeTree, false);
        stop!(SessionShutdown, true);
        Ok(())
    }
}

#[cfg(test)]
mod parity;
