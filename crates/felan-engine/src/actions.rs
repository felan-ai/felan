use crate::*;
use async_trait::async_trait;
use felan_extension::{Delivery, HostActions, MessageOptions};
use std::sync::{OnceLock, Weak};

#[derive(Clone, Default)]
pub struct SessionHandle {
    session: Arc<OnceLock<Weak<AgentSession>>>,
    pub selection: Selection,
    pub(crate) turn_classification: Option<Arc<crate::turn_classification::Registry>>,
    share_classification: bool,
}
impl SessionHandle {
    pub fn enable_turn_classification(&mut self, shared: bool) {
        self.turn_classification = Some(Arc::new(crate::turn_classification::Registry::default()));
        self.share_classification = shared;
    }
    pub fn binding(&self, runtime: Arc<dyn AgentRuntime>) -> felan_extension::Binding {
        let mut b = felan_extension::Binding::new(runtime, Arc::new(self.clone()));
        b.automation.selection = Some(Arc::new(self.selection.clone()));
        if self.share_classification {
            b.automation.turn_classification = self
                .turn_classification
                .clone()
                .map(|registry| registry as _);
        }
        b
    }
    pub(crate) fn bind(&self, s: &Arc<AgentSession>) -> Result<()> {
        self.session
            .set(Arc::downgrade(s))
            .map_err(|_| "Session handle is already bound".into())
    }
    pub fn session(&self) -> Result<Arc<AgentSession>> {
        self.session
            .get()
            .and_then(Weak::upgrade)
            .filter(|s| !s.invalidated.load(Ordering::Acquire))
            .ok_or_else(|| "Session is unavailable".into())
    }
    pub fn send_message_observed(
        &self,
        m: h::CustomMessage,
        o: MessageOptions,
        observe: impl FnOnce(&Value, &str) -> Result<()>,
    ) -> Result<()> {
        let s = self.session()?;
        let app = s.custom(m);
        if matches!(o.deliver_as, Some(Delivery::NextTurn)) {
            s.pending.lock().unwrap().next_turn.push(app);
        } else if s.is_streaming() && o.trigger_turn != Some(false) {
            let kind = if matches!(o.deliver_as, Some(Delivery::FollowUp)) {
                "follow_up"
            } else {
                "steer"
            };
            observe(&app, kind)?;
            if matches!(o.deliver_as, Some(Delivery::FollowUp)) {
                s.agent.follow_up(app);
            } else {
                s.agent.steer(app);
            }
        } else if o.trigger_turn == Some(true) {
            if let Some(actions) = s.deferred.lock().unwrap().as_mut() {
                actions.push(crate::run::Deferred::Custom(app));
                return Ok(());
            }
            tokio::spawn(async move { s.start(h::Trigger::Custom { message: app }).await });
        } else if s.is_streaming() {
            s.pending.lock().unwrap().custom.push(app);
        } else {
            s.append_custom(app)?;
        }
        Ok(())
    }
}
#[async_trait]
impl HostActions for SessionHandle {
    fn context(&self) -> ExtensionContext {
        self.session().map(|s| s.context()).unwrap_or_default()
    }
    fn send_message(&self, m: h::CustomMessage, o: MessageOptions) -> Result<()> {
        self.send_message_observed(m, o, |_, _| Ok(()))
    }
    fn get_active_tools(&self) -> Result<Vec<String>> {
        Ok(self.session()?.active_tools())
    }
    fn set_active_tools(&self, names: Vec<String>) -> Result<()> {
        self.session()?.apply_tools(&names);
        Ok(())
    }
    fn refresh_tools(&self) -> Result<()> {
        self.session()?.refresh_tools();
        Ok(())
    }
    async fn set_model(&self, m: Model, update: bool) -> Result<bool> {
        let s = self.session()?;
        if !s.models.has_configured_auth(&m.provider).await? {
            return Ok(false);
        }
        let switch = s.switch_model(m, update, !update, None, h::ModelSelectSource::Set);
        if update {
            switch.await?;
        } else {
            s.selection.automated(switch).await?;
        }
        Ok(true)
    }
    fn set_thinking_level(&self, v: &str, persist: bool) -> Result<()> {
        let s = self.session()?;
        let event = s.change_thinking(v, persist)?;
        if event.is_none() && persist && s.turn_classification.is_none() {
            s.selection.manual_thinking();
        }
        if let Some(mut event) = event {
            if persist {
                s.manual_thinking_selection();
            } else if let Some(dynamic) = &s.dynamic_thinking {
                dynamic.automated_override();
            }
            tokio::spawn(async move {
                let ctx = s.context();
                let dispatch = s.runner.notify(&mut event, &ctx);
                if persist {
                    dispatch.await;
                } else {
                    s.selection.automated(dispatch).await;
                }
            });
        }
        Ok(())
    }
}
