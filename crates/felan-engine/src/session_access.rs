use crate::*;
use async_trait::async_trait;
use felan_extension::session::{
    CommandInfo, CommandSource, ContextUsage, ScopedModel, SessionAccess, UserMessage,
};
use felan_session::SessionProjection;

#[async_trait]
impl SessionAccess for SessionHandle {
    fn visit_transcript(&self, read: &mut (dyn FnMut(&Transcript) + Send)) -> Result<()> {
        self.session()?.read_transcript(read);
        Ok(())
    }
    fn scoped_models(&self) -> Result<Vec<ScopedModel>> {
        Ok(self.session()?.scoped.lock().unwrap().clone())
    }
    fn settings(&self) -> Result<Value> {
        Ok(self.session()?.settings.lock().unwrap().clone())
    }
    fn system_prompt_options(&self) -> Result<PromptOptions> {
        Ok(self.session()?.base_prompt_options())
    }
    fn all_tools(&self) -> Result<Vec<RegisteredTool>> {
        Ok(self
            .session()?
            .registry
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect())
    }
    fn commands(&self) -> Result<Vec<CommandInfo>> {
        let session = self.session()?;
        let mut commands = session
            .commands()
            .into_iter()
            .map(|c| CommandInfo {
                name: c.invocation_name,
                description: c.command.description,
                source: CommandSource::Extension,
                path: Some(c.source),
            })
            .collect::<Vec<_>>();
        for skill in &session.base.lock().unwrap().skills {
            if let Some(name) = skill["name"].as_str() {
                commands.push(CommandInfo {
                    name: format!("skill:{name}"),
                    description: skill["description"].as_str().map(str::to_owned),
                    source: CommandSource::Skill,
                    path: skill["filePath"].as_str().map(str::to_owned),
                });
            }
        }
        Ok(commands)
    }
    fn is_idle(&self) -> Result<bool> {
        Ok(self.session()?.is_idle())
    }
    fn has_pending_messages(&self) -> Result<bool> {
        let s = self.session()?;
        let p = s.pending.lock().unwrap();
        Ok(!p.steering.is_empty() || !p.follow_up.is_empty())
    }
    async fn wait_for_idle(&self) -> Result<()> {
        self.session()?.wait_for_idle().await;
        Ok(())
    }
    fn context_usage(&self) -> Result<Option<ContextUsage>> {
        let s = self.session()?;
        if !s.selected.load(Ordering::Acquire) {
            return Ok(None);
        }
        let window = s.state().model.context_window;
        if window <= 0. {
            return Ok(None);
        }
        let tokens = s.read_transcript(|t| {
            projected_tokens(&t.build_session_projection(), &t.get_branch(None))
        });
        Ok(Some(ContextUsage {
            tokens,
            context_window: window,
            percent: tokens.map(|n| 100. * (n / window)),
        }))
    }
    async fn compact(&self, instructions: Option<&str>) -> Result<h::Compaction> {
        self.session()?.compact(instructions).await
    }
    async fn send_user_message(&self, m: UserMessage) -> Result<()> {
        self.session()?
            .prompt_with(
                &m.text,
                PromptInput {
                    images: m.images,
                    source: Some(h::InputSource::Extension),
                    streaming_behavior: m.deliver_as,
                    expand: Some(m.expand_prompt_templates),
                },
            )
            .await?;
        Ok(())
    }
    fn append_entry(&self, kind: &str, data: Option<Value>) -> Result<()> {
        let s = self.session()?;
        let entry = {
            let mut t = s.transcript.lock().unwrap();
            let id = t.append_custom_entry(kind, data).map_err(err)?;
            t.entry(&id).cloned()
        };
        if let Some(entry) = entry {
            s.emit(json!({"type":"entry_appended","entry":entry}));
        }
        Ok(())
    }
    async fn set_session_name(&self, name: &str) -> Result<()> {
        let s = self.session()?;
        let name = {
            let mut t = s.transcript.lock().unwrap();
            t.append_session_info(name).map_err(err)?;
            t.session_name().map(str::to_owned)
        };
        let mut wire = json!({"type":"session_info_changed"});
        if let Some(n) = &name {
            wire["name"] = n.clone().into();
        }
        s.emit(wire);
        s.runner
            .notify(&mut h::SessionInfoChanged { name }, &s.context())
            .await;
        Ok(())
    }
    fn set_label(&self, id: &str, label: Option<&str>) -> Result<()> {
        self.session()?
            .transcript
            .lock()
            .unwrap()
            .append_label_change(id, label)
            .map_err(err)?;
        Ok(())
    }
}

fn estimate(m: &Value) -> usize {
    let len = |v: &Value| v.as_str().unwrap_or_default().encode_utf16().count();
    let role = m["role"].as_str().unwrap_or_default();
    let content = &m["content"];
    let mut chars = match role {
        "bashExecution" if m["excludeFromContext"] != true => {
            len(&m["command"]) + len(&m["output"])
        }
        "branchSummary" | "compactionSummary" => len(&m["summary"]),
        "assistant" | "user" | "system" | "custom" | "toolResult" => {
            content.as_array().map_or_else(
                || len(content),
                |blocks| {
                    blocks
                        .iter()
                        .map(|b| match b["type"].as_str() {
                            Some("text") => len(&b["text"]),
                            Some("image") if role != "assistant" => 4800,
                            Some("thinking") if role == "assistant" => len(&b["thinking"]),
                            Some("toolCall") if role == "assistant" => {
                                len(&b["name"])
                                    + felan_json::to_string(&b["arguments"])
                                        .encode_utf16()
                                        .count()
                            }
                            _ => 0,
                        })
                        .sum()
                },
            )
        }
        _ => 0,
    };
    if role == "system" {
        chars += m["sections"]
            .as_object()
            .into_iter()
            .flat_map(|o| o.values())
            .map(len)
            .sum::<usize>();
        if let Some(v) = m.get("toolsAdded") {
            chars += felan_json::to_string(v).encode_utf16().count();
        }
    }
    chars.div_ceil(4)
}
fn projected_tokens(p: &SessionProjection, branch: &[&Value]) -> Option<f64> {
    let mut index = 0;
    let mut last = None;
    for entry in &p.entries {
        for m in &entry.messages {
            if m["role"] == "assistant"
                && !matches!(m["stopReason"].as_str(), Some("aborted" | "error"))
            {
                let u = &m["usage"];
                let total = u["totalTokens"]
                    .as_f64()
                    .filter(|n| *n != 0.)
                    .unwrap_or_else(|| {
                        ["input", "output", "cacheRead", "cacheWrite"]
                            .iter()
                            .filter_map(|k| u[k].as_f64())
                            .sum()
                    });
                if total > 0. {
                    last = Some((index, total, &entry.source_entry["id"]));
                }
            }
            index += 1;
        }
    }
    let source = last.and_then(|(_, _, id)| branch.iter().position(|e| &e["id"] == id));
    let compact = branch.iter().rposition(|e| e["type"] == "compaction");
    if compact.is_some() && compact >= source {
        return None;
    }
    if let Some((i, total, _)) = last
        && source
            > branch
                .iter()
                .rposition(|e| matches!(e["type"].as_str(), Some("compaction" | "context_edit")))
    {
        return Some(total + p.messages.iter().skip(i + 1).map(estimate).sum::<usize>() as f64);
    }
    let system = prompt::current_system(&p.messages)
        .as_ref()
        .map(estimate)
        .unwrap_or_default();
    Some(
        (system
            + p.messages
                .iter()
                .filter(|m| m["role"] != "system")
                .map(estimate)
                .sum::<usize>()) as f64,
    )
}
