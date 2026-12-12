use crate::{
    ExtensionContext, ProjectTrustContext, Result,
    hooks::*,
    registration::{Group, Registration},
};
use futures::future::BoxFuture;
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::Arc,
};

pub type Handler<E> = dyn for<'a> Fn(&'a mut E, &'a <E as Hook>::Ctx) -> BoxFuture<'a, Result<Option<<E as Hook>::Reply>>>
    + Send
    + Sync;
type Slots<E> = IndexMap<u64, Arc<Handler<E>>>;
#[derive(Default)]
pub(crate) struct Handlers {
    by_type: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    next: u64,
}
#[derive(Clone)]
pub struct Subscription(pub(crate) Arc<dyn Fn() + Send + Sync>);
impl Subscription {
    pub fn unsubscribe(&self) {
        (self.0)()
    }
}
impl Registration {
    pub fn on<E: Hook>(
        &self,
        f: impl for<'a> Fn(&'a mut E, &'a E::Ctx) -> BoxFuture<'a, Result<Option<E::Reply>>>
        + Send
        + Sync
        + 'static,
    ) -> Result<Subscription> {
        let owner = self.group()?;
        let mut h = owner.handlers.lock().unwrap();
        let id = h.next;
        h.next += 1;
        let slots = h
            .by_type
            .entry(TypeId::of::<E>())
            .or_insert_with(|| Box::new(Slots::<E>::new()))
            .downcast_mut::<Slots<E>>()
            .unwrap();
        slots.insert(id, Arc::new(f));
        let owner = Arc::downgrade(&owner);
        Ok(Subscription(Arc::new(move || {
            if let Some(owner) = owner.upgrade()
                && let Some(s) = owner
                    .handlers
                    .lock()
                    .unwrap()
                    .by_type
                    .get_mut(&TypeId::of::<E>())
            {
                s.downcast_mut::<Slots<E>>().unwrap().shift_remove(&id);
            }
        })))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookError {
    pub extension_path: String,
    pub event: String,
    pub error: String,
}
pub struct Runner {
    pub(crate) bus: Arc<crate::named_events::EventBus>,
    pub(crate) pending_namespaces: crate::pending_namespaces::PendingNamespaces,
    pub(crate) packages: std::collections::HashSet<String>,
    pub(crate) groups: Vec<Arc<Group>>,
    pub(crate) capabilities: Vec<crate::Capability>,
    errors: Arc<dyn Fn(HookError) + Send + Sync>,
}
impl Default for Runner {
    fn default() -> Self {
        Self::new(|_| {})
    }
}
impl Runner {
    pub fn new(on_error: impl Fn(HookError) + Send + Sync + 'static) -> Self {
        let errors: Arc<dyn Fn(HookError) + Send + Sync> = Arc::new(on_error);
        Self {
            bus: Arc::new(crate::named_events::EventBus::new(errors.clone())),
            pending_namespaces: Default::default(),
            packages: Default::default(),
            groups: vec![],
            capabilities: vec![],
            errors,
        }
    }
    fn snapshot<E: Hook>(&self) -> Vec<(Arc<Group>, Arc<Handler<E>>)> {
        let mut out = vec![];
        for g in &self.groups {
            let h = g.handlers.lock().unwrap();
            if let Some(s) = h.by_type.get(&TypeId::of::<E>()) {
                out.extend(
                    s.downcast_ref::<Slots<E>>()
                        .unwrap()
                        .values()
                        .map(|f| (g.clone(), f.clone())),
                );
            }
        }
        out
    }
    pub fn has_handlers<E: Hook>(&self) -> bool {
        self.groups.iter().any(|g| {
            g.handlers
                .lock()
                .unwrap()
                .by_type
                .get(&TypeId::of::<E>())
                .is_some_and(|s| !s.downcast_ref::<Slots<E>>().unwrap().is_empty())
        })
    }
    fn error<E: Hook>(&self, g: &Group, error: String) {
        (self.errors)(HookError {
            extension_path: g.path.clone(),
            event: E::NAME.into(),
            error,
        })
    }
    async fn call<E: Hook>(
        &self,
        g: &Group,
        f: &Handler<E>,
        e: &mut E,
        ctx: &E::Ctx,
    ) -> Option<E::Reply> {
        match f(e, ctx).await {
            Ok(r) => r,
            Err(s) => {
                self.error::<E>(g, s);
                None
            }
        }
    }
    pub async fn notify<E: Hook<Reply = (), Ctx = ExtensionContext>>(
        &self,
        e: &mut E,
        ctx: &ExtensionContext,
    ) {
        for (g, f) in self.snapshot::<E>() {
            self.call(&g, &*f, e, ctx).await;
        }
    }
    pub async fn notify_lazy<E: Hook<Reply = (), Ctx = ExtensionContext>>(
        &self,
        build: impl FnOnce() -> (E, ExtensionContext),
    ) {
        let handlers = self.snapshot::<E>();
        if handlers.is_empty() {
            return;
        }
        let (mut event, context) = build();
        for (group, handler) in handlers {
            self.call(&group, &*handler, &mut event, &context).await;
        }
    }
    pub async fn session_before<E: Hook<Ctx = ExtensionContext>>(
        &self,
        e: &mut E,
        ctx: &ExtensionContext,
    ) -> Option<E::Reply>
    where
        E::Reply: CancelReply,
    {
        let mut last = None;
        for (g, f) in self.snapshot::<E>() {
            if let Some(r) = self.call(&g, &*f, e, ctx).await {
                let stop = r.cancelled();
                last = Some(r);
                if stop {
                    break;
                }
            }
        }
        last
    }
    pub async fn project_trust(
        &self,
        e: &mut ProjectTrust,
        ctx: &ProjectTrustContext,
    ) -> (Option<TrustDecision>, Vec<HookError>) {
        let mut errors = vec![];
        for (g, f) in self.snapshot::<ProjectTrust>() {
            match f(e, ctx).await {
                Ok(Some(r)) if r.trusted != Trust::Undecided => return (Some(r), errors),
                Ok(Some(_)) => (),
                other => errors.push(HookError {
                    extension_path: g.path.clone(),
                    event: ProjectTrust::NAME.into(),
                    error: other.err().unwrap_or_else(|| {
                        "Cannot read properties of undefined (reading 'trusted')".into()
                    }),
                }),
            }
        }
        (None, errors)
    }
    pub async fn resources(
        &self,
        e: &ResourcesDiscover,
        ctx: &ExtensionContext,
    ) -> ResourcePaths<ResourcePath> {
        let mut out = ResourcePaths::default();
        for (g, f) in self.snapshot::<ResourcesDiscover>() {
            if let Some(r) = self.call(&g, &*f, &mut e.clone(), ctx).await {
                let path = |path| ResourcePath {
                    path,
                    extension_path: g.path.clone(),
                };
                out.skill_paths.extend(r.skill_paths.into_iter().map(path));
                out.prompt_paths
                    .extend(r.prompt_paths.into_iter().map(path));
                out.theme_paths.extend(r.theme_paths.into_iter().map(path));
            }
        }
        out
    }
    pub async fn input(&self, e: Input, ctx: &ExtensionContext) -> InputReply {
        let mut curr = e.clone();
        for (g, f) in self.snapshot::<Input>() {
            match self.call(&g, &*f, &mut curr.clone(), ctx).await {
                Some(InputReply::Handled) => return InputReply::Handled,
                Some(InputReply::Transform { text, images }) => {
                    curr.text = text;
                    if images.is_some() {
                        curr.images = images;
                    }
                }
                _ => (),
            }
        }
        let same = match (&curr.images, &e.images) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same && e.text == curr.text {
            InputReply::Continue
        } else {
            InputReply::Transform {
                text: curr.text,
                images: curr.images,
            }
        }
    }
    pub async fn before_agent_start(
        &self,
        e: &mut BeforeAgentStart,
        ctx: &ExtensionContext,
    ) -> Vec<CustomMessage> {
        let mut messages = vec![];
        let prompt = e.clone();
        let ctx = ExtensionContext {
            get_system_prompt: Some(Arc::new(move || prompt.system_prompt())),
            ..ctx.clone()
        };
        for (g, f) in self.snapshot::<BeforeAgentStart>() {
            if let Some(r) = self.call(&g, &*f, &mut e.clone(), &ctx).await {
                messages.extend(r.message);
                if let Some(prompt) = r.system_prompt {
                    e.edit_options(|o| o.force_system_prompt = Some(prompt));
                }
            }
        }
        messages
    }
    pub async fn before_provider_request(
        &self,
        mut payload: Value,
        ctx: &ExtensionContext,
    ) -> Value {
        for (g, f) in self.snapshot::<BeforeProviderRequest>() {
            let mut e = BeforeProviderRequest { payload };
            payload = self.call(&g, &*f, &mut e, ctx).await.unwrap_or(e.payload);
        }
        payload
    }
    pub async fn cache_warming_decision(
        &self,
        e: &mut CacheWarmingDecision,
        ctx: &ExtensionContext,
    ) -> WarmingAction {
        let mut action = e.action;
        for (g, f) in self.snapshot::<CacheWarmingDecision>() {
            if let Some(a) = self.call(&g, &*f, e, ctx).await {
                action = a;
            }
        }
        action
    }
    pub async fn tool_call(
        &self,
        e: &mut ToolCall,
        ctx: &ExtensionContext,
    ) -> Result<Option<ToolCallReply>> {
        let mut last = None;
        for (_, f) in self.snapshot::<ToolCall>() {
            if let Some(r) = f(e, ctx).await? {
                let stop = r.block == Some(true);
                last = Some(r);
                if stop {
                    break;
                }
            }
        }
        Ok(last)
    }
    pub async fn user_bash(
        &self,
        e: &mut UserBash,
        ctx: &ExtensionContext,
    ) -> Result<Option<BashReply>> {
        for (g, f) in self.snapshot::<UserBash>() {
            match f(e, ctx).await {
                Ok(None) => (),
                Ok(r) => return Ok(r),
                Err(error) => {
                    self.error::<UserBash>(&g, error.clone());
                    return Err(error);
                }
            }
        }
        Ok(None)
    }
    pub async fn tool_result(
        &self,
        mut e: ToolResult,
        ctx: &ExtensionContext,
    ) -> Option<ToolResultReply> {
        let mut changed = false;
        for (g, f) in self.snapshot::<ToolResult>() {
            if let Some(r) = self.call(&g, &*f, &mut e, ctx).await {
                if let Some(c) = r.content {
                    e.content = c;
                    e.structured_content = None;
                    changed = true;
                }
                if r.details.is_some() {
                    e.details = r.details;
                    changed = true;
                }
                if r.structured_content.is_some() {
                    e.structured_content = r.structured_content;
                    changed = true;
                }
                if let Some(b) = r.is_error {
                    e.is_error = b;
                    changed = true;
                }
                if r.usage.is_some() {
                    e.usage = r.usage;
                    changed = true;
                }
            }
        }
        changed.then_some(ToolResultReply {
            content: Some(e.content),
            details: e.details,
            structured_content: e.structured_content,
            is_error: Some(e.is_error),
            usage: e.usage,
        })
    }
    pub async fn message_end(&self, mut e: MessageEnd, ctx: &ExtensionContext) -> Option<Value> {
        let mut changed = false;
        for (g, f) in self.snapshot::<MessageEnd>() {
            if let Some(m) = self.call(&g, &*f, &mut e, ctx).await {
                if m["role"] != e.message["role"] {
                    self.error::<MessageEnd>(
                        &g,
                        "message_end handlers must return a message with the same role".into(),
                    );
                    continue;
                }
                e.message = m;
                changed = true;
            }
        }
        changed.then_some(e.message)
    }
    pub fn has_context_handlers(&self) -> bool {
        self.has_handlers::<Context>() || self.has_handlers::<ContextWithSystem>()
    }
    pub async fn context(&self, messages: Vec<Value>, ctx: &ExtensionContext) -> Vec<Value> {
        let handlers = self.snapshot::<Context>();
        if handlers.is_empty() && !self.has_handlers::<ContextWithSystem>() {
            return messages;
        }
        let mut current: ContextMessages = messages.into_iter().map(ContextMessage::from).collect();
        for (g, f) in handlers {
            let visible: Vec<_> = current.iter().filter(|m| !m.is_system()).cloned().collect();
            let mut e = Context {
                messages: visible.clone(),
            };
            let returned = match f(&mut e, ctx).await {
                Ok(r) => r.unwrap_or(e.messages),
                Err(err) => {
                    self.error::<Context>(&g, err);
                    continue;
                }
            };
            if returned.len() != visible.len()
                || !returned.iter().zip(&visible).all(|(a, b)| a.same(b))
            {
                current = current_system_message(&current)
                    .into_iter()
                    .map(ContextMessage::from)
                    .chain(returned)
                    .collect();
            }
        }
        let mut e = ContextWithSystem { messages: current };
        for (g, f) in self.snapshot::<ContextWithSystem>() {
            let leading = e.messages.first().is_some_and(ContextMessage::is_system);
            match f(&mut e, ctx).await {
                Ok(r) => {
                    if let Some(r) = r {
                        e.messages = r;
                    }
                    if leading && !e.messages.first().is_some_and(ContextMessage::is_system) {
                        self.error::<ContextWithSystem>(&g,"Handler removed the leading system message; the request has no prompt or initial tool declarations. Keep it at index 0 or replace a dropped prefix with getCurrentSystemMessage().".into());
                    }
                }
                Err(err) => self.error::<ContextWithSystem>(&g, err),
            }
        }
        e.messages
            .into_iter()
            .map(ContextMessage::into_message)
            .collect()
    }
    pub async fn boundary<E: Boundary<Ctx = ExtensionContext>>(
        &self,
        e: &mut E,
        ctx: &ExtensionContext,
        build: impl for<'a> Fn(&'a [BoundaryDraft]) -> BoxFuture<'a, Result<BoundaryPreview>>,
    ) -> Result<BoundaryResult> {
        let mut state = BoundaryState {
            context: build(&[]).await?,
            ..Default::default()
        };
        let mut valid = true;
        for (g, f) in self.snapshot::<E>() {
            *e.state() = state.clone();
            let result = self.call(&g, &*f, e, ctx).await;
            state.entries = std::mem::take(&mut e.state().entries);
            if let Some(r) = result {
                if let Some(entries) = r.entries {
                    state.entries = entries;
                }
                if let Some(b) = r.should_continue {
                    state.should_continue = b;
                }
            }
            match build(&state.entries).await {
                Ok(c) => {
                    state.context = c;
                    valid = true
                }
                Err(err) => {
                    valid = false;
                    self.error::<E>(&g, format!("Invalid boundary entries: {err}"));
                }
            }
        }
        if !valid {
            state.entries.clear();
            state.should_continue = false;
        }
        Ok(BoundaryResult { state, valid })
    }
}
fn current_system_message(messages: &ContextMessages) -> Option<Value> {
    let mut content = vec![];
    let mut timestamp = None;
    let mut tools = IndexMap::new();
    let mut sections = serde_json::Map::new();
    for handle in messages {
        handle.read(|m| {
            if m["role"] != "system" {
                return;
            }
            if timestamp.is_none() {
                timestamp = m.get("timestamp").cloned();
            }
            let text = m["content"].as_str().map(str::to_owned).unwrap_or_else(|| {
                m["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            if !text.is_empty() {
                content.push(text);
            }
            for (k, v) in m["sections"].as_object().into_iter().flatten() {
                if v.is_null() {
                    sections.shift_remove(k);
                } else {
                    sections.insert(k.clone(), v.clone());
                }
            }
            for t in m["toolsRemoved"].as_array().into_iter().flatten() {
                if let Some(name) = t["name"].as_str() {
                    tools.shift_remove(name);
                }
            }
            for t in m["toolsAdded"].as_array().into_iter().flatten() {
                if let Some(name) = t["name"].as_str() {
                    tools.insert(name.to_string(), t.clone());
                }
            }
        });
    }
    if timestamp.is_none() && tools.is_empty() {
        return None;
    }
    let mut out = json!({"role":"system","content":content.join("\n\n")});
    if !sections.is_empty() {
        out["sections"] = Value::Object(sections);
    }
    if !tools.is_empty() {
        out["toolsAdded"] = json!(tools.into_values().collect::<Vec<_>>());
    }
    out["timestamp"] = timestamp.unwrap_or(json!(0));
    Some(out)
}
