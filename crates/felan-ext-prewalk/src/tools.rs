use super::*;
use felan_agent::AgentToolResult;
use felan_extension::ui::{RequestOptions, UiForm, UiRequestResult};
use std::fmt::Write;

fn result(text: impl AsRef<str>, details: Value, terminate: bool) -> AgentToolResult {
    let mut r = AgentToolResult::new();
    r.insert(
        "content".into(),
        json!([{"type":"text","text":text.as_ref()}]),
    );
    r.insert("details".into(), details);
    if terminate {
        r.insert("terminate".into(), json!(true));
    }
    r
}
fn entry_form(description: &str) -> Value {
    json!({
        "hint": {"id":"prewalk.plan-review","version":"1"},
        "title":"Enter Prewalk?",
        "description":description,
        "fallback":"Prewalk entry requires explicit approval.",
        "input":{"fields":[]},
        "actions":[
            {"id":"enter","label":"Enter Prewalk","target":"element","outcome":"submit"},
            {"id":"cancel","label":"Continue without Prewalk","target":"element","outcome":"cancel"}
        ]
    })
}
fn review_form(plan: &str) -> Value {
    let mut markdown = String::with_capacity(plan.len());
    for c in plan.chars() {
        match c {
            '&' => markdown.push_str("&amp;"),
            '<' => markdown.push_str("&lt;"),
            '>' => markdown.push_str("&gt;"),
            '[' => markdown.push_str("&#91;"),
            ']' => markdown.push_str("&#93;"),
            '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}' => {
                write!(markdown, "\\u{:04x}", c as u32).unwrap()
            }
            _ => markdown.push(c),
        }
    }
    json!({
        "hint": {"id":"prewalk.plan-review","version":"1"},
        "title":"Review Prewalk plan",
        "markdown":markdown,
        "description":"Approve the complete plan, request changes with feedback, or cancel Prewalk.",
        "fallback":"Review the complete Prewalk plan before approving implementation.",
        "input":{"fields":[{"id":"feedback","kind":"string","label":"Feedback when requesting changes","required":false,"multiline":true,"maxLength":16384}]},
        "actions":[
            {"id":"approve","label":"Approve plan","target":"element","outcome":"submit"},
            {"id":"feedback","label":"Provide feedback","target":"element","outcome":"submit"},
            {"id":"cancel","label":"Cancel Prewalk","target":"element","outcome":"cancel"}
        ]
    })
}
impl Flow {
    async fn request(&self, form: Value, signal: &CancellationToken) -> Result<Value> {
        if form["markdown"]
            .as_str()
            .is_some_and(|s| s.len() > 128 * 1024)
            || felan_json::to_string(&form).len() > 192 * 1024
        {
            return Err(
                "Prewalk review exceeds the UI form byte limit; no plan content was omitted."
                    .into(),
            );
        }
        let _guard = self.pending.read().await;
        let combined = self.lifetime.child_token();
        let aborted = || Err("This operation was aborted".into());
        if combined.is_cancelled() || signal.is_cancelled() {
            return aborted();
        }
        let request = self.api.ui.request(
            UiForm::from_wire(form).map_err(|e| e.to_string())?,
            RequestOptions {
                signal: Some(combined.clone()),
                ..Default::default()
            },
        );
        tokio::pin!(request);
        let reply = tokio::select! {
            biased;
            _ = signal.cancelled() => { combined.cancel(); let _ = request.await; return aborted(); }
            reply = &mut request => reply?,
        };
        if combined.is_cancelled() || signal.is_cancelled() {
            return aborted();
        }
        Ok(match reply {
            UiRequestResult::Answered { answer } => json!(answer),
            _ => Value::Null,
        })
    }
    pub(super) async fn enter(
        &self,
        ctx: &ExtensionContext,
        signal: &CancellationToken,
    ) -> Result<AgentToolResult> {
        if self.child {
            return Err("Prewalk is available only in the user's session, not in subagents. Continue the current task without Prewalk.".into());
        }
        let phase = self.state().phase;
        if phase != Phase::Idle {
            return Err(format!(
                "Prewalk is already {phase}; continue the active run without calling enter_prewalk again."
            ));
        }
        if !self
            .api
            .actions
            .get_active_tools()?
            .iter()
            .any(|n| state::mutation(n))
        {
            return Err(state::NO_MUTATION.into());
        }
        if ctx.model.is_none() {
            return Err("Prewalk requires a selected planner model.".into());
        }
        match self.cfg("entryApproval") {
            "deny" => return Err("Model-requested Prewalk entry is disabled. Continue the current task without Prewalk.".into()),
            "ask" => {
                let description = format!("The model wants to enter Prewalk for this task. Prewalk will establish a capable same-provider planner at high effort or above, then use the configured {} target at {} thinking for implementation.",self.target,self.cfg("targetThinking"));
                let a = self.request(entry_form(&description),signal).await?;
                if a["actionId"] != "enter" || a["outcome"] != "submit" { return Err("Prewalk entry was not approved. Continue the current task without Prewalk.".into()); }
            }
            _ => {}
        }
        if signal.is_cancelled() || self.lifetime.is_cancelled() {
            return Err("This operation was aborted".into());
        }
        if !self.start(ctx, false).await? {
            return Err(
                "Prewalk could not establish a capable planning profile. Continue without Prewalk."
                    .into(),
            );
        }
        self.classify_depth(ctx).await;
        let review = if self.review() {
            " submit the plan through exit_plan_mode for user review,"
        } else {
            ""
        };
        Ok(result(
            format!(
                "Prewalk entered for the current task. Follow the injected planning guidance, initialize Tasks when both task tools are active, keep the task graph concise,{review} and make one focused mutation before the handoff to {} at {} thinking.",
                self.target,
                self.cfg("targetThinking")
            ),
            json!({"phase":"planning","targetModel":self.target,"targetThinking":self.cfg("targetThinking")}),
            false,
        ))
    }
    pub(super) async fn exit_plan(
        &self,
        ctx: &ExtensionContext,
        args: &Value,
        signal: &CancellationToken,
    ) -> Result<AgentToolResult> {
        let plan = args["plan"].as_str().unwrap_or("");
        if trim(plan).is_empty() {
            return Err("exit_plan_mode requires a non-empty plan.".into());
        }
        if plan.encode_utf16().count() > 32000 {
            return Err("exit_plan_mode plan must not exceed 32000 characters.".into());
        }
        let g = {
            let mut s = self.state();
            if s.phase != Phase::Planning {
                return Err(format!(
                    "exit_plan_mode requires an active Prewalk planning run; current phase is {}.",
                    s.phase
                ));
            }
            if s.run.review_approved {
                return Err("The Prewalk plan is already approved. Make the focused mutation that triggers implementation handoff.".into());
            }
            if !s.run.review_required {
                return Err("Plan review is disabled for the active Prewalk run. Continue the configured focused-mutation flow.".into());
            }
            if !s.run.task_graph_ready {
                return Err("Complete the required TaskCreate and in-progress TaskUpdate calls before presenting the Prewalk plan.".into());
            }
            s.plan = Some(plan.into());
            s.anchor = None;
            s.phase = Phase::Reviewing;
            s.generation
        };
        self.status(ctx)?;
        let a = self.request(review_form(plan), signal).await;
        let approved = a
            .as_ref()
            .is_ok_and(|v| v["actionId"] == "approve" && v["outcome"] == "submit");
        let cancel = a
            .as_ref()
            .is_ok_and(|v| v["actionId"] == "cancel" && v["outcome"] == "cancel");
        {
            let mut s = self.state();
            if s.generation != g || s.phase != Phase::Reviewing {
                return Ok(result(
                    format!(
                        "The plan review is no longer active; Prewalk is {}. Ignore the stale selection and stop this tool turn.",
                        s.phase
                    ),
                    json!({"phase":s.phase.to_string(),"decision":"stale"}),
                    true,
                ));
            }
            if !cancel {
                s.run.begin(false);
                s.run.review_approved = approved;
                s.phase = Phase::Planning;
                s.anchor = None;
            }
        }
        if cancel {
            self.turn_off(ctx).await?;
            return Ok(result(
                "The user cancelled Prewalk. Stop this run and wait for new instructions.",
                json!({"phase":"idle","decision":"cancelled"}),
                true,
            ));
        }
        self.status(ctx)?;
        let a = a?;
        if approved {
            return Ok(result(
                "The user approved the Prewalk plan. On the next model turn, make one focused mutation that establishes the implementation direction before handoff.",
                json!({"phase":"planning","decision":"approved"}),
                false,
            ));
        }
        if a["actionId"] == "feedback"
            && a["outcome"] == "submit"
            && let Some(f) = a["values"].get("feedback")
        {
            let feedback = trim(
                f.as_str()
                    .filter(|s| s.len() <= 16384)
                    .ok_or("Invalid Prewalk feedback.")?,
            );
            if !feedback.is_empty() {
                return Ok(result(
                    format!(
                        "The user requested plan changes:\n\n{feedback}\n\nRevise the plan and call exit_plan_mode again with the complete updated plan. Do not modify the repository before approval."
                    ),
                    json!({"phase":"planning","decision":"feedback","feedback":feedback}),
                    false,
                ));
            }
        }
        Ok(result(
            "Plan review was dismissed. Prewalk remains in planning; wait for the user or call exit_plan_mode again with the complete plan.",
            json!({"phase":"planning","decision":"dismissed"}),
            true,
        ))
    }
}
