use crate::normalize::{
    AskUserRequest, normalize_ask_user_request, prepare_ask_user_arguments, validate_answers,
    validate_ask_user_host_outcome,
};
use crate::ui::UiAskUserHost;
use async_trait::async_trait;
use felan_agent::{AgentToolResult, CancellationToken, ToolExecutionMode, ToolUpdate};
use felan_extension::{Extension, ExtensionContext, ExtensionTool, Init, ToolMetadata};
use felan_models::Tool;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Definition {
    capability: Capability,
    declaration: Tool,
    label: String,
    prompt_snippet: String,
    prompt_guidelines: Vec<String>,
}
#[derive(Deserialize)]
struct Capability {
    id: String,
    instructions: String,
}
static DEFINITION: LazyLock<Definition> = LazyLock::new(|| {
    serde_json::from_value(
        felan_json::parse(include_str!("definition.json")).expect("static tool definition JSON"),
    )
    .expect("static ask-user definition")
});

pub fn tool_declaration() -> &'static Tool {
    &DEFINITION.declaration
}

pub struct AskUserExecution<'a> {
    pub request_id: &'a str,
    pub session_id: &'a str,
    pub signal: &'a CancellationToken,
    pub extension_context: &'a ExtensionContext,
    pub report_progress: &'a (dyn Fn(&Value) + Send + Sync),
}

#[async_trait]
pub trait AskUserHost: Send + Sync {
    async fn ask(
        &self,
        request: &AskUserRequest,
        execution: AskUserExecution<'_>,
    ) -> Result<Value, String>;
}

#[derive(Default)]
pub struct AskUserExtension {
    host: Option<Arc<dyn AskUserHost>>,
}
impl AskUserExtension {
    pub fn with_host(host: Arc<dyn AskUserHost>) -> Self {
        Self { host: Some(host) }
    }
}
#[async_trait]
impl Extension for AskUserExtension {
    fn name(&self) -> &str {
        "@felan-ai/ext-ask-user"
    }
    async fn register(&self, init: &mut Init<'_>) -> Result<(), String> {
        let d = &*DEFINITION;
        init.register_capability(&d.capability.id, &d.capability.instructions)?;
        let host = self
            .host
            .clone()
            .unwrap_or_else(|| Arc::new(UiAskUserHost(init.api.ui.clone())));
        let tool = ExtensionTool {
            declaration: d.declaration.clone(),
            label: d.label.clone(),
            mode: Some(ToolExecutionMode::Sequential),
            replay: None,
            output_schema: None,
            host: init.api.actions.clone(),
            prepare: Some(Arc::new(|v| Ok(prepare_ask_user_arguments(v)))),
            execute: Arc::new(move |id, args, signal, update, ctx| {
                let host = host.clone();
                Box::pin(
                    async move { Ok(execute(host.as_ref(), id, args, signal, update, ctx).await) },
                )
            }),
        };
        init.api.registration.register_tool(
            Arc::new(tool),
            ToolMetadata {
                prompt_snippet: Some(d.prompt_snippet.clone()),
                prompt_guidelines: d.prompt_guidelines.clone(),
                ..Default::default()
            },
        )
    }
}

async fn execute(
    host: &dyn AskUserHost,
    id: &str,
    args: Value,
    signal: &CancellationToken,
    update: &ToolUpdate<'_>,
    ctx: ExtensionContext,
) -> AgentToolResult {
    let req = match normalize_ask_user_request(&args) {
        Ok(req) => req,
        Err(e) => return error(e),
    };
    let aborted = || json!({"status":"cancelled","reason":"abort"});
    if signal.is_cancelled() {
        return outcome_result(&req, &aborted());
    }
    let progress = |answers: &[Value]| {
        let count = answers.iter().filter(|a| !a["response"].is_null()).count();
        let mut text = "Waiting for user input...".to_owned();
        if count > 0 {
            text.push_str(&format!(" {count}/{} answered", req.questions.len()));
        }
        update(result(
            &text,
            details(&req, "pending", answers, &Value::Null),
            false,
        ));
    };
    progress(&[]);
    let report_progress = |raw: &Value| {
        if let Some(raw) = raw.as_array()
            && let Ok(answers) = validate_answers(raw, &req, false)
        {
            progress(&answers);
        }
    };
    let execution = AskUserExecution {
        request_id: id,
        session_id: &ctx.session_id,
        signal,
        extension_context: &ctx,
        report_progress: &report_progress,
    };
    let raw = tokio::select! {
        biased;
        r = host.ask(&req, execution) => match r {
            _ if signal.is_cancelled() => aborted(),
            Ok(v) => v,
            Err(e) => return error(format!("Ask-user host failed: {e}")),
        },
        _ = signal.cancelled() => aborted(),
    };
    match validate_ask_user_host_outcome(&raw, &req) {
        Ok(o) => outcome_result(&req, &o),
        Err(e) => error(e),
    }
}

fn details(req: &AskUserRequest, status: &str, answers: &[Value], outcome: &Value) -> Value {
    let mut responses = json!({});
    for q in &req.questions {
        responses[&q.id] = Value::Null;
    }
    for a in answers {
        responses[a["questionId"].as_str().expect("validated answer ID")] = a["response"].clone();
    }
    let mut out = if let [q] = &req.questions[..] {
        json!({"kind":"single","status":status,"question":q,"response":responses[&q.id]})
    } else {
        json!({"kind":"wizard","status":status,"questions":req.questions,"responses":responses})
    };
    for k in ["reason", "message", "interactionId"] {
        if let Some(v) = outcome.get(k) {
            out[k] = v.clone();
        }
    }
    out
}
fn format_response(r: &Value) -> String {
    if let Some(text) = r["text"].as_str() {
        return text.into();
    }
    let mut s = r["selections"]
        .as_array()
        .expect("validated selection response")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(comment) = r["comment"].as_str() {
        s.push_str(" — ");
        s.push_str(comment);
    }
    s
}
fn outcome_result(req: &AskUserRequest, o: &Value) -> AgentToolResult {
    let status = o["status"].as_str().expect("validated host status");
    let answers = o["answers"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let d = details(req, status, answers, o);
    let text = match status {
        "answered" if req.questions.len() == 1 => {
            format!("User answered: {}", format_response(&d["response"]))
        }
        "answered" => format!(
            "User answered questions:\n{}",
            req.questions
                .iter()
                .map(|q| {
                    let response = &d["responses"][&q.id];
                    format!(
                        "- {} — {}: {}",
                        q.header,
                        q.question,
                        if response.is_null() {
                            "Skipped".into()
                        } else {
                            format_response(response)
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        ),
        "deferred" => format!(
            "Question sent to the user (interaction: {}).{} End this turn without taking further action and wait for the user's response in a new turn.",
            o["interactionId"]
                .as_str()
                .expect("validated interaction ID"),
            o["message"]
                .as_str()
                .map(|m| format!(" {m}"))
                .unwrap_or_default()
        ),
        _ => o["message"]
            .as_str()
            .unwrap_or(match o["reason"].as_str() {
                Some("timeout") => "User did not answer before the prompt timed out",
                Some("abort") => "Ask-user prompt was aborted",
                Some("unavailable") => "Ask-user presentation is unavailable in this host mode",
                _ if req.questions.len() == 1 => "User cancelled the question",
                _ => "User cancelled the questions",
            })
            .into(),
    };
    result(&text, d, o["reason"] == "unavailable")
}
fn result(text: &str, details: Value, error: bool) -> AgentToolResult {
    let mut r = AgentToolResult::new();
    r.insert("content".into(), json!([{"type":"text","text":text}]));
    if error {
        r.insert("isError".into(), json!(true));
    }
    r.insert("details".into(), details);
    r
}
fn error(e: String) -> AgentToolResult {
    result(&e, json!({"error":e}), true)
}
