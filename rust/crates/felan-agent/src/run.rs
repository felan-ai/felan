use crate::*;
use crate::{execution::execute_batch, transcript::declare_changes};
use felan_models::{AssistantMessageEvent as E, Context};
use futures::{FutureExt, Stream, StreamExt};
use serde_json::{Value, json};
use std::{
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
};
use tokio::sync::{mpsc, watch};

pub(crate) async fn message_events(message: &AgentMessage, emit: &EventSink) -> Result<(), String> {
    emit(AgentEvent::MessageStart {
        message: message.clone(),
    })
    .await?;
    emit(AgentEvent::MessageEnd {
        message: message.clone(),
    })
    .await
}
fn apply(config: &mut AgentLoopConfig, update: RequestUpdate) -> Option<AgentContext> {
    if let Some(m) = update.model {
        config.model = m;
    }
    if let Some(level) = update.thinking_level {
        config.options.reasoning = (level != "off").then_some(level);
    }
    update.context
}
async fn response(
    context: &mut AgentContext,
    config: &AgentLoopConfig,
    stream_fn: &dyn StreamFn,
    signal: &CancellationToken,
    emit: &EventSink,
) -> Result<Value, String> {
    let transformed = config
        .hooks
        .transform_context(context.messages.clone(), signal)
        .await?;
    let llm = Context {
        messages: config.hooks.convert_to_llm(transformed).await?,
        ..Default::default()
    };
    let mut options = config.options.clone();
    if let Some(key) = config
        .hooks
        .get_api_key(&config.model.provider)
        .await?
        .filter(|s| !s.is_empty())
    {
        options.api_key = Some(key);
    }
    let mut identity =
        json!({"attribution":{"name":"pi","url":"https://pi.dev","categories":["cli-agent"]}});
    for key in ["userAgent", "attribution", "version"] {
        if let Some(v) = options.identity.get(key) {
            identity[key] = v.clone();
        }
    }
    options.identity = identity;
    options.signal = signal.clone();
    let mut stream = stream_fn.stream(&config.model, &llm, options)?;
    let mut index = None;
    while let Some(e) = stream.next().await {
        match &e {
            E::Start { partial } => {
                let m = json!(partial);
                index = Some(context.messages.len());
                context.messages.push(m.clone());
                emit(AgentEvent::MessageStart { message: m }).await?;
            }
            E::Done { .. } | E::Error { .. } => break,
            E::TextStart { partial, .. }
            | E::TextDelta { partial, .. }
            | E::TextEnd { partial, .. }
            | E::ThinkingStart { partial, .. }
            | E::ThinkingDelta { partial, .. }
            | E::ThinkingEnd { partial, .. }
            | E::ToolcallStart { partial, .. }
            | E::ToolcallDelta { partial, .. }
            | E::ToolcallEnd { partial, .. } => {
                if let Some(i) = index {
                    let message = Arc::new(partial.clone());
                    if let Err(error) = emit(AgentEvent::MessageUpdate {
                        assistant_message_event: Box::new(e),
                        message: message.clone(),
                    })
                    .await
                    {
                        context.messages[i] = json!(message);
                        return Err(error);
                    }
                }
            }
        }
    }
    let mut message = json!(stream.result().await?);
    message["thinkingLevel"] = json!(config.options.reasoning.as_deref().unwrap_or("off"));
    if let Some(i) = index {
        context.messages[i] = message.clone();
    } else {
        context.messages.push(message.clone());
        emit(AgentEvent::MessageStart {
            message: message.clone(),
        })
        .await?;
    }
    emit(AgentEvent::MessageEnd {
        message: message.clone(),
    })
    .await?;
    Ok(message)
}
fn check_continue(context: &AgentContext) -> Result<(), String> {
    match context.messages.last() {
        None => Err("Cannot continue: no messages in context".into()),
        Some(m) if m["role"] == "assistant" => {
            Err("Cannot continue from message role: assistant".into())
        }
        _ => Ok(()),
    }
}
pub async fn run_agent_loop(
    prompts: Vec<AgentMessage>,
    mut context: AgentContext,
    config: AgentLoopConfig,
    emit: EventSink,
    signal: CancellationToken,
) -> Result<Vec<AgentMessage>, String> {
    run(Some(prompts), &mut context, config, emit, signal).await
}
pub async fn run_agent_loop_continue(
    context: &mut AgentContext,
    config: AgentLoopConfig,
    emit: EventSink,
    signal: CancellationToken,
) -> Result<Vec<AgentMessage>, String> {
    check_continue(context)?;
    run(None, context, config, emit, signal).await
}
async fn run(
    prompts: Option<Vec<AgentMessage>>,
    initial: &mut AgentContext,
    mut config: AgentLoopConfig,
    emit: EventSink,
    signal: CancellationToken,
) -> Result<Vec<AgentMessage>, String> {
    let mut replacement: AgentContext;
    let mut context = initial;
    let mut new_messages = prompts
        .map(|p| declare_changes(context, p, || config.clock.timestamp()))
        .unwrap_or_default();
    context.messages.extend(new_messages.iter().cloned());
    emit(AgentEvent::AgentStart).await?;
    emit(AgentEvent::TurnStart).await?;
    for m in &new_messages {
        message_events(m, &emit).await?;
    }
    let stream_fn = match &config.stream_fn {
        Some(f) => f.clone(),
        None => get_default_stream_fn()?,
    };
    let mut pending = config.queues.steering().await?;
    let mut previous: Option<(AgentMessage, Vec<AgentMessage>)> = None;
    loop {
        if let Some((message, tool_results)) = &previous {
            let turn = AgentTurnContext {
                message,
                tool_results,
                context,
                new_messages: &new_messages,
            };
            let update = config.hooks.prepare_next_turn(&turn, &signal).await?;
            if let Some(c) = apply(&mut config, update.request) {
                replacement = c;
                context = &mut replacement;
            }
            if pending.is_empty() {
                pending = config.queues.steering().await?;
            }
            let mut messages = update.messages;
            messages.append(&mut pending);
            pending = messages;
            emit(AgentEvent::TurnStart).await?;
        }
        for m in declare_changes(context, std::mem::take(&mut pending), || {
            config.clock.timestamp()
        }) {
            message_events(&m, &emit).await?;
            context.messages.push(m.clone());
            new_messages.push(m);
        }
        let update = config
            .hooks
            .prepare_request(
                context,
                &config.model,
                config.options.reasoning.as_deref().unwrap_or("off"),
                &signal,
            )
            .await?;
        if let Some(c) = apply(&mut config, update) {
            replacement = c;
            context = &mut replacement;
        }
        let message = response(context, &config, stream_fn.as_ref(), &signal, &emit).await?;
        new_messages.push(message.clone());
        let hard_exit = matches!(message["stopReason"].as_str(), Some("aborted" | "error"));
        let calls: Vec<AgentToolCall> = message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| !hard_exit && v["type"] == "toolCall")
            .map(|v| serde_json::from_value(v.clone()))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        let (tool_results, terminate) =
            execute_batch(context, &message, &config, &signal, &emit, &calls).await?;
        context.messages.extend(tool_results.iter().cloned());
        new_messages.extend(tool_results.iter().cloned());
        let turn = AgentTurnContext {
            message: &message,
            tool_results: &tool_results,
            context,
            new_messages: &new_messages,
        };
        let mut decision = config.hooks.finish_turn(&turn, &signal).await?;
        if !hard_exit
            && !terminate
            && !tool_results.is_empty()
            && decision != TurnDecision::End
            && let Some(hold) = config.hooks.wait_at_tool_step(signal.clone())
            && hold.await
        {
            decision = TurnDecision::End;
        }
        emit(AgentEvent::TurnEnd {
            message: message.clone(),
            tool_results: tool_results.clone(),
        })
        .await?;
        if hard_exit || decision == TurnDecision::End {
            break;
        }
        previous = Some((message, tool_results));
        pending = config.queues.steering().await?;
        if !calls.is_empty() && !terminate || !pending.is_empty() {
            continue;
        }
        pending = config.queues.follow_up().await?;
        if pending.is_empty() && decision != TurnDecision::Continue {
            break;
        }
    }
    emit(AgentEvent::AgentEnd {
        messages: new_messages.clone(),
    })
    .await?;
    Ok(new_messages)
}

type RunResult = Result<Vec<AgentMessage>, String>;
pub struct AgentEventStream {
    events: mpsc::UnboundedReceiver<AgentEvent>,
    result: watch::Receiver<Option<RunResult>>,
}
impl Stream for AgentEventStream {
    type Item = AgentEvent;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        self.events.poll_recv(cx)
    }
}
impl AgentEventStream {
    pub async fn result(&self) -> RunResult {
        let mut rx = self.result.clone();
        let result = rx
            .wait_for(|r| r.is_some())
            .await
            .map_err(|_| "Agent loop closed without a result")?;
        result
            .clone()
            .ok_or_else(|| "Agent loop closed without a result".to_owned())?
    }
}
fn spawn(
    prompts: Option<Vec<AgentMessage>>,
    mut context: AgentContext,
    config: AgentLoopConfig,
    signal: CancellationToken,
) -> AgentEventStream {
    let (tx, events) = mpsc::unbounded_channel();
    let (done, result) = watch::channel(None);
    tokio::spawn(async move {
        let emit: EventSink = Arc::new(move |e| {
            let _ = tx.send(e);
            futures::future::ready(Ok(())).boxed()
        });
        done.send_replace(Some(run(prompts, &mut context, config, emit, signal).await));
    });
    AgentEventStream { events, result }
}
pub fn agent_loop(
    prompts: Vec<AgentMessage>,
    context: AgentContext,
    config: AgentLoopConfig,
    signal: CancellationToken,
) -> AgentEventStream {
    spawn(Some(prompts), context, config, signal)
}
pub fn agent_loop_continue(
    context: AgentContext,
    config: AgentLoopConfig,
    signal: CancellationToken,
) -> Result<AgentEventStream, String> {
    check_continue(&context)?;
    Ok(spawn(None, context, config, signal))
}
