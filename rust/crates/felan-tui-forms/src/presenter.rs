use std::sync::Arc;

use felan_client::{Result, ui::present_ui_form};
use felan_ext_ask_user::data::{encode_ask_user_form_answer, read_ask_user_form};
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{
    AskUserConfig, AskUserOptions, AskUserOutcome, AskUserQuestion, AskUserRequest,
    CancellationReason, CustomAnswer, CustomDialog, DialogOptions, FormHost, QuestionAnswer,
    Response, create_generic_tui_driver,
    form::check_questions,
    host::invalid,
    preferences::{timer_duration, trim},
};

pub type ProgressCallback = Arc<dyn Fn(&[QuestionAnswer]) + Send + Sync>;

#[derive(Clone, Debug, Default)]
pub struct AskUserPresenter {
    config: AskUserConfig,
}

pub fn create_tui_ask_user_presenter(config: AskUserConfig) -> AskUserPresenter {
    AskUserPresenter { config }
}

impl AskUserPresenter {
    pub async fn present(
        &self,
        request: AskUserRequest,
        ui: &impl FormHost,
        signal: &CancellationToken,
        progress: Option<ProgressCallback>,
    ) -> Result<AskUserOutcome> {
        if signal.is_cancelled() {
            return Ok(cancel(CancellationReason::Abort));
        }
        check_questions(&request.questions).map_err(invalid)?;
        let options = AskUserOptions::resolve(&request, &self.config);
        let questions: Arc<[_]> = request.questions.into();
        let timeout = request.hints.get("timeout").and_then(Value::as_f64);
        let answer = tokio::select! {
            biased;
            () = signal.cancelled() => return Ok(cancel(CancellationReason::Abort)),
            answer = ui.custom(CustomDialog::ask(questions.clone(), options, progress), signal) => answer?,
        };
        Ok(match answer {
            Some(CustomAnswer::Ask(answer)) => answer,
            Some(CustomAnswer::Read(_)) => return Err(invalid("Unexpected form result.")),
            None if signal.is_cancelled() => cancel(CancellationReason::Abort),
            None => {
                let result = tokio::select! {
                    biased;
                    () = signal.cancelled() => cancel(CancellationReason::Abort),
                    result = via_dialogs(&questions, timeout, ui, signal) => result?,
                };
                result
            }
        })
    }
}

pub async fn present_ask_user_form(
    form: &Value,
    ui: &impl FormHost,
    signal: &CancellationToken,
    config: AskUserConfig,
    progress: Option<ProgressCallback>,
) -> Result<Option<Value>> {
    let Some(questions) = read_ask_user_form(form) else {
        return present_ui_form(form, &create_generic_tui_driver(ui), signal).await;
    };
    let questions = serde_json::from_value(questions).map_err(|e| invalid(e.to_string()))?;
    let result = create_tui_ask_user_presenter(config)
        .present(
            AskUserRequest {
                questions,
                hints: Default::default(),
            },
            ui,
            signal,
            progress,
        )
        .await?;
    if signal.is_cancelled() {
        return Ok(None);
    }
    let answers = match result {
        AskUserOutcome::Answered { answers } => {
            serde_json::to_value(answers).map_err(|e| invalid(e.to_string()))?
        }
        AskUserOutcome::Cancelled { .. } => Value::Null,
    };
    encode_ask_user_form_answer(form, &answers)
        .map(Some)
        .map_err(invalid)
}

fn cancel(reason: CancellationReason) -> AskUserOutcome {
    AskUserOutcome::Cancelled { reason }
}

async fn via_dialogs(
    questions: &[AskUserQuestion],
    timeout_ms: Option<f64>,
    ui: &impl FormHost,
    signal: &CancellationToken,
) -> Result<AskUserOutcome> {
    let start = Instant::now();
    let remaining = |ms| ms - start.elapsed().as_millis() as f64;
    let mut answers = Vec::new();
    for q in questions {
        if signal.is_cancelled() {
            return Ok(cancel(CancellationReason::Abort));
        }
        let timeout = timeout_ms.map(remaining);
        if timeout.is_some_and(|t| t <= 0.0) {
            return Ok(cancel(CancellationReason::Timeout));
        }
        let response = ask_via_dialogs(
            q,
            DialogOptions {
                timeout: timeout.map(timer_duration),
                ..Default::default()
            },
            ui,
            signal,
        )
        .await?;
        if response.is_none() && timeout_ms.is_some_and(|ms| remaining(ms) <= 0.0) {
            return Ok(cancel(CancellationReason::Timeout));
        }
        answers.push(QuestionAnswer {
            question_id: q.id.clone(),
            response,
        });
    }
    Ok(if answers.iter().any(|a| a.response.is_some()) {
        AskUserOutcome::Answered { answers }
    } else {
        cancel(CancellationReason::User)
    })
}

async fn ask_via_dialogs(
    q: &AskUserQuestion,
    options: DialogOptions<'_>,
    ui: &impl FormHost,
    signal: &CancellationToken,
) -> Result<Option<Response>> {
    const FREEFORM: &str = "Type custom response...";
    let prompt = q.context.as_deref().filter(|s| !s.is_empty()).map_or_else(
        || q.question.clone(),
        |ctx| format!("{}\n\nContext:\n{ctx}", q.question),
    );
    let (selected, heading) = if q.options.is_empty() {
        return Ok(input(ui, &prompt, "Type your answer...", options, signal)
            .await?
            .as_deref()
            .and_then(Response::freeform));
    } else if q.allow_multiple {
        let listed = q
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let description = o
                    .description
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(" — {s}"))
                    .unwrap_or_default();
                format!("{}. {}{description}", i + 1, o.title)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let title = format!("{prompt}\n\nOptions (select one or more):\n{listed}");
        let Some(answer) = input(
            ui,
            &title,
            "Type option titles separated by commas...",
            options,
            signal,
        )
        .await?
        else {
            return Ok(None);
        };
        let selected: Vec<_> = answer
            .split(',')
            .map(trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if selected.is_empty() {
            return Ok(None);
        }
        (selected, "Selected:")
    } else {
        let mut labels: Vec<_> = q.options.iter().map(|o| o.title.clone()).collect();
        if q.allow_freeform {
            labels.push(FREEFORM.into());
        }
        let Some(selected) = ui.select(&prompt, &labels, options, signal).await? else {
            return Ok(None);
        };
        if selected == FREEFORM {
            return Ok(input(ui, &prompt, "Type your answer...", options, signal)
                .await?
                .as_deref()
                .and_then(Response::freeform));
        }
        (vec![selected], "Selected option:")
    };
    let comment = if q.allow_comment {
        let bullets = selected
            .iter()
            .map(|s| format!("- {s}"))
            .collect::<Vec<_>>()
            .join("\n");
        input(
            ui,
            &format!("{prompt}\n\n{heading}\n{bullets}"),
            "Optional comment (press Enter to skip)...",
            options,
            signal,
        )
        .await?
    } else {
        None
    };
    Ok(Response::selection(selected, comment.as_deref()))
}

async fn input(
    ui: &impl FormHost,
    title: &str,
    placeholder: &str,
    options: DialogOptions<'_>,
    signal: &CancellationToken,
) -> Result<Option<String>> {
    ui.input(
        title,
        DialogOptions {
            placeholder: Some(placeholder),
            ..options
        },
        signal,
    )
    .await
}
