use crate::{
    Error, Result,
    admission::Command,
    commands::reject,
    projection::prompt_input,
    registry::{Entry, Registry},
};
use felan_engine::{PromptInput, Submission};
use felan_extension::hooks::{InputSource, StreamingBehavior};
use futures::{StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use std::sync::{Mutex, atomic::Ordering};

pub(crate) fn unknown_command<'a>(name: &str, commands: impl Iterator<Item = &'a str>) -> String {
    let query: Vec<_> = name.to_lowercase().chars().collect();
    let max = if name.strip_prefix("skill:").unwrap_or(name).chars().count() > 3 {
        2
    } else {
        1
    };
    let mut matches = Vec::new();
    for command in commands {
        let candidate: Vec<_> = command.to_lowercase().chars().collect();
        if query.len().abs_diff(candidate.len()) > max {
            continue;
        }
        let mut row: Vec<_> = (0..=candidate.len()).collect();
        for ch in &query {
            let mut diagonal = row[0];
            row[0] += 1;
            for (i, c) in candidate.iter().enumerate() {
                let prev = row[i + 1];
                row[i + 1] = (prev + 1)
                    .min(row[i] + 1)
                    .min(diagonal + usize::from(ch != c));
                diagonal = prev;
            }
        }
        let distance = row[candidate.len()];
        if distance <= max {
            matches.push((distance, command));
        }
    }
    matches.sort_by(|(a, x), (b, y)| {
        a.cmp(b)
            .then_with(|| x.encode_utf16().cmp(y.encode_utf16()))
    });
    let label = |s: &str| {
        format!(
            "/{}",
            s.replace(
                |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
                " "
            )
        )
    };
    let mut message = format!("Unknown or unavailable command: {}.", label(name));
    if !matches.is_empty() {
        let names: Vec<_> = matches.iter().take(3).map(|(_, n)| label(n)).collect();
        message.push_str(&format!(" Did you mean {}?", names.join(", ")));
    }
    message
}
impl Registry {
    pub(crate) async fn compact_run(&self, e: &Entry, run: &str, instructions: Option<&str>) {
        let compact = if e.cancelling.load(Ordering::Acquire) {
            Ok(())
        } else {
            e.engine.compact(instructions).await.map(|_| ())
        };
        let delivery = self.deliver_compaction_input(e).await;
        let _ = e.projection.with_state(|p, v, s| {
            p.set_manual_compaction(false);
            if let Err(error) = &delivery {
                p.discard_compaction_input(v, s)?;
                p.set_presentation(s, &json!({"id":"queue-delivery-error","kind":"notification","level":"error","text":crate::admission::diagnostic_message(&format!("Queued input could not be sent after compaction: {}", error.message))}))?;
            }
            Ok(())
        });
        self.finish_run(e, run);
        if let Err(message) = compact
            && !e.cancelling.load(Ordering::Acquire)
        {
            eprintln!(
                "Session compaction failed: {}",
                crate::admission::diagnostic_message(&message)
            );
            let _ = e.projection.with_state(|p, _, s| {
                p.set_presentation(s, &json!({"id":"run-error","kind":"notification","level":"error","text":"Run failed. Inspect the session before retrying."}))
            });
        }
    }

    async fn deliver_compaction_input(&self, e: &Entry) -> Result<()> {
        let mut active = FuturesUnordered::new();
        let dispatched = async {
            loop {
                let item = e.projection.with_state(|p, v, s| {
                    if p.compaction_inputs().is_empty() {
                        p.set_manual_compaction(false);
                        return Ok(None);
                    }
                    if e.cancelling.load(Ordering::Acquire) {
                        let count = p.discard_compaction_input(v, s)?;
                        p.set_manual_compaction(false);
                        let subject = if count == 1 { "message was" } else { "messages were" };
                        p.set_presentation(s, &json!({"id":"queue-discarded","kind":"notification","level":"warning","text":format!("{count} queued {subject} discarded because compaction was cancelled.")}))?;
                        return Ok(None);
                    }
                    let item = p.take_compaction_input(v, s)?;
                    if let Some(item) = &item && v.idle {
                        p.set_origin(item["origin"].clone());
                    }
                    Ok(item)
                })?;
                let Some(item) = item else { return Ok(()) };
                self.check()?;
                let (started, mut running) = tokio::sync::oneshot::channel();
                let mut delivery = Box::pin(async move {
                    let prompt = prompt_input(&item["prompt"]);
                    let kind = item["kind"].as_str().unwrap();
                    let input = PromptInput {
                        source: Some(InputSource::Rpc),
                        images: Some(serde_json::from_value(prompt["images"].clone())?),
                        streaming_behavior: Some(delivery_kind(kind)),
                        expand: Some(false),
                    };
                    e.engine.deliver_input(prompt["text"].as_str().unwrap(), input, &|m| {
                        e.projection.with_state(|p, _, _| {
                            p.observe_enqueue(m, kind, Some(&item["origin"]));
                            Ok(())
                        }).map_err(|e| e.message)
                    }, started).await.map_err(|s| Error::new("unavailable", s))
                });
                loop {
                    tokio::select! {
                        biased;
                        signal = &mut running => {
                            if signal.is_ok() { active.push(delivery); } else { delivery.await?; }
                            break;
                        }
                        result = &mut delivery => { result?; break; }
                        Some(result) = active.next(), if !active.is_empty() => { result?; }
                    }
                }
            }
        }.await;
        let mut result = dispatched;
        while let Some(delivered) = active.next().await {
            if result.is_ok() {
                result = delivered.map(|_| ());
            }
        }
        result
    }
    pub(crate) async fn queue_session_input(
        &self,
        cmd: &Command,
        e: &Entry,
        sid: &str,
        op: &str,
        params: &Value,
        origin: &Value,
    ) -> Result<Value> {
        let req = &cmd.request;
        let native = e.engine.queues();
        let held = e.projection.with_state(|p, _, _| {
            if p.holds_compaction_input() {
                return p
                    .prepare_compaction_input(
                        op,
                        params,
                        origin,
                        req["id"].as_str().unwrap(),
                        &json!({"steering":native.0,"followUp":native.1}),
                    )
                    .map(Some);
            }
            if !p.can_observe_queue() {
                return Err(reject("unavailable"));
            }
            Ok(None)
        })?;
        if let Some(item) = held {
            self.commit(cmd, sid)?;
            let id = e
                .projection
                .with_state(|p, v, s| p.enqueue_prepared(item, v, s))?;
            e.flush().await?;
            return Ok(json!({"itemId":id}));
        }
        let prompt = prompt_input(params);
        let input = PromptInput {
            source: Some(InputSource::Rpc),
            images: Some(serde_json::from_value(prompt["images"].clone())?),
            streaming_behavior: Some(delivery_kind(op)),
            expand: (req["op"] == "command.invoke").then_some(false),
        };
        self.commit(cmd, sid)?;
        let id = Mutex::new(None);
        let status = e
            .engine
            .queue_input(prompt["text"].as_str().unwrap(), input, &|m| {
                *id.lock().unwrap() = e
                    .projection
                    .with_state(|p, _, _| Ok(p.observe_enqueue(m, op, Some(origin))))
                    .map_err(|e| e.message)?;
                Ok(())
            })
            .await
            .map_err(|message| Error::new("unavailable", message))?;
        let result = if status == Submission::Handled {
            json!({"status":"handled"})
        } else {
            json!({"itemId":id.into_inner().unwrap().ok_or_else(||reject("indeterminate"))?})
        };
        e.projection.with_state(|p, v, s| p.refresh(v, s))?;
        e.flush().await?;
        Ok(result)
    }
    pub(crate) async fn session_action(
        &self,
        cmd: &Command,
        sid: &str,
        origin: &Value,
    ) -> Result<Value> {
        let e = self.entry(sid)?;
        let req = &cmd.request;
        let params = &req["params"];
        let op = req["op"].as_str().unwrap();
        let fail = |s: String| Error::new("unavailable", s);
        let mut result = json!({});
        match op {
            "steer" | "follow_up" => {
                return self
                    .queue_session_input(cmd, &e, sid, op, params, origin)
                    .await;
            }
            "queue.clear" => {
                let (steering, follow) = e.engine.queues();
                result = e
                    .projection
                    .with_state(|p, _, _| {
                        p.queue_restore_result(
                            req["id"].as_str().unwrap(),
                            &json!({"steering":steering,"followUp":follow}),
                            None,
                        )
                    })
                    .map_err(|_| {
                        Error::new(
                            "unavailable",
                            "Queued input exceeds protocol limits; nothing was cleared.",
                        )
                    })?;
                self.commit(cmd, sid)?;
                e.engine.clear_queue();
                e.projection.with_state(|p, v, s| {
                    p.observe_clear(None);
                    p.discard_compaction_input(v, s)
                })?;
            }
            "set_model" => {
                let (provider, id) = (
                    params["provider"].as_str().unwrap(),
                    params["id"].as_str().unwrap(),
                );
                let available = e
                    .engine
                    .context()
                    .model_registry
                    .ok_or_else(|| reject("unavailable"))?
                    .get_available()
                    .await
                    .map_err(fail)?;
                if available.is_empty() {
                    return Err(Error::new(
                        "authentication_required",
                        "No model is available. Log in with /login or configure a provider API key.",
                    ));
                }
                let model = available
                    .into_iter()
                    .find(|m| m.provider == provider && m.id == id)
                    .ok_or_else(|| {
                        Error::new(
                            "not_found",
                            format!("Model {provider}/{id} is not available."),
                        )
                    })?;
                self.commit(cmd, sid)?;
                e.engine.set_model(model, false).await.map_err(fail)?;
            }
            "set_thinking" => {
                self.commit(cmd, sid)?;
                e.engine
                    .set_thinking_level(params["thinking"].as_str().unwrap(), false)
                    .await
                    .map_err(fail)?;
            }
            "session.rename" => {
                let access = e
                    .engine
                    .context()
                    .session_access
                    .ok_or_else(|| reject("unavailable"))?;
                self.commit(cmd, sid)?;
                access
                    .set_session_name(params["name"].as_str().unwrap())
                    .await
                    .map_err(fail)?;
            }
            _ => return Err(reject("unavailable")),
        }
        e.projection.with_state(|p, v, s| p.refresh(v, s))?;
        e.flush().await?;
        Ok(result)
    }
}

fn delivery_kind(op: &str) -> StreamingBehavior {
    if op == "steer" {
        StreamingBehavior::Steer
    } else {
        StreamingBehavior::FollowUp
    }
}
