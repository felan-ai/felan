use super::*;
use felan_extension::{
    automation::*,
    session::UserMessage,
    ui::UiStatusSeverity::{Error, Info, Warning},
};

pub(super) fn text_only(m: &Value) -> bool {
    m["role"] == "assistant"
        && m["stopReason"] == "stop"
        && m["content"]
            .as_array()
            .is_some_and(|a| !a.iter().any(|v| v["type"] == "toolCall"))
}
impl Flow {
    pub(super) async fn command(&self, args: &str, ctx: &ExtensionContext) -> Result<()> {
        let cmd = trim(args);
        if cmd == "status" {
            let msg = {
                let s = self.state();
                let planner = s
                    .snapshot
                    .as_ref()
                    .map(|(m, _)| format!(" | planner {}", key(m)))
                    .unwrap_or_default();
                let exit = if s.exit { " | exit pending" } else { "" };
                format!(
                    "Prewalk: {} | target {} | target thinking {} | restore planner {} | model entry {} | plan review {} ({}){planner}{exit}",
                    s.phase,
                    self.target,
                    self.cfg("targetThinking"),
                    if self.restore_enabled() { "on" } else { "off" },
                    self.cfg("entryApproval"),
                    self.cfg("planReview"),
                    if self.review() { "ask" } else { "skip" }
                )
            };
            return self.notify(ctx, &msg, Info);
        }
        if matches!(cmd, "off" | "exit" | "cancel") {
            return self.turn_off(ctx).await;
        }
        let phase = self.state().phase;
        if phase != Phase::Idle {
            return self.notify(
                ctx,
                &format!(
                    "Prewalk is already {phase}. Use /prewalk off before starting another run."
                ),
                Warning,
            );
        }
        if !(self.is_idle)(ctx)? {
            return self.notify(
                ctx,
                "Prewalk can only be armed while the agent is idle.",
                Warning,
            );
        }
        if !self
            .api
            .actions
            .get_active_tools()?
            .iter()
            .any(|n| state::mutation(n))
        {
            return self.notify(ctx, state::NO_MUTATION, Error);
        }
        self.state().phase = Phase::Armed;
        self.status(ctx)?;
        let review = if self.review() {
            ", review the plan with you"
        } else {
            ""
        };
        self.notify(ctx,&format!("Prewalk armed. The next task will plan, initialize Tasks when both task tools are active{review}, make one mutation, then hand off to {} at {} thinking.",self.target,self.cfg("targetThinking")),Info)?;
        if cmd.is_empty() {
            return Ok(());
        }
        if ctx.has_ui {
            let session = ctx.session_access.clone().ok_or("Session is unavailable")?;
            let runtime = self.api.runtime.clone();
            let message = UserMessage {
                text: cmd.into(),
                ..Default::default()
            };
            tokio::spawn(async move {
                if let Err(error) = session.send_user_message(message).await {
                    runtime.logger().error(
                        [
                            ("event".into(), json!("send_user_message")),
                            ("error".into(), json!(error)),
                        ]
                        .into_iter()
                        .collect(),
                        Some("Prewalk could not send the user message."),
                    );
                }
            });
            return Ok(());
        }
        self.state().last_prompt = cmd.into();
        if self.start(ctx, true).await? {
            self.classify_depth(ctx).await;
            self.api.actions.send_message(
                Self::message("pi-prewalk-task", cmd, true),
                MessageOptions {
                    trigger_turn: Some(true),
                    ..Default::default()
                },
            )?;
            ctx.session()?.wait_for_idle().await?;
        }
        Ok(())
    }
    pub(super) async fn turn_off(&self, ctx: &ExtensionContext) -> Result<()> {
        let (phase, snapshot) = {
            let s = self.state();
            (s.phase, s.snapshot.is_some())
        };
        if phase == Phase::Idle {
            return self.notify(ctx, "Prewalk is already off.", Info);
        }
        if snapshot && self.restore_enabled() {
            if phase != Phase::Restoring
                && (phase == Phase::Handoff
                    || self.switch.try_lock().is_err()
                    || !(self.is_idle)(ctx)?)
            {
                let pending = std::mem::replace(&mut self.state().exit, true);
                let text = if pending {
                    "Prewalk exit is already pending."
                } else {
                    self.status(ctx)?;
                    "Prewalk will exit and restore the planner when the current agent run settles."
                };
                return self.notify(ctx, text, Info);
            }
            if self.restore(ctx).await? {
                self.notify(
                    ctx,
                    "Prewalk is off and the planner model has been restored.",
                    Info,
                )?
            }
            return Ok(());
        }
        self.clear(ctx)?;
        self.notify(ctx, "Prewalk is off.", Info)
    }
    pub(super) fn tool_call(&self, e: &ToolCall) {
        let mut s = self.state();
        let name = &e.tool.tool_name;
        let id = &e.tool.tool_call_id;
        if s.phase == Phase::Implementing
            && name == "Agent"
            && e.input
                .get("subagent_type")
                .is_some_and(|v| v == "reviewer")
        {
            s.reviewer_ids.insert(id.clone());
        }
        if s.phase != Phase::Planning {
            return;
        }
        if name == "TaskCreate" && s.tasks.len() < 20 {
            let mut task = e
                .input
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if let Some(c) = e.input.get("acceptance_criteria").and_then(Value::as_str) {
                task += " — ";
                task += c;
            }
            s.tasks.push(evidence::prefix(&task, 500).0.into());
        }
        s.run
            .call(id, name, e.input.get("status").and_then(Value::as_str));
    }
    pub(super) async fn turn_end(&self, ctx: &ExtensionContext, e: &TurnEnd) -> Result<()> {
        let (implementing, savings, handoff, next) = {
            let mut s = self.state();
            if s.phase == Phase::Implementing {
                for v in &e.tool_results {
                    if v["toolCallId"]
                        .as_str()
                        .is_some_and(|id| s.reviewer_ids.remove(id))
                        && v["isError"] != true
                        && let Some(id) = v["details"]["agentId"].as_str()
                    {
                        s.review_requested = true;
                        s.reviewers.insert(id.into(), "pending".into());
                        s.accepted = false;
                    }
                }
                if e.message["role"] == "assistant" {
                    s.completion_pending = false;
                }
                (true, s.savings.clone(), false, false)
            } else if s.phase == Phase::Planning && !s.exit {
                let (h, n) = s.run.reduce(&e.tool_results, text_only(&e.message));
                (false, None, h, n)
            } else {
                return Ok(());
            }
        };
        if implementing {
            if let Some((planner, target)) = savings
                && let Some(report) = &self.api.automation.savings
                && let Some(m) = savings_report(planner, target, &e.message)
            {
                let _ = report.report(m).await;
            }
            return Ok(());
        }
        self.status(ctx)?;
        if handoff {
            return self.handoff(ctx).await;
        }
        if next {
            self.api.actions.send_message(
                Self::message(
                    prompt("CONTINUATION_MESSAGE_TYPE"),
                    prompt("CONTINUATION_INSTRUCTION"),
                    false,
                ),
                MessageOptions {
                    deliver_as: Some(Delivery::FollowUp),
                    ..Default::default()
                },
            )?;
        }
        Ok(())
    }
    pub(super) fn notice(&self, m: &Value) {
        if m["role"] != "custom" || m["customType"] != "felan-subagent-completion" {
            return;
        }
        let mut s = self.state();
        if s.phase != Phase::Implementing {
            return;
        }
        let d = &m["details"];
        for n in d["notices"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(&d["notice"]))
        {
            if n["type"] == "reviewer"
                && let Some(status @ ("completed" | "cancelled" | "failed")) = n["status"].as_str()
                && let Some(id) = n["agentId"].as_str()
                && s.reviewers.get(id).is_some_and(|v| v == "pending")
            {
                s.reviewers.insert(id.into(), status.into());
                s.reassess = true;
            }
        }
    }
    pub(super) async fn settled(&self, ctx: &ExtensionContext) -> Result<()> {
        let (phase, exit, planner, wait) = {
            let mut s = self.state();
            if s.phase == Phase::Idle {
                s.entry_active = false;
                return Ok(());
            }
            if !s.exit
                && (matches!(s.phase, Phase::Reviewing | Phase::Armed | Phase::Restoring)
                    || (s.phase == Phase::Planning
                        && s.run.review_required
                        && !s.run.review_approved))
            {
                return Ok(());
            }
            let wait = if s.phase == Phase::Implementing && !s.exit {
                let pending = s.reviewers.values().any(|v| v == "pending");
                let verify = if s.classified {
                    !s.accepted
                } else {
                    !s.reviewers.values().any(|v| v == "completed")
                };
                if pending {
                    Some("Prewalk is waiting for the reviewer completion.")
                } else if verify {
                    Some(
                        if s.reviewers
                            .values()
                            .any(|v| matches!(v.as_str(), "failed" | "cancelled"))
                        {
                            "Prewalk review ended without a result; verification is pending. Continue verification or use /prewalk off."
                        } else {
                            "Prewalk verification is pending; continue the run or use /prewalk off."
                        },
                    )
                } else {
                    None
                }
            } else {
                None
            };
            (
                s.phase,
                s.exit,
                s.snapshot.as_ref().map(|(m, _)| key(m)),
                wait,
            )
        };
        if let Some(msg) = wait {
            self.status(ctx)?;
            return self.notify(ctx, msg, Warning);
        }
        if let Some(p) = planner.filter(|_| self.restore_enabled()) {
            let restored = self.restore(ctx).await?;
            if (phase != Phase::Planning || exit) && restored {
                self.notify(ctx, &format!("Prewalk restored {p}."), Info)?
            }
        } else {
            self.clear(ctx)?;
        }
        if phase == Phase::Planning && !exit {
            self.notify(
                ctx,
                "Prewalk ended before a qualifying first mutation.",
                Warning,
            )?
        }
        Ok(())
    }
}
fn savings_report(
    planner: ModelReference,
    target: ModelReference,
    m: &Value,
) -> Option<SavingsMeasurement> {
    if m["role"] != "assistant" || matches!(m["stopReason"].as_str(), Some("aborted" | "error")) {
        return None;
    }
    let usage = &m["usage"];
    let n = |k: &str| {
        usage[k]
            .as_f64()
            .filter(|v| v.fract() == 0. && (0.0..=9007199254740991.).contains(v))
    };
    let i = n("input")?;
    let o = n("output")?;
    let r = n("cacheRead")?;
    let w = n("cacheWrite")?;
    if i + o + r + w == 0. {
        return None;
    }
    let h = if usage.get("cacheWrite1h").is_some() {
        Some(n("cacheWrite1h")?)
    } else {
        None
    };
    let outcome = |model, ratio: f64| {
        let scale = |v: f64| (v * ratio).round();
        SavingsOutcome {
            model: Some(model),
            cost_usd: None,
            tokens: Some(TokenUsage {
                input: scale(i),
                output: scale(o),
                cache_read: Some(scale(r)),
                cache_write: Some(scale(w)),
                cache_write_1h: h.map(scale),
            }),
        }
    };
    Some(SavingsMeasurement {
        category: SavingsCategory::ModelRouting,
        operation: Some("implementation-turn".into()),
        baseline: outcome(planner, 2. / 3.),
        actual: outcome(target, 1.),
        kind: ComparisonKind::EstimatedBaseline,
        method: "planner-two-thirds-usage-v1".into(),
        calls: None,
        tool: None,
        techniques: None,
    })
}
