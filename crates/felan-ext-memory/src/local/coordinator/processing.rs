use super::*;

use crate::{
    hydration::{create_memory_snapshot, memory_artifact_fingerprint},
    local::{
        history::sanitize_diagnostic,
        hydration::{hydrate_memory_directory, read_memory_directory},
        lease::LocalMemoryLease,
        store::{
            BeginLocalMemoryAttempt, CheckpointFailure, LocalMemoryAttemptIdentity,
            LocalMemoryAttemptOutcome,
        },
    },
    validation::{MemoryValidationOptions, ValidationMode, extract_source_ids},
};

struct Run<'a> {
    project: &'a Arc<Project>,
    work: &'a Work,
    options: AttachmentOptions,
    store: LocalMemoryStore,
    signal: CancellationToken,
    attempt: Option<LocalMemoryAttemptIdentity>,
    published: bool,
    retained: Option<super::super::run::LocalMemoryRun>,
    bypass_retry: bool,
}

impl LocalMemoryCoordinator {
    pub(super) fn launch(
        self: &Arc<Self>,
        project: &Arc<Project>,
        bypass_retry: bool,
        preferred: Option<&Arc<Attachment>>,
    ) -> Option<Arc<Work>> {
        if preferred.is_some_and(|driver| !self.eligible(driver)) {
            return None;
        }
        let driver = self.driver(project, preferred)?;
        let work = Work::new(driver);
        {
            let mut details = lock(&project.details);
            if details.work.is_some() || details.storage_blocked || !self.eligible(&work.driver) {
                return None;
            }
            details.work = Some(work.clone());
            details.failed_driver = None;
            details.state = State::Processing;
            details.message = None;
        }
        let operation = work.clone();
        let this = self.clone();
        let project = project.clone();
        work.driver.spawn(async move {
            this.changed();
            let result = this
                .process(&project, &operation, bypass_retry)
                .await
                .map_err(|error| error.to_string());
            {
                let mut details = lock(&project.details);
                if let Err(error) = &result {
                    details.state = State::Error;
                    details.failed_driver = Some(Arc::downgrade(&operation.driver));
                    details.message = Some(sanitize_diagnostic(error));
                    if !bypass_retry && !operation.driver.closing.load(Ordering::Acquire) {
                        details.storage_blocked = true;
                    }
                }
                details.work = None;
            }
            *lock(&operation.result) = result;
            operation.done.cancel();
            this.schedule_pending(&project).await;
            this.changed();
        });
        Some(work)
    }

    async fn process(
        self: &Arc<Self>,
        project: &Arc<Project>,
        work: &Work,
        bypass_retry: bool,
    ) -> Result<()> {
        let options = lock(&work.driver.options).clone();
        let store = self.store(project, options.runtime.clone())?;
        let mut lease = match acquire_local_memory_lease(
            options.runtime.clone(),
            &store.project_directory,
            self.options.lease,
        )
        .await
        {
            Ok(Some(lease)) => lease,
            result => {
                if work.abort.is_cancelled() {
                    project.set(State::Idle, Some(self.cancellation_message(work).into()));
                } else {
                    self.schedule_writer_retry(project);
                    let (state, message) = match result {
                        Err(error) => (State::Error, safe_processing_message(&error.to_string())),
                        _ => (
                            State::Blocked,
                            "Another Felan Code process owns the memory writer",
                        ),
                    };
                    project.set(state, Some(message.into()));
                    lock(&project.details).failed_driver = Some(Arc::downgrade(&work.driver));
                }
                return Ok(());
            }
        };
        if let Some(timer) = lock(&project.details).timer.take() {
            timer.stop.cancel();
        }
        let signal = work.abort.child_token();
        let compromised = lease.compromised();
        let watch_lease = tokio::spawn({
            let signal = signal.clone();
            async move {
                compromised.cancelled().await;
                signal.cancel();
            }
        });
        let mut run = Run {
            project,
            work,
            options,
            store,
            signal,
            attempt: None,
            published: false,
            retained: None,
            bypass_retry,
        };
        if let Err(error) = self.publish(&mut run, &lease).await {
            self.finish_failed(&mut run, &lease, &error).await;
        }
        watch_lease.abort();
        let release = lease.release().await;
        if work.abort.is_cancelled() {
            Ok(())
        } else {
            release
        }
    }

    pub(super) async fn reconcile(
        &self,
        project: &Project,
        store: &LocalMemoryStore,
        runtime: Arc<dyn AgentRuntime>,
        lease: &LocalMemoryLease,
    ) -> Result<()> {
        self.reconcile_control(project, store, runtime, lease)
            .await
            .map(|_| ())
    }

    async fn reconcile_control(
        &self,
        project: &Project,
        store: &LocalMemoryStore,
        runtime: Arc<dyn AgentRuntime>,
        lease: &LocalMemoryLease,
    ) -> Result<Value> {
        use super::super::run::{LocalMemoryRun, RunLocation};
        let previous = store.control(self.now()).await?;
        let control = store.reconcile_abandoned_attempt(lease, self.now()).await?;
        if previous["updatedAt"] != control["updatedAt"] {
            self.changed();
        }
        let location = RunLocation {
            project_directory: store.project_directory.clone(),
            project_key: project.identity.key.clone(),
            session_directory: self.options.session_dir.join("memory"),
            protected_run_ids: str_owned(&control["lastDisabledRunId"])
                .into_iter()
                .collect(),
        };
        if let Some(outcome) = control.get("lastOutcome") {
            LocalMemoryRun::reconcile(runtime.as_ref(), &location, outcome, self.now()).await?;
        }
        let live = [
            control["activeAttempt"]["runId"].as_str(),
            control["lastOutcome"]["runId"].as_str(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        LocalMemoryRun::reconcile_abandoned(runtime.as_ref(), &location, &live, self.now()).await?;
        Ok(control)
    }

    async fn publish(self: &Arc<Self>, run: &mut Run<'_>, lease: &LocalMemoryLease) -> Result<()> {
        use super::super::{
            dreamer::{DreamInput, MaterializeInput, materialize_memory_input, run_dreamer},
            run::{LocalMemoryRun, RunLocation},
        };
        self.check_run(run)?;
        let runtime = &run.options.runtime;
        let project = run.project;
        let store = &run.store;
        let control = self
            .reconcile_control(project, store, runtime.clone(), lease)
            .await?;
        if control.get("autoDisabled").is_some() {
            project.set(State::Disabled, None);
            return Ok(());
        }
        if !run.bypass_retry
            && parse_date(&control["nextRetryAt"]).is_some_and(|at| at > self.now())
        {
            project.set(State::Scheduled, None);
            return Ok(());
        }
        let blocked = lock(&project.details).blocked.clone();
        let snapshot = store
            .processing_snapshot(usize::MAX, |checkpoint| !is_blocked(&blocked, checkpoint))
            .await?;
        if snapshot.checkpoints.is_empty() {
            project.set(State::Idle, None);
            return Ok(());
        }
        if !self.project_available(project, &run.options).await? {
            return Ok(());
        }
        let location = RunLocation {
            project_directory: store.project_directory.clone(),
            project_key: project.identity.key.clone(),
            session_directory: self.options.session_dir.join("memory"),
            protected_run_ids: str_owned(&control["lastDisabledRunId"])
                .into_iter()
                .collect(),
        };
        let selected = snapshot
            .checkpoints
            .iter()
            .take(self.options.batch_size)
            .map(|stored| stored.checkpoint().clone())
            .collect();
        run.retained = Some(
            LocalMemoryRun::create(
                runtime.clone(),
                location,
                &project.identity.canonical_root,
                selected,
                &snapshot.fingerprint,
                self.options.now,
            )
            .await?,
        );
        let retained = run
            .retained
            .as_mut()
            .ok_or_else(|| Error::message("Missing retained memory run"))?;
        let staging = retained.workspace.clone();
        let memory_directory = staging.join(".memory");
        let read_options = MemoryValidationOptions {
            mode: ValidationMode::Read,
            ..Default::default()
        };
        let base_snapshot =
            create_memory_snapshot(snapshot.artifact.clone(), ".memory", &read_options)
                .map_err(Error::message)?;
        hydrate_memory_directory(
            runtime.as_ref(),
            snapshot.artifact,
            &memory_directory,
            &read_options,
            false,
        )
        .await?;
        let mut previous = HashMap::new();
        if let Some(processed) = snapshot.state["processed"].as_object() {
            for (id, value) in processed {
                let checkpoint = serde_json::from_value(value["checkpoint"].clone())
                    .map_err(|error| Error::message(error.to_string()))?;
                previous.insert(id.clone(), checkpoint);
            }
        }
        let candidates = snapshot
            .checkpoints
            .iter()
            .map(|stored| stored.checkpoint().clone())
            .collect::<Vec<_>>();
        let manifest = materialize_memory_input(
            runtime.as_ref(),
            run.options.sessions.as_ref(),
            MaterializeInput {
                staging_directory: &staging,
                checkpoints: &candidates,
                previous_checkpoints: &previous,
                base_snapshot: &base_snapshot,
                max_input_bytes: self.options.max_input_bytes,
                max_transcript_bytes: self.options.max_transcript_bytes,
                max_sessions: self.options.batch_size,
                signal: &run.signal,
                now: self.now(),
            },
        )
        .await?;
        check_signal(&run.signal)?;
        let mut dropped_message = None;
        if !manifest.failures.is_empty() {
            run.options
                .sessions
                .list(
                    HistoryScope::Project,
                    PageOptions {
                        limit: Some(1),
                        signal: Some(run.signal.clone()),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|error| Error::message(error.to_string()))?;
            let dropped = store
                .drop_checkpoints(
                    lease,
                    &manifest
                        .failures
                        .iter()
                        .map(|failed| CheckpointFailure {
                            checkpoint: failed.checkpoint.clone(),
                            reason: failed.code.to_string(),
                        })
                        .collect::<Vec<_>>(),
                    self.now(),
                )
                .await?;
            if dropped != 0 {
                let suffix = if dropped == 1 { "" } else { "s" };
                dropped_message = Some(format!(
                    "Dropped {dropped} memory checkpoint{suffix} that could not be read"
                ));
            }
        }
        let processed = snapshot
            .checkpoints
            .into_iter()
            .filter(|stored| {
                let checkpoint = stored.checkpoint();
                manifest.manifest.sessions.iter().any(|session| {
                    session.checkpoint.session_id == checkpoint.session_id
                        && same_cursor(&session.checkpoint, checkpoint)
                })
            })
            .collect::<Vec<_>>();
        if processed.is_empty() {
            retained
                .finish(
                    "blocked",
                    Some(
                        dropped_message
                            .as_deref()
                            .unwrap_or("Memory checkpoints changed before they could be read"),
                    ),
                    self.now(),
                )
                .await?;
            project.set(State::Idle, dropped_message);
            return Ok(());
        }
        retained.record(serde_json::json!({"phase":"model","checkpoints":processed.iter().map(|stored| stored.checkpoint()).collect::<Vec<_>>()})).await?;
        check_signal(&run.signal)?;
        let attempt = store
            .begin_attempt(
                lease,
                BeginLocalMemoryAttempt {
                    run_id: retained.session_id(),
                    base_fingerprint: &snapshot.fingerprint,
                    checkpoints: &processed,
                    bypass_retry_at: run.bypass_retry,
                    deadline_at: None,
                },
                self.now(),
            )
            .await?;
        let Some(attempt) = attempt else {
            retained
                .finish(
                    "cancelled",
                    Some("Memory inputs or processing policy changed before the attempt started"),
                    self.now(),
                )
                .await?;
            project.set(State::Idle, None);
            return Ok(());
        };
        run.attempt = Some(attempt.identity.clone());
        self.changed();
        run_dreamer(DreamInput {
            runtime: runtime.clone(),
            workers: run.options.workers.clone(),
            models: run.options.models.clone(),
            worker_factory: run.options.worker_factory.clone(),
            selected_model: run.options.selected_model.as_ref(),
            scoped_models: run.options.scoped_models.as_deref(),
            staging_directory: &staging,
            manifest: &manifest.manifest,
            run: retained,
            signal: &run.signal,
        })
        .await?;
        check_signal(&run.signal)?;
        retained
            .record(serde_json::json!({"phase":"validate"}))
            .await?;
        let allowed_sources = base_snapshot
            .files
            .iter()
            .flat_map(|file| extract_source_ids(&file.content))
            .map(str::to_owned)
            .chain(
                manifest
                    .manifest
                    .sessions
                    .iter()
                    .map(|session| session.checkpoint.session_id.clone()),
            )
            .collect::<Vec<_>>();
        let artifact = read_memory_directory(
            runtime.as_ref(),
            &memory_directory,
            &MemoryValidationOptions {
                source_session_ids: Some(&allowed_sources),
                require_sources: Some(true),
                ..Default::default()
            },
        )
        .await?;
        retained.record(serde_json::json!({"phase":"publish","outputFingerprint":memory_artifact_fingerprint(&artifact.files)})).await?;
        store
            .commit_at(
                lease,
                &snapshot.fingerprint,
                artifact,
                &processed,
                Some(&attempt.identity),
                Some(self.now()),
            )
            .await?;
        run.published = true;
        store
            .finish_attempt(
                Some(lease),
                &attempt.identity,
                LocalMemoryAttemptOutcome::Success,
                self.now(),
            )
            .await?;
        retained.finish("completed", None, self.now()).await?;
        project.set(State::Idle, dropped_message);
        Ok(())
    }

    async fn finish_failed(&self, run: &mut Run<'_>, lease: &LocalMemoryLease, error: &Error) {
        let lease_valid = lease.verify().await.unwrap_or(false);
        let cancelled = error.code().as_deref() == Some("ABORT_ERR")
            || run.work.abort.is_cancelled()
            || !self.enabled.load(Ordering::Acquire)
            || self.closed.load(Ordering::Acquire);
        let message = error.to_string();
        let model_unavailable = message == super::super::dreamer::MODEL_UNAVAILABLE;
        let blocked = run.retained.is_some() && run.attempt.is_none() && !cancelled;
        let safe = sanitize_diagnostic(&message);
        if let Some(attempt) = &run.attempt
            && (lease_valid || cancelled)
        {
            let outcome = if cancelled || model_unavailable {
                LocalMemoryAttemptOutcome::Cancelled { reason: None }
            } else {
                LocalMemoryAttemptOutcome::Failure {
                    reason: safe.clone(),
                }
            };
            match run
                .store
                .finish_attempt(
                    (!cancelled && !model_unavailable).then_some(lease),
                    attempt,
                    outcome,
                    self.now(),
                )
                .await
            {
                Ok(control) => {
                    run.published |= control["lastOutcome"]["runId"] == attempt.run_id
                        && control["lastOutcome"]["status"] == "success"
                }
                Err(_) if !cancelled => lock(&run.project.details).storage_blocked = true,
                _ => (),
            }
        }
        let phase = if cancelled {
            run.project.set(
                State::Idle,
                Some(self.cancellation_message(run.work).into()),
            );
            "cancelled"
        } else if run.published {
            run.project.set(
                State::Idle,
                Some("Memory was published, but its diagnostics could not be fully saved".into()),
            );
            return;
        } else {
            let mut details = lock(&run.project.details);
            details.failed_driver = Some(Arc::downgrade(&run.work.driver));
            details.state = if model_unavailable || blocked {
                State::Blocked
            } else {
                State::Error
            };
            details.message = Some(if !lease_valid {
                safe_processing_message("Memory writer lease was lost").into()
            } else {
                safe_processing_message(&message).into()
            });
            if run.retained.is_none() {
                details.storage_blocked = true;
                details.message = Some(format!("Memory processing is paused: {safe}"));
            }
            if model_unavailable || blocked {
                if let Some(retained) = &run.retained {
                    for checkpoint in retained.checkpoints() {
                        details
                            .blocked
                            .insert(checkpoint.session_id.clone(), checkpoint.clone());
                    }
                }
                "blocked"
            } else if !lease_valid {
                "interrupted"
            } else {
                "failed"
            }
        };
        if let Some(retained) = &mut run.retained
            && retained
                .finish(phase, Some(&safe), self.now())
                .await
                .is_err()
            && !cancelled
        {
            let mut details = lock(&run.project.details);
            details.storage_blocked = true;
            details.message =
                Some("Memory diagnostics could not be saved; evidence remains pending".into());
        }
    }

    fn check_run(&self, run: &Run<'_>) -> Result<()> {
        if !self.enabled.load(Ordering::Acquire) {
            return Err(Error::message(DISABLED));
        }
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::message(SHUTDOWN));
        }
        check_signal(&run.signal)
    }

    fn cancellation_message(&self, work: &Work) -> &'static str {
        if work.driver.closing.load(Ordering::Acquire) || self.closed.load(Ordering::Acquire) {
            SHUTDOWN
        } else {
            CANCELLED
        }
    }
}

fn check_signal(signal: &CancellationToken) -> Result<()> {
    if signal.is_cancelled() {
        Err(Error::message(CANCELLED))
    } else {
        Ok(())
    }
}

fn safe_processing_message(error: &str) -> &'static str {
    if error == super::super::dreamer::MODEL_UNAVAILABLE {
        return "Low-tier memory model is unavailable; evidence remains pending";
    }
    if error.contains("cancel") {
        return CANCELLED;
    }
    if error.contains("writer lease") {
        return "Memory writer lease was lost; evidence remains pending";
    }
    if error.contains("changed") {
        return "Memory changed during processing; evidence remains pending";
    }
    "Memory processing failed; evidence remains pending"
}
