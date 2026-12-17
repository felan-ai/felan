# felan-engine

`AgentSession` owns one live agent and its `felan_session::Transcript`. The daemon owns admission, the session's lifetime, client attachments and the conversion of Pi events into protocol events. Subscribe once per live session, not once per prompt. Use `agent_settled`, not `agent_end`, to decide when a submitted run has finished.

## Create or resume

Start with the runtime for the admitted cwd, a transcript and a model registry. The same constructor handles fresh and resumed sessions. For example, inside an async function, with host values already resolved:

```rust
let transcript = match resume_path {
    Some(path) => felan_session::Transcript::open(path, agent_dir)?,
    None => felan_session::Transcript::create(runtime.cwd(), session_dir)?,
};
let mut options = felan_engine::SessionOptions::new(runtime.clone(), transcript, models);
options.settings = settings;
options.write_settings = settings_writer;
options.context = extension_context;
options.actions = handle;
options.runner = runner;
let session = felan_engine::AgentSession::compose(options).await?;
let subscription = session.subscribe(listener);
session.activate().await;
```

In this example, `handle` is a fresh `SessionHandle::default()`. Load `runner` using `handle.binding(runtime.clone())` for each package before moving both into `options`. Alternatively, construct `options` first and create package bindings from `options.actions`. The handle binds only once. Never reuse the previous session's handle when resuming. `AgentSession::create(options).await` combines `compose` and `activate` when no subscriber needs to be present during startup. `Transcript::in_memory(cwd)` avoids a session file. See `tests/oracle.rs` for both a file-backed creation and a reopen.

Pass a runtime whose cwd matches the intended transcript cwd. `compose` restores the current branch, not every entry in the file. A branch counts as existing only when its projection contains messages. An explicit `model` takes precedence over an available recorded model, then the configured default, then the first available model. Check `model_fallback` for restore failures. With no available model, construction can succeed but a prompt cannot start. `thinking_level` takes precedence over restored thinking, or a per-model setting on a fresh branch, then the global setting or `medium`. The engine clamps the result to the selected model. It restores tool selection from recorded system declarations and adds defaults for tools not mentioned there.

### Host inputs

- Supply an `Arc<dyn AgentRuntime>` with file access and shell policy for this cwd and session. The engine reads `AGENTS.md` in the cwd, then tries `CLAUDE.md` if the first read fails. An empty first file suppresses the fallback. The engine places nonblank instructions in a hidden `felan-project-instructions` custom message in request context, after the current system message. It does not write that injection to the transcript. Do not also append these instructions to the system prompt.
- Supply an `Arc<ModelRegistry>` with provider configuration, credentials and available models already resolved. For model cycling, pass resolved `scoped_models` with optional thinking levels. The engine does not look up account credentials or resolve model globs. Leave `stream_fn` unset to use the registry with the loaded packages' stream wrappers. Setting it replaces that chain rather than wrapping it.
- Create a `felan_extension::Runner` with the host's error handler. Await `runner.load(extension, overrides, binding)` for each enabled package **in host configuration order**. Do not sort by crate name or load concurrently. Handle errors and `LoadResult::MissingService`. Fill each binding's `agent_dir`, service registry, package UI and config callbacks as needed. Its defaults use the cwd as the agent directory, empty services and unavailable UI. Set `options.context.mode`, `has_ui` and the status sink to match that UI. The daemon must route interactions and replies; `activate` does not attach a client. See [felan-extension](../felan-extension/README.md) for the binding contract.
- Supply effective settings as a JSON object and optionally `write_settings`, which receives the updated object. Without the callback, changes to defaults stay in memory. The engine reads model and thinking defaults, per-model thinking levels, thinking budgets, steering and follow-up modes, image blocking, provider timeouts and retry settings. It does not open or merge settings files.
- Supply parsed skill records in `skills`, or leave it `None` and pass `skill_paths`. `Some(vec![])` explicitly disables skills. On activation the engine also accepts extension-discovered skill paths unless `skills` is explicit. Inspect `diagnostics` for resource and command errors. `/skill:name` expands before queueing or submission. Pass other prompt additions in `append_system_prompt`. Nonblank additions follow the capabilities of loaded packages in the Felan preamble's addendum.
- The engine starts with registered extension tools, fills missing names with runtime coding tools, then installs `custom_tools` by name. A package can therefore replace the built-in `bash`; an explicit custom tool can override either. The engine recreates model-aware tools on a model change. Do not register Pi's built-in tools again.
- Set `start.reason` and `start.previous_session_file` when the host knows why the session opened. The default is `Startup` without a previous file. Tests can pass `clock`, transcript `Sources` and `preview_sources` to pin message times, entry times and IDs. Production can leave these defaults in place.

## Calls used by the daemon

| Rust `AgentSession` method | TypeScript counterpart and behavior |
| --- | --- |
| `create`, `compose`, `activate` | `createAgentCoreSession` and `session.bindExtensions`. `compose` builds and binds without notifying startup handlers. `activate` sends `session_start`, discovers resources and refreshes tools once. |
| `prompt(text)`, `prompt_with(text, input)` | `session.prompt(text, options)`. `PromptInput` accepts images, source, expansion and streaming behavior. Commands and `input` handlers can return `Handled` without a run. A normal call returns `Started` after settlement. While busy, specify `Steer` or `FollowUp` to get `Queued`. A prompt submitted during settled dispatch returns `Deferred` and runs afterward. |
| `steer(text)`, `follow_up(text)` | `session.steer`, `session.followUp`. These queue text rather than starting an idle agent. Steering feeds the next eligible turn; follow-up waits until normal work and steering have drained. A matching extension command cannot be queued. |
| `queues`, `clear_queue` | `getSteeringMessages` and `getFollowUpMessages`, or `clearQueue`. Both return steering first and follow-up second. Clearing also clears both agent queues and emits `queue_update`. |
| `abort`, `wait_for_idle`, `is_streaming` | `abort`, `waitForIdle`, `isStreaming`. Abort signals the current run and cancels retry delay, then waits. `wait_for_idle` includes prompt preflight and deferred activity. Do not await it inside an active hook that must return for the run to finish. |
| `set_model(model, persist)`, `cycle_model(forward, persist)` | `setModel`, `cycleModel`. Both require an available provider. Cycling uses the configured scope when present and returns `None` for no switch, otherwise the model, effective effort and whether cycling used a scope. `persist` updates defaults, not whether the engine records the change in the transcript. |
| `set_thinking_level(level, persist)` | `setThinkingLevel`. The engine clamps effort, optionally updates the default and notifies selection automation. In a session with a classifier, an explicit no-op leaves automatic thinking enabled. Only a change of effective level emits `thinking_level_changed`. |
| `state`, `settings`, `options` | `session.state`, effective `settingsManager` values, and the inputs to `session.systemPrompt`. These return snapshots. Use `felan_engine::prompt::render(&session.options())` for prompt text. `options` reflects run-specific changes while a run is active. |
| `context`, `read_transcript(f)` | Pi's extension context factory and read access to `sessionManager`. `context` includes the live model, thinking, signal and prompt getter. `read_transcript` runs a synchronous closure under the transcript lock. Copy out what you need; do not reenter the session from the closure. |
| `active_tools`, `apply_tools(names)`, `refresh_tools` | `getActiveToolNames`, `setActiveToolsByName` and the tool refresh after registration or model selection. Applying names ignores unknown and hidden tools. Changes in declarations reach the transcript through the next system patch. |
| `subscribe(listener)`, `unsubscribe(id)` | `session.subscribe(listener)` and the unsubscribe function it returns. Rust returns a numeric token. Listeners run synchronously in registration order and receive `&serde_json::Value`. Copy the event if the daemon will process it later. |
| `shutdown(reason, target_session_file)` | The shutdown hook, context invalidation and `dispose` part of Pi session teardown. It closes admission to this session, aborts and waits, notifies extensions, resets selection ownership, invalidates the handle and clears listeners. It does not open another transcript. |

`SessionHandle::binding(runtime)` replaces building the Pi extension action bindings. `SessionHandle::session()` upgrades its weak reference to the live `Arc<AgentSession>` or returns an error before binding or after invalidation. Retain the strong session reference in the daemon registry. The session and handle share `selection`, the session-local model-selection ownership object.

For a root runtime with a classifier, call `options.actions.enable_turn_classification(true)` before loading extensions. This adds the shared registry to their bindings. Children can pass `false` to keep the registry private. Set `options.dynamic_thinking` to enable effort selection when no level is requested. To store savings, supply `options.dynamic_thinking_savings`. The first model request waits for the classifier's remaining preflight time, up to two seconds from the start of classification. Abort and shutdown cancel preflight without waiting for a provider response. See [the comparison instructions](../../migration/session-cases/k19/README.md).

The handle implements `felan_extension::HostActions`. `context` builds the Pi hook context. `send_message` replaces `sendCustomMessage` and honors `nextTurn`, steering, follow-up and `trigger_turn`. `get_active_tools`, `set_active_tools` and `refresh_tools` are the extension equivalents of reading, selecting and rebuilding active tools. `set_model` and `set_thinking_level` implement `pi.setModel` and `pi.setThinkingLevel`. Passing `false` requests an automated session-only change, not a new global default. The model action returns `false` for an unavailable provider; the synchronous thinking action schedules its extension notification.

The engine also installs the handle as `felan_agent::AgentHooks`. These callbacks replace Pi's internal loop bindings, not daemon RPCs. `transform_context` applies project instructions, extension context hooks and request-only system/tool filtering; `convert_to_llm` converts those messages for the model. `prepare_request` resynchronizes edited messages. `prepare_next_turn` refreshes the branch, model, tools and system patch. `finish_turn` runs the `turn_end` boundary. `before_tool_call` and `after_tool_call` implement `tool_call` argument edits or blocking and `tool_result` replacement. The daemon should not invoke these methods itself.

## Listener order and transcript writes

The JSON `type` strings below are the Pi `AgentSessionEvent` names, unchanged. They are not numbered daemon protocol events. `session_start`, `input`, `before_agent_start`, `model_select`, `thinking_level_select`, `agent_before_settle` and `session_shutdown` are extension hooks, not listener events.

1. Creation starts a `session` header. On a new branch the engine appends `model_change` if a model exists, then `thinking_level_change`. Resume does not duplicate those entries, except that a branch missing thinking gets a `thinking_level_change`. `felan-session` controls the file write: setup entries can remain in memory until the first user or assistant message. Startup itself sends no listener event.
2. A normal prompt emits `agent_start`, then `turn_start`. Each starting message has `message_start` then `message_end`: the changed system sections/tool declarations, if any, then the user or triggering custom message, then pending next-turn messages and messages from `before_agent_start`. The engine omits an unchanged system patch. The request-only cwd message does not generate either event. A handled command or input creates no automatic user entry.
3. An assistant reply emits `message_start`, zero or more `message_update` events, then `message_end`. Deltas do not write entries. At ordinary `message_end` the extension may replace the message. The listener sees the final version **before** the engine appends it. System, user, assistant and tool result roles append `message` entries; the custom role appends `custom_message`. Do not look up the new entry ID from inside that listener.
4. A tool call in the assistant message can produce `tool_execution_start`, optional `tool_execution_update`, then `tool_execution_end` for that call. Multiple calls can interleave. The tool result receives its own `message_start` and `message_end`. The assistant and the tool result are separate `message` entries. Execution events write no entries. `turn_end` contains the assistant message and tool results. Another `turn_start` follows if more work remains. The next turn can carry a system patch if tools or instructions changed.
5. Enqueueing emits `queue_update` with `steering` and `followUp`, without appending a message. On delivery the engine removes the matching text and emits `queue_update` before the user's `message_start`. Clearing undelivered text does not write it. A non-triggering custom message held during a run flushes at a safe boundary. This append path writes the `custom_message` **before** sending its `message_start` and `message_end`, as does idle non-triggering delivery.
6. Accepted turn-end or before-settle drafts append `custom`, `custom_message` or `context_edit` entries, rebuild context and emit `entry_appended` per entry. Ordinary message appends do **not** emit `entry_appended`. `agent_end` includes finalized `messages` and `willRetry`. Queued work, a retry or a before-settle continuation can lead to another `agent_start` before settlement.
7. On a retryable failure, the assistant error is a `message` entry. After `agent_end`, `auto_retry_start` reports the attempt, budget, delay and error. The engine appends null-replacement `context_edit` entries for the failed message and any associated tool results it removes from context, emitting `entry_appended` for each. The transcript retains the originals. A successful retry emits `auto_retry_end` after the successful assistant's `message_end` and before `turn_end`. Failure or cancellation can end the retry with `success: false` and `finalError`.
8. The final event is `agent_settled` with `aborted`. An in-flight provider abort can still produce a finalized assistant message with `stopReason: "aborted"`, `turn_end` and `agent_end`. There is no separate abort entry. A prompt deferred during settled dispatch starts a new sequence. Shutdown itself writes no entry.

Outside that sequence, a successful explicit model set appends `model_change`, even if it selects the same model. A switch can also clamp or restore effort. A changed effort appends `thinking_level_change` **before** emitting `thinking_level_changed`. Neither selecting a model nor saving settings emits a public model-change event. At prompt start the engine can also append a thinking entry to reconcile the branch with the live effort.

Manual and automatic compaction emit `compaction_start` and `compaction_end`. The engine persists the summary and rebuilds the model context before it notifies `session_compact` handlers. With overflow recovery, a null-replacement `context_edit` removes the failed response and any associated tool results from the next model request. The transcript retains the failed attempt. Tree navigation can append a summary of the branch the user leaves.

## Reproduce the fixtures

From the repository root, use the existing TypeScript `packages/agent-core/dist` and Node.js 22.23.4. No daemon, client, package installation or TypeScript build is required.

```sh
node crates/felan-engine/tests/generate.mjs         # Compare the original with the saved files
node crates/felan-engine/tests/generate.mjs --write # Regenerate deliberately
cargo test -p felan-engine
```

The generator creates `/tmp/felan-engine-pi-oracle-v1` exclusively. Run one generator at a time; do not remove a directory another run owns. It sets isolated home and agent directories, uses an in-process session and a loopback scripted provider, pins clocks and IDs, and cleans up on exit. If `dist/index.js` is missing it reports a skip, not a successful comparison. It writes `tests/oracle.json`, `tests/tiers.json` and `src/bash.json` only in `--write` mode. Review all three diffs rather than editing expected values by hand.

`tests/oracle.rs` replays eight fresh or resumed phases and compares 14 outgoing request bodies byte for byte, listener event values and complete transcript bytes. It separately checks the independent part of the `s01` system prompt and six non-shell coding tool declarations. The reference capability addendum and the replacement `bash` declaration require the configured feature packages. `tests/tiers.rs` checks model family, strength and tier choices against the recorded TypeScript implementation. This is coverage of the scripted provider, not a parity claim for other providers.

## Not ported

- **Images.** Prompt and queued images pass through without Pi's image decoding, resizing, model-specific size limits or omission hints. `images.blockImages` during conversion still applies. The engine does not have a shared prompt-image processor. The convenience `steer` and `follow_up` methods take text only; `prompt_with` accepts images and streaming behavior.
- **Tool calls inside tools.** The top-level tool loop works. It does not reproduce nested execution dispatch, `parentToolCallId`, nested usage accounting or nested tool inspection APIs. There is no public Pi-style callable-tool inventory or arbitrary invocation service on the session.
- **Providers and model setup.** `before_provider_headers` runs where Pi runs it, on the credential and caller headers before the adapter adds its own. Transport selection, arbitrary model fields and their original order, virtual routing and `routedModel`, dynamic/native provider registration, offline discovery and Pi's detailed OAuth/auth fallback flow are not reproduced. The host supplies an available registry. Initial selection uses the fallback described above rather than Pi's full provider preference table. Caller stream injection is replacement, not Pi's outer wrapper with setup-failure disposal.
- **Session replacement and history operations.** There is no in-place new, switch, resume, import, fork, cwd validation, cancellable replacement hook sequence or automatic host rebind. The daemon must validate the target before tearing down the old session, construct a new runtime and handle, and attach its projections to the new session. Export to HTML/JSONL, bug reports, session statistics and last-response convenience getters are not engine operations. Use transcript reads for existing history. New metadata mutations need a separate owner; a daemon should not synthesize a `message_end` to record them.
- **Resources and extension services.** No dynamic JavaScript package loader, general Pi resource loader, project trust prompt, package/event-bus discovery, hot reload or extension rebind. Only skill paths from `resources_discover` are consumed. There is no prompt-template expansion, theme loading, arbitrary context-file collection or client renderer/shortcut implementation. The host constructs compiled packages and their services in order. Built-in selection ownership and turn classification are present. The engine does not instantiate the three M1 feature packages or contribute their prompt text itself.
- **Host and UI conveniences.** No standalone Pi `executeBash`, buffered `bashExecution` transcript writer, `abortBash` or `bash_execution_update`. The model's runtime `bash` tool is separate; background processes belong to the background-bash extension and host. No Pi terminal UI, command-context replacement actions, `sendUserMessage` convenience wrapper, generic context refresh, cache warming, mutable queue-mode/retry controls, independent `abortRetry`, live settings reload or full `SettingsManager` storage. Prompt through the session, use the host actions above, and supply resolved settings on construction. Selection scopes are inputs and can grow on a persistent selection; there is no public `setScopedModels`, thinking-level cycle or full Pi inspection API.
- **Timing and provider coverage.** A streaming event holds the message as of that event, not Pi's live object (ADR-022). Chunk timing, error strings and behavior for providers outside the loopback fixtures have not been established as identical. See [agent session research](../../migration/research/engine/agent-session.md) and [prompt composition research](../../migration/research/engine/prompt-composition.md) for the original call paths.

## Pi error and tree cases

Run `node crates/felan-engine/tests/retry.mjs` with Node 22.23.4 and the built Pi 1.10.0 dependencies in `original/`. Run `node crates/felan-engine/tests/tree.mjs` to check the tree hooks against Pi. Add `--write` to either command to record again. `cargo test -p felan-engine` checks both sets of cases without Node.

Check that no session, CLI, ACP or tmux comparison is running before recording or comparing protocol cases. Move any existing reference aside first. Use the standard recorder and select the host and case:

```sh
FELAN_COMPARE_HOST=m1 FELAN_COMPARE_ONLY=compact-byte-limit node migration/tools/session-compare/run.mjs record --daemon ts
```

Record `compact-byte-limit`, `retry-upstream-sse` and `retry-malformed-response` on `m1`, `retry-throttling` on `k7`, and `session-tree-destination` on both `m1` and `k4`. Replace `record` with `compare` to check against TypeScript. For Rust, compare with `--daemon-cmd /tmp/felan-rust-target/k28/release/felan-daemon`. Run `node crates/felan-engine/tests/session-cases.mjs` to check request sequencing and branch summary input in the saved references.
