//! Publishes Powerline views and statuses for every session mode.
mod data;
mod git;
mod presentation;
mod subscription;
use async_trait::async_trait;
use felan_extension::{
    Extension, ExtensionApi, ExtensionContext, Init, Result, config::*, hooks::*, services::*,
};
use felan_runtime::CancellationToken;
use presentation::{Presentation, segment};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    future::{Future, poll_fn, ready},
    sync::{Arc, Mutex},
    task::Poll,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
#[derive(Default)]
pub struct PowerlineExtension;
fn config() -> ConfigDefinition {
    let boolean = |b, desc| ConfigField::new(FieldType::Boolean, json!(b), desc);
    let number = |def: u32, max: u32, desc| {
        let mut f = ConfigField::new(FieldType::Number, json!(def), desc);
        f.validate = Some(Arc::new(move |v| {
            (!v.as_f64()
                .is_some_and(|n| n.fract() == 0. && (1. ..=max as f64).contains(&n)))
            .then(|| format!("must be an integer from 1 to {max}"))
        }));
        f
    };
    ConfigDefinition {
        id: "powerline".into(),
        title: "Powerline".into(),
        fields: [
            (
                "showWorkingTree".into(),
                boolean(true, "Collect Git working-tree changes"),
            ),
            (
                "showStashCount".into(),
                boolean(false, "Collect Git stash count"),
            ),
            (
                "periodDays".into(),
                number(7, 3650, "Savings query period in days"),
            ),
            (
                "maxWindows".into(),
                number(3, 8, "Maximum subscription usage windows"),
            ),
        ]
        .into_iter()
        .collect(),
    }
}
#[async_trait]
impl Extension for PowerlineExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-powerline"
    }
    fn config_definition(&self) -> Option<ConfigDefinition> {
        Some(config())
    }
    fn service_requirements(&self) -> Requirements {
        Requirements {
            optional: vec![
                MODELS_SERVICE.key(),
                SESSIONS_SERVICE.key(),
                USAGE_SERVICE.key(),
            ],
            ..Default::default()
        }
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<()> {
        let api = &init.api;
        let sessions = api.services.get(&SESSIONS_SERVICE)?;
        let shared = sessions.as_ref().is_none_or(|service| {
            let session = service.current();
            session.id == session.root
        });
        let services = Sources {
            models: if shared {
                api.services.get(&MODELS_SERVICE)?
            } else {
                None
            },
            usage: if shared {
                api.services.get(&USAGE_SERVICE)?
            } else {
                None
            },
            sessions,
            shared,
        };
        let (tx, rx) = watch::channel(Request::default());
        let tx = Arc::new(tx);
        let shutdown = CancellationToken::new();
        let worker = Arc::new(Mutex::new(None));
        let start = Mutex::new(Some((services, rx)));
        let channel = tx.clone();
        let api2 = api.clone();
        let signal = shutdown.clone();
        let job = worker.clone();
        api.registration.on::<SessionStart>(move |_, ctx| {
            let start = start.lock().unwrap().take();
            let ctx = ctx.clone();
            let channel = channel.clone();
            let api = api2.clone();
            let signal = signal.clone();
            let job = job.clone();
            Box::pin(async move {
                if let Some((sources, rx)) = start {
                    let mut worker = Worker::new(&api, &sources);
                    worker.refresh_shared(&api, &sources, &ctx, &signal, false);
                    worker.refresh_executions(0, sources.sessions.as_ref(), &signal);
                    let providers = provider_count(&ctx).await;
                    let mut initial = Box::pin({
                        let api = api.clone();
                        let ctx = ctx.clone();
                        let signal = signal.clone();
                        let shared = sources.shared;
                        async move {
                            let result = worker
                                .publish_initial(&api, &ctx, &signal, shared, providers)
                                .await;
                            (worker, result)
                        }
                    });
                    // A ready view belongs in the attach snapshot. A host that needs to wait
                    // for UI I/O must leave activation free to return and shutdown free to cancel.
                    let polled = tokio::task::unconstrained(poll_fn(|cx| {
                        Poll::Ready(initial.as_mut().poll(cx))
                    }))
                    .await;
                    let updates = Arc::downgrade(&channel);
                    channel.send_modify(|req| req.ctx = Some(ctx));
                    *job.lock().unwrap() = Some(tokio::spawn(async move {
                        let (worker, statuses) = match polled {
                            Poll::Ready(result) => result,
                            Poll::Pending => initial.await,
                        };
                        run(api, sources, rx, updates, signal, worker, statuses).await
                    }));
                } else {
                    channel.send_modify(|req| {
                        req.ctx = Some(ctx);
                        req.refresh += 1;
                    });
                }
                Ok(None)
            })
        })?;
        macro_rules! hook {
            ($ty:ty,$force:expr) => {{
                let tx = tx.clone();
                api.registration.on::<$ty>(move |_, ctx| {
                    tx.send_modify(|req| {
                        req.ctx = Some(ctx.clone());
                        req.force += u64::from($force);
                        req.refresh += 1;
                    });
                    Box::pin(async { Ok(None) })
                })?;
            }};
        }
        hook!(AgentStart, false);
        hook!(AgentEnd, false);
        hook!(TurnEnd, false);
        hook!(ToolExecutionEnd, false);
        hook!(SessionCompact, false);
        hook!(SessionTree, false);
        hook!(ThinkingLevelSelect, false);
        hook!(ModelSelect, true);
        if shared {
            api.registration
                .on::<AfterProviderResponse>(move |e, ctx| {
                    if ctx
                        .model
                        .as_ref()
                        .is_some_and(|m| m.provider.eq_ignore_ascii_case("claude-code"))
                    {
                        tx.send_modify(|r| {
                            if r.ctx.is_some() {
                                r.ctx = Some(ctx.clone());
                                r.headers = json!(e.headers);
                                r.response += 1;
                            }
                        })
                    }
                    Box::pin(async { Ok(None) })
                })?;
        }
        api.registration.on::<SessionShutdown>(move |_, _| {
            shutdown.cancel();
            let job = worker.lock().unwrap().take();
            Box::pin(async move {
                if let Some(job) = job {
                    job.await.map_err(|e| e.to_string())??;
                }
                Ok(None)
            })
        })?;
        Ok(())
    }
}
#[derive(Clone, Default)]
struct Request {
    ctx: Option<ExtensionContext>,
    force: u64,
    refresh: u64,
    response: u64,
    executions: u64,
    headers: Value,
}
struct Sources {
    shared: bool,
    models: Option<Arc<dyn ModelsService>>,
    sessions: Option<Arc<dyn SessionsService>>,
    usage: Option<Arc<dyn UsageService>>,
}
async fn executions(service: &dyn SessionsService, signal: &CancellationToken) -> Option<[f64; 5]> {
    let mut sum = [0.; 5];
    let mut cursor = None;
    loop {
        if signal.is_cancelled() {
            return None;
        }
        let p = service
            .executions(
                true,
                PageOptions {
                    cursor,
                    signal: Some(signal.clone()),
                    limit: None,
                },
            )
            .await
            .ok()?;
        for e in p.items {
            if let Some(u) = e.usage {
                for (v, n) in
                    sum.iter_mut()
                        .zip([u.input, u.output, u.cache_read, u.cache_write, u.cost])
                {
                    *v += n
                }
            }
        }
        cursor = p.next_cursor.filter(|s| !s.is_empty());
        if cursor.is_none() {
            return Some(sum);
        }
    }
}
async fn provider_count(ctx: &ExtensionContext) -> Result<usize> {
    match &ctx.model_registry {
        None => Ok(0),
        Some(registry) => Ok(registry
            .get_available()
            .await?
            .into_iter()
            .map(|model| model.provider)
            .collect::<HashSet<_>>()
            .len()),
    }
}

struct Projection {
    git: Option<Value>,
    sub: subscription::Subscription,
    savings: Option<Value>,
    additional: [f64; 5],
    period: i64,
    view: Presentation,
}
impl Projection {
    async fn publish_view(
        &mut self,
        api: &ExtensionApi,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
        providers: usize,
    ) -> Result<Option<Vec<Value>>> {
        let mut sum = self.additional;
        let mut context = Value::Null;
        if let Some(session) = &ctx.session_access {
            ctx.read_transcript(|t| {
                for e in t
                    .entries()
                    .filter(|e| e["type"] == "message" && e["message"]["role"] == "assistant")
                {
                    let u = &e["message"]["usage"];
                    for (v, field) in sum.iter_mut().zip([
                        &u["input"],
                        &u["output"],
                        &u["cacheRead"],
                        &u["cacheWrite"],
                        &u["cost"]["total"],
                    ]) {
                        *v += field.as_f64().unwrap_or(0.);
                    }
                }
            })?;
            if let Some(u) = session.context_usage()? {
                context =
                    json!({"tokens":u.tokens,"percent":u.percent,"contextWindow":u.context_window})
            }
        }
        let session = json!({"input":sum[0],"output":sum[1],"cacheRead":sum[2],"cacheWrite":sum[3],"cost":sum[4]});
        let model = ctx.model.as_ref();
        let mut m = json!({"id":model.map_or("no-model",|m|&m.id),"provider":model.map_or("",|m|&m.provider),"reasoning":model.is_some_and(|m|m.reasoning)});
        if let Some(t) = ctx.thinking_level.as_ref().filter(|s| !s.is_empty()) {
            m["thinkingLevel"] = json!(t)
        }
        m["providerCount"] = json!(providers);
        let mut segments = vec![
            segment("directory", json!({"cwd":ctx.cwd})),
            segment("model", m),
            segment("session", session.clone()),
        ];
        if let Some(g) = &self.git {
            segments.push(segment("git", g.clone()))
        }
        if let Some(s) = &self.sub.values {
            segments.push(segment("subscription", s.clone()))
        }
        if let Some(s) = &self.savings {
            let mut data = s.clone();
            data["periodDays"] = json!(self.period);
            segments.push(segment("savings", data));
        }
        if let Some(window) = context["contextWindow"]
            .as_f64()
            .or_else(|| model.map(|m| m.context_window))
            .filter(|n| *n != 0.)
        {
            segments.push(segment("context",json!({"tokens":context["tokens"],"percent":context["percent"],"contextWindow":window})))
        }
        if let Some(host) = api.runtime.host().filter(|h| !h.version.is_empty()) {
            segments.push(segment("version", json!({"version":host.version})));
        }
        self.view
            .publish_view(api.ui.as_ref(), segments, session, context, signal)
            .await
    }
    async fn publish(
        &mut self,
        api: &ExtensionApi,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
    ) -> Result<bool> {
        let Some(statuses) = self
            .publish_view(api, ctx, signal, provider_count(ctx).await?)
            .await?
        else {
            return Ok(false);
        };
        self.view
            .publish_statuses(api.ui.as_ref(), statuses, 0, signal)
            .await?;
        Ok(true)
    }
}
enum Update {
    Git(Option<Value>),
    Savings(Option<SavingsSummary>),
    Executions(Option<[f64; 5]>),
    Subscription(&'static str, u64, Result<Option<SubscriptionUsage>>),
}
struct Worker {
    projection: Projection,
    max_windows: usize,
    git_busy: bool,
    savings_busy: bool,
    executions_busy: bool,
    seen_executions: Option<u64>,
    jobs: tokio::task::JoinSet<Update>,
}
impl Worker {
    fn new(api: &ExtensionApi, sources: &Sources) -> Self {
        let number = |key, default| {
            api.config
                .get(key)
                .and_then(Value::as_f64)
                .unwrap_or(default)
        };
        Self {
            projection: Projection {
                git: None,
                sub: Default::default(),
                savings: sources.usage.as_ref().map(|_| json!({"loading":true})),
                additional: [0.; 5],
                period: number("periodDays", 7.) as i64,
                view: Default::default(),
            },
            max_windows: number("maxWindows", 3.) as usize,
            git_busy: false,
            savings_busy: false,
            executions_busy: false,
            seen_executions: None,
            jobs: Default::default(),
        }
    }
    async fn publish_initial(
        &mut self,
        api: &ExtensionApi,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
        shared: bool,
        providers: Result<usize>,
    ) -> Result<(Vec<Value>, usize)> {
        let statuses = self
            .projection
            .publish_view(api, ctx, signal, providers?)
            .await?
            .unwrap_or_default();
        let mut published = 0;
        if shared
            && !signal.is_cancelled()
            && let Some(status) = statuses.first()
        {
            self.projection
                .view
                .publish_status(api.ui.as_ref(), status.clone())
                .await?;
            published = 1;
        }
        Ok((statuses, published))
    }

    fn refresh_shared(
        &mut self,
        api: &ExtensionApi,
        sources: &Sources,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
        force: bool,
    ) {
        if !sources.shared {
            return;
        }
        if !self.git_busy {
            let api = api.clone();
            let cwd = ctx.cwd.clone();
            let signal = signal.clone();
            let prior = self.projection.git.clone();
            self.git_busy = true;
            self.jobs.spawn(async move {
                Update::Git(git::refresh(&api, &cwd, &signal, prior.as_ref()).await)
            });
        }
        if !self.savings_busy
            && let Some(usage) = sources.usage.clone()
        {
            let signal = signal.clone();
            let period = self.projection.period;
            self.savings_busy = true;
            self.projection.savings.as_mut().unwrap()["loading"] = json!(true);
            self.jobs.spawn(async move {
                let to = now();
                let from = to.div_euclid(86_400_000) * 86_400_000 - (period - 1) * 86_400_000;
                Update::Savings(usage.query_savings(from, to, Some(&signal)).await.ok())
            });
        }
        if let Some(request) = self.projection.sub.prepare(
            ctx.model.as_ref(),
            sources.models.is_some(),
            signal,
            force,
            self.max_windows,
            now(),
        ) && let Some(models) = sources.models.clone()
        {
            self.jobs.spawn(async move {
                Update::Subscription(
                    request.provider,
                    request.id,
                    request.run(models.as_ref()).await,
                )
            });
        }
    }
    fn apply(&mut self, result: Update) -> bool {
        let projection = &mut self.projection;
        match result {
            Update::Git(git) => {
                self.git_busy = false;
                projection.git = git;
            }
            Update::Savings(result) => {
                self.savings_busy = false;
                if let Some(st) = &mut projection.savings {
                    st["loading"] = json!(false);
                    if let Some(r) = result {
                        st["result"] = json!({"savedCostUsd":r.saved_cost_usd,"hasUnpricedMeasurements":r.has_unpriced_measurements})
                    }
                }
            }
            Update::Executions(sum) => {
                self.executions_busy = false;
                if let Some(sum) = sum {
                    projection.additional = sum;
                }
            }
            Update::Subscription(p, id, result) => {
                return projection
                    .sub
                    .commit(p, id, result, self.max_windows, now());
            }
        }
        false
    }
    fn after_publication(
        &mut self,
        published: bool,
        mut finish_subscription: bool,
    ) -> Result<bool> {
        // The publisher keeps only the last state offered while a block is in flight.
        let mut publish_again = finish_subscription;
        if published {
            while let Some(job) = self.jobs.try_join_next() {
                publish_again = true;
                finish_subscription |= self.apply(job.map_err(|e| e.to_string())?);
            }
        }
        if finish_subscription && let Some(values) = &mut self.projection.sub.values {
            values["loading"] = json!(false);
        }
        Ok(publish_again)
    }
    fn refresh_executions(
        &mut self,
        revision: u64,
        service: Option<&Arc<dyn SessionsService>>,
        signal: &CancellationToken,
    ) {
        if self.executions_busy || self.seen_executions == Some(revision) {
            return;
        }
        let Some(service) = service.cloned() else {
            return;
        };
        self.seen_executions = Some(revision);
        self.executions_busy = true;
        let signal = signal.clone();
        self.jobs
            .spawn(async move { Update::Executions(executions(service.as_ref(), &signal).await) });
    }
}
async fn run(
    api: ExtensionApi,
    s: Sources,
    mut rx: watch::Receiver<Request>,
    updates: std::sync::Weak<watch::Sender<Request>>,
    signal: CancellationToken,
    mut worker: Worker,
    initial_statuses: Result<(Vec<Value>, usize)>,
) -> Result<()> {
    let mut unsubscribe = None;
    let mut current = Request::default();
    let mut timer = s.shared.then(|| {
        let period = Duration::from_secs(60);
        let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        timer
    });
    let result=async {
        let (statuses, published) = initial_statuses?;
        worker.projection.view.publish_statuses(api.ui.as_ref(), statuses, published, &signal).await?;
        let mut publish_again = worker.after_publication(true, false)?;
        loop {
            let mut refresh=false;let mut force=false;let mut finish_subscription=false;
            tokio::select! {
                biased;
                _=signal.cancelled()=>break,
                changed=rx.changed()=>{
                    if changed.is_err(){break}
                    let next=rx.borrow_and_update().clone();
                    if current.ctx.is_none() && next.ctx.is_some(){
                        if let Some(timer) = &mut timer { timer.reset(); }
                        if let Some(sessions)=&s.sessions {
                            let tx=updates.clone();
                            unsubscribe=Some(sessions.subscribe(Arc::new(move|e|{
                                if matches!(e,SessionsEvent::Execution(_)) && let Some(sender)=tx.upgrade(){sender.send_modify(|req|req.executions+=1)}
                            })));
                        }
                    }
                    refresh=next.refresh!=current.refresh;force=next.force!=current.force;
                    if next.response!=current.response {worker.projection.sub.headers(&next.headers,worker.max_windows);}
                    current=next;
                }
                _=ready(()),if publish_again=>{},
                _=async { if let Some(timer) = &mut timer { timer.tick().await; } },if current.ctx.is_some() && s.shared=>refresh=true,
                Some(job)=worker.jobs.join_next(),if !worker.jobs.is_empty()=>{
                    finish_subscription |= worker.apply(job.map_err(|e|e.to_string())?);
                    while let Some(job)=worker.jobs.try_join_next(){finish_subscription |= worker.apply(job.map_err(|e|e.to_string())?);}
                }
            }
            let Some(ctx)=current.ctx.as_ref()else{continue};
            worker.refresh_executions(current.executions,s.sessions.as_ref(),&signal);
            if refresh {
                worker.refresh_shared(&api, &s, ctx, &signal, force);
            }
            let published = worker.projection.publish(&api,ctx,&signal).await?;
            publish_again = worker.after_publication(published, finish_subscription)?;
        }
        Ok(())
    }.await;
    signal.cancel();
    if let Some(f) = unsubscribe {
        f()
    }
    while worker.jobs.join_next().await.is_some() {}
    let cleanup = worker.projection.view.clear(api.ui.as_ref()).await;
    if result.is_err() || cleanup.is_err() {
        let mut fields = serde_json::Map::new();
        fields.insert("component".into(), json!("powerline"));
        api.runtime.logger().error(
            fields,
            Some(if result.is_err() {
                "Powerline data projection failed."
            } else {
                "Powerline cleanup failed."
            }),
        );
    }
    cleanup.and(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn recorded() -> Value {
        felan_json::parse(include_str!("../tests/recorded.json")).unwrap()
    }
    #[test]
    fn git_formats_and_validated_segments() {
        let cases = recorded();
        for row in cases["status"].as_array().unwrap() {
            assert_eq!(json!(git::parse(row[0].as_str().unwrap())), row[1])
        }
        for row in cases["age"].as_array().unwrap() {
            assert_eq!(git::age(0, row[0].as_i64().unwrap() * 1000), row[1])
        }
        for row in cases["invalid"].as_array().unwrap() {
            assert_eq!(
                data::validate(&row[0])
                    .map(|_| row[0].clone())
                    .unwrap_or_else(Value::String),
                row[1]
            )
        }
    }
    #[test]
    fn config_matches_typescript() {
        let config = config();
        let expected = &recorded()["config"];
        let mut fields = json!({});
        for (k, v) in &config.fields {
            fields[k] = json!({"type":match v.kind{FieldType::Number=>"number",FieldType::Boolean=>"boolean",_=>unreachable!()},"default":v.default,"description":v.description});
        }
        assert_eq!(
            json!({"id":config.id,"title":config.title,"fields":fields}),
            *expected
        );
        for (key, v) in [("periodDays", 0), ("periodDays", 3651), ("maxWindows", 9)] {
            assert!(config.fields[key].validate.as_ref().unwrap()(&json!(v)).is_some());
        }
    }
    #[test]
    #[cfg_attr(not(feature = "migration"), ignore = "needs the TypeScript original")]
    fn live_node_oracle() {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/generate.mjs");
        match std::process::Command::new("node").arg(script).status() {
            Ok(s) => assert!(s.success()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("Skipping live Powerline oracle: node is missing.")
            }
            Err(e) => panic!("{e}"),
        }
    }
}
