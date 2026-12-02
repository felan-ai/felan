# Memory extension

`felan_ext_memory::MemoryExtension` registers the `memory` capability. The original does not register tools. A root records checkpoints on `agent_settled`; a reader only recalls. Both send the hidden `felan-memory-context` message without triggering a turn. A copy of the memory wiki lives in session storage. Edits there do not change the canonical files. `/memory` opens retained-run history. It shows recent runs first and searches older retained runs on request.

The default adapter records checkpoints and recalls memory. It does not schedule workers. Part 2 supplies the coordinator and scheduler before this extension joins the default host.

## Verification

The tests do not start a daemon or client. The oracle scripts under `tests/` load built TypeScript and use isolated fixture directories under `/tmp`. Run a script with `--write` to record from the original again. Without Node or the built package, tests report the skip and replay the recorded fixtures.

- `lifecycle.json` has five checkpoint, 16 paginated-history and five recall cases. Rust checks the capability instruction, hidden message, prompt, status requests and hook registration. The recall replay uses a stand-in for the transcript access callback. It does not test the daemon's transcript locking or message persistence.
- `artifacts.json` has nine validation, 17 input materialization and 14 manifest cases. It also checks the canonical snapshot, the rebased projection and the exact prompt and dreaming instructions.
- `storage-peer.mjs` runs the built TypeScript store, locks and leases against a real temporary directory. The test runs a separate TypeScript-only baseline, then Rust, TypeScript and Rust record successive checkpoints for one session in the same store. Each side tries the state lock while the other holds it and sees `ELOCKED`. TypeScript also tries the writer lease while Rust holds it. The test compares the final state, control, project metadata and Markdown bytes, checks the two implementations' lock directory names, and compares their lease owner record fields.
- `store-oracle.mjs` records 69 cases in `store.json`. `store_transactions_match_typescript` replays each case, including atomic-write failures and recovery. It compares results, errors and exact bytes for state, control, project metadata, commit journals and canonical Markdown. It substitutes only fixture paths and generated lease tokens, checks the oversized control file by SHA-256, and checks rejection rather than parser wording for invalid state JSON. `recorded_store_cases_match_the_live_typescript_oracle` verifies the recording against Node and the built TypeScript package.
- `history-oracle.mjs` records five catalog cases, seven transcript previews and 15 view states in `history.json`. Rust checks the documents, structured messages, paging budgets, fallbacks and view actions. The runner test checks that duplicate opens do not create a second view and shutdown closes an open view.
- `project-oracle.mjs` records four project identity inputs and a 15-project discovery fixture. `lease-oracle.mjs` records seven lease cases, including heartbeat, stale takeover, legacy migration and cleanup after a failed acquisition. The Rust tests replay both recordings.

## Part 2 interfaces

- `MemoryHost` has `read_current`, `record_checkpoint` and `status`. `register_memory_context` registers the prompt and root-only hooks for a part 2 attachment that implements this trait. `MemoryExtension::with_host` constructs the prompt-only extension for a supplied host. Replace the default `LocalStoreHost` adapter when the coordinator owns the attachment lifecycle.
- `MEMORY_SCHEDULER_SERVICE` is the package's typed service key. Its `MemorySchedulerService::status` returns the status of each project.
- `read_memory_session_checkpoint` uses paginated `SessionsHistory`. `materialize_memory_session_checkpoint` pins one journal revision across both evidence passes. `materialize_memory_input_delta` accepts a replayable line stream for local journals. Both return evidence or the original public failure code and message.
- `LocalMemoryStore` exposes state and control records, checkpoint recording and dropping, filtered pending counts and processing snapshots, staging creation and cleanup, compare-and-swap `commit`, and attempt start, finish, cancel, reset and recovery. State and control reads return ordered JSON records. Processing snapshots return `StoredCheckpoint` values, which keep legacy fields and order when acknowledged. `BeginLocalMemoryAttempt`, `LocalMemoryAttemptIdentity`, `LocalMemoryAttemptOutcome` and `CheckpointFailure` carry the inputs for the coordinator. `state_lock` uses the TypeScript lock path and retry schedule. `LocalMemoryLease` exposes its token, owner time, verification and compromise signal. Part 2 must not call `state_lock` recursively or keep a lease alive after the runtime closes.
- `discover_local_memory_projects` takes `Arc<dyn AgentRuntime>` so it can acquire a writer lease for legacy backfill. It can discover a project without updating its metadata while another writer owns the lease.
- `list_local_session_history` exposes the project-scoped retained-run catalog. `read_memory_history_snapshot` and `memory_transcript_pages` read retained transcripts without modifying them. `MemoryHistoryView` presents the catalog and its transcript pages. Part 2 can reuse them when it owns command and attachment lifetime.
- The artifact, manifest and prompt functions are independent of session and worker lifetimes. `open_directory` only asks about host-audience support. It does not open a directory or send a session form.

## Not ported

- `/memory run` reports that scheduling is unavailable until part 2.
- Coordinator, dream worker, run records and retention, scheduler provider and full control command lifecycle belong to part 2.
- The open-directory action requires host console forms. It never falls back to a session audience or executes an opener. Unix lock and filesystem fixtures ran on macOS only.

## Differences

- Manifest, control and history dates must be RFC 3339 or an ISO calendar date, rather than any string accepted by V8's `Date.parse`. Collation uses the compiled ICU default rather than V8's process locale. Rust JSON cannot preserve lone UTF-16 surrogates, and invalid JSON uses the Rust parser's error text where errors are not classified.
- Relative I/O paths resolve against the runtime cwd. Lock callers supply retry durations instead of JavaScript retry option objects. Heartbeat errors use typed runtime codes and do not carry JavaScript causes. Release stops the Tokio heartbeat; a dropped handle leaves the directory for stale-lock recovery.
- Bounded snapshots reject symlinks, non-regular files and oversized state. A read of a directory with too many bytes can reject before decoding all files. Rust rejects cycles in startup history instead of following them forever. Processing snapshots reject pending records that lack a typed checkpoint or a string `recordedAt`. A transcript page drops optional fallback fields if those fields would make one oversized message exceed the page budget.
- Lease owner verification uses a bounded, no-follow 4 KiB snapshot. Stale legacy migration compares the full file metadata before replacement. Stale owner cleanup stops at the first error rather than scheduling all removals at once.

## Test map

The paths below are relative to `packages/ext-memory/test`. Each entry names a TypeScript test declaration, including parameterized declarations. A named Rust test covers the behavior exercised by the replay, not necessarily every fault injection in the TypeScript test. No TypeScript tests changed.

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

- loads and reports disabled scheduling without the %s capability. Not ported. The default coordinator registration and lifetime are part 2.
- releases a failed session attachment and shared coordinator when lifetime registration throws. Not ported. The default coordinator registration and lifetime are part 2.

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

- clears status before joining a pending view so a later session cannot be cleared by stale shutdown. `history_rejects_duplicate_and_shutdown_closes_pending_view` covers view shutdown. Cross-session status ownership belongs to part 2.

### `local/memory-control.test.ts`

- does not expose runtime enable or disable commands. Not ported as a dedicated test. The default command accepts only the empty argument, `run` and `open`.
- starts explicit processing commands without waiting for completion. Not ported. Scheduling belongs to part 2.
- reports a detached processing request failure. Not ported. Scheduling belongs to part 2.
- refreshes the footer when memory status changes and stops after shutdown. Not ported. Coordinator status subscription belongs to part 2.
- ignores a stale shutdown after a replacement session starts. Not ported. Coordinator status ownership belongs to part 2.
- does not let an older refresh overwrite a newer pending count. Not ported. Coordinator status subscription belongs to part 2.
- defers the startup warning until automatic-disable control becomes readable. Not ported. Coordinator startup warning belongs to part 2.

### `local/memory-comparison.test.ts`

- publishes the same sourced wiki with full, JSONL, and view evidence. Not ported. The full workflow needs the part 2 coordinator and worker.

### `local/memory-lifecycle-process.test.ts`

- shares three failures, durable disablement, inspection, warning, and explicit recovery across processes. Not ported. The full workflow needs the part 2 coordinator and worker.
- reconciles an abruptly terminated process before automatically continuing. Not ported. The full workflow needs the part 2 coordinator and worker.

