use crate::{
    Error, Result, admission::Command, commands::reject, projection::prompt_input,
    registry::Registry,
};
use felan_engine::{PromptInput, Submission};
use felan_extension::hooks::{InputSource, StreamingBehavior};
use serde_json::{Value, json};
use std::sync::Mutex;

pub(crate) fn unknown_command(name: &str, commands: &[felan_extension::ResolvedCommand]) -> String {
    let query: Vec<_> = name.to_lowercase().chars().collect();
    let max = if name.trim_start_matches("skill:").chars().count() > 3 {
        2
    } else {
        1
    };
    let mut matches = Vec::new();
    for c in commands {
        let candidate: Vec<_> = c.invocation_name.to_lowercase().chars().collect();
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
            matches.push((distance, &c.invocation_name));
        }
    }
    matches.sort();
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
                if !e
                    .projection
                    .with_state(|p, _, _| Ok(p.can_observe_queue()))?
                {
                    return Err(reject("unavailable"));
                }
                let prompt = prompt_input(params);
                let input = PromptInput {
                    source: Some(InputSource::Rpc),
                    images: Some(serde_json::from_value(prompt["images"].clone())?),
                    streaming_behavior: Some(if op == "steer" {
                        StreamingBehavior::Steer
                    } else {
                        StreamingBehavior::FollowUp
                    }),
                    ..Default::default()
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
                    .map_err(fail)?;
                result = if status == Submission::Handled {
                    json!({"status":"handled"})
                } else {
                    json!({"itemId":id.into_inner().unwrap().ok_or_else(||reject("indeterminate"))?})
                };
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
                let mut available = self.input.models.get_available().peekable();
                if available.peek().is_none() {
                    return Err(Error::new(
                        "authentication_required",
                        "No model is available. Log in with /login or configure a provider API key.",
                    ));
                }
                let model = available
                    .find(|m| m.provider == provider && m.id == id)
                    .ok_or_else(|| {
                        Error::new(
                            "not_found",
                            format!("Model {provider}/{id} is not available."),
                        )
                    })?
                    .clone();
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
