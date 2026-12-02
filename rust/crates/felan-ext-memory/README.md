# Memory extension

`felan_ext_memory::MemoryExtension` registers the `memory` capability. The original does not register tools. A root records checkpoints on `agent_settled`; a reader only recalls. Both send the hidden `felan-memory-context` message without triggering a turn. A copy of the memory wiki lives in session storage. Edits there do not change the canonical files.

This crate does not yet have parity with the TypeScript package. Do not enable it in the default host until it can recover the canonical store and present retained-run history.

## Verification

The tests do not start a daemon or client. `tests/lifecycle-oracle.mjs` and `tests/artifacts-oracle.mjs` load built TypeScript under isolated directories in `/tmp`. They record JavaScript output for Rust to replay with the same JSON key order. Run either script with `--write` to record from the original again. Without Node or the built package, tests report the skip and replay the recorded fixtures.

- `lifecycle.json` has five checkpoint, 16 paginated-history and five recall cases. Rust checks the capability instruction, hidden message, prompt, status requests and hook registration. The recall replay uses a stand-in for the transcript access callback. It does not test the daemon's transcript locking or message persistence.
- `artifacts.json` has nine validation, 17 input materialization and 14 manifest cases. It also checks the canonical snapshot, the rebased projection and the exact prompt and dreaming instructions.
- `storage-peer.mjs` runs the built TypeScript store, locks and leases against a real temporary directory. The test runs a separate TypeScript-only baseline, then Rust, TypeScript and Rust record successive checkpoints for one session in the same store. Each side tries the state lock while the other holds it and sees `ELOCKED`. TypeScript also tries the writer lease while Rust holds it. The test compares the final state, control, project metadata and Markdown bytes, checks the two implementations' lock directory names, and compares their lease owner record fields.

## Part 2 interfaces

- `MemoryHost` has `read_current`, `record_checkpoint` and `status`. `register_memory_context` registers the prompt and root-only hooks for a part 2 attachment that implements this trait. `MemoryExtension::with_host` constructs the prompt-only extension for a supplied host. Replace the default `LocalStoreHost` adapter when the coordinator owns the attachment lifecycle.
- `MEMORY_SCHEDULER_SERVICE` is the package's typed service key. Its `MemorySchedulerService::status` returns the status of each project.
- `read_memory_session_checkpoint` uses paginated `SessionsHistory`. `materialize_memory_session_checkpoint` pins one journal revision across both evidence passes. `materialize_memory_input_delta` accepts a replayable line stream for local journals. Both return evidence or the original public failure code and message.
- `LocalMemoryStore` exposes the canonical and staging paths, state and control reads, checkpoint writes, and session projections. `state_lock` uses the TypeScript lock path and retry schedule. `LocalMemoryLease` exposes its token, owner time, verification and compromise signal. Part 2 must not call `state_lock` recursively or keep a lease alive after the runtime closes.
- The artifact, manifest and prompt functions are independent of session and worker lifetimes. `open_directory` only asks about host-audience support. It does not open a directory or send a session form.

## Not ported

- Store publication, compare-and-swap, journal recovery, checkpoint dropping, processing snapshots and attempt control. The current store reads and updates ordinary checkpoint state. It refuses to initialize with staging contents, rather than resetting canonical memory without journal recovery. Control parsing currently validates only the top-level record fields.
- Legacy project discovery through run manifests and backfill under a lease. Project discovery only reads existing `project.json` files.
- Retained-run catalog and transcript preview, history documents and views, paging and search. `/memory` reports status in a notification instead of opening the history view. `/memory run` reports that scheduling is unavailable.
- Coordinator, dream worker, run records and retention, scheduler provider and full control command lifecycle belong to part 2.
- The open-directory action requires host console forms. It never falls back to a session audience or executes an opener. Unix lock and filesystem fixtures ran on macOS only.

## Differences

- Manifest dates must be RFC 3339 or an ISO calendar date, rather than any string accepted by V8's `Date.parse`. Collation uses the compiled ICU default rather than V8's process locale. Rust JSON cannot preserve lone UTF-16 surrogates, and invalid JSON uses the Rust parser's error text where errors are not classified.
- Relative I/O paths resolve against the runtime cwd. Lock callers supply retry durations instead of JavaScript retry option objects. Heartbeat errors use typed runtime codes and do not carry JavaScript causes. Release stops the Tokio heartbeat; a dropped handle leaves the directory for stale-lock recovery.
- Bounded snapshots reject symlinks, non-regular files and oversized state. A read of a directory with too many bytes can reject before decoding all files. Rust rejects cycles in startup history instead of following them forever.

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

- writes private project metadata without replacing valid metadata. Not ported. The storage peer compares project metadata bytes. Metadata replacement, permission and fault cases lack direct tests.
- repairs missing project metadata while another store holds the writer lease. Not ported. The storage peer compares project metadata bytes. Metadata replacement, permission and fault cases lack direct tests.
- repairs %s project metadata without writer ownership. Not ported. The storage peer compares project metadata bytes. Metadata replacement, permission and fault cases lack direct tests.
- cleans up a failed atomic project metadata write and can retry initialization. Not ported. The storage peer compares project metadata bytes. Metadata replacement, permission and fault cases lack direct tests.
- initializes canonical current memory and records idempotent checkpoints. `pi_and_rust_share_the_writer_lease_and_state_lock_without_lost_updates`
- counts accepted newer cursors from the same session until publication. `pi_and_rust_share_the_writer_lease_and_state_lock_without_lost_updates`
- drops only matching pending cursors and ignores them when recorded again. Not ported. Store publication, recovery and attempt controls are not implemented.
- restores project control when local eligibility changes during retry reset persistence. Not ported. Store publication, recovery and attempt controls are not implemented.
- projects current memory into session storage without making the projection authoritative. `projection_is_non_authoritative_and_refuses_symlinks`
- keeps semantically broken memory readable and projectable. Not ported. The artifact replay covers read normalization, not this disk case.
- publishes a validated artifact and acknowledges only matching pending cursors. Not ported. Store publication, recovery and attempt controls are not implemented.
- rejects a compare-and-swap commit when canonical memory changed. Not ported. Store publication, recovery and attempt controls are not implemented.
- does not acknowledge a newer cursor recorded while the artifact was being produced. Not ported. Store publication, recovery and attempt controls are not implemented.
- preserves every pending cursor when recovering a legacy session-ID-only journal. Not ported. Store publication, recovery and attempt controls are not implemented.
- rolls back a state-write failure without acknowledging input or changing control. Not ported. Store publication, recovery and attempt controls are not implemented.
- preserves published journal evidence if control finalization fails after state acknowledgement. Not ported. Store publication, recovery and attempt controls are not implemented.
- does not roll back a completed publication if reset occurs before journal cleanup recovery. Not ported. Store publication, recovery and attempt controls are not implemented.
- recognizes committed success during %s without waiting for the writer lease. Not ported. Store publication, recovery and attempt controls are not implemented.
- recovers an interrupted failure-state write exactly once. Not ported. Store publication, recovery and attempt controls are not implemented.
- retains proof of commit when writing the success outcome fails. Not ported. Store publication, recovery and attempt controls are not implemented.
- keeps lease-loss rollback fenced and leaves checkpoints pending. Not ported. Store publication, recovery and attempt controls are not implemented.
- makes unchanged-output recovery idempotent before transaction cleanup. Not ported. Store publication, recovery and attempt controls are not implemented.
- preserves invalid canonical state rather than reinitializing %s. Not ported. Invalid state preservation needs a fault fixture.
- preserves unsupported or malformed journal evidence %s. Not ported. Store publication, recovery and attempt controls are not implemented.
- rejects symlinked transaction directories without mutating their targets or canonical memory. Not ported. Store publication, recovery and attempt controls are not implemented.
- rejects a FIFO commit journal without blocking recovery. Not ported. Store publication, recovery and attempt controls are not implemented.

### `local/memory-lease.test.ts`

- allows one owner and fences a replaced owner token. `replaced_owner_record_fences_writer` and the storage peer test
- recovers a stale lock and rejects the old owner after takeover. Not ported. Lease expiry, stale takeover, legacy migration or heartbeat needs direct verification.
- does not compromise its heartbeat when fencing metadata is written. Not ported. Lease expiry, stale takeover, legacy migration or heartbeat needs direct verification.
- migrates a stale legacy owner record without disturbing fresh legacy locks. Not ported. Lease expiry, stale takeover, legacy migration or heartbeat needs direct verification.
- treats a populated stale legacy lock as still owned. Not ported. Lease expiry, stale takeover, legacy migration or heartbeat needs direct verification.
- does not remove a successor lock when the old owner releases after takeover. Not ported. Lease expiry, stale takeover, legacy migration or heartbeat needs direct verification.

### `local/memory-project.test.ts`

- uses a canonical path hash and never includes the path in the storage directory. Not ported. Project discovery and Git root selection lack a full replay.
- falls back to a canonical cwd outside a repository. `pi_and_rust_share_the_writer_lease_and_state_lock_without_lost_updates` compares project identity outside a Git repository.
- returns no projects when the storage directory does not exist. Not ported. Project discovery and Git root selection lack a full replay.
- discovers persisted projects without requiring the workspace to exist or rewriting metadata. Not ported. Project discovery and Git root selection lack a full replay.
- backfills private project metadata from a valid run while ignoring newer invalid manifests. Not ported. Legacy project backfill is not implemented.
- can discover a legacy project while a writer owns its lease without writing metadata. Not ported. Legacy project backfill is not implemented.
- skips invalid identities and metadata without falling back from a malformed project file. Not ported. Project discovery and Git root selection lack a full replay.
- skips symlinked projects, metadata and run directories. Not ported. Project discovery and Git root selection lack a full replay.

### `local/memory-history-owner.test.ts`

- preserves the previous diagnostic text without its redundant renderer dependency. Not ported. The retained-run catalog and preview are not implemented.

### `local/memory-history.test.ts`

- adds standard retained memory sessions to current and all history with Memory labels. Not ported. The retained-run catalog and preview are not implemented.
- keeps retained runs project-scoped. Not ported. The retained-run catalog and preview are not implemented.
- loads only the newest retained runs when limited. Not ported. The retained-run catalog and preview are not implemented.
- discovers malformed transcripts from validated headers and preserves earlier messages. Not ported. The retained-run catalog and preview are not implemented.
- skips symlinks and FIFOs during bounded history discovery. Not ported. The retained-run catalog and preview are not implemented.
- reports early, missing, malformed, and truncated artifacts without mutating them. Not ported. The retained-run catalog and preview are not implemented.
- sanitizes untrusted diagnostic text before presentation. Not ported. The retained-run catalog and preview are not implemented.

### `local/transcript-pages.test.ts`

- carries structured messages and a readable fallback instead of JSON. Not ported. Retained transcript paging is not implemented.
- keeps every page under the UI hint limit and tool calls beside their results. Not ported. Retained transcript paging is not implemented.

### `local/ui.test.ts`

- uses literal argv only after host confirmation. Not ported. Host console forms are unsupported. `open_directory_requires_host_console` checks the guard, not the opener.
- reports an opener failure. Not ported. Host console forms are unsupported. `open_directory_requires_host_console` checks the guard, not the opener.
- keeps exit code 1 as a failure on POSIX. Not ported. Host console forms are unsupported. `open_directory_requires_host_console` checks the guard, not the opener.
- accepts Explorer exit code 1 without treating spawn errors or termination as success. Not ported. Host console forms are unsupported. `open_directory_requires_host_console` checks the guard, not the opener.
- omits inspect when empty (filtered: %s) but retains search and refresh recovery. Not ported. The memory history view is not implemented.
- lists recent runs first and loads every run only to search. Not ported. The memory history view is not implemented.

### `local/memory-comparison.test.ts`

- publishes the same sourced wiki with full, JSONL, and view evidence. Not ported. The full workflow needs store publication and the part 2 coordinator.

### `local/memory-lifecycle-process.test.ts`

- shares three failures, durable disablement, inspection, warning, and explicit recovery across processes. Not ported. The full workflow needs store publication and the part 2 coordinator.
- reconciles an abruptly terminated process before automatically continuing. Not ported. The full workflow needs store publication and the part 2 coordinator.

