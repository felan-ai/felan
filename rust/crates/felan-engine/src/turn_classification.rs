mod evidence;

use crate::{AgentSession, ExtensionContext, Result};
use async_trait::async_trait;
use felan_extension::automation::{
    ClassificationContribution, ClassificationRequest, SelectionAutomation, TurnClassification,
};
use felan_runtime::{CancellationToken, ClassifierEvaluation, ClassifierQuestions};
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
pub(crate) struct Registry(Mutex<State>);

#[derive(Default)]
struct State {
    contributions: IndexMap<String, Arc<dyn ClassificationContribution>>,
    started: bool,
    active: Option<Arc<Active>>,
}

type Answers = IndexMap<String, ClassifierEvaluation>;
struct Active {
    request: ClassificationRequest,
    model: Option<(String, String)>,
    api: Option<String>,
    thinking: Option<String>,
    selection: crate::Selection,
    session: String,
    signal: CancellationToken,
    result: Shared<BoxFuture<'static, Arc<Answers>>>,
}
impl Drop for Active {
    fn drop(&mut self) {
        self.signal.cancel();
    }
}
impl Active {
    fn matches(
        &self,
        prompt: &str,
        image_count: usize,
        ctx: &ExtensionContext,
        selection_owned: bool,
    ) -> bool {
        self.request.prompt == prompt
            && self.request.image_count == image_count
            && self.session == ctx.session_id
            && (selection_owned
                || self.model.as_ref().map(|(p, id)| (p.as_str(), id.as_str()))
                    == ctx
                        .model
                        .as_ref()
                        .map(|m| (m.provider.as_str(), m.id.as_str())))
    }
}

impl Registry {
    pub(crate) fn start(&self, session: &AgentSession, prompt: &str, image_count: usize) {
        let contributions = {
            let mut state = self.0.lock().unwrap();
            if state.contributions.is_empty() && session.dynamic_thinking.is_none() {
                return;
            }
            state.started = true;
            state.contributions.values().cloned().collect::<Vec<_>>()
        };
        let ctx = session.context();
        if self
            .0
            .lock()
            .unwrap()
            .active
            .as_ref()
            .is_some_and(|active| {
                active.matches(
                    prompt,
                    image_count,
                    &ctx,
                    session.selection.owner().is_some(),
                )
            })
        {
            return;
        }
        self.finish();
        let request = ClassificationRequest {
            prompt: evidence::sanitize(prompt, 4096),
            image_count,
        };
        let thinking = ctx.thinking_level.clone();
        let api = ctx.model.as_ref().map(|m| m.api.clone());
        let effort = session.dynamic_thinking.as_ref().and_then(|dynamic| {
            dynamic.prepare(
                session,
                &request.prompt,
                ctx.model.as_ref()?,
                thinking.as_deref()?,
            )
        });
        if contributions.is_empty() && effort.is_none() {
            return;
        }
        let evidence = session.read_transcript(evidence::collect);
        let runtime = session.rt.clone();
        let signal = CancellationToken::new();
        let stop = signal.clone();
        let model = ctx
            .model
            .as_ref()
            .map(|m| (m.provider.clone(), m.id.clone()));
        let session_id = ctx.session_id.clone();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let result = async move {
            let work = async {
                let Some(classifier) = runtime.classifier() else {
                    return Answers::new();
                };
                let prepared = futures::future::join_all(
                    contributions
                        .iter()
                        .map(|producer| producer.prepare(&request, &evidence, &ctx, &stop)),
                )
                .await;
                let mut questions = ClassifierQuestions::new();
                let mut state = json!({"request":request.prompt,"image_count":request.image_count,
                    "session":evidence::json(&evidence),"extensions":{}});
                let mut accepted = Vec::new();
                let entries = contributions
                    .iter()
                    .map(|p| p.id())
                    .zip(prepared.into_iter().map(|p| p.ok().flatten()))
                    .chain(std::iter::once((crate::dynamic_thinking::ID, effort)));
                for (id, prepared) in entries {
                    let Some(prepared) = prepared else { continue };
                    let mut own_state = Value::Object(prepared.state.unwrap_or_default());
                    sanitize_state(&mut own_state);
                    if prepared.questions.is_empty()
                        || !classifier.can_evaluate(&own_state, &prepared.questions)
                    {
                        continue;
                    }
                    let keys: Vec<_> = prepared
                        .questions
                        .into_iter()
                        .map(|(key, question)| {
                            let full = format!("{id}:{key}");
                            questions.insert(full.clone(), question);
                            (key, full)
                        })
                        .collect();
                    state["extensions"][id] = own_state;
                    if classifier.can_evaluate(&state, &questions) {
                        accepted.push((id.to_owned(), keys));
                    } else {
                        for (_, key) in keys {
                            questions.shift_remove(&key);
                        }
                        if let Some(ext) = state["extensions"].as_object_mut() {
                            ext.shift_remove(id);
                        }
                    }
                }
                if questions.is_empty() || stop.is_cancelled() {
                    return Answers::new();
                }
                let Ok(mut response) = classifier.classify(&state, &questions, Some(&stop)).await
                else {
                    return Answers::new();
                };
                if !questions
                    .keys()
                    .all(|key| response.answers.contains_key(key))
                {
                    return Answers::new();
                }
                accepted
                    .into_iter()
                    .map(|(id, keys)| {
                        let answers = keys
                            .into_iter()
                            .filter_map(|(key, full)| {
                                response
                                    .answers
                                    .shift_remove(&full)
                                    .map(|answer| (key, answer))
                            })
                            .collect();
                        (
                            id,
                            ClassifierEvaluation {
                                answers,
                                metadata: response.metadata.clone(),
                            },
                        )
                    })
                    .collect()
            };
            Arc::new(tokio::select! {
                biased;
                () = stop.cancelled() => Answers::new(),
                () = tokio::time::sleep_until(deadline) => { stop.cancel(); Answers::new() },
                answers = work => answers,
            })
        }
        .boxed()
        .shared();
        self.0.lock().unwrap().active = Some(Arc::new(Active {
            request: ClassificationRequest {
                prompt: prompt.to_owned(),
                image_count,
            },
            model,
            api,
            thinking,
            selection: session.selection.clone(),
            session: session_id,
            signal,
            result: result.clone(),
        }));
        tokio::spawn(result);
    }

    pub(crate) fn initial(
        &self,
        request: &ClassificationRequest,
        ctx: &ExtensionContext,
    ) -> Option<(String, String)> {
        let guard = self.0.lock().unwrap();
        let active = guard.active.as_ref()?;
        active
            .matches(&request.prompt, request.image_count, ctx, false)
            .then_some(())?;
        Some((active.thinking.clone()?, active.api.clone()?))
    }

    pub(crate) fn finish(&self) {
        if let Some(active) = self.0.lock().unwrap().active.take() {
            active.signal.cancel();
        }
    }
}

#[async_trait]
impl TurnClassification for Registry {
    fn register(&self, contribution: Arc<dyn ClassificationContribution>) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        let id = contribution.id();
        if state.started {
            return Err(
                "Turn classification registration is only available during initialization".into(),
            );
        }
        if id.trim().is_empty() || id.contains(':') || state.contributions.contains_key(id) {
            return Err(format!(
                "Invalid or duplicate turn classification producer: {id}"
            ));
        }
        state.contributions.insert(id.to_owned(), contribution);
        Ok(())
    }

    async fn result(
        &self,
        id: &str,
        request: &ClassificationRequest,
        ctx: &ExtensionContext,
    ) -> Result<Option<ClassifierEvaluation>> {
        let active = self.0.lock().unwrap().active.clone();
        let Some(active) = active else {
            return Ok(None);
        };
        if !active.matches(
            &request.prompt,
            request.image_count,
            ctx,
            active.selection.owner().is_some(),
        ) || active.signal.is_cancelled()
        {
            return Ok(None);
        }
        let results = active.result.clone().await;
        Ok((!active.signal.is_cancelled())
            .then(|| results.get(id).cloned())
            .flatten())
    }
}

fn sanitize_state(value: &mut Value) {
    match value {
        Value::String(s) => *s = evidence::sanitize(s, s.len()),
        Value::Array(values) => values.iter_mut().for_each(sanitize_state),
        Value::Object(values) => values.values_mut().for_each(sanitize_state),
        _ => {}
    }
}

fn tool_value(tool: &felan_extension::automation::ToolEvidence) -> Value {
    use felan_extension::automation::ToolOutcome;
    let mut value = Map::new();
    value.insert("tool".into(), json!(tool.tool));
    value.insert("input".into(), json!(tool.input));
    if let Some(result) = &tool.result {
        value.insert(
            "result".into(),
            json!(match result {
                ToolOutcome::Ok => "ok",
                ToolOutcome::Failed => "failed",
            }),
        );
    }
    if let Some(code) = tool.exit_code {
        value.insert("exit_code".into(), json!(code));
    }
    if let Some(status) = &tool.task_status {
        value.insert("task_status".into(), json!(status));
    }
    Value::Object(value)
}
