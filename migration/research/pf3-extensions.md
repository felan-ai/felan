# Extension state with multiple session workers

Paths in the tables are relative to `crates/`, with `felan-ext-` omitted from the first component. The review covers product code in 25 crates. Memory, Codebase Memory and Tasks have a separate review. Fusion was read but not changed or tested.

An activation belongs to one session. Under ADR-045, a root and its descendants use one worker, even when they share a provider. Roots on different workers may share the extension object, host services and process statics. A Tokio lock, watch or cancellation token can wake a waiter on either runtime. That does not move a task to the runtime of the waiter. The owner must keep driving its runtime until the root's shutdown hooks finish. Statements about that routing are conditional on daemon verification.

## Mutable state, caches and tasks

| Source | State or work | Two-runtime result |
| --- | --- | --- |
| `antigravity/src/lib.rs:34-58` | Extension clones share `Discovery` and a mutex-protected weak provider list. | Safe. Each provider belongs to one runtime object; worker lookup checks that object's identity. |
| `antigravity/src/activation.rs:42-70,142-194` | Synchronous mutexes protect executable discovery, warning deduplication and version-cell replacement. A Tokio `OnceCell` holds the in-flight version check, and a Tokio mutex holds the last model listing across a CLI call. | Safe. The invoking runtime drives the CLI call. Waiters share only the result and do not inherit its process or executor. |
| `antigravity/src/cli.rs:144` | A probe spawns cleanup of its local process handle. | Safe while the owner drives its runtime. The task has the process handle and no session UI callback. |
| `antigravity/src/process.rs:189,291-299` | Explicit disposal and the `Agy` drop fallback each spawn disposal. `Drop` looks up the current handle, not the creation handle. | Safe inside the provider actor. Dropping the live wrapper outside the owning runtime would put cleanup on the dropper or skip it without a current runtime. Verify actor shutdown and eviction in the daemon. |
| `antigravity/src/provider.rs:138,270-275,628` | A provider's actor starts on demand. A run spawns its file writer. | Safe when the daemon calls the provider and its descendant hooks on the root owner. The actor owns its process and the writer returns files through a join handle. |
| `antigravity/src/tool_bridge.rs:109,141,179-202` | The bridge spawns its listener and connection tasks. Synchronous mutexes guard dispatch state. | Safe. The bridge belongs to the provider actor, and requests reach that actor through channels. No bridge or connection object goes into process discovery. |
| `ask-user/src/tool.rs:57-76` | An optional injected host can outlive activations. Default registration uses the activation's UI. | The default is safe. An injected host must route requests by the supplied session context, not retain another activation's UI. The host is `Send + Sync`. |
| `background-bash/src/launches.rs:7-48`, `background-bash/src/manager.rs:93-100,135-137,521` | The process launch map uses a synchronous mutex and one watch per path. | A colliding launch used to replace the first watch and remove the path on drop. One counted slot now stays pending until the last guard drops. Waiters subscribe under the mutex and await after unlocking. |
| `background-bash/src/retention.rs:17-52,63-67` | A process map keeps one retention counter and cursor per store path. An atomic counts mutations, and the batch mutex guards the cursor across store I/O. | Safe. Both runtimes use the same batch and job locks. The manager releases its job lock before calling `drain`, so the batch can acquire job locks in the same order. |
| `background-bash/src/store.rs:22,200-213` | One process token marks foreground ownership. A synchronous mutex protects weak job locks keyed by path. Tokio job guards cover file I/O and process-state transitions in `manager.rs`. | Safe. The token is immutable after initialization. Both roots upgrade the same job lock while it has a live owner or waiter. The key is the constructed path, not a filesystem alias. |
| `background-bash/src/lib.rs:51-57,154,230` | Tokio once cells cache the probe and tool registration for one activation. A poller and a join set run notice work. | Safe under owner routing. The cells contain values, the poller uses that activation's manager, and shutdown stops polling and drains notice writes. |
| `background-bash/src/manager.rs:81,311`, `background-bash/src/pty.rs:132` | A manager shutdown read or write guard spans PTY start or cleanup. An entry mutex spans reads and log and completion writes. | Safe. The guards are activation-local. The host may attach a PTY by ID, but the per-job store lock still guards shared file state. |
| `background-bash/src/pty.rs:50` | Detached entry cleanup runs in a Tokio task using the owned process. | Safe if the owner remains live through shutdown. The task does not deliver another session's UI. |
| `background-bash/src/view.rs:256,278,288,298,356,417,435` | A presentation holds its active-view guard across loads, mutations and close. A separate cleanup mutex tracks a spawned close and its join. | Safe when action callbacks run on the view's owner. Closed handles belong to that view; two roots do not share the locks or handles. |
| `browser/src/installer.rs:299-339,397-419` | The process miss cache is a mutex-protected list keyed by weak runtime identity. | Safe between roots. Probe and installation I/O run outside the mutex, and a miss or invalidation for one runtime does not affect a different runtime object. The cache is not an installation lock. |
| `browser/src/lib.rs:58-75,121-125` | A Tokio `OnceCell` shares the verified invocation between the tool and authorization for one activation. | Safe. Initialization awaits detection on the calling task and stores the command and source, not a handle or child. |
| `browser/src/attachment.rs:121-146,240-277,395-461,597-629` | Each generation has one-time endpoint, lease and invocation fields, a short synchronous state lock, a watch and Tokio open and cleanup locks. | Safe with the callback on the owner. The open lock guards native CLI setup, and cleanup serializes lease and process teardown. Generation and cancellation checks fence a stale grant. |
| `browser/src/attachment.rs:287-331,439-441` | Authorization spawns negotiation and the host call. The `Attach` callback captures the requesting runtime. The lease revocation watcher runs inside attachment. | Before the fix a host could poll `Attach` on a foreign worker and move CLI setup and lease revocation there. Same-runtime calls still execute inline; foreign calls join work scheduled on the owner. If that runtime is gone, the callback denies attachment and attempts to close the lease without calling into the session. |
| `browser/src/live_view.rs:30-45,118-160`, `browser/src/tool.rs:215,287` | A live view stores reports under a short mutex and holds an async queue across host publication. It spawns reports and late repair. Port reads and shutdown use an activation-local Tokio lock. | Safe when tool and UI operations use the owner. All updates carry the originating ID. Test host publication ordering and shutdown with separate daemon workers. |
| `browser/src/image.rs:203` | Image fitting uses a blocking task. | Safe. It owns image data and returns the result to the waiting caller without a callback. |
| `claude-code/src/lib.rs:29-58`, `claude-code/src/models.rs:20-35` | Extension clones share a mutex-protected weak provider list. A second mutex guards process-wide inactive model IDs. | Safe as shared state. Provider lookup checks runtime identity. Model availability has a process-wide meaning, so an update from either root affects both, as before. |
| `claude-code/src/pipe.rs:143-151` | The drop fallback spawns disposal with the current handle. | Safe when provider work and disposal stay on the owner. A drop off-owner would move or skip disposal, so test the ownership in the daemon. |
| `claude-code/src/provider.rs:121-135,197,337,751` | Provider slots hold Tokio guards over SDK pipe operations, retirement and state changes. A stream and deferred retirement are spawned on their callers. | Safe under root placement. Slots are shared by descendants of the same root. Their guarded state includes a live pipe; moving a slot's work to another runtime is not supported. |
| `codemode/src/execute.rs:26-47,233-251,278-281` | A process `OnceLock` captures the configured worker limit and a Tokio semaphore. Each VM holds a permit in its blocking task. | Safe. The first caller fixes the process limit. Permit handoff wakes either runtime. The blocking task owns only its VM input and channel endpoints. |
| `codemode/src/vm.rs:127-129,183,328-333` | `Rc` and `RefCell` store the result, output and queued calls inside the VM. | Safe. Each VM builds and drops these objects inside one blocking call. No VM object crosses the channel. |
| `codex/src/patch.rs:264-296,444-462` | A synchronous map indexes weak Tokio path locks. The patch holds owned guards throughout filesystem writes and takes multiple locks in sorted order. | Safe for the same normalized path. Both workers acquire the same queue and the guard spans the first patch's write. Symlink aliases are outside the lexical key. |
| `codex/src/compaction.rs:107-122`, `codex/src/images.rs:28-33,332-340` | Compaction spawns deferred work for the current run. The image provider holds a per-activation HTTP client and spawns an availability lookup, which it aborts on drop. | Safe under owner routing. These tasks have session-specific state. The image client must not follow the provider to a different runtime after it opens a pooled connection. |
| `context-view/src/lib.rs:142-176,194` | A short mutex protects the latest prompt and project captures. A read guard covers the report command; shutdown cancels and waits for the write guard. | Safe. These are activation state and a local drain barrier, not a shared report queue. |
| `context/src/lib.rs:32-49,84,96,122-125` | A Tokio mutex guards context state; discovery keeps the guard across file reads. | Safe. Each activation gets its own state and runtime. Short non-discovery reads and resets do not hold the guard across I/O. |
| `discretestack/src/lib.rs:105-124` | The stream task resolves credentials and forwards events through a channel. | Safe. It owns request inputs and runs on the caller's runtime. Neither request credentials nor a client connection are stored in the static model catalog. |
| `fusion/src/lib.rs:25-57,104-115,429-454` | The app has a synchronous lifecycle mutex and a Tokio command lock. A linked cancellation task forwards a signal and is aborted when the link drops. | Deferred. The code creates one app per activation. Its command lock serializes work through stop. No process cache or captured runtime handle was found. |
| `insights/src/date.rs:30,39-52` | A `LazyLock` caches the system zone. A `cfg(test)` thread-local replaces it with UTC on the current thread. | Safe in product code. Tests must set the UTC guard on each runtime thread that computes a date; it is not inherited. |
| `insights/src/lib.rs:78,116-158,368-380` | The command queue spans one report, shutdown waits for it, and progress runs in a spawned task against the activation UI. | Safe if daemon command and UI delivery stay on the owner. The progress task consumes a channel and is joined by the command. |
| `insights/src/view.rs:76-137,151-230,272-286` | The view and its state have separate Tokio mutexes. Guards span UI open, close and refresh. Confirmation is spawned into an activation task tracker. | Safe under owner routing. Disposal cancels and waits for confirmation tasks. Guards and revision checks prevent a late action from overwriting the current view. |
| `markitdown/src/lib.rs:48-77,106-113` | A mutex-protected weak registry spans activations. Entries are found by exact runtime identity. | Safe. Another worker can change its own activation's atomic enabled flag without reusing its runtime or UI. |
| `markitdown/src/lib.rs:126-140,191-205,212-218,252-272` | The PDF and read queue spans detection and conversion. A detection guard moves into a spawned probe. The claimed PDF work runs in its own task. | Safe when events are delivered on the owning runtime. The queue handoff uses a Tokio owned guard, and probe results cache an invocation, not a process. |
| `markitdown/src/lib.rs:54,147`, `markitdown/src/command.rs:26-54`, `markitdown/src/savings.rs:54` | An activation mutex stores an install completion future. The install and savings reports spawn separately. | Safe under owner routing and host install serialization. Installation and reporting use the activation's runtime and services after the initiating hook can return. |
| `mcp/src/lib.rs:85-93,219-302`, `mcp/src/manager.rs:267-313,322-341` | Synchronous control protects a session's lifecycle and server slots. Tokio transition and connect guards span initialization and shutdown. | Safe. The same configured remote server has distinct transports in two roots. Closing one does not cancel the other's connection. |
| `mcp/src/transport.rs:159-160,369,475` | One-time protocol and session headers belong to a transport. That transport spawns its event readers. | Safe when the manager stays on its owner. The readers complete pending requests through synchronized state and channels. |
| `mcp/src/oauth.rs:99-144,189-198,242,292-314,414-438,505,556,623,765-775` | Active authorizations use a per-session mutex and watches. The process account map uses weak Tokio locks. A per-session cell holds the HTTP client. The presentation runs on the initiating runtime. | Safe under owner routing. A second root can wait for an account lock held across secret and network I/O, but its own presentation and cancellation stay with its activation. Do not share the HTTP cell with another root. |
| `output-style/src/lib.rs:191,233-246`, `output-style/src/savings.rs:10-54` | The turn hook spawns a savings report and keeps no join handle. It captures the shared host reporter and an owned measurement without a session callback. | Safe for concurrent hooks if the host serializes writes to a shared bucket. Root eviction does not stop the worker. Confirm report durability at daemon drain, when a whole runtime can stop. |
| `powerline/src/lib.rs:84-151,205,457-483,538-545` | Per-activation watches feed a refresh worker, which spawns git, model, usage and execution queries in a join set. | Safe under owner routing. Only the activation's worker publishes UI. Query results can come from shared services without sending another root's UI handle with them. |
| `prewalk/src/lib.rs:102-112,236,311-334,388-412`, `prewalk/src/selection.rs:131,241,360`, `prewalk/src/tools.rs:72` | The flow uses short synchronous state locks, a Tokio switch lock across selection, and a pending read or write barrier. The manual selection callback reads the activation's context. | Safe when the selection service invokes its callback on that activation's owner. The flow and its listener are not shared across roots. Verify the callback routing in the daemon. |
| `prewalk/src/lifecycle.rs:87-100` | A command spawns a send to the current session instead of waiting for it. | Safe if command admission and the session send stay on the owner. The detached task has only that session's access and runtime. |
| `prompt-history/src/lib.rs:66,99-126`, `prompt-history/src/view.rs:66,82-84,149,190-200,237,264,276,308` | Each activation keeps its current view, guarded action state, cleanup watch and tracked history tasks. View guards span presentation changes; one spawned cleanup owns the close ordering. | Safe under owner routing. Shared history calls return values; the UI and cleanup state belong to the activation. |
| `rtk-optimizer/src/command.rs:102-130`, `rtk-optimizer/src/lib.rs:130,258-283,423,573-575` | The install job guard spans onboarding, and a refresh guard spans the runtime probe. A synchronous mutex indexes per-activation gain segments. The savings send is spawned. | Safe between roots at these locks. They do not serialize process-wide installation; that stays with the host dependency service. Reports contain no cross-session callback. |
| `session-compaction/src/cache_state.rs:6`, `session-compaction/src/compact.rs:44`, `session-compaction/src/expiry.rs:28,42,147-180` | Session cache and compaction attempt state are activation-local. The expiry scheduler takes the caller's handle to spawn a cancelable timer; it does not cache the handle. | Safe if the hook runs on the owner and shutdown cancels the timer there. Generation and session ID checks reject stale callbacks. |
| `session-title/src/lib.rs:105-150,194-204,236-251` | A synchronous state lock tracks title attempts. Skip reporting and title generation are spawned; the latter owns a deadline and an attempt guard. | Safe under owner routing. The generation task uses the originating context, and shutdown cancels the current attempt and waits for its guard. |
| `subagents/src/savings.rs:37-54,153-208` | The subscription captures the owner handle. A short mutex orders tickets; a ticket holds entries across awaited listing and reporting, not the mutex. | Safe. A publisher on another runtime only queues a ticket and wakes the owner's runtime. Shutdown unsubscribes before draining. Stopping the publisher does not stop the report. |
| `web-access/src/lib.rs:40-99`, `web-access/src/extract.rs:64-84,212-222`, `web-access/src/ssrf.rs:170` | Tool configuration is activation-local. One extraction holds a Tokio mutex of per-origin cells. Each cell initializes one probe across HTTP; the map guard drops first. The pinned DNS client is per request. | Safe. No pooled client, probe state or executor is shared between activations. |

## Read-only process statics

The items below are initialized by `LazyLock` and then read concurrently. They hold no session context, worker handle or task. The web converter's tag handler reads its own element and walk context for each call. Insights' zone and background bash's process token are listed with their callers above.

| Source | State |
| --- | --- |
| `antigravity/src/cli.rs:178,179,184` | `VERSION`, `ID`, `AUTH`. |
| `ask-user/src/data.rs:29,53` | `QUESTIONS`, `ANSWERS`. |
| `ask-user/src/tool.rs:28` | `DEFINITION`. |
| `background-bash/src/lib.rs:32` | `DEFINITIONS`. |
| `background-bash/src/manager.rs:779` | `ANSI`. |
| `background-bash/src/output.rs:17,339` | `PATTERNS`, `WS`. |
| `background-bash/src/store.rs:24,29` | `RE`, `RE`. |
| `browser/src/attachment.rs:31,92` | `BROWSER_AUTHORIZATION_SERVICE`, `CONTROLS`. |
| `browser/src/installer.rs:150,185` | `ANSI`, `VERSION_RE`. |
| `browser/src/lib.rs:51` | `DEFINITIONS`. |
| `browser/src/live_view.rs:15` | `BROWSER_LIVE_VIEW_SERVICE`. |
| `claude-code/src/managed.rs:19,22,259` | `DEPS`, `ANSI`, `STAGING`. |
| `claude-code/src/models.rs:13` | `CATALOG`. |
| `codemode/src/lib.rs:20` | `DEFINITION`. |
| `codex/src/policy.rs:10` | `SCHEMA`. |
| `context-view/src/history.rs:136,153` | `PATH`, `NON_LITERAL`. |
| `context-view/src/report.rs:67,68,70,72,128` | `SCRIPT`, `INDEX`, `PACKAGE`, `EXTENSION`, `HEADING`. |
| `context/src/discovery.rs:9` | `FILE_TAG`. |
| `discretestack/src/data.rs:15` | `DISCRETESTACK_MODELS`. |
| `felan-api/src/lib.rs:28` | `DEFINITION`. |
| `fusion/src/models.rs:25` | `REDACT`. |
| `fusion/src/ui.rs:11` | `UI`. |
| `insights/src/parser.rs:39,46` | `RAGE`, `GIT`. |
| `insights/src/report.rs:14` | `ESCAPED_SCRIPT`. |
| `markitdown/src/diagnostic.rs:5` | `ANSI`. |
| `mcp/src/boundary.rs:542,545,551,555,559` | `ANSI`, `AUTH_SCHEME`, `QUERY_CREDENTIAL`, `FIELD_CREDENTIAL`, `HTTP_URL`. |
| `mcp/src/lib.rs:45` | `PARAMETERS`. |
| `mcp/src/oauth.rs:77` | `MCP_OAUTH_CALLBACK_SERVICE`. |
| `model-tools/src/lib.rs:34` | `DEFINITIONS`. |
| `powerline/src/git.rs:19,20,21,22` | `UP`, `AHEAD`, `BEHIND`, `AB`. |
| `powerline/src/presentation.rs:9` | `ANSI`. |
| `prewalk/src/classification.rs:7` | `QUESTIONS`. |
| `prewalk/src/evidence.rs:33,62,171` | `RULES`, `CODE`, `VERIFY`. |
| `prewalk/src/lib.rs:34,37` | `DEFINITIONS`, `PROMPTS`. |
| `prewalk/src/models.rs:41,86,183,231` | `O`, `PARAM`, `GLM`, `NUM`. |
| `rtk-optimizer/src/compact/text.rs:18` | `RE`. |
| `rtk-optimizer/src/runtime.rs:129` | `PREFIX`. |
| `rtk-optimizer/src/runtime/gain.rs:27,31,35` | `CAPTURE`, `DATABASE`, `MANIFEST`. |
| `rtk-optimizer/src/runtime/installer.rs:189,199` | `VERSION`, `CSI`. |
| `rtk-optimizer/src/runtime/recovery.rs:37` | `RECOVERY_NAME`. |
| `session-compaction/src/compact.rs:490` | `CLAIM`. |
| `session-compaction/src/diagnostic.rs:9` | `PATTERNS`. |
| `session-compaction/src/recall.rs:264` | `COLLATOR`. |
| `session-compaction/src/selection.rs:18,63,164,212` | `O`, `PARAM`, `GLM`, `NUM`. |
| `session-compaction/src/summary/evidence.rs:7` | `RE`. |
| `session-compaction/src/summary/mod.rs:278` | `RE`. |
| `session-title/src/selection.rs:9,157` | `RE`, `COLLATOR`. |
| `subagents/src/lib.rs:34` | `REGISTRATION`. |
| `subagents/src/routing.rs:31` | `DISCOVERY`. |
| `subagents/src/selection.rs:14,289,337,339,423,460` | `QUESTIONS`, `OPENAI_ID`, `GLM`, `KIMI_NEW`, `SIZE`, `VERSION`. |
| `web-access/src/content_find.rs:12,14` | `LETTER_OR_NUMBER`, `FOLDED_LETTER_OR_NUMBER`. |
| `web-access/src/extract/html.rs:13` | `MARKDOWN`. |
| `web-access/src/lib.rs:20` | `DEFINITIONS`. |
| `web-access/src/providers.rs:760` | `BODY`. |
| `web-access/src/registry.rs:38,43` | `COLLATOR`, `SIMPLE`. |

Prompt History and Output Style have no process statics in product code. The Ask User, Felan API and Model Tools declarations have no spawned task or async lock in the extension. Their I/O runs in the invoking session's tool future.

## Threaded checks in this unit

| Case | What it checks | Before a product fix |
| --- | --- | --- |
| `background_jobs_launch_on_two_session_runtimes_with_shared_storage` | Gates two PTY starts during their first log writes in one store. Both persist the command in their own job directory. | The original test gate at the metadata write passed before the fix. The final gate is after directory creation, so a first ID collision can retry rather than deadlock the test. |
| `colliding_launch_cannot_clear_another_runtimes_pending_job` | Drops the colliding guard on another runtime while the first guard stays live. A waiter must remain pending until the first guard drops. | Failed. The second drop removed the first launch's slot. |
| `sessions_on_two_runtimes_initialize_and_close_the_same_server_independently` | A loopback server holds both initializes at a barrier. After the first session closes, the second still has its own connected transport. | Passed. |
| `credentials_reuse_typescript_record_and_rotate_once_under_concurrency` | Holds the first token POST open while the second runtime enters refresh for the same account. Both see the same rotated token from one POST. | Passed. |
| `authorization_uses_one_host_form_and_exchanges_pkce_code` | Completes the loopback callback on a second runtime. One form stays on the initiating runtime, and both callers of the same authorization get the same outcome. | Passed. |
| `recorded_concurrent_exclusive_add` | Holds the first write open while the second runtime polls `apply_patch`. The second cannot enter file I/O and the results match the original recording. | Passed. |
| `unsubscribes_before_draining_pending_reports_at_shutdown` | Publishes from a second runtime and stops it. The owner's shutdown still waits for the report. | Passed. |
| `foreign_runtime_attachment_runs_on_the_requesting_session_runtime` | Polls one root's host callback on a different worker that also authorizes for its own root. The CLI must open on the originating worker and return the same authorization state as the inline call. | Failed. The foreign runtime ran the originating root's CLI. |
| `two_session_runtimes_return_from_the_hook_before_shared_savings_finish` | Two hooks use one gated reporter. Both return first, and each later reports the original measurement on its own runtime. | Passed. |
| `foreign_runtime_attachment_releases_a_lease_after_the_owner_runtime_stops` | Runs a late callback after its owner exits. It denies the attachment, closes the lease and does not open a CLI process. | Not run before the fix. |
| `codemode_worker_limit_is_shared_across_session_runtimes` | Exhausts the process semaphore on one runtime. A second runtime finds the same limit and waits until the first releases its permits. | Passed. |
