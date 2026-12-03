mod restricted;
mod selection;
mod triage;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use felan_extension::{
    Mode, RegisteredTool,
    services::{HostWorker, ModelsService, WorkerLauncher},
};
use felan_models::ModelReference;
use felan_runtime::{AgentRuntime, CancellationToken, Error, FileWriteOptions, Result};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use tokio::sync::mpsc;

use super::{
    lease::timestamp,
    lock::files,
    run::{LocalMemoryRun, worker_usage},
};
use crate::{
    contracts::{MemoryInputManifest, MemoryInputSession, MemorySnapshot, SessionCheckpoint},
    input_materializer::{
        MemoryInputMaterializationFailureCode as FailureCode, MemoryInputMaterializationResult,
    },
    manifest::create_memory_input_manifest,
    schema::create_memory_dreamer_instructions,
    session_history::{
        MaterializeMemorySessionCheckpointOptions, materialize_memory_session_checkpoint,
    },
};

pub(crate) const MODEL_UNAVAILABLE: &str =
    "No authenticated low-tier local memory model is configured";
const CANCELLED: &str = "Memory processing was cancelled";
const DREAM_TOOLS: [&str; 6] = ["read", "ls", "grep", "edit", "write", "remove_memory_page"];

pub struct MaterializeInput<'a> {
    pub staging_directory: &'a Path,
    pub checkpoints: &'a [SessionCheckpoint],
    pub previous_checkpoints: &'a HashMap<String, SessionCheckpoint>,
    pub base_snapshot: &'a MemorySnapshot,
    pub max_input_bytes: usize,
    pub max_transcript_bytes: Option<usize>,
    pub max_sessions: usize,
    pub signal: &'a CancellationToken,
    pub now: OffsetDateTime,
}

#[derive(Debug, Serialize)]
pub struct MaterializeFailure {
    pub checkpoint: SessionCheckpoint,
    pub code: &'static str,
    pub message: &'static str,
}

#[derive(Debug, Serialize)]
pub struct MaterializedInput {
    #[serde(flatten)]
    pub manifest: MemoryInputManifest,
    pub failures: Vec<MaterializeFailure>,
}

pub async fn materialize_memory_input(
    runtime: &dyn AgentRuntime,
    sessions: &dyn felan_extension::services::SessionsHistory,
    options: MaterializeInput<'_>,
) -> Result<MaterializedInput> {
    check_signal(options.signal)?;
    if !(1..=9_007_199_254_740_991).contains(&(options.max_input_bytes as u64)) {
        return Err(Error::message(
            "Memory input byte limit must be a positive safe integer",
        ));
    }
    let input = options.staging_directory.join(".dreaming/input");
    let fs = files(runtime)?;
    fs.ensure_private_directory(&input.join("sessions"), true)
        .await?;
    let mut items = Vec::new();
    let mut failures = Vec::new();
    let mut bytes = 0usize;
    let write = FileWriteOptions {
        no_follow: true,
        read_only: true,
        ..Default::default()
    };
    for (index, checkpoint) in options.checkpoints.iter().enumerate() {
        check_signal(options.signal)?;
        let digest = hex::encode(Sha256::digest(checkpoint.session_id.as_bytes()));
        let directory = format!("sessions/{index:03}-{}", &digest[..16]);
        fs.ensure_private_directory(&input.join(&directory), true)
            .await?;
        let result =
            materialize_memory_session_checkpoint(MaterializeMemorySessionCheckpointOptions {
                sessions,
                checkpoint,
                previous_checkpoint: options.previous_checkpoints.get(&checkpoint.session_id),
                max_output_bytes: options.max_transcript_bytes,
                signal: Some(options.signal),
            })
            .await;
        let evidence = match result {
            MemoryInputMaterializationResult::Success(evidence) => evidence,
            MemoryInputMaterializationResult::Failure(failed) => {
                let code = match failed.code {
                    FailureCode::PreviousCheckpointChanged => "previous_checkpoint_changed",
                    FailureCode::CheckpointChanged => "checkpoint_changed",
                    FailureCode::OutputTooLarge => "output_too_large",
                    FailureCode::SourceChanged => "source_changed",
                    _ => "source_unavailable",
                };
                failures.push(MaterializeFailure {
                    checkpoint: checkpoint.clone(),
                    code,
                    message: failed.message,
                });
                continue;
            }
        };
        let metadata_path = format!("{directory}/metadata.json");
        let transcript_path = format!("{directory}/transcript.jsonl");
        runtime
            .write_file(
                &input.join(&transcript_path),
                evidence.text.as_bytes(),
                &write,
            )
            .await?;
        let metadata = json!({"sessionId":checkpoint.session_id,"leafId":checkpoint.leaf_id,"transcriptDigest":checkpoint.transcript_digest,
            "sessionFile":checkpoint.session_file,"projection":evidence.projection});
        runtime
            .write_file(
                &input.join(&metadata_path),
                (felan_json::to_string_pretty(&metadata) + "\n").as_bytes(),
                &write,
            )
            .await?;
        bytes = bytes.saturating_add(evidence.byte_length);
        items.push(MemoryInputSession {
            checkpoint: checkpoint.clone(),
            metadata_path,
            transcript_path,
            materialized_digest: evidence.materialized_digest,
            byte_length: evidence.byte_length,
            redaction_count: evidence.redaction_count,
            projection: Some(evidence.projection),
        });
        if bytes >= options.max_input_bytes || items.len() >= options.max_sessions {
            break;
        }
    }
    let manifest = create_memory_input_manifest(
        &options.base_snapshot.fingerprint,
        &items,
        Some(&timestamp(options.now)?),
    )
    .map_err(Error::message)?;
    let wire =
        serde_json::to_value(&manifest).map_err(|error| Error::message(error.to_string()))?;
    runtime
        .write_file(
            &input.join("manifest.json"),
            (felan_json::to_string_pretty(&wire) + "\n").as_bytes(),
            &write,
        )
        .await?;
    Ok(MaterializedInput { manifest, failures })
}

pub struct MemoryWorkerRequest {
    pub runtime: Arc<dyn AgentRuntime>,
    pub transcript_path: PathBuf,
    pub settings: Value,
    pub model: ModelReference,
    pub thinking_level: String,
    pub custom_tools: Vec<RegisteredTool>,
    pub append_system_prompt: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub signal: CancellationToken,
}

#[async_trait]
pub trait MemoryWorkerFactory: Send + Sync {
    async fn open(
        &self,
        workers: &dyn WorkerLauncher,
        options: MemoryWorkerRequest,
    ) -> felan_extension::Result<Arc<dyn HostWorker>>;
}

pub(super) struct DreamInput<'a> {
    pub runtime: Arc<dyn AgentRuntime>,
    pub workers: Option<Arc<dyn WorkerLauncher>>,
    pub worker_factory: Option<Arc<dyn MemoryWorkerFactory>>,
    pub models: Option<Arc<dyn ModelsService>>,
    pub selected_model: Option<&'a ModelReference>,
    pub scoped_models: Option<&'a [ModelReference]>,
    pub staging_directory: &'a Path,
    pub manifest: &'a MemoryInputManifest,
    pub run: &'a mut LocalMemoryRun,
    pub signal: &'a CancellationToken,
}

pub(super) async fn run_dreamer(input: DreamInput<'_>) -> Result<()> {
    check_signal(input.signal)?;
    input.run.record(json!({"phase":"model"})).await?;
    let models = input
        .models
        .ok_or_else(|| Error::message(MODEL_UNAVAILABLE))?;
    let available = models
        .get_available(None, Some(input.signal))
        .await
        .map_err(Error::message)?;
    let model = selection::select_low_model(available, input.selected_model, input.scoped_models)
        .ok_or_else(|| Error::message(MODEL_UNAVAILABLE))?;
    input
        .run
        .record(json!({"phase":"model","model":{"provider":model.provider,"id":model.id}}))
        .await?;
    let mut guided = false;
    if let Some(classifier) = models.classifier()
        && let Some(diagnostics) = triage::stage_decisions(
            input.runtime.as_ref(),
            &input.staging_directory.join(".dreaming/input"),
            input.manifest,
            classifier,
            input.signal,
        )
        .await
    {
        input.run.record(json!({"triage":diagnostics})).await?;
        guided = true;
    }
    let restricted: Arc<dyn AgentRuntime> = Arc::new(restricted::MemoryRuntime::new(
        input.runtime,
        input.staging_directory.to_owned(),
    ));
    let workers = input
        .workers
        .ok_or_else(|| Error::message("Host workers are unavailable"))?;
    let factory = input.worker_factory.ok_or_else(|| {
        Error::message("Memory worker transcript construction is unavailable on this host")
    })?;
    check_signal(input.signal)?;
    let worker = factory.open(workers.as_ref(), MemoryWorkerRequest {
        transcript_path: input.run.session_path.clone(), runtime: restricted.clone(),
        settings: json!({"packages":[],"extensions":[],"skills":[],"prompts":[],"themes":[],"retry":{"enabled":false}}),
        model: ModelReference { provider: model.provider.clone(), id: model.id.clone() }, thinking_level: "medium".into(),
        custom_tools: vec![restricted::remove_tool(restricted)],
        append_system_prompt: vec![create_memory_dreamer_instructions(".memory", ".dreaming/input", "project", guided)],
        allowed_tools: DREAM_TOOLS.map(str::to_owned).into(), signal: input.signal.clone(),
    }).await.map_err(Error::message)?;
    let result = async {
        let thinking = worker.thinking_level().map_err(Error::message)?;
        input
            .run
            .record_worker_model(&model.provider, &model.id, &thinking)
            .await?;
        worker
            .bind_extensions(Mode::Print)
            .await
            .map_err(Error::message)?;
        worker
            .set_active_tools(DREAM_TOOLS.map(str::to_owned).into())
            .map_err(Error::message)?;
        let active = worker.active_tools().map_err(Error::message)?;
        if active.len() != DREAM_TOOLS.len()
            || !DREAM_TOOLS
                .iter()
                .all(|tool| active.iter().any(|name| name == tool))
        {
            return Err(Error::message(
                "Memory dream session could not restrict its tools",
            ));
        }
        check_signal(input.signal)?;
        let prompt = if guided {
            include_str!("dreamer/classified-prompt.txt")
        } else {
            include_str!("dreamer/prompt.txt")
        };
        run_worker_with_journal(&worker, input.run, input.signal, prompt).await
    }
    .await;
    let result = finish_worker_run(&worker, input.run, result).await;
    let disposed = worker.dispose().await.map_err(Error::message);
    result.and(disposed)
}

/// A host that interrupts its workers reports the prompt with the text of an abort without a
/// reason. The original receives an `AbortError` there, which the coordinator records as a
/// cancelled run and not as a failed one.
fn worker_error(message: String) -> Error {
    if message == "This operation was aborted" {
        Error::System {
            code: "ABORT_ERR".into(),
            message,
        }
    } else {
        Error::message(message)
    }
}

async fn run_worker_with_journal(
    worker: &Arc<dyn HostWorker>,
    run: &mut LocalMemoryRun,
    signal: &CancellationToken,
    text: &str,
) -> Result<()> {
    let (send, mut turns) = mpsc::unbounded_channel();
    let source = Arc::downgrade(worker);
    let unsubscribe = worker
        .subscribe(Arc::new(move |event| {
            if event["type"] == "turn_end"
                && let Some(worker) = source.upgrade()
            {
                let _ = send.send(worker.messages().map_err(Error::message));
            }
        }))
        .map_err(Error::message)?;
    let prompt = async {
        let response = worker.prompt(text);
        tokio::pin!(response);
        let stopped = tokio::select! {
            biased;
            _ = signal.cancelled() => CANCELLED,
            _ = tokio::time::sleep(Duration::from_secs(3600)) => "Memory dream exceeded its runtime limit",
            result = &mut response => return result.map_err(worker_error).and_then(|()| check_signal(signal)),
        };
        let _ = tokio::join!(worker.abort(), response);
        Err(Error::message(stopped))
    };
    tokio::pin!(prompt);
    let mut journal = Ok(());
    let response = loop {
        tokio::select! {
            biased;
            Some(turn) = turns.recv() => {
                if journal.is_ok() {
                    journal = match turn {
                        Ok(messages) => run.flush_worker_messages(messages).await,
                        Err(error) => Err(error),
                    };
                }
            }
            result = &mut prompt => break result,
        }
    };
    unsubscribe();
    while let Ok(turn) = turns.try_recv() {
        journal?;
        run.flush_worker_messages(turn?).await?;
        journal = Ok(());
    }
    response.and(journal)
}

async fn finish_worker_run(
    worker: &Arc<dyn HostWorker>,
    run: &mut LocalMemoryRun,
    result: Result<()>,
) -> Result<()> {
    let messages = worker.messages().map_err(Error::message)?;
    let usage = worker_usage(&messages);
    let inferred = result.and_then(|()| {
        let assistant = messages
            .iter()
            .rev()
            .find(|message| message["role"] == "assistant")
            .ok_or_else(|| {
                Error::message("Memory dream completed without an assistant response")
            })?;
        match assistant["stopReason"].as_str() {
            Some("error") => Err(Error::message(
                assistant["errorMessage"]
                    .as_str()
                    .filter(|message| !message.is_empty())
                    .unwrap_or("Local memory model request failed"),
            )),
            Some("aborted") => Err(Error::System {
                code: "ABORT_ERR".into(),
                message: "Memory model request was interrupted".into(),
            }),
            _ => Ok(()),
        }
    });
    run.flush_worker_messages(messages).await?;
    let mut update = json!({});
    if inferred.is_ok() {
        update["status"] = "worker_completed".into();
    }
    if let Some(usage) = usage {
        update["usage"] = usage;
    }
    if inferred.is_ok() || update.get("usage").is_some() {
        run.record(update).await?;
    }
    inferred
}

fn check_signal(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        Err(Error::message(CANCELLED))
    } else {
        Ok(())
    }
}
