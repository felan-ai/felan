use crate::*;
use felan_extension::automation::{Release, SelectionAutomation};
use std::future::Future;
tokio::task_local! {static AUTOMATED:usize;}
#[derive(Default)]
struct State {
    owner: Option<(String, u64)>,
    sequence: u64,
    listeners: IndexMap<u64, Arc<dyn Fn() + Send + Sync>>,
}
#[derive(Clone, Default)]
pub struct Selection(Arc<Mutex<State>>);
impl Selection {
    pub fn try_acquire(&self, name: &str) -> Result<Release> {
        let mut state = self.0.lock().unwrap();
        if prompt::trim(name).is_empty() || state.owner.is_some() {
            return Err("Model selection is already owned or the owner is invalid".into());
        }
        state.sequence += 1;
        let id = state.sequence;
        state.owner = Some((name.into(), id));
        let weak = Arc::downgrade(&self.0);
        Ok(Box::new(move || {
            if let Some(lock) = weak.upgrade() {
                let mut state = lock.lock().unwrap();
                if state.owner.as_ref().is_some_and(|(_, token)| *token == id) {
                    state.owner = None;
                }
            }
        }))
    }
    pub(crate) async fn automated<T>(&self, f: impl Future<Output = T>) -> T {
        AUTOMATED.scope(Arc::as_ptr(&self.0) as usize, f).await
    }
    pub(crate) fn manual_model(&self) {
        self.0.lock().unwrap().owner = None;
    }
    pub(crate) fn manual_thinking(&self) {
        let listeners = {
            let mut state = self.0.lock().unwrap();
            state.owner = None;
            state.listeners.values().cloned().collect::<Vec<_>>()
        };
        for f in listeners {
            f();
        }
    }
    pub(crate) fn reset(&self) {
        let mut state = self.0.lock().unwrap();
        state.owner = None;
        state.listeners.clear();
    }
}
impl SelectionAutomation for Selection {
    fn owner(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .owner
            .as_ref()
            .map(|(n, _)| n.clone())
    }
    fn is_automated(&self) -> bool {
        AUTOMATED
            .try_with(|id| *id == Arc::as_ptr(&self.0) as usize)
            .unwrap_or(false)
    }
    fn acquire(&self, name: &str) -> Release {
        self.try_acquire(name).unwrap_or_else(|_| Box::new(|| {}))
    }
    fn on_manual_thinking_selection(&self, cb: Arc<dyn Fn() + Send + Sync>) -> Release {
        let id = {
            let mut s = self.0.lock().unwrap();
            s.sequence += 1;
            let id = s.sequence;
            s.listeners.insert(id, cb);
            id
        };
        let weak = Arc::downgrade(&self.0);
        Box::new(move || {
            if let Some(s) = weak.upgrade() {
                s.lock().unwrap().listeners.shift_remove(&id);
            }
        })
    }
}
pub use felan_extension::session::ScopedModel;
fn same(a: &Model, b: &Model) -> bool {
    a.provider == b.provider
        && a.id == b.id
        && a.r#type.as_deref().unwrap_or("text") == b.r#type.as_deref().unwrap_or("text")
}
impl AgentSession {
    pub async fn cycle_model(
        &self,
        forward: bool,
        persist: bool,
    ) -> Result<Option<(Model, String, bool)>> {
        let state = self.state();
        let scope = self.scoped.lock().unwrap().clone();
        let scoped = !scope.is_empty();
        let available = self.models.get_available().await?;
        let candidates = if scoped {
            scope
                .into_iter()
                .filter(|s| available.iter().any(|m| same(m, &s.model)))
                .collect::<Vec<_>>()
        } else {
            available
                .into_iter()
                .map(|m| ScopedModel {
                    model: m.clone(),
                    thinking_level: None,
                })
                .collect()
        };
        let len = candidates.len();
        let index = candidates.iter().position(|m| same(&m.model, &state.model));
        let n = match (index, len) {
            (_, 0) | (Some(_), 1) => return Ok(None),
            (None, _) if forward => 0,
            (None, _) => len - 1,
            (Some(i), _) if forward => (i + 1) % len,
            (Some(i), _) => (i + len - 1) % len,
        };
        let next = candidates[n].clone();
        self.switch_model(
            next.model.clone(),
            persist,
            false,
            next.thinking_level.as_deref(),
            h::ModelSelectSource::Cycle,
        )
        .await?;
        Ok(Some((next.model, self.state().thinking_level, scoped)))
    }
    pub async fn set_model(&self, model: Model, persist: bool) -> Result<()> {
        self.switch_model(model, persist, false, None, h::ModelSelectSource::Set)
            .await
    }
    pub(crate) async fn switch_model(
        &self,
        model: Model,
        persist: bool,
        session_only: bool,
        explicit: Option<&str>,
        source: h::ModelSelectSource,
    ) -> Result<()> {
        if !self.models.has_configured_auth(&model.provider).await? {
            return Err(format!("No API key for {}/{}", model.provider, model.id));
        }
        let state = self.state();
        let previous = self
            .selected
            .swap(true, Ordering::AcqRel)
            .then_some(state.model);
        let changed = previous.as_ref().is_none_or(|m| !same(m, &model));
        let settings = if session_only {
            Value::Null
        } else {
            self.settings()
        };
        let level = explicit
            .or(
                settings["modelThinkingLevels"][format!("{}/{}", model.provider, model.id)]
                    .as_str(),
            )
            .or(settings["defaultThinkingLevel"].as_str())
            .unwrap_or(&state.thinking_level);
        self.agent.set_model(model.clone());
        self.transcript
            .lock()
            .unwrap()
            .append_model_change(&model.provider, &model.id)
            .map_err(err)?;
        if persist {
            let add = {
                let mut scope = self.scoped.lock().unwrap();
                let add = !scope.is_empty() && !scope.iter().any(|m| same(&m.model, &model));
                if add {
                    scope.push(ScopedModel {
                        model: model.clone(),
                        thinking_level: None,
                    });
                }
                add
            };
            self.update_settings(|s| {
                s["defaultModel"] = json!(model.id);
                s["defaultProvider"] = json!(model.provider);
                if add
                    && let Some(list) = s["enabledModels"].as_array_mut()
                    && !list.is_empty()
                {
                    let r = format!("{}/{}", model.provider, model.id);
                    if !list.iter().any(|s| {
                        s.as_str()
                            .is_some_and(|s| s.to_lowercase() == r.to_lowercase())
                    }) {
                        list.push(json!(r));
                    }
                }
            })?;
        }
        self.refresh_tools();
        if let Some(mut event) = self.change_thinking(level, false)? {
            if !session_only {
                self.selection.manual_model();
                self.finish_classification();
                if let Some(dynamic) = &self.dynamic_thinking {
                    dynamic.manual();
                }
            } else if let Some(dynamic) = &self.dynamic_thinking {
                dynamic.automated_override();
            }
            self.runner.notify(&mut event, &self.context()).await;
        }
        if changed {
            if !session_only {
                self.selection.manual_model();
                self.finish_classification();
            }
            if let Some(dynamic) = &self.dynamic_thinking {
                dynamic.clear_pending();
            }
            self.runner
                .notify(
                    &mut h::ModelSelect {
                        model,
                        previous_model: previous,
                        source,
                    },
                    &self.context(),
                )
                .await;
        }
        Ok(())
    }
}
