# Memory extension

`felan_ext_memory::MemoryExtension` registers the `memory` capability. The original does not register tools. A root records checkpoints on `agent_settled`; a reader only recalls. Both send the hidden `felan-memory-context` message without triggering a turn. A copy of the memory wiki lives in session storage. Edits there do not change the canonical files. `/memory` opens retained-run history. It shows recent runs first and searches older retained runs on request.

Root sessions with worker and lifetime bindings can run `/memory run` or schedule a dream after five accepted updates. After publication, automatic work waits for the 24-hour interval unless a persisted retry deadline applies. The writer lease fences publication across processes. The coordinator retains run transcripts and prunes verified terminal runs. When a classifier can identify routine evidence, the worker receives a read-only inspect and noise split alongside the original JSONL. Unusable guidance leaves the worker on the full-audit prompt.

## Host registration

- Load `MemoryExtension::with_worker_factory` through `Runner::load`. Bind `MODELS_SERVICE`, `SESSIONS_SERVICE` and an `AgentRuntime` with file operations. Bind `HOST_WORKERS_SERVICE` and `RUNTIME_LIFETIME_SERVICE` to enable session-owned scheduling. Without them, root sessions still capture and recall memory. `ModelsService::classifier` is optional.
- The host implements `MemoryWorkerFactory` to build `WorkerOptions` and call the supplied `WorkerLauncher`. Pass the request's restricted runtime, settings, model, tools, system prompt and signal through. The worker's transcript must not write the retained journal itself. The extension owns the JSONL and flushes it on `turn_end`. `HostWorker::messages` must expose the committed message timeline at that event. Deliver subscription callbacks outside any lock that `messages` takes. The worker uses the model registry's stream function.
- For background scheduling without a session, create `daemon_provider::MemoryScheduler` with `HostMaintenance`, optional host models and the same worker factory. Bind `scheduler.provided_service()` as `felan.memory.scheduler@1`, call `activate`, and drain or force-settle it with the host's runtime lifetime. The scheduler shares the session coordinator when the host passes the same agent directory. `HostMaintenance` provides the model scope, project history access, worker launcher and shutdown signal. Without host models the scheduler reports read-only project status.

## Verification

The tests do not start a daemon or client. The oracle scripts under `tests/` load built TypeScript and use isolated fixture directories under `/tmp`. Run a script with `--write` to record from the original again. Without Node or the built package, tests report the skip and replay the recorded fixtures.

- `lifecycle.json` has five checkpoint, 16 paginated-history and five recall cases. Rust checks the capability instruction, hidden message, prompt, status requests and hook registration. The recall replay uses a stand-in for the transcript access callback. It does not test the daemon's transcript locking or message persistence.
- `artifacts.json` has nine validation, 17 input materialization and 14 manifest cases. It also checks the canonical snapshot, the rebased projection and the exact prompt and dreaming instructions.
- `storage-peer.mjs` runs the built TypeScript store, locks and leases against a real temporary directory. The test runs a separate TypeScript-only baseline, then Rust, TypeScript and Rust record successive checkpoints for one session in the same store. Each side tries the state lock while the other holds it and sees `ELOCKED`. TypeScript also tries the writer lease while Rust holds it. The test compares the final state, control, project metadata and Markdown bytes, checks the two implementations' lock directory names, and compares their lease owner record fields.
- `store-oracle.mjs` records 69 cases in `store.json`. `store_transactions_match_typescript` replays each case, including atomic-write failures and recovery. It compares results, errors and exact bytes for state, control, project metadata, commit journals and canonical Markdown. It substitutes only fixture paths and generated lease tokens, checks the oversized control file by SHA-256, and checks rejection rather than parser wording for invalid state JSON. `recorded_store_cases_match_the_live_typescript_oracle` verifies the recording against Node and the built TypeScript package.
- `history-oracle.mjs` records five catalog cases, seven transcript previews and 15 view states in `history.json`. Rust checks the documents, structured messages, paging budgets, fallbacks and view actions. The runner test checks that duplicate opens do not create a second view and shutdown closes an open view.
- `project-oracle.mjs` records four project identity inputs and a 15-project discovery fixture. `lease-oracle.mjs` records seven lease cases, including heartbeat, stale takeover, legacy migration and cleanup after a failed acquisition. The Rust tests replay both recordings.
- `processing-oracle.mjs` records staged evidence, retained manifests and journals, retention, worker requests, classifier calls, active control commands and scheduler wake-ups. Rust compares model request bodies and run files byte for byte. It substitutes fixture paths and generated IDs in run records. The interruption case reads the journal while the worker is still running, then stops the worker before a second model request. The control case compares notifications and status while a run is active. The scheduler replay exercises a debounced status change and a periodic scan with a paused clock.

## Internal interfaces

- `MemoryHost` has `read_current`, `record_checkpoint` and `status`. `register_memory_context` registers the prompt and root-only hooks. `MemoryExtension::with_host` constructs the prompt-only extension for a supplied host.
- `MEMORY_SCHEDULER_SERVICE` is the package's typed service key. Its `MemorySchedulerService::status` returns the status of each project.
- `read_memory_session_checkpoint` uses paginated `SessionsHistory`. `materialize_memory_session_checkpoint` pins one journal revision across both evidence passes. `materialize_memory_input_delta` accepts a replayable line stream for local journals. Both return evidence or the original public failure code and message.
- `LocalMemoryStore` exposes state and control records, checkpoint recording and dropping, filtered pending counts and processing snapshots, staging creation and cleanup, compare-and-swap `commit`, and attempt start, finish, cancel, reset and recovery. State and control reads return ordered JSON records. Processing snapshots return `StoredCheckpoint` values, which keep legacy fields and order when acknowledged. `BeginLocalMemoryAttempt`, `LocalMemoryAttemptIdentity`, `LocalMemoryAttemptOutcome` and `CheckpointFailure` carry the inputs for the coordinator. `state_lock` uses the TypeScript lock path and retry schedule. `LocalMemoryLease` exposes its token, owner time, verification and compromise signal.
- `discover_local_memory_projects` takes `Arc<dyn AgentRuntime>` so it can acquire a writer lease for legacy backfill. It can discover a project without updating its metadata while another writer owns the lease.
- `list_local_session_history` exposes the project-scoped retained-run catalog. `read_memory_history_snapshot` and `memory_transcript_pages` read retained transcripts without modifying them. `MemoryHistoryView` presents the catalog and its transcript pages.
- The artifact, manifest and prompt functions are independent of session and worker lifetimes. `open_directory` only asks about host-audience support. It does not open a directory or send a session form.

## Not ported

- The open-directory action requires host console forms. It never falls back to a session audience or executes an opener. Unix lock and filesystem fixtures ran on macOS only.
- The test map names unported scenarios, including process-level crash and restart tests. These fixtures use an in-process worker, not a loaded daemon and engine.

## Differences

- Manifest, control and history dates must be RFC 3339 or an ISO calendar date, rather than any string accepted by V8's `Date.parse`. Collation uses the compiled ICU default rather than V8's process locale. Rust JSON cannot preserve lone UTF-16 surrogates, and invalid JSON uses the Rust parser's error text where errors are not classified.
- Relative I/O paths resolve against the runtime cwd. Lock callers supply retry durations instead of JavaScript retry option objects. Heartbeat errors use typed runtime codes and do not carry JavaScript causes. Release stops the Tokio heartbeat; a dropped handle leaves the directory for stale-lock recovery.
- Bounded snapshots reject symlinks, non-regular files and oversized state. A read of a directory with too many bytes can reject before decoding all files. Rust rejects cycles in startup history instead of following them forever. Processing snapshots reject pending records that lack a typed checkpoint or a string `recordedAt`. A transcript page drops optional fallback fields if those fields would make one oversized message exceed the page budget.
- Lease owner verification uses a bounded, no-follow 4 KiB snapshot. Stale legacy migration compares the full file metadata before replacement. Stale owner cleanup stops at the first error rather than scheduling all removals at once.
- The worker rejects paths through symlinks even when the link points to a file inside `.memory`. The TypeScript runtime checks the lexical path and followed both an internal link and a link outside the staging directory in `processing.json`. Matching that behavior would expose files outside the worker's allowed directories.

## Test map

The paths below are relative to `packages/ext-memory/test`. This checkout has 285 TypeScript test declarations. The map counts parameterized declarations once, including the subprocess fixture. A named Rust test covers the behavior exercised by the replay, not necessarily every fault injection in the TypeScript test. No TypeScript tests changed.

### `index.test.ts`

- creates a deterministic checkpoint from the active branch only. `checkpoints_match_typescript`
- incrementally digests active branches with the canonical checkpoint encoding. `checkpoints_match_typescript`
- removes the persisted memory message without breaking branch ancestry. `checkpoints_match_typescript`
- validates a complete linked Markdown wiki and preserves a stable fingerprint. `artifact_validation_projection_and_prompts_match_typescript`
- rebases resolvable links for a session projection without changing canonical memory. `artifact_validation_projection_and_prompts_match_typescript`
- treats summary links as non-blocking orientation, not artifact navigation. `artifact_validation_projection_and_prompts_match_typescript`
- keeps publication checks focused on artifact boundaries and provenance. `artifact_validation_projection_and_prompts_match_typescript`
- accepts ordinary links and incomplete navigation in retained pages. `artifact_validation_projection_and_prompts_match_typescript`
- normalizes incomplete memory for availability-safe reads. `artifact_validation_projection_and_prompts_match_typescript`
- returns validation errors instead of throwing for malformed artifact input. `artifact_validation_projection_and_prompts_match_typescript`
- hydrates only validated regular Markdown files and rejects symlinks. `projection_is_non_authoritative_and_refuses_symlinks`
- ignores macOS metadata only when reading an existing memory artifact. `projection_is_non_authoritative_and_refuses_symlinks`
- renders memory as hidden lower-priority reference context. `artifact_validation_projection_and_prompts_match_typescript`
- keeps the session usable when memory cannot be read. `prompt_and_registration_match_typescript`
- lets root sessions checkpoint and reader sessions only recall. `prompt_and_registration_match_typescript`
- does not let unavailable generic presentation prevent checkpoint recording. `prompt_and_registration_match_typescript`
- coalesces concurrent reads and retries checkpoint failures without leaking provider errors. `prompt_and_registration_match_typescript`

### `extension.test.ts`

- loads and reports disabled scheduling without the %s capability. Not ported. The replay does not vary the host worker, file or lifetime bindings.
- releases a failed session attachment and shared coordinator when lifetime registration throws. Not ported. The Rust registration fixture supplies a working lifetime service.

### `package.test.ts`

- publishes a compatible portable package. Not ported. The npm publishing contract does not apply to a private Rust crate.
- declares core model and session services. `package_uses_core_service_requirements`

### `manifest.test.ts`

- sorts sessions and preserves the target boundary. `input_manifest_matches_typescript`
- rejects unsafe input paths and invalid digests. `input_manifest_matches_typescript`

### `input-materializer.test.ts`

- projects visible evidence, reparents hidden context, redacts secrets, and omits image data. `two_pass_materialization_matches_typescript`
- classifies unchanged and appended lineages using their longest common prefix. `two_pass_materialization_matches_typescript`
- emits the complete current visible lineage after divergence. `two_pass_materialization_matches_typescript`
- is deterministic across source object key order. `two_pass_materialization_matches_typescript`
- rejects output over the cap without returning partial JSONL. `two_pass_materialization_matches_typescript`
- rejects %s without leaking source content. `two_pass_materialization_matches_typescript`
- detects a non-replayable or changed source. `two_pass_materialization_matches_typescript`
- validates current and previous digests independently. `two_pass_materialization_matches_typescript`
- returns a deterministic cancellation result. `two_pass_materialization_matches_typescript`

### `session-history.test.ts`

- preserves legacy checkpoints and produces identical evidence from full paginated history. `paginated_history_matches_typescript`
- verifies a retained checkpoint on an abandoned branch instead of replacing it with the current leaf. `paginated_history_matches_typescript`
- blocks incomplete active-branch-only history rather than silently dropping the previous lineage. `paginated_history_matches_typescript`
- rejects matching IDs whose retained content no longer matches the recorded digest. `paginated_history_matches_typescript`
- does not treat a missing canonical journal as an empty historical session. `paginated_history_matches_typescript`
- accepts a verified empty journal with a null canonical branch. `paginated_history_matches_typescript`
- rejects revision drift and sanitizes backend diagnostics. `paginated_history_matches_typescript`
- rejects mismatched session identity, repeating cursors and changed replay content. `paginated_history_matches_typescript`
- retains whole records on output-limit failures and supports cancellation. `paginated_history_matches_typescript`
- rejects a page from another session despite matching revision and branch. `paginated_history_matches_typescript`
- records the same checkpoint a live session records, from paginated history. `paginated_history_matches_typescript`
- excludes memory-context entries from the active branch digest exactly as live checkpoints do. `paginated_history_matches_typescript`
- fails instead of mixing pages when the history revision changes between pages. `paginated_history_matches_typescript`

### `local/memory-store.test.ts`

- writes private project metadata without replacing valid metadata. `store_transactions_match_typescript`
- repairs missing project metadata while another store holds the writer lease. `store_transactions_match_typescript`
- repairs %s project metadata without writer ownership. `store_transactions_match_typescript`
- cleans up a failed atomic project metadata write and can retry initialization. `store_transactions_match_typescript`
- initializes canonical current memory and records idempotent checkpoints. `pi_and_rust_share_the_writer_lease_and_state_lock_without_lost_updates` and `store_transactions_match_typescript`
- counts accepted newer cursors from the same session until publication. `pi_and_rust_share_the_writer_lease_and_state_lock_without_lost_updates` and `store_transactions_match_typescript`
- drops only matching pending cursors and ignores them when recorded again. `store_transactions_match_typescript`
- restores project control when local eligibility changes during retry reset persistence. `store_transactions_match_typescript`
- projects current memory into session storage without making the projection authoritative. `projection_is_non_authoritative_and_refuses_symlinks`
- keeps semantically broken memory readable and projectable. `store_transactions_match_typescript`
- publishes a validated artifact and acknowledges only matching pending cursors. `store_transactions_match_typescript`
- rejects a compare-and-swap commit when canonical memory changed. `store_transactions_match_typescript`
- does not acknowledge a newer cursor recorded while the artifact was being produced. `store_transactions_match_typescript`
- preserves every pending cursor when recovering a legacy session-ID-only journal. `store_transactions_match_typescript`
- rolls back a state-write failure without acknowledging input or changing control. `store_transactions_match_typescript`
- preserves published journal evidence if control finalization fails after state acknowledgement. `store_transactions_match_typescript`
- does not roll back a completed publication if reset occurs before journal cleanup recovery. `store_transactions_match_typescript`
- recognizes committed success during %s without waiting for the writer lease. `store_transactions_match_typescript`
- recovers an interrupted failure-state write exactly once. `store_transactions_match_typescript`
- retains proof of commit when writing the success outcome fails. `store_transactions_match_typescript`
- keeps lease-loss rollback fenced and leaves checkpoints pending. `store_transactions_match_typescript`
- makes unchanged-output recovery idempotent before transaction cleanup. `store_transactions_match_typescript`
- preserves invalid canonical state rather than reinitializing %s. `store_transactions_match_typescript`
- preserves unsupported or malformed journal evidence %s. `store_transactions_match_typescript`
- rejects symlinked transaction directories without mutating their targets or canonical memory. `store_transactions_match_typescript`
- rejects a FIFO commit journal without blocking recovery. `store_transactions_match_typescript`

### `local/memory-control-state.test.ts`

All of these use `store_transactions_match_typescript`:

- creates private, separately versioned control without changing valid v1 state.
- persists 60s/300s backoff, then disables across checkpoints, projects and restarts. Replay covers retry timing, restart and durable disablement. Independent state is isolated per case.
- resets failures only after a proven successful publication.
- does not charge cancelled/blocked work, missing input or lease contention.
- cancels and resets from another store while the writer lease is still held. Replay calls the same unfenced operations on the store while the writer lease remains held.
- requires current exclusive ownership and exact active input for publication.
- explicitly resets durable disable without removing pending evidence or last-run reference.
- fails closed and preserves malformed or newer control: %s.
- rejects inconsistent active generation, cursors and timing rather than discarding ownership.
- rejects oversized control metadata without loading or replacing it.
- cancels an abandoned prior lease without consuming the retry budget.
- accounts for an expired current attempt once without a turn cap.
- recovers a committed attempt after journal cleanup as success, not paid work again.
- recovers output replacement with %s journal and exact cursors.
- restores the last canonical artifact when interrupted at %s.
- never creates empty canonical memory while an unreleased writer has recovery evidence.
- never repairs a publication fingerprint without acquiring writer ownership.
- rolls back an unacknowledged stale generation instead of publishing after reset.
- treats late failure after successful publication as success.
- requires processed-cursor evidence in addition to a pre-publication run manifest.
- uses retained run output and exact committed state if outcome evidence was interrupted.
- distinguishes an unchanged staged artifact from an unchanged published artifact.

### `local/memory-lease.test.ts`

- allows one owner and fences a replaced owner token. `lease_fences_replaced_owner_token`
- recovers a stale lock and rejects the old owner after takeover. `lease_takes_over_expired_locks`
- does not compromise its heartbeat when fencing metadata is written. `lease_heartbeat_preserves_fence_and_signals_lock_loss`
- migrates a stale legacy owner record without disturbing fresh legacy locks. `lease_migrates_stale_legacy_owner_and_preserves_fresh_lock`
- treats a populated stale legacy lock as still owned. `lease_leaves_populated_legacy_directory_owned`
- does not remove a successor lock when the old owner releases after takeover. `lease_fenced_release_leaves_successor_current`

### `local/memory-project.test.ts`

- uses a canonical path hash and never includes the path in the storage directory. `project_identity_and_discovery_match_typescript`
- falls back to a canonical cwd outside a repository. `project_identity_and_discovery_match_typescript`
- returns no projects when the storage directory does not exist. `project_identity_and_discovery_match_typescript`
- discovers persisted projects without requiring the workspace to exist or rewriting metadata. `project_identity_and_discovery_match_typescript`
- backfills private project metadata from a valid run while ignoring newer invalid manifests. `project_identity_and_discovery_match_typescript`
- can discover a legacy project while a writer owns its lease without writing metadata. `project_identity_and_discovery_match_typescript`
- skips invalid identities and metadata without falling back from a malformed project file. `project_identity_and_discovery_match_typescript`
- skips symlinked projects, metadata and run directories. `project_identity_and_discovery_match_typescript`

### `local/memory-history-owner.test.ts`

- preserves the previous diagnostic text without its redundant renderer dependency. `retained_catalog_and_previews_match_typescript`

### `local/memory-history.test.ts`

- adds standard retained memory sessions to current and all history with Memory labels. `retained_catalog_and_previews_match_typescript`
- keeps retained runs project-scoped. `retained_catalog_and_previews_match_typescript`
- loads only the newest retained runs when limited. `retained_catalog_and_previews_match_typescript`
- discovers malformed transcripts from validated headers and preserves earlier messages. `retained_catalog_and_previews_match_typescript`
- skips symlinks and FIFOs during bounded history discovery. `retained_catalog_and_previews_match_typescript`
- reports early, missing, malformed, and truncated artifacts without mutating them. `retained_catalog_and_previews_match_typescript`
- sanitizes untrusted diagnostic text before presentation. `retained_catalog_and_previews_match_typescript`

### `local/transcript-pages.test.ts`

- carries structured messages and a readable fallback instead of JSON. `retained_catalog_and_previews_match_typescript`
- keeps every page under the UI hint limit and tool calls beside their results. `memory_history_views_and_actions_match_typescript`

### `local/ui.test.ts`

- uses literal argv only after host confirmation. Not ported. Host console forms are unsupported. `open_directory_requires_host_console` checks the guard, not the opener.
- reports an opener failure. Not ported. Host console forms are unsupported. `open_directory_requires_host_console` checks the guard, not the opener.
- keeps exit code 1 as a failure on POSIX. Not ported. Host console forms are unsupported. `open_directory_requires_host_console` checks the guard, not the opener.
- accepts Explorer exit code 1 without treating spawn errors or termination as success. Not ported. Host console forms are unsupported. `open_directory_requires_host_console` checks the guard, not the opener.
- omits inspect when empty (filtered: %s) but retains search and refresh recovery. `memory_history_views_and_actions_match_typescript`
- lists recent runs first and loads every run only to search. `memory_history_views_and_actions_match_typescript`

### `local/memory-control-host.test.ts`

- clears status before joining a pending view so a later session cannot be cleared by stale shutdown. `history_rejects_duplicate_and_shutdown_closes_pending_view` covers view shutdown. The fixture does not simulate two sessions sharing status.

### `local/memory-control.test.ts`

- does not expose runtime enable or disable commands. `control_commands_stay_detached_during_an_active_run` checks the usage response for `disable`.
- starts explicit processing commands without waiting for completion. `control_commands_stay_detached_during_an_active_run` issues another run while a worker is parked between turns.
- reports a detached processing request failure. Not ported. The active command replay does not inject a coordinator error.
- refreshes the footer when memory status changes and stops after shutdown. Not ported. The control replay compares command notifications, not the timing of footer updates.
- ignores a stale shutdown after a replacement session starts. Not ported. The control replay does not replace the live session during shutdown.
- does not let an older refresh overwrite a newer pending count. Not ported. The control replay compares command notifications, not the timing of footer updates.
- defers the startup warning until automatic-disable control becomes readable. Not ported. No control replay temporarily makes the disable record unreadable.

### `local/memory-comparison.test.ts`

- publishes the same sourced wiki with full, JSONL, and view evidence. Not ported. The fixture compares scripted worker requests and files rather than output from a live model.

### `local/memory-lifecycle-process.test.ts`

- shares three failures, durable disablement, inspection, warning, and explicit recovery across processes. Not ported. The process-level workflow has no Rust fixture. The store replay verifies durable disablement.
- reconciles an abruptly terminated process before automatically continuing. Not ported. The worker fixture stops between turns but does not kill a process.

### `daemon-provider.test.ts`

- declares valid daemon provider contracts. `scheduler_discovers_projects_on_coalesced_and_periodic_wakes`
- activates lazily and dreams stored accepted updates through host workers with no session attachment. Not ported. The scheduler recording has no host models; it checks discovery, not unattended publication.
- keeps projects readable without models and never schedules a worker. `scheduler_discovers_projects_on_coalesced_and_periodic_wakes`
- schedules projects created after activation on a coordinator status change. `scheduler_discovers_projects_on_coalesced_and_periodic_wakes`
- rescans on an unreferenced ten-minute timer and deduplicates extra project roots. `scheduler_discovers_projects_on_coalesced_and_periodic_wakes`
- uses a custom runtime and all-session selector for an explicit team project. Not ported. The replay uses the injected runtime and default selector, not a custom team selector.
- resolves subdirectory sessions to their git-root project and materializes their checkpoints. Not ported. The scheduler recording does not create Git roots or nested sessions.
- keeps paginated project listings scoped without changing read access or cursors. Not ported. No replay exercises filtering across several scheduler history pages.
- does not discover stored project directories when discovery is disabled and refreshes explicit roots periodically. Not ported. The scheduler recording has discovery enabled.
- coalesces status-change rescans for two seconds. `scheduler_discovers_projects_on_coalesced_and_periodic_wakes`
- keeps scheduling enabled across rescans while the resolved scope is unchanged. Not ported. The replay does not configure a model scope.
- passes the allowed model scope to attachments and refreshes it on rescan. Not ported. The replay does not change model scope.
- keeps activation readable after a %s failure and retries scope on a debounced scan. Not ported. The replay does not inject a model scope failure.
- resolves activation while model scope is pending and schedules once it resolves. Not ported. The replay returns scope immediately.
- bounds a hung model scope and completes %s. Not ported. The replay does not hang model scope during settlement.
- aborts a hung scope wait when host maintenance closes. Not ported. The replay does not abort a pending scope call.
- keeps the resolved model scope after an aborted rescan without warning. Not ported. The replay does not interrupt a rescan.
- keeps scheduling after an interrupted worker without closing the provider. Not ported. No scheduler fixture interrupts a host-launched worker.
- refreshes cached session roots after git initialization on the periodic scan. Not ported. The periodic fixture adds a stored project, not a new Git root.
- blocks missing project roots with %i updates without failures and resumes when the root returns. Not ported. The scheduler fixture leaves project roots present.
- marks attachments draining before host maintenance interrupts an active dream. Not ported. No scheduler fixture drains an active worker on host cancellation.
- retries cleanup on dispose after settlement fails and releases its coordinator reference. Not ported. No scheduler fixture injects settlement errors.
- resolves activation before the first project scan finishes. `scheduler_discovers_projects_on_coalesced_and_periodic_wakes`
- retries transient project initialization failures on the next scan without duplicating attachments. Not ported. No scheduler fixture injects initialization failures.
- shares the extension coordinator and releases only its own attachments. Not ported. The wake fixture shares a coordinator but does not check attachment ownership during release.
- escalates a drain to force settlement without discarding pending evidence. Not ported. The scheduler replay only drains idle attachments.
- does not report busy for work owned by another coordinator attachment. Not ported. The scheduler replay does not test busy status for another attachment.

### `local/fixtures/memory-process-worker.test.ts`

- executes one isolated coordinator lifecycle. Not ported. This subprocess test supports the TypeScript process-level lifecycle suite. The Rust processing replays use scripted in-process workers.

### `local/memory-coordinator.test.ts`

- drains an accepted memory run without aborting it or starting more work. Not ported. No replay drains a running coordinator without cancellation.
- preserves pending checkpoints while a drained coordinator refuses new processing. Not ported. No replay submits new work after a drain.
- rejects invalid batch sizes. Not ported. The replay does not vary coordinator batch size.
- passes the selected root-session model and model scope to the dream runner. Not ported. The scripted coordinator case covers empty scope but not selected model preferences.
- notifies attached status subscribers when checkpoints and processing state change. Not ported. The scheduler fixture sees checkpoint notifications, not the sequence of processing notifications.
- runs explicit processing and ignores duplicate cursors. `scripted_dream_requests_match_typescript_and_publish` checks explicit processing. `store_transactions_match_typescript` checks duplicate cursors.
- waits for five accepted checkpoints and 24 hours after publication. Not ported. The coordinator replay uses an explicit run, not the automatic publication interval.
- batches a root checkpoint, redacts/bounds evidence, publishes, and refreshes the projection. `scripted_dream_requests_match_typescript_and_publish` checks publish; `staged_evidence_matches_typescript` checks the staged evidence.
- keeps evidence pending and requires an explicit project retry to bypass backoff. Not ported. No coordinator fixture waits through backoff and calls explicit retry.
- aborts an active worker when the writer lease is compromised without crashing TUI. Not ported. The lease takeover fixture fences an old holder before inference, not during inference.
- processes valid checkpoints when another checkpoint has changed evidence. `staged_evidence_matches_typescript` checks changed plus valid evidence; it does not drive coordinator checkpoint dropping.
- runs checkpoints recorded while a scheduled worker is active. Not ported. No replay writes a checkpoint during a scheduled worker.
- schedules checkpoints recorded while a forced worker is active. Not ported. No replay writes a checkpoint during an explicit worker.
- keeps unreadable checkpoints pending while the Sessions service is unavailable. Not ported. No coordinator fixture takes Sessions offline.
- drops an all-invalid batch until its cursor changes. Not ported. No replay tests whether an all-invalid batch is re-enabled by a new cursor.
- fills the batch past unreadable checkpoints in one run. Not ported. The staging replay fills past bad inputs, but does not exercise scheduler follow-ups.
- does not restore dropped checkpoints after a restart. Not ported. No coordinator replay restarts after dropping a checkpoint.
- enforces the eight-session durable metadata bound. Not ported. No replay exercises the eight-session coordinator cap.
- stops after the crossing delta without charging failed materializations to the byte target. `staged_evidence_matches_typescript`
- does not acknowledge pending evidence when shutdown cancels the isolated worker. Not ported. The interrupted worker fixture throws between turns; it does not cancel by shutting down the host.
- cancels before worker entry when shutdown overlaps persisted attempt creation. Not ported. No replay holds an attempt write open during shutdown.
- leaves normal TUI startup usable when no local model is configured. `scripted_dream_requests_match_typescript_and_publish`
- recovers stable root sessions on startup but does not scan child session paths. Not ported. No scheduler replay supplies recoverable root and child history.
- skips a session whose history cannot be read without restarting recovery for the others. Not ported. No scheduler replay injects a startup history failure for a single session.
- retries a failed session listing once without reading history. Not ported. No scheduler replay injects a listing failure.
- retries startup session listing without another attachment call and records stable sessions. Not ported. No scheduler replay waits for the listing retry timer.
- aborts an in-flight recovery read when processing is disabled and reruns it when re-enabled. Not ported. No replay toggles processing during recovery.
- aborts an in-flight recovery read on dispose. Not ported. No replay disposes during recovery.
- records startup recovery checkpoints that match the live checkpoint, excluding memory context on the active branch. `paginated_history_matches_typescript` checks checkpoint equivalence without a recovery timer.
- defers startup recovery until processing is enabled. Not ported. No replay enables processing after an initially disabled recovery.
- drains startup recovery without recording evidence after disposal begins. Not ported. No replay drains during startup recovery.
- pauses before model work when retained diagnostics cannot be safely accounted for. Not ported. No coordinator replay tampers with diagnostic storage before model selection.

### `local/memory-dreamer.test.ts`

- persists a standard memory session before creating the model session. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- flushes completed turns while the worker is still running and unsubscribes before disposal. `worker_turns_flush_and_classifier_guidance_matches_typescript` compares live journal bytes; it does not run Pi.
- persists a safe failed outcome when no low-tier model is available. `scripted_dream_requests_match_typescript_and_publish`
- treats an empty configured model scope as having no eligible models. `scripted_dream_requests_match_typescript_and_publish`
- redacts provider error fields before persisting the standard JSONL transcript. Not ported. The run-record replay checks error redaction in metadata, not on an assistant line.
- prefers a low-tier model from the selected model provider and family. Not ported. Selected provider and family ordering are not replayed.
- uses an available low-tier model when the selected provider has none. Not ported. Cross-provider fallback is not replayed.
- stages classifier decisions and gives the worker addressable original evidence. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- stages classifier guidance for more than 256 transcript candidates. Not ported. The classifier fixture does not stage 256 candidates.
- keeps mixed text/tool-call inspect records in original JSONL instead of a lossy view. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- does not use low thinking when some transcript entries still need review. `worker_turns_flush_and_classifier_guidance_matches_typescript` checks the medium thinking level passed to the factory.
- keeps the medium-thinking full-audit worker when classification fails or is unusable. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- falls back to full audit if split evidence cannot be staged. Not ported. No replay injects an error writing split evidence.
- lets the worker recover supporting evidence from misclassified noise without mirroring routine output. `worker_turns_flush_and_classifier_guidance_matches_typescript` checks that the original evidence and recovery instructions are available; it does not judge live model output.
- cancels before creating the worker when classification aborts. Not ported. The classifier fixture does not abort the classifier call.
- runs a filesystem-backed Pi session with no extensions or process access. `scripted_dream_requests_match_typescript_and_publish` compares the restricted worker request and rejects outside paths; it does not run the Pi session.
- aborts and disposes the Pi session without producing an artifact. Not ported. The interruption fixture returns an error; it does not abort a Pi session.
- uses only a high wall-clock failsafe for a runaway session. Not ported. The one-hour failsafe is not exercised.
- rejects an invalid cumulative input budget. `staged_evidence_matches_typescript`
- batches complete checkpoint deltas until reaching the cumulative input budget. `staged_evidence_matches_typescript`
- streams a large source file and ignores large abandoned branches. `two_pass_materialization_matches_typescript` checks branch filtering; it does not repeat the large-source load test.
- keeps oversized active evidence pending without writing partial JSONL. `staged_evidence_matches_typescript`
- isolates a changed checkpoint as a deterministic materialization failure. `staged_evidence_matches_typescript`
- honors cancellation before materializing source evidence. `staged_evidence_matches_typescript`

### `local/memory-persistent-coordinator.test.ts`

- opens stored pending work by cwd and dreams without a session attachment. Not ported. The scheduler recording uses a read-only persistent attachment. It does not replay persistent worker ownership or restart behavior.
- joins a project %s its context exists and keeps its timer after session detach. Not ported. The scheduler recording uses a read-only persistent attachment. It does not replay persistent worker ownership or restart behavior.
- keeps project-scoped recovery and scheduling isolated when tracking starts %s another context exists. Not ported. The scheduler recording uses a read-only persistent attachment. It does not replay persistent worker ownership or restart behavior.
- prefers a live session even when a persistent attachment requests the run. Not ported. The scheduler recording uses a read-only persistent attachment. It does not replay persistent worker ownership or restart behavior.
- re-arms cancelled session work through the persistent attachment. Not ported. The scheduler recording uses a read-only persistent attachment. It does not replay persistent worker ownership or restart behavior.
- records %s during daemon drain as cancelled and schedules it on restart. Not ported. The scheduler recording uses a read-only persistent attachment. It does not replay persistent worker ownership or restart behavior.
- re-arms %s cancellation without draining the attachment. Not ported. The scheduler recording uses a read-only persistent attachment. It does not replay persistent worker ownership or restart behavior.
- still stops scheduling when the last non-persistent attachment detaches. Not ported. The scheduler recording uses a read-only persistent attachment. It does not replay persistent worker ownership or restart behavior.

### `local/memory-run-retention.test.ts`

- does not create missing storage directories. `run_retention_matches_typescript`
- retains the newest 50 terminal records and removes only older records. `run_retention_matches_typescript`
- counts terminal statuses while preserving active and protected records. `run_retention_matches_typescript`
- preserves malformed and foreign records without blocking valid pruning. `run_retention_matches_typescript`
- tolerates a terminal workspace that was already removed. `run_retention_matches_typescript`

### `local/memory-run.test.ts`

- persists an in-memory journal through Runtime before the worker completes. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- surfaces a journal write failure on this and subsequent explicit flushes. Not ported. No replay injects a journal append failure.
- uses standard sessions with original project identity and private, separate working files. `run_records_and_reconciliation_match_typescript`
- retains useful error details while redacting credentials. `run_records_and_reconciliation_match_typescript`
- appends ordinary messages without rewriting or duplicating the pre-persisted header. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- distinguishes unknown usage and retains both pre-compaction and compaction inference. `run_records_and_reconciliation_match_typescript`
- enforces the terminal run count without needing another attempt to start. `run_retention_matches_typescript` checks the pruning decision; it does not drive a finish at the limit.
- reconciles a pre-attempt crash without consuming the retry budget or requiring pending work. `run_records_and_reconciliation_match_typescript`
- validates transcript ownership read-only before reconciling metadata. Not ported. The replay reconciles valid runs but does not supply mismatched transcript ownership.
- refuses oversized reconciliation transcripts before opening a SessionManager. Not ported. The replay does not exceed the reconciliation size limit.
- preserves failed worker session and manifest after coordinator cleanup. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- does not relabel committed memory as failed when its final diagnostic write fails. Not ported. No replay fails the final diagnostics write after a successful publication.

### `local/memory-scheduler.test.ts`

- allows only one cross-process worker for the same project. `pi_and_rust_share_the_writer_lease_and_state_lock_without_lost_updates` checks cross-process ownership; it does not launch two workers.
- derives the persisted publication deadline when a separate process next checks status. Not ported. No scheduler fixture reads the persisted publication deadline from a separate process.
- defaults the automatic publication interval to 24 hours. Not ported. The scheduler recording exercises discovery timers, not the automatic publication interval.
- retries writer lease contention on its targeted timer and processes pending evidence after release. `worker_turns_flush_and_classifier_guidance_matches_typescript` checks lease contention and stale takeover after an explicit wake; it does not exercise the writer retry timer.
- keeps retry control isolated by project. Not ported. No scheduler replay retries two projects independently.
- keeps retry state durable across explicit runs and new checkpoints. `store_transactions_match_typescript`
- retries automatically at the persisted backoff deadline instead of the publication interval. Not ported. No scheduler fixture advances to a persisted retry deadline.
- allows an explicit run to bypass retry backoff without resetting failures. Not ported. No scheduler fixture requests a backoff bypass after an inference failure.
- resets persisted failures after a successful publication. `store_transactions_match_typescript`
- shares an automatic three-attempt ceiling across attachments, survives restart, and recovers explicitly. `store_transactions_match_typescript` checks durable disablement and reset at the store boundary.
- cancels active work immediately when another attachment resets the project generation. Not ported. No scheduler fixture resets an active attempt from another attachment.
- fences publication without consuming a failure when a separate process resets an active attempt. `store_transactions_match_typescript` checks the generation fence at the store boundary.
- cancels a queued automatic worker when shutdown precedes runner entry. Not ported. No replay shuts down between queueing and worker entry.
- rechecks local eligibility after project context initialization before retry reset. Not ported. No replay changes eligibility during coordinator initialization.
- rolls back a breaker reset when local processing is disabled while reset waits. `store_transactions_match_typescript`
- keeps recall available but processing blocked when control metadata is corrupt. `store_transactions_match_typescript`
- retries initialization on the next attachment call after another writer releases ownership. Not ported. The lease fixture starts with an initialized store.

### `local/memory-shared-coordinator.test.ts`

- keys the registry by resolved directories and disposes only after the last idempotent release. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- shares checkpoint status and schedules accepted updates through attachment events without polling. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- pins the requesting driver environment and models, then preserves evidence on force settlement. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- drains only the attached driver without aborting its accepted run or driving new work. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- uses the caller runtime after a newer reader runtime is sealed. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- cancels a sealed closing driver through a live scheduling member without holding the writer lease. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- clears a sealed driver failure after its run ends before force settlement. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- uses a checkpoint caller for scheduling reads while a newer driver is sealed. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- retries a sealed recovery driver store failure once through a live driver. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- keeps explicit failures retryable, pauses automatic failures, and clears the pause for runNow. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- drains an in-flight run that rejects during lease cleanup. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- retries a project when the in-flight run fails during lease cleanup. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- keeps non-scheduling attachments readable without driving work: %s. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- aborts another attachment in process when a project retry resets its active attempt. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- retries an externally held writer lease after writerRetryMs without another attachment call. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.
- removes only the detached attachment listeners and keeps surviving attachments usable. Not ported. The wake fixture shares a coordinator. It does not replay attachment handoff, shutdown interleaving or runtime failures.

### `triage.test.ts`

- protects materialized interactive answers from confident noise decisions. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- packs every entry across provider-sized session chunks without claiming a final wiki decision. `worker_turns_flush_and_classifier_guidance_matches_typescript` checks capacity splits in one session, not standalone wiki candidate collection.
- keeps user answers and oversized evidence for original review. Not ported. The protected-answer replay does not test the oversized candidate.
- inspects mixed text and tool calls even when routine text would be noise. `worker_turns_flush_and_classifier_guidance_matches_typescript`
- falls back on missing provider capacity, failure, duplicate id, or abort. `worker_turns_flush_and_classifier_guidance_matches_typescript` covers classifier failure and separate no-classifier execution.
- inspects unexpected $type answers without losing source identity. Not ported. The classifier replay does not return unexpected answer types.
- reviews uncertain noise and entries that cannot fit one provider request. Not ported. The classifier replay constrains the number of items in a batch, not an item that is too large on its own.
- keeps every original JSONL record exactly once with its original identity and order. `worker_turns_flush_and_classifier_guidance_matches_typescript` compares split JSONL bytes and record order.
- renders full inspect text with source identity, and leaves mixed or malformed records in JSONL. `worker_turns_flush_and_classifier_guidance_matches_typescript`
