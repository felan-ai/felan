use crate::{
    Error, Result,
    admission::{Command, Handler, Outcome},
    projection::prompt_input,
    registry::Registry,
};
use felan_engine::PromptInput;
use felan_extension::hooks::InputSource;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::Ordering};
use tokio::sync::oneshot;

pub(crate) const OPERATIONS: &[&str] = &[
    "hello",
    "host.status",
    "attach",
    "detach",
    "sessions.list",
    "sessions.create",
    "close",
    "prompt",
    "cancel",
    "session.history",
    "ui.action",
    "interaction.answer",
];
pub(crate) fn reject(code: &'static str) -> Error {
    Error::new(code, "Operation unavailable or rejected.")
}
pub(crate) fn accepted(req: &Value, result: Value) -> Value {
    json!({"v":1,"re":req["id"],"outcome":"accepted","result":result})
}
impl Registry {
    fn commit(&self, cmd: &Command, session: &str) -> Result<()> {
        cmd.dispatch(|| ())?;
        let meta = self.input.store.lock().unwrap().session_metadata(session)?;
        self.entry(session)?.publish(json!({"v":1,"session":session,"rev":meta["revision"],"change":{"type":"run.updated","run":meta["run"]}}));
        Ok(())
    }
    pub(crate) fn handler(
        self: &Arc<Self>,
        origin: Value,
        client: String,
        kinds: Vec<&'static str>,
        signal: felan_models::CancellationToken,
        response_sent: oneshot::Receiver<()>,
    ) -> Handler {
        let r = self.clone();
        Box::new(move |cmd| {
            Box::pin(async move {
                r.check()?;
                let req = &cmd.request;
                let session = req["session"].as_str().unwrap_or_default();
                let params = &req["params"];
                let result = match req["op"].as_str() {
                    Some("sessions.create") => {
                        if ["requirePolicy", "extensions", "config"]
                            .iter()
                            .any(|k| params.get(k).is_some())
                        {
                            return Err(reject("unavailable").into());
                        }
                        if r.input.models.get_available().next().is_none() {
                            return Err(Error::new("authentication_required","No model is available. Log in with /login or configure a provider API key.").into());
                        }
                        cmd.dispatch(|| ())?;
                        let session_id = r.create(params).await?;
                        json!({"sessionId":session_id})
                    }
                    Some("prompt") => {
                        let e = r.entry(session)?;
                        if e.busy.load(Ordering::Acquire) {
                            return Err(
                                Error::new("busy", "Wait for the current run to finish.").into()
                            );
                        }
                        let p = prompt_input(params);
                        let input = PromptInput {
                            source: Some(InputSource::Rpc),
                            expand: Some(false),
                            images: Some(
                                serde_json::from_value(p["images"].clone()).map_err(Error::from)?,
                            ),
                            ..Default::default()
                        };
                        e.projection.with_state(|p, v, s| {
                            p.set_origin(origin.clone());
                            p.sync_cursor(v, s)
                        })?;
                        r.commit(cmd, session)?;
                        let id = uuid::Uuid::new_v4().to_string();
                        let run = json!({"state":"running","id":id,"origin":origin});
                        e.projection.with_state(|p, _, s| {
                            p.publish(
                                s,
                                json!({"type":"run.updated","run":run}),
                                Some(json!({"run":run})),
                            )
                        })?;
                        e.flush().await?;
                        e.busy.store(true, Ordering::Release);
                        e.run_done.send_replace(false);
                        let run_id = id.clone();
                        tokio::spawn(async move {
                            let _ = response_sent.await;
                            let outcome = e
                                .engine
                                .prompt_with(p["text"].as_str().unwrap_or_default(), input)
                                .await;
                            e.busy.store(false, Ordering::Release);
                            if e.projection
                                .with_state(|p, v, s| {
                                    if !e.cancelling.load(Ordering::Acquire) {
                                        p.settle_run(s, v, Some(&run_id))?;
                                    }
                                    p.refresh(v, s)
                                })
                                .is_err()
                            {
                                r.fenced.store(true, Ordering::Release);
                            }
                            e.run_done.send_replace(true);
                            if let Err(message) = outcome {
                                eprintln!(
                                    "Session prompt failed: {}",
                                    crate::admission::diagnostic_message(&message)
                                );
                            }
                        });
                        json!({"runId":id})
                    }
                    Some("ui.action") => {
                        let action = r.entry(session)?.ui.prepare_action(params)?;
                        let request = req.clone();
                        let ctx = felan_extension::ui::ActionContext {
                            request_id: req["id"].as_str().unwrap().into(),
                            signal,
                        };
                        cmd.dispatch(|| ())?;
                        return Ok(Outcome::pending(async move {
                            r.input.store.lock().unwrap().assert_current()?;
                            action.invoke(ctx).await?;
                            r.input.store.lock().unwrap().assert_current()?;
                            Ok(accepted(&request, json!({})))
                        }));
                    }
                    Some("interaction.answer") => {
                        cmd.assert_dispatch()?;
                        r.answer(req, &client, &kinds)?;
                        json!({})
                    }
                    Some("cancel") => {
                        let e = r.entry(session)?;
                        let m = r
                            .input
                            .store
                            .lock()
                            .unwrap()
                            .session_metadata(session)
                            .map_err(Error::from)?;
                        if params.get("runId").is_some_and(|id| id != &m["run"]["id"]) {
                            return Err(Error::new("not_found", "Run not found.").into());
                        }
                        r.commit(cmd, session)?;
                        if e.busy.load(Ordering::Acquire) {
                            e.cancelling.store(true, Ordering::Release);
                            let run = m["run"]["id"].as_str();
                            e.projection.with_state(|p, _, s| {
                                p.transition_for_safety(s, "cancelling", run)
                            })?;
                            let mut done = e.run_done.subscribe();
                            e.engine.abort().await;
                            done.wait_for(|done| *done)
                                .await
                                .map_err(|_| reject("unavailable"))?;
                            e.projection.with_state(|p, v, s| {
                                p.transition_for_safety(s, "idle", run)?;
                                p.refresh(v, s)
                            })?;
                            e.flush().await?;
                            e.cancelling.store(false, Ordering::Release);
                        }
                        json!({})
                    }
                    Some("close") => {
                        r.commit(cmd, session)?;
                        r.close(session, true).await?;
                        json!({})
                    }
                    _ => return Err(reject("unavailable").into()),
                };
                Ok(Outcome::ready(accepted(req, result)))
            })
        })
    }
    pub(crate) fn history(&self, req: &Value) -> Result<Value> {
        let id = req["session"].as_str().unwrap();
        let args = &req["params"];
        self.entry(id)?.projection.with_state(|p, v, s| {
            p.refresh(v, s)?;
            let m = s.session_metadata(id)?;
            if args["revision"] != m["revision"] || args["branch"] != m["branch"] {
                return Err(reject("resync_required"));
            }
            p.history(
                v,
                m["revision"].as_i64().unwrap(),
                args["cursor"].as_str(),
                args["limit"]
                    .as_u64()
                    .map_or(felan_protocol::limits::PAGE_ENTRIES, |n| n as usize),
            )
        })
    }
}

fn preview<'a>(rows: impl Iterator<Item = &'a Value>) -> String {
    static SPACES: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"[\p{Cc}\p{Cf}\s]+").unwrap());
    let Some(text) = rows
        .filter(|r| r["type"] == "message" && r["message"]["role"] == "user")
        .map(|r| {
            let c = &r["message"]["content"];
            c.as_str().map(str::to_owned).unwrap_or_else(|| {
                c.as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| {
                        p["text"]
                            .as_str()
                            .filter(|_| p["type"] == "text")
                            .unwrap_or("")
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        })
        .find(|s| !s.trim().is_empty())
    else {
        return String::new();
    };
    let flat = SPACES.replace_all(&text, " ");
    let flat = flat.trim();
    if flat.chars().count() > 120 {
        format!("{}…", flat.chars().take(119).collect::<String>().trim_end())
    } else {
        flat.into()
    }
}
impl Registry {
    pub(crate) fn list(&self, params: &Value) -> Result<Value> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let scope = felan_json::to_string(&json!(["sessions", params["cwd"], params["root"]]));
        let cursor = params["cursor"]
            .as_str()
            .map(|t| {
                URL_SAFE_NO_PAD
                    .decode(t)
                    .ok()
                    .and_then(|b| felan_json::parse(std::str::from_utf8(&b).ok()?).ok())
                    .filter(|v| v[0] == scope && v[1].as_i64().is_some() && v[2].is_string())
                    .ok_or_else(|| reject("resync_required"))
            })
            .transpose()?;
        let mut rows = self.input.store.lock().unwrap().session_metadatas()?;
        rows.retain(|r| {
            r.get("deletedAt").is_none()
                && r["draft"] != true
                && ["cwd", "root"]
                    .iter()
                    .all(|k| params.get(k).is_none_or(|v| v == &r[k]))
        });
        let activity = |r: &Value| {
            r["activityAt"]
                .as_i64()
                .or(r["updatedAt"].as_i64())
                .unwrap_or_default()
        };
        rows.sort_by(|a, b| {
            activity(b)
                .cmp(&activity(a))
                .then(a["id"].as_str().cmp(&b["id"].as_str()))
        });
        let mut entries = vec![];
        let mut next = None;
        let mut size = 0;
        let limit = params["limit"]
            .as_u64()
            .unwrap_or(felan_protocol::limits::PAGE_ENTRIES as u64);
        for r in rows {
            let id = r["id"].as_str().unwrap();
            let at = activity(&r);
            if cursor.as_ref().is_some_and(|c| {
                at > c[1].as_i64().unwrap()
                    || at == c[1].as_i64().unwrap() && id <= c[2].as_str().unwrap()
            }) {
                continue;
            }
            let mut item = json!({"session":id,"root":r["root"]});
            for k in [
                "parent",
                "cwd",
                "revision",
                "state",
                "residency",
                "title",
                "model",
            ] {
                if let Some(v) = r.get(k) {
                    item[k] = v.clone()
                }
            }
            item["lastActivity"] = json!(at);
            item["run"] = r["run"].clone();
            item["policy"] = r["policy"].clone();
            size += felan_json::to_string(&item).len();
            if entries.len() as u64 >= limit || size > felan_protocol::limits::PAGE_BYTES / 2 {
                let last: &Value = entries.last().ok_or_else(|| reject("unavailable"))?;
                next = Some(URL_SAFE_NO_PAD.encode(felan_json::to_string(&json!([
                    scope,
                    last["lastActivity"],
                    last["session"]
                ]))));
                break;
            }
            let text = if let Ok(e) = self.entry(id) {
                e.engine.read_transcript(|t| preview(t.entries()))
            } else {
                let path = self
                    .input
                    .owner
                    .assert_owns_path(std::path::Path::new(r["piPath"].as_str().unwrap()))?;
                felan_session::load_entries_from_file(&path)
                    .map(|t| preview(t.iter()))
                    .unwrap_or_default()
            };
            if !text.is_empty() {
                item["preview"] = json!(text);
            }
            entries.push(item);
        }
        let mut result = json!({"entries":entries});
        if let Some(token) = next {
            result["cursor"] = json!(token)
        }
        Ok(result)
    }
}
