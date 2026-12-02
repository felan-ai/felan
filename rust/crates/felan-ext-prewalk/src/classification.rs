use super::*;
use evidence::{snapshot, truncate};
use felan_extension::automation::*;
use felan_runtime::{ClassifierAnswer, ClassifierQuestion, ClassifierQuestions};
use std::sync::Weak;

static QUESTIONS: LazyLock<Value> = LazyLock::new(|| {
    felan_json::parse(include_str!("questions.json")).expect("static Prewalk questions")
});
fn questions(k: &str) -> ClassifierQuestions {
    serde_json::from_value(QUESTIONS[k].clone()).expect("static classifier questions")
}
pub(super) struct Entry(pub Weak<Flow>);
#[async_trait]
impl ClassificationContribution for Entry {
    fn id(&self) -> &str {
        "prewalk"
    }
    async fn prepare(
        &self,
        _: &ClassificationRequest,
        _: &SessionEvidence,
        ctx: &ExtensionContext,
        _: &CancellationToken,
    ) -> Result<Option<Preparation>> {
        let Some(f) = self.0.upgrade() else {
            return Ok(None);
        };
        let armed = {
            let mut s = f.state();
            s.entry_profile = None;
            s.profiles.clear();
            s.phase == Phase::Armed
        };
        if f.child || (!armed && !f.entry_eligible()?) {
            return Ok(None);
        }
        let profiles = models::profiles(
            ctx.model.as_ref(),
            &models::available(ctx).await?,
            &f.thinking(),
        );
        let mut q = if armed {
            Default::default()
        } else {
            questions("entry")
        };
        if profiles.len() > 1 {
            q.insert("planner".into(), ClassifierQuestion::Choice{
                instructions:"Assuming `request` enters Prewalk, select the capable planning model/effort profile from `extensions.prewalk.profiles`. Use high effort for complex planning; stronger effort or models are for unusually difficult architecture, security or debugging. This is independent of the regular-path effort answer.".into(),
                criteria:profiles.iter().enumerate().map(|(i,p)|(format!("p{i}"),format!("{} model {} at {} thinking",p.tier,key(&p.model),p.thinking))).collect(),
            });
        }
        let state = json!({"profiles":profiles.iter().enumerate().map(|(i,p)|json!({"key":format!("p{i}"),"model":key(&p.model),"tier":p.tier,"thinking":p.thinking})).collect::<Vec<_>>()});
        f.state().profiles = profiles;
        Ok((!q.is_empty()).then(|| Preparation {
            questions: q,
            state: state.as_object().cloned(),
        }))
    }
}
impl Flow {
    fn entry_eligible(&self) -> Result<bool> {
        if self.api.runtime.classifier().is_none()
            || self.state().phase != Phase::Idle
            || self.child
            || self.cfg("entryApproval") == "deny"
        {
            return Ok(false);
        }
        let tools = self.api.actions.get_active_tools()?;
        Ok(tools.iter().any(|n| n == "enter_prewalk") && tools.iter().any(|n| state::mutation(n)))
    }
    pub(super) async fn before_start(
        &self,
        ctx: &ExtensionContext,
        text: &str,
        images: usize,
    ) -> Result<Option<BeforeAgentReply>> {
        {
            let mut s = self.state();
            s.last_prompt = text.into();
            s.entry_active = false;
        }
        let armed = self.state().phase == Phase::Armed;
        if !armed && !self.entry_eligible()? {
            return Ok(None);
        }
        let r = if let Some(c) = &self.api.automation.turn_classification {
            c.result(
                "prewalk",
                &ClassificationRequest {
                    prompt: text.into(),
                    image_count: images,
                },
                ctx,
            )
            .await?
        } else {
            None
        };
        if let Some(r) = &r
            && let Some(ClassifierAnswer::Choice { choice, .. }) = r.answers.get("planner")
        {
            let mut s = self.state();
            s.entry_profile = choice
                .get(1..)
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|i| s.profiles.get(i))
                .cloned();
        }
        if self.state().phase == Phase::Armed {
            if self.start(ctx, true).await? {
                self.classify_depth(ctx).await;
            }
            return Ok(None);
        }
        if let Some(r) = r
            && matches!(r.answers.get("route"),Some(ClassifierAnswer::Choice{choice,..}) if choice=="prewalk")
            && self.state().phase == Phase::Idle
        {
            self.state().entry_active = true;
            return Ok(Some(BeforeAgentReply {
                message: Some(Self::message(
                    prompt("ENTRY_MESSAGE_TYPE"),
                    prompt("ENTRY_GUIDANCE"),
                    false,
                )),
                ..Default::default()
            }));
        }
        Ok(None)
    }
    fn classifier_state(&self, ctx: &ExtensionContext, session: bool) -> Result<Value> {
        let mut state = {
            let s = self.state();
            let mut v = json!({"request":s.request});
            if let Some(p) = &s.plan {
                v["plan"] = json!(truncate(p, 6000));
            }
            v["tasks"] = json!(s.tasks);
            v
        };
        if session {
            state["session"] = ctx.read_transcript(|t| {
                let p = t.build_session_projection();
                let skip = p.entries.len().saturating_sub(4096);
                snapshot(p.entries.into_iter().skip(skip).flat_map(|e| {
                    if matches!(
                        e.source_entry["type"].as_str(),
                        Some("compaction" | "branch_summary")
                    ) {
                        vec![json!({"role":"summary","text":e.source_entry["summary"]})]
                    } else {
                        e.messages
                    }
                }))
            })?;
        }
        Ok(state)
    }
    pub(super) async fn ask(
        &self,
        ctx: &ExtensionContext,
        decision: &str,
        k: &str,
        state: &Value,
    ) -> Option<Value> {
        let classifier = self.api.runtime.classifier()?;
        let q = questions(k);
        let fields = |v: Value| v.as_object().unwrap().clone();
        let answer = async {
            let evaluation = classifier.classify(state, &q, None).await.map_err(|e|e.to_string())?;
            let mut choices = json!({});
            for (id, question) in q {
                let ClassifierQuestion::Choice{criteria,..} = question else { unreachable!("static Prewalk choice question") };
                match evaluation.answers.get(&id) {
                    Some(ClassifierAnswer::Choice{choice,..}) if criteria.contains_key(choice) => choices[&id] = json!(choice),
                    _ => return Err(format!("Classifier returned no valid {id} choice")),
                }
            }
            let mut log = json!({"component":"prewalk-classifier", "event":"decision", "decision":decision,
                "sessionId":ctx.session_id, "choices":choices});
            if let Some(metadata) = evaluation.metadata { log["classifier"]=json!(metadata); }
            self.api.runtime.logger().debug(fields(log), Some("prewalk classifier decision"));
            Ok(choices)
        }.await;
        match answer {
            Ok(v) => Some(v),
            Err(e) => {
                self.api.runtime.logger().warn(fields(json!({"component":"prewalk-classifier","event":"decision","decision":decision,"sessionId":ctx.session_id,"outcome":"failed","error":{"name":"Error","message":e}})),Some("prewalk classifier failed"));
                None
            }
        }
    }
    pub(super) async fn classify_depth(&self, ctx: &ExtensionContext) {
        let g = {
            let s = self.state();
            if !s.classified {
                return;
            }
            s.generation
        };
        if let Ok(state) = self.classifier_state(ctx, true)
            && let Some(r) = self.ask(ctx, "exploration-depth", "depth", &state).await
            && self.active(Phase::Planning, g)
        {
            self.state().depth = r["depth"].as_str().map(str::to_owned);
        }
    }
    pub(super) async fn recommendation(&self, ctx: &ExtensionContext, g: u64) -> Result<()> {
        let s = self.classifier_state(ctx, false)?;
        if let Some(r) = self.ask(ctx, "implementation-profile", "tier", &s).await
            && self.active(Phase::Handoff, g)
        {
            let tier = r["tier"].as_str().unwrap();
            let think = r["thinking"].as_str().unwrap();
            fn rank(v: &str) -> usize {
                ["off", "low", "medium", "high", "xhigh", "max"]
                    .iter()
                    .position(|&s| s == v)
                    .unwrap_or(0)
            }
            if rank(tier) > rank(&self.target) || rank(think) > rank(self.cfg("targetThinking")) {
                self.notify(ctx,&format!("Prewalk classifier recommends {tier}/{think} implementation; keeping configured {}/{}.",self.target,self.cfg("targetThinking")),UiStatusSeverity::Warning)?;
            }
        }
        Ok(())
    }
    pub(super) async fn before_settle(
        &self,
        ctx: &ExtensionContext,
        e: &AgentBeforeSettle,
    ) -> Result<Option<BoundaryReply>> {
        if e.outcome != Outcome::Completed
            || e.state.should_continue
            || !e.state.context.pending_messages.is_empty()
        {
            return Ok(None);
        }
        let Some(msg) = e
            .state
            .context
            .context_messages
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
            .filter(|m| lifecycle::text_only(m))
        else {
            return Ok(None);
        };
        let g = {
            let mut s = self.state();
            if s.phase != Phase::Implementing
                || !s.classified
                || s.accepted
                || s.exit
                || s.reviewers.values().any(|r| r == "pending")
                || (s.checks >= 2 && !s.reassess)
            {
                return Ok(None);
            }
            s.reassess = false;
            s.checks = s.checks.saturating_add(1);
            s.generation
        };
        let mut evidence = self.classifier_state(ctx, true)?;
        evidence["final_message"] = json!(truncate(&evidence::content_text(&msg["content"]), 3000));
        let answer = self.ask(ctx, "completion", "verdict", &evidence).await;
        let verdict = verified_verdict(
            &evidence,
            answer.as_ref().and_then(|v| v["verdict"].as_str()),
        );
        let content = {
            let mut s = self.state();
            if s.generation != g || s.phase != Phase::Implementing || s.exit {
                return Ok(None);
            }
            s.accepted = verdict == Some("done");
            if s.accepted {
                return Ok(None);
            }
            let text = if verdict == Some("gap") && s.checks < 2 {
                prompt("COMPLETION_GAP_INSTRUCTION")
            } else {
                if s.review_requested {
                    let exit =
                        !s.reviewers.is_empty() && s.reviewers.values().all(|r| r == "completed");
                    s.exit |= exit;
                    drop(s);
                    if exit {
                        self.notify(ctx,"Prewalk exited after the completed review; automatic verification could not confirm completion.",UiStatusSeverity::Warning)?;
                    }
                    return Ok(None);
                }
                s.review_requested = true;
                s.checks = 2;
                prompt("COMPLETION_REVIEW_INSTRUCTION")
            };
            s.completion_pending = true;
            text
        };
        let mut entries = e.state.entries.clone();
        entries.push(BoundaryDraft::CustomMessage {
            message: Self::message(prompt("COMPLETION_MESSAGE_TYPE"), content, false),
        });
        Ok(Some(BoundaryReply {
            entries: Some(entries),
            should_continue: Some(true),
        }))
    }
}
pub(super) fn verified_verdict<'a>(state: &Value, v: Option<&'a str>) -> Option<&'a str> {
    if v == Some("done")
        && (state["session"]["verification_after_last_mutation"] != true
            || state["session"]["failed_verification"] == true)
    {
        Some("unsure")
    } else {
        v
    }
}
