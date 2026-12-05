use super::*;
use felan_extension::ui::UiStatusSeverity::{Error, Info, Warning};
use felan_models::clamp_thinking_level;
use models::{available, profiles, same, scoped, select, tiers};
use std::sync::atomic::Ordering;

pub(super) struct Transition {
    expected: String,
    external: Option<Model>,
    thinking: Option<String>,
}
impl Flow {
    fn automated(&self) -> bool {
        self.api
            .automation
            .selection
            .as_ref()
            .is_some_and(|s| s.is_automated())
    }
    pub(super) fn selected_model(&self, ctx: &ExtensionContext, m: &Model) -> Result<()> {
        let auto = self.automated();
        let mut t = self.transition.lock().unwrap();
        if let Some(t) = t.as_mut() {
            if t.expected == key(m) && (auto || self.api.automation.selection.is_none()) {
                return Ok(());
            }
            if !auto {
                t.external = Some(m.clone());
                t.thinking = ctx.thinking_level.clone();
            }
        }
        drop(t);
        if auto {
            return Ok(());
        }
        if self.state().phase == Phase::Idle {
            self.state().entry_profile = None;
            return Ok(());
        }
        self.clear(ctx)?;
        self.notify(
            ctx,
            &format!("Prewalk cancelled after the model changed to {}.", key(m)),
            Warning,
        )
    }
    pub(super) fn selected_thinking(
        &self,
        ctx: &ExtensionContext,
        l: &str,
        manual: bool,
    ) -> Result<()> {
        if !manual && (self.internal_thinking.load(Ordering::Acquire) || self.automated()) {
            return Ok(());
        }
        if let Some(t) = self.transition.lock().unwrap().as_mut() {
            t.thinking = Some(l.into());
            return Ok(());
        }
        if self.state().phase == Phase::Idle {
            self.state().entry_profile = None;
            return Ok(());
        }
        self.clear(ctx)?;
        let msg = if manual {
            format!("Prewalk cancelled after a manual thinking selection of {l}.")
        } else {
            format!("Prewalk cancelled after the thinking level changed to {l}.")
        };
        self.notify(ctx, &msg, Warning)
    }
    pub(super) fn thinking(&self) -> String {
        self.api
            .actions
            .context()
            .thinking_level
            .unwrap_or_else(|| "off".into())
    }
    fn set_thinking(&self, l: &str) -> Result<()> {
        self.internal_thinking.store(true, Ordering::Release);
        let result = self.api.set_thinking_level(l, Some(false));
        self.internal_thinking.store(false, Ordering::Release);
        result
    }
    async fn switch_model(&self, m: &Model) -> Result<(bool, Option<Model>, Option<String>)> {
        *self.transition.lock().unwrap() = Some(Transition {
            expected: key(m),
            external: None,
            thinking: None,
        });
        let switched = self.api.set_model(m.clone(), Some(false)).await;
        let retained = async {
            loop {
                let current = self.api.actions.context().model;
                let external = {
                    let mut lock = self.transition.lock().unwrap();
                    let t = lock.as_mut().unwrap();
                    let Some(m) = t
                        .external
                        .as_ref()
                        .filter(|m| current.as_ref().is_none_or(|v| !same(v, m)))
                    else {
                        break;
                    };
                    t.expected = key(m);
                    m.clone()
                };
                if !self.api.set_model(external.clone(), Some(false)).await? {
                    return Err(format!("could not retain manual model {}", key(&external)));
                }
            }
            let thinking = self
                .transition
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .thinking
                .clone();
            if let Some(l) = thinking {
                self.set_thinking(&l)?;
            }
            Ok(())
        }
        .await;
        let t = self.transition.lock().unwrap().take().unwrap();
        retained?;
        Ok((switched?, t.external, t.thinking))
    }
    pub(super) async fn start(&self, ctx: &ExtensionContext, armed: bool) -> Result<bool> {
        let guard = self.switch.lock().await;
        if !matches!(self.state().phase, Phase::Idle | Phase::Armed) {
            return Ok(false);
        }
        let Some(current) = &ctx.model else {
            self.fail(ctx, "Prewalk requires a selected planner model.")?;
            return Ok(false);
        };
        let generation = self.state().generation;
        let before = self.thinking();
        let options = profiles(Some(current), &available(ctx).await?, &before);
        let fresh = self.api.actions.context();
        if self.lifetime.is_cancelled()
            || self.state().generation != generation
            || self.thinking() != before
            || fresh.model.as_ref().is_none_or(|m| !same(m, current))
        {
            return Ok(false);
        }
        let entry = self.state().entry_profile.clone();
        let selected = options
            .iter()
            .find(|p| {
                entry
                    .as_ref()
                    .is_some_and(|e| same(&e.model, &p.model) && e.thinking == p.thinking)
            })
            .or(options.first());
        let Some(selected) = selected else {
            self.fail(ctx,"Prewalk requires an authenticated, scoped high-capability model supporting high planning effort on the current provider. Continue without Prewalk.")?;
            return Ok(false);
        };
        if self
            .api
            .automation
            .selection
            .as_ref()
            .and_then(|a| a.owner())
            .is_some()
        {
            self.fail(
                ctx,
                "Prewalk cannot enter while another workflow owns model selection.",
            )?;
            return Ok(false);
        }
        let tools = self.api.actions.get_active_tools()?;
        let release = self
            .api
            .automation
            .selection
            .as_ref()
            .map(|a| a.acquire(PACKAGE));
        let g = {
            let mut s = self.state();
            s.release = release;
            s.snapshot = Some((current.clone(), before));
            s.phase = Phase::Planning;
            s.generation += 1;
            s.classified = self.api.runtime.classifier().is_some() && !self.child;
            s.anchor = None;
            s.entry_active = false;
            s.request = s.last_prompt.clone();
            s.exit = false;
            s.run = Run::new(
                armed,
                tools.iter().any(|n| n == "TaskCreate") && tools.iter().any(|n| n == "TaskUpdate"),
                self.review(),
            );
            s.generation
        };
        let promoted = async {
            if !same(current, &selected.model) {
                let (ok, external, l) = self.switch_model(&selected.model).await?;
                if !self.active(Phase::Planning, g) {
                    return Ok(false);
                }
                if !ok {
                    return Err("planning model selection failed".to_owned());
                }
                if external.is_some() || l.is_some() {
                    self.clear(ctx)?;
                    return Ok(false);
                }
            }
            if self.thinking() != selected.thinking {
                self.set_thinking(selected.thinking)?
            }
            self.state().active_planner = Some(selected.model.clone());
            self.status(ctx)?;
            Ok(true)
        }
        .await;
        drop(guard);
        match promoted {
            Ok(b) => Ok(b),
            Err(e) => {
                if self.active(Phase::Planning, g) {
                    self.restore(ctx).await?;
                }
                self.notify(
                    ctx,
                    &format!("Prewalk planning promotion failed: {e}"),
                    Error,
                )?;
                Ok(false)
            }
        }
    }
    pub(super) async fn handoff(&self, ctx: &ExtensionContext) -> Result<()> {
        let _guard = self.switch.lock().await;
        let (g, snapshot, initial, planner, classified) = {
            let mut s = self.state();
            if s.phase != Phase::Planning || s.exit {
                return Ok(());
            }
            let Some((m, l)) = s.snapshot.clone() else {
                return Ok(());
            };
            s.phase = Phase::Handoff;
            s.anchor = None;
            (
                s.generation,
                m.clone(),
                l,
                s.active_planner.clone().unwrap_or(m),
                s.classified,
            )
        };
        self.status(ctx)?;
        let target = if tiers(&self.target) {
            if classified {
                self.recommendation(ctx, g).await?;
            }
            if !self.active(Phase::Handoff, g) {
                return Ok(());
            }
            let mut models = scoped(ctx)?;
            if models.is_empty()
                && let Some(reg) = &ctx.model_registry
            {
                models = reg.get_available().await?;
            }
            select(&self.target, &models, &planner)
                .cloned()
                .unwrap_or_else(|| planner.clone())
        } else {
            let (p, i) = self.target.split_once('/').unwrap();
            let registry = ctx
                .model_registry
                .as_ref()
                .ok_or("Model registry is unavailable")?;
            let Some(m) = registry.find(p, i) else {
                return self.fail(
                    ctx,
                    &format!("Prewalk target model is unavailable: {}.", self.target),
                );
            };
            let scope = scoped(ctx)?;
            let target = if scope.is_empty() {
                m
            } else if let Some(m) = scope.into_iter().find(|m| m.provider == p && m.id == i) {
                m
            } else {
                return self.fail(
                    ctx,
                    &format!(
                        "Prewalk target model is outside the current session model scope: {}.",
                        self.target
                    ),
                );
            };
            if !registry.has_configured_auth(p).await? {
                return self.fail(
                    ctx,
                    &format!(
                        "Prewalk target model is not authenticated: {}.",
                        self.target
                    ),
                );
            }
            target
        };
        if !self.active(Phase::Handoff, g) {
            return Ok(());
        }
        let id = key(&target);
        let level = self.cfg("targetThinking");
        let level = if level == "off" {
            "off"
        } else {
            clamp_thinking_level(&target, level)
        };
        let current = self.api.actions.context();
        let already = current.model.as_ref().is_some_and(|v| same(v, &target));
        let previous = self.thinking();
        let work = async {
            if !already {
                let (ok, external, thinking) = self.switch_model(&target).await?;
                if !self.active(Phase::Handoff, g) { return Ok(()); }
                if !ok { return self.fail(ctx, &format!("Prewalk could not switch to {id}.")); }
                let cancellation = external.map(|m| format!("Prewalk cancelled after the model changed to {}.", key(&m)))
                    .or_else(|| thinking.map(|t| format!("Prewalk cancelled after the thinking level changed to {t}.")));
                if let Some(msg) = cancellation { self.clear(ctx)?; return self.notify(ctx, &msg, Warning); }
            } else if level == previous && same(&target, &snapshot) && initial == previous {
                self.clear(ctx)?;
                let msg = format!("Prewalk target {id} at {level} thinking already matches the planner; continuing without a handoff.");
                return self.notify(ctx, &msg, Info);
            }
            self.set_thinking(level)?;
            let reference = |m: &Model| ModelReference { provider: m.provider.clone(), id: m.id.clone() };
            {
                let mut s = self.state();
                s.phase = Phase::Implementing;
                s.savings = (!already).then(|| (reference(&planner), reference(&target)));
            }
            self.status(ctx)?;
            let extra = if already { " without changing models" } else { "" };
            let msg = format!("Prewalk handed implementation to {id} at {} thinking{extra}.", self.thinking());
            self.notify(ctx, &msg, Info)
        }.await;
        if let Err(e) = work
            && self.active(Phase::Handoff, g)
        {
            self.fail(ctx, &format!("Prewalk could not switch to {id}: {e}"))?;
        }
        Ok(())
    }
    pub(super) async fn restore(&self, ctx: &ExtensionContext) -> Result<bool> {
        let _guard = self.switch.lock().await;
        let snapshot = self.state().snapshot.clone();
        let Some((m, level)) = snapshot else {
            self.clear(ctx)?;
            return Ok(true);
        };
        let g = {
            let mut s = self.state();
            s.phase = Phase::Restoring;
            s.generation
        };
        self.status(ctx)?;
        let id = key(&m);
        let work = async {
            if self
                .api
                .actions
                .context()
                .model
                .as_ref()
                .is_none_or(|v| key(v) != id)
            {
                let (ok, external, thinking) = self.switch_model(&m).await?;
                if !self.active(Phase::Restoring, g) {
                    return Ok(false);
                }
                if !ok {
                    return Err(format!("model {id} is not authenticated"));
                }
                if external.is_some() || thinking.is_some() {
                    self.clear(ctx)?;
                    return Ok(true);
                }
            }
            self.set_thinking(&level)?;
            self.clear(ctx)?;
            Ok(true)
        }
        .await;
        match work {
            Ok(b) => Ok(b),
            Err(e) => {
                if self.active(Phase::Restoring, g) {
                    self.fail(ctx, &format!("Prewalk could not restore {id}: {e}"))?
                }
                Ok(false)
            }
        }
    }
}
